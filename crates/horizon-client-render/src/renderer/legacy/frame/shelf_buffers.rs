//! Retain plain shelf items in local coordinates. Rebuild the ordered draw
//! list from this frame's visible slots, never from a saved camera pose.
use super::*;
use smallvec::SmallVec;
use std::sync::atomic::{AtomicU64, Ordering};

const UPLOAD_BYTES: usize = 512 << 10;
const MAX_PAGES: usize = 64;
const MAX_ITEMS: usize = 4096;

pub struct ShelfTemplate {
    id: u64,
    pub vertices: Box<[Vertex]>,
    pub eligible: bool,
}

impl ShelfTemplate {
    pub fn new(vertices: Vec<Vertex>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        // WorldSink has already shaded these faces. Anything requiring a
        // different state, glint, a late pass or special normals stays live.
        let eligible = !vertices.is_empty()
            && vertices.len().is_multiple_of(4)
            && vertices
                .iter()
                .all(|v| v.layer & 0xffff == 0 && v.normal == crate::mesher::CULL_BACK);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            vertices: vertices.into_boxed_slice(),
            eligible,
        }
    }
}

pub struct ShelfDraw {
    pub first: usize,
    pub at: [i32; 3],
    pub offset: Vec3,
    pub light: u32,
    pub template: Arc<ShelfTemplate>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    model: u64,
    at: [i32; 3],
    offset: [u32; 3],
    light: u32,
}
impl ShelfDraw {
    fn key(&self) -> Key {
        Key {
            model: self.template.id,
            at: self.at,
            offset: self.offset.to_array().map(f32::to_bits),
            light: self.light,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct ShelfStats {
    pub eligible: u64,
    pub resident: u64,
    pub uploaded: u64,
    pub draws: u64,
}

#[derive(Clone, Copy)]
struct Run {
    texture: usize,
    first: u32,
    count: u32,
}

struct Page {
    origin: [i32; 3],
    mesh: dx::Mesh,
    runs: Vec<Run>,
    last: u64,
}

struct Slot {
    page: usize,
    runs: Range<usize>,
}

struct Packet {
    quads: Range<usize>,
    calls: Range<usize>,
    before: usize,
}

type Segments = SmallVec<[(usize, Range<usize>, Option<usize>); 5]>;

#[derive(Default)]
pub(in crate::renderer::legacy) struct Cache {
    input: Vec<ShelfDraw>,
    context: Option<(u64, u64)>,
    pages: Vec<Page>,
    slots: HashMap<Key, Slot>,
    budget: usize,
    frame: u64,
    retry: u64,
    scratch: Vec<dx::Vertex>,
    calls: Vec<(usize, Run)>,
    packets: Vec<Packet>,
    pub(super) matrices: (Mat4, Mat4),
    pub(in crate::renderer::legacy) stats: ShelfStats,
}

impl Cache {
    pub(in crate::renderer::legacy) fn new(budget: usize) -> Self {
        Self {
            budget,
            ..Default::default()
        }
    }

    pub(in crate::renderer::legacy) fn stage(&mut self, items: &mut Vec<ShelfDraw>) {
        self.input.clear();
        std::mem::swap(items, &mut self.input);
        self.stats = ShelfStats::default();
    }

    pub(in crate::renderer::legacy) fn bytes(&self) -> usize {
        self.pages.iter().map(|p| p.mesh.bytes() as usize).sum()
    }

    pub(in crate::renderer::legacy) fn clear(&mut self) {
        *self = Self::new(self.budget);
    }

    // Keep slots stable across visibility changes. Only recycle buffers
    // absent for a while, so a full cache cannot thrash on a crowded frame.
    fn make_room(&mut self, bytes: usize, items: usize) -> bool {
        while self.pages.len() >= MAX_PAGES
            || self.bytes() + bytes > self.budget
            || self.slots.len() + items > MAX_ITEMS
        {
            let Some((old, _)) = self
                .pages
                .iter()
                .enumerate()
                .filter(|(_, p)| self.frame.saturating_sub(p.last) > 120)
                .min_by_key(|(_, p)| p.last)
            else {
                return false;
            };
            self.pages.swap_remove(old);
            self.slots.retain(|_, slot| {
                if slot.page == old {
                    return false;
                }
                if slot.page == self.pages.len() {
                    slot.page = old;
                }
                true
            });
        }
        true
    }

    fn upload(&mut self, device: &mut dx::Device, atlas: &Pixels) -> Result<()> {
        let limit = device
            .max_vertices()
            .min(self.budget.min(UPLOAD_BYTES) / size_of::<dx::Vertex>());
        let mut vertices = std::mem::take(&mut self.scratch);
        vertices.clear();
        let mut slots = Vec::new();
        let mut runs = Vec::new();
        let mut origin = None;
        let pixels = atlas.view();
        for item in &self.input {
            if self.slots.contains_key(&item.key())
                || !item.template.eligible
                || item.template.vertices.len() > limit
            {
                continue;
            }
            if vertices.len() + item.template.vertices.len() > limit || slots.len() == MAX_ITEMS {
                break;
            }
            // Keep nearby slots together in stream order. The buffer origin
            // lies on a section boundary and stays fixed for its lifetime.
            let base = *origin.get_or_insert_with(|| item.at.map(|x| x & !15));
            let shift = (DVec3::from_array(item.at.map(f64::from))
                - DVec3::from_array(base.map(f64::from)))
            .as_vec3()
                + item.offset;
            let first = vertices.len();
            let start = runs.len();
            for quad in item.template.vertices.as_chunks::<4>().0 {
                let source = quad.each_ref().map(|v| {
                    let mut dst = vertex(v);
                    dst.pos = (Vec3::from(v.pos) + shift).to_array();
                    dst.light = light_uv((item.light & 255) | (item.light & 0xff00).max(v.light));
                    dst
                });
                // The main atlas never moves tiles. Use the same clipping
                // and seam windows as the live non-compact path.
                pixels.polygon(&source, |texture, poly| {
                    let at = vertices.len();
                    atlas::quads(poly, &mut vertices);
                    let n = (vertices.len() - at) as u32;
                    if n == 0 {
                        return;
                    }
                    if runs.len() > start
                        && let Some(Run {
                            texture: page,
                            count,
                            ..
                        }) = runs.last_mut()
                        && *page == texture
                    {
                        *count += n;
                    } else {
                        runs.push(Run {
                            texture,
                            first: at as u32,
                            count: n,
                        });
                    }
                });
                if vertices.len() > limit {
                    break;
                }
            }
            if vertices.len() > limit {
                vertices.truncate(first);
                runs.truncate(start);
                if first != 0 {
                    break;
                }
                continue;
            }
            if runs.len() > start {
                slots.push((item.key(), start..runs.len()));
            }
        }
        self.scratch = vertices;
        let bytes = self.scratch.len() * size_of::<dx::Vertex>();
        if slots.is_empty() || !self.make_room(bytes, slots.len()) {
            self.retry = self.frame + 60;
            return Ok(());
        }
        // Keep full item precision even on devices that compact terrain.
        let upload = if device.compact_vertices() {
            device.mesh_encoded(&dx::EncodedVertices::new(&self.scratch, false))
        } else {
            device.mesh(&self.scratch)
        };
        let mesh = match upload {
            Ok(mesh) => mesh,
            Err(e) if dx::is_device_lost(e.as_ref()) => return Err(e),
            Err(_) => {
                self.retry = self.frame + 120;
                return Ok(());
            }
        };
        self.stats.uploaded += self.scratch.len() as u64;
        let page = self.pages.len();
        for (key, runs) in slots {
            self.slots.insert(key, Slot { page, runs });
        }
        self.pages.push(Page {
            origin: origin.unwrap(),
            mesh,
            runs,
            last: self.frame,
        });
        Ok(())
    }

    pub(super) fn prepare(
        &mut self,
        device: &mut dx::Device,
        atlas: &Pixels,
        len: usize,
    ) -> Result<()> {
        self.packets.clear();
        self.calls.clear();
        self.frame = self.frame.wrapping_add(1);
        if self.input.is_empty() || self.budget == 0 {
            return Ok(());
        }
        let _time = crate::spans::guard("d3d9_shelf_buffers");
        let context = Some((device.resets, atlas.revision()));
        if self.context != context || self.pages.iter().any(|p| !p.mesh.resident()) {
            self.pages.clear();
            self.slots.clear();
            self.context = context;
            self.retry = 0;
        }
        let mut missing = false;
        let mut end = 0;
        for item in &self.input {
            if !item.template.eligible
                || item.first < end
                || !item.first.is_multiple_of(4)
                || item.first.saturating_add(item.template.vertices.len()) > len
            {
                return Ok(());
            }
            end = item.first + item.template.vertices.len();
            self.stats.eligible += item.template.vertices.len() as u64;
            if let Some(s) = self.slots.get(&item.key()) {
                self.pages[s.page].last = self.frame;
            } else {
                missing = true;
            }
        }
        if missing && self.frame >= self.retry {
            self.upload(device, atlas)?;
        }
        for item in &self.input {
            let Some(slot) = self.slots.get(&item.key()) else {
                continue;
            };
            let count = item.template.vertices.len();
            self.stats.resident += count as u64;
            append(
                &mut self.packets,
                &mut self.calls,
                item.first / 4..(item.first + count) / 4,
                slot.page,
                &self.pages[slot.page].runs[slot.runs.clone()],
            );
        }
        Ok(())
    }

    pub(super) fn has_packets(&self) -> bool {
        !self.packets.is_empty()
    }
    pub(super) fn insert_before(&mut self, index: usize, before: usize) {
        self.packets[index].before = before;
    }
    pub(super) fn segments(&self, ranges: [Range<usize>; 5], phase: u8) -> Segments {
        split(ranges, if phase <= 1 { &self.packets } else { &[] })
    }
}

// Adjacent slots can share a draw only when their output is contiguous on
// the same page and no live geometry intervenes. Preserve every other gap.
fn append(
    packets: &mut Vec<Packet>,
    calls: &mut Vec<(usize, Run)>,
    quads: Range<usize>,
    page: usize,
    runs: &[Run],
) {
    if packets.last().is_none_or(|p| p.quads.end != quads.start) {
        packets.push(Packet {
            quads: quads.clone(),
            calls: calls.len()..calls.len(),
            before: 0,
        });
    }
    let packet = packets.last_mut().unwrap();
    packet.quads.end = quads.end;
    for &run in runs {
        if calls.len() > packet.calls.start
            && let Some((p, last)) = calls.last_mut()
            && *p == page
            && last.texture == run.texture
            && last.first + last.count == run.first
        {
            last.count += run.count;
        } else {
            calls.push((page, run));
        }
    }
    packet.calls.end = calls.len();
}

// Never allow an ordered face run to cross an inserted buffer. F3 source
// boundaries enclose complete shelf items, even when one range is empty.
fn split(ranges: [Range<usize>; 5], packets: &[Packet]) -> Segments {
    let mut output = Segments::new();
    let mut next = 0;
    for (part, range) in ranges.into_iter().enumerate() {
        let mut start = range.start;
        while let Some(p) = packets.get(next)
            && p.quads.start < range.end
        {
            debug_assert!(start <= p.quads.start && p.quads.end <= range.end);
            if start < p.quads.start {
                output.push((part, start..p.quads.start, None));
            }
            output.push((part, p.quads.clone(), Some(next)));
            start = p.quads.end;
            next += 1;
        }
        if start < range.end {
            output.push((part, start..range.end, None));
        }
    }
    output
}

impl Renderer {
    fn draw_live_pixels(&mut self, batches: &[Batch], compact: bool) -> Result<()> {
        if batches.is_empty()
            || (self.entity_staging && self.try_stage_entity_batches(batches, &[], compact)?)
        {
            return Ok(());
        }
        draw_pixels(
            &mut self.device,
            self.hud.atlas.entity_or_main(compact),
            &self.lightmap,
            batches,
            false,
        )
    }

    pub(super) fn draw_with_shelves(
        &mut self,
        camera: DVec3,
        fog: Option<dx::Fog>,
        batches: &[Batch],
        sprites: &[Batch],
        compact: bool,
    ) -> Result<()> {
        self.hud.atlas.prepare(&mut self.device)?;
        let (view, projection) = self.shelf_buffers.matrices;
        let state = DrawState {
            blend: Blend::Alpha,
            lightmap: true,
            depth_test: true,
            depth_write: true,
            cull: true,
            alpha_test: true,
            alpha_ref: 25,
            fog,
            linear: self.linear,
            mipmaps: false,
            ..Default::default()
        };
        let mut first = 0;
        for i in 0..self.shelf_buffers.packets.len() {
            let before = self.shelf_buffers.packets[i].before;
            self.draw_live_pixels(&batches[first..before], compact)?;
            first = before;
            let start = self.entity_timing.as_ref().map(|_| Instant::now());
            let textures = self.hud.atlas.textures();
            let cache = &mut self.shelf_buffers;
            let mut active = None;
            for &(page, run) in &cache.calls[cache.packets[i].calls.clone()] {
                let buffer = &cache.pages[page];
                if active != Some(buffer.origin) {
                    let offset =
                        (DVec3::from_array(buffer.origin.map(f64::from)) - camera).as_vec3();
                    self.device.transform(
                        Mat4::from_translation(offset).to_cols_array(),
                        view.to_cols_array(),
                        projection.to_cols_array(),
                    )?;
                    active = Some(buffer.origin);
                }
                if let Some(texture) = &textures[run.texture] {
                    self.device.state(state, texture, Some(&self.lightmap))?;
                    self.device.draw(&buffer.mesh, run.first, run.count)?;
                    cache.stats.draws += 1;
                }
            }
            self.device.transform(
                Mat4::IDENTITY.to_cols_array(),
                view.to_cols_array(),
                projection.to_cols_array(),
            )?;
            if let (Some(start), Some(t)) = (start, self.entity_timing.as_mut()) {
                t.block_cpu += start.elapsed();
            }
        }
        self.draw_live_pixels(&batches[first..], compact)?;
        if !sprites.is_empty()
            && !(self.entity_staging && self.try_stage_entity_batches(&[], sprites, compact)?)
        {
            for b in sprites {
                self.device
                    .state(b.state, &self.sprites.pages[b.page], Some(&self.lightmap))?;
                self.device.draw_transient(&b.vertices)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_adjacent_visible_geometry_with_the_same_material_can_merge() {
        let mut packets = Vec::new();
        let mut calls = Vec::new();
        for (quad, page, texture, first) in [
            (2, 0, 2, 0),
            (3, 0, 2, 4),  // contiguous
            (4, 0, 2, 12), // an invisible slot
            (5, 1, 2, 16), // different buffer
            (6, 1, 3, 20), // different texture
            (8, 1, 3, 24), // live slot at 7
        ] {
            append(
                &mut packets,
                &mut calls,
                quad..quad + 1,
                page,
                &[Run {
                    texture,
                    first,
                    count: 4,
                }],
            );
        }
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[0].1.count, 8);
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[0].calls, 0..4);
        assert_eq!(packets[1].calls, 4..5);
        for ranges in [
            [0..2, 2..9, 9..11, 11..12, 12..14],
            [0..14, 0..0, 0..0, 0..0, 0..0],
        ] {
            let segments = split(ranges, &packets);
            assert!(segments.iter().flat_map(|(_, r, _)| r.clone()).eq(0..14));
            assert!(
                segments
                    .iter()
                    .filter_map(|(_, r, p)| p.map(|n| (r.clone(), n)))
                    .eq([(2..7, 0), (8..9, 1)])
            );
        }
    }

    #[test]
    fn slot_identity_tracks_model_placement_and_light_but_not_visible_order() {
        let v = Vertex {
            pos: [0.; 3],
            uv: [0.; 2],
            layer: 0,
            color: 0xffffffff,
            light: 0,
            normal: crate::mesher::CULL_BACK,
            glint_uv: [0.; 2],
        };
        let template = Arc::new(ShelfTemplate::new(vec![v; 4]));
        assert!(template.eligible);
        assert!(!ShelfTemplate::new(vec![Vertex { layer: 7, ..v }; 4]).eligible);
        assert!(
            !ShelfTemplate::new(vec![
                Vertex {
                    normal: [0; 4],
                    ..v
                };
                4
            ])
            .eligible
        );
        let mut slot = ShelfDraw {
            first: 0,
            at: [1, 2, 3],
            offset: Vec3::ZERO,
            light: 0,
            template,
        };
        let key = slot.key();
        slot.first = 96;
        assert!(key == slot.key());
        slot.light = 0x3030;
        assert!(key != slot.key());
        slot.light = 0;
        slot.offset.x = 0.3125;
        assert!(key != slot.key());
        slot.offset = Vec3::ZERO;
        slot.at[2] += 1;
        assert!(key != slot.key());
        slot.at[2] -= 1;
        slot.template = Arc::new(ShelfTemplate::new(vec![v; 4]));
        assert!(key != slot.key());
    }
}
