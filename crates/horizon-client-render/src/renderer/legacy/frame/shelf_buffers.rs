//! Retain shelf items, frame bodies and framed items in local coordinates. Rebuild the ordered draw
//! list from this frame's visible slots, never from a saved camera pose.
mod sides;
use super::*;
use smallvec::SmallVec;
use std::sync::atomic::{AtomicU64, Ordering};

const UPLOAD_BYTES: usize = 512 << 10;
const MAX_PAGES: usize = 64;
const MAX_ITEMS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Kind {
    Shelf,
    Body,
    Item,
}

/// Temporary SWVP trial. Normal builds pass None and never create shadows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemPath {
    Buffered,
    Direct,
    ShelfSides,
    BothSides,
}
impl ItemPath {
    fn direct(self, kind: Kind) -> bool {
        kind != Kind::Body && self != Self::Buffered
    }

    fn filter(self, kind: Kind) -> bool {
        match kind {
            Kind::Shelf => matches!(self, Self::ShelfSides | Self::BothSides),
            Kind::Item => self == Self::BothSides,
            Kind::Body => false,
        }
    }
}

// Source ranges use the original vertex stream. The last two sources
// (painting and armour stand) have no resident buffer path.
#[derive(Clone, Copy, Default)]
pub struct ItemBufferStats {
    pub eligible: [u64; 3],
    pub resident: [u64; 3],
    pub uploaded: [u64; 3],
    pub draws: [u64; 3],
    pub submit_ns: [u64; 3],
    // The following counts are after atlas clipping. Only credit work
    // avoided if the driver actually accepted the selected vertices.
    pub sent: [u64; 3],
    pub direct: [u64; 3],
    pub tested: [u64; 3],
    pub skipped: [u64; 3],
    pub filter_ns: [u64; 3],
    pub fallbacks: [u64; 3],
    pub convert_ns: [u64; 5],
}

impl ItemBufferStats {
    fn submitted(&mut self, index: usize, count: u32, direct: bool, accepted: Option<u32>) {
        let sent = accepted.unwrap_or(count);
        self.draws[index] += u64::from(sent != 0);
        self.sent[index] += u64::from(sent);
        self.direct[index] += u64::from(accepted.unwrap_or(0));
        self.skipped[index] += u64::from(count - sent);
        self.fallbacks[index] += u64::from(direct && accepted.is_none());
    }
}

pub struct ShelfTemplate {
    kind: Kind,
    id: u64,
    pub vertices: Box<[Vertex]>,
    pub eligible: bool,
}

impl ShelfTemplate {
    pub fn new(vertices: Vec<Vertex>) -> Self {
        Self::build(vertices, Kind::Shelf)
    }

    pub fn framed_item(vertices: Vec<Vertex>) -> Self {
        Self::build(vertices, Kind::Item)
    }

    pub fn frame_body(mut vertices: Vec<Vertex>, nether: bool) -> Self {
        // The frame model always uses white vertices, with signed-byte
        // normals and no backface culling. Bake the same DX9 diffuse term.
        for v in &mut vertices {
            let [x, y, z, _] = v.normal;
            let n = Vec3::new(x as f32, y as f32, z as f32) / 127.;
            v.color = shade_normal(v.color, n, nether);
            v.normal = [0; 4];
        }
        Self::build(vertices, Kind::Body)
    }

    fn build(vertices: Vec<Vertex>, kind: Kind) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        // WorldSink has already shaded these faces. Anything requiring a
        // different state, glint, a late pass or special normals stays live.
        let eligible = !vertices.is_empty()
            && vertices.len().is_multiple_of(4)
            && vertices.iter().all(|v| {
                v.layer & 0xffff == 0
                    && v.normal
                        == if kind == Kind::Body {
                            [0; 4]
                        } else {
                            crate::mesher::CULL_BACK
                        }
            });
        Self {
            kind,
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

#[derive(Clone, Copy)]
struct Run {
    texture: usize,
    first: u32,
    count: u32,
}

struct Page {
    origin: [i32; 3],
    mesh: dx::Mesh,
    shadow: Option<sides::Shadow>,
    runs: Vec<Run>,
    last: u64,
}

struct Slot {
    page: usize,
    runs: Range<usize>,
}

struct Packet {
    kind: Kind,
    quads: Range<usize>,
    calls: Range<usize>,
    before: usize,
}

type Segments = SmallVec<[(usize, Range<usize>, Option<usize>); 5]>;

#[derive(Default)]
pub(in crate::renderer::legacy) struct Cache {
    input: Vec<ShelfDraw>,
    trial: Option<ItemPath>,
    profile: Option<[Range<usize>; 5]>,
    pub(in crate::renderer::legacy) stats: ItemBufferStats,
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
}

impl Cache {
    pub(in crate::renderer::legacy) fn new(budget: usize) -> Self {
        Self {
            budget,
            ..Default::default()
        }
    }

    pub(in crate::renderer::legacy) fn stage(
        &mut self,
        items: &mut Vec<ShelfDraw>,
        profile: Option<[Range<usize>; 5]>,
        trial: Option<ItemPath>,
    ) {
        self.trial = trial;
        self.profile = profile.map(|ranges| ranges.map(|r| r.start / 4..r.end / 4));
        if self.profile.is_some() {
            self.stats = ItemBufferStats::default();
        }
        self.input.clear();
        std::mem::swap(items, &mut self.input);
    }

    pub(super) fn charge_setup(&self, t: &mut EntityTiming, elapsed: Duration) {
        if let (Some(first), Some(last)) = (self.input.first(), self.input.last()) {
            if last.template.kind == Kind::Shelf {
                t.block_cpu += elapsed;
            } else if first.template.kind != Kind::Shelf {
                t.entity_cpu += elapsed;
            }
        }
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
                slots.push((
                    item.key(),
                    start..runs.len(),
                    item.template.kind,
                    vertices.len() - first,
                ));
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
        // Prepare the same pages for all arms, including the buffered
        // control, so a switch never forces an upload. SWVP alone owns
        // the user-memory quad index table.
        let shadow = if self.trial.is_some()
            && device.has_user_quad_indices()
            && slots.iter().any(|(_, _, kind, _)| *kind != Kind::Body)
        {
            sides::Shadow::new(&self.scratch)
        } else {
            None
        };
        let page = self.pages.len();
        for (key, runs, kind, uploaded) in slots {
            if self.profile.is_some() {
                self.stats.uploaded[kind as usize] += uploaded as u64;
            }
            self.slots.insert(key, Slot { page, runs });
        }
        self.pages.push(Page {
            origin: origin.unwrap(),
            mesh,
            shadow,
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
            if self.profile.is_some() {
                self.stats.eligible[item.template.kind as usize] +=
                    item.template.vertices.len() as u64;
            }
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
            if self.profile.is_some() {
                self.stats.resident[item.template.kind as usize] += count as u64;
            }
            append(
                &mut self.packets,
                &mut self.calls,
                item.template.kind,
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
        let segments = split(ranges, if phase <= 1 { &self.packets } else { &[] });
        if phase <= 1
            && let Some(sources) = &self.profile
        {
            return profile_segments(segments, sources);
        }
        segments
    }
    pub(super) fn category(&self, range: &Range<usize>, phase: u8) -> Option<usize> {
        if phase > 1 {
            return None;
        }
        self.profile
            .as_ref()?
            .iter()
            .position(|r| r.contains(&range.start))
    }
}

// Only during capture, stop the face converter at each source boundary.
// Leave Output intact so this cannot split draw calls or change order.
fn profile_segments(segments: Segments, sources: &[Range<usize>; 5]) -> Segments {
    let mut result = Segments::new();
    for (part, range, packet) in segments {
        if packet.is_some() {
            result.push((part, range, packet));
            continue;
        }
        let mut start = range.start;
        while start < range.end {
            let end = sources
                .iter()
                .filter(|r| !r.is_empty())
                .flat_map(|r| [r.start, r.end])
                .filter(|&x| x > start && x < range.end)
                .min()
                .unwrap_or(range.end);
            result.push((part, start..end, None));
            start = end;
        }
    }
    result
}

// Adjacent slots can share a draw only when their output is contiguous on
// the same page and no live geometry intervenes. Preserve every other gap.
fn append(
    packets: &mut Vec<Packet>,
    calls: &mut Vec<(usize, Run)>,
    kind: Kind,
    quads: Range<usize>,
    page: usize,
    runs: &[Run],
) {
    if packets
        .last()
        .is_none_or(|p| p.quads.end != quads.start || p.kind != kind)
    {
        packets.push(Packet {
            kind,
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
        let path = self.shelf_buffers.trial.unwrap_or(ItemPath::Buffered);
        let eye = if path.filter(Kind::Shelf) && self.device.has_user_quad_indices() {
            sides::eye(view, projection)
        } else {
            None
        };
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
            let start = (self.entity_timing.is_some() || self.shelf_buffers.profile.is_some())
                .then(Instant::now);
            let textures = self.hud.atlas.textures();
            let cache = &mut self.shelf_buffers;
            let kind = cache.packets[i].kind;
            let state = DrawState {
                cull: kind != Kind::Body,
                ..state
            };
            let mut active = None;
            let mut local_eye = None;
            let direct = path.direct(kind);
            let profile = cache.profile.is_some();
            let index = kind as usize;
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
                    if path.filter(kind) {
                        local_eye = eye.and_then(|p| sides::Eye::local(p - offset));
                    }
                    active = Some(buffer.origin);
                }
                if let Some(texture) = &textures[run.texture] {
                    self.device.state(state, texture, Some(&self.lightmap))?;
                    // Read the clock the same number of times in all four
                    // arms. Only charge selection to runs that used a filter.
                    let time = (profile && state.cull && cache.trial.is_some()).then(Instant::now);
                    let shadow = buffer
                        .shadow
                        .as_ref()
                        .filter(|_| direct && self.device.has_user_quad_indices());
                    let vertices =
                        shadow.and_then(|s| s.select(run, local_eye, &mut cache.scratch));
                    if let Some(t) = time {
                        let ns = t.elapsed().as_nanos() as u64;
                        if local_eye.is_some() && shadow.is_some() {
                            cache.stats.filter_ns[index] += ns;
                            cache.stats.tested[index] += u64::from(run.count);
                        }
                    }
                    let accepted = if let Some(vertices) = vertices
                        && self.device.try_draw_user_quads(vertices)?
                    {
                        Some(vertices.len() as u32)
                    } else {
                        None
                    };
                    if accepted.is_none() {
                        self.device.draw(&buffer.mesh, run.first, run.count)?;
                    }
                    if profile {
                        cache.stats.submitted(index, run.count, direct, accepted);
                    }
                }
            }
            self.device.transform(
                Mat4::IDENTITY.to_cols_array(),
                view.to_cols_array(),
                projection.to_cols_array(),
            )?;
            if let Some(start) = start {
                let elapsed = start.elapsed();
                if cache.profile.is_some() {
                    cache.stats.submit_ns[kind as usize] += elapsed.as_nanos() as u64;
                }
                if let Some(t) = self.entity_timing.as_mut() {
                    if kind == Kind::Shelf {
                        t.block_cpu += elapsed;
                    } else {
                        t.entity_cpu += elapsed;
                    }
                }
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
    fn trial_preserves_double_sided_bodies_and_counts_only_accepted_savings() {
        use ItemPath::*;
        for path in [Buffered, Direct, ShelfSides, BothSides] {
            assert!(!path.direct(Kind::Body) && !path.filter(Kind::Body));
            for kind in [Kind::Item, Kind::Shelf] {
                assert_eq!(path.direct(kind), path != Buffered);
                assert_eq!(
                    path.filter(kind),
                    path == BothSides || (path == ShelfSides && kind == Kind::Shelf)
                );
            }
        }
        let mut s = ItemBufferStats::default();
        let k = Kind::Shelf as usize;
        s.submitted(k, 8, false, None);
        s.submitted(k, 12, true, None);
        s.submitted(k, 16, true, Some(4));
        s.submitted(k, 4, true, Some(0));
        assert_eq!((s.draws[k], s.sent[k], s.skipped[k]), (3, 24, 16));
        assert_eq!((s.direct[k], s.fallbacks[k]), (4, 1));
    }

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
                Kind::Shelf,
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
    fn frame_bodies_do_not_merge_with_items_and_profile_keeps_live_order() {
        let mut packets = vec![];
        let mut calls = vec![];
        for (q, kind) in [Kind::Shelf, Kind::Body, Kind::Item]
            .into_iter()
            .enumerate()
        {
            append(
                &mut packets,
                &mut calls,
                kind,
                q..q + 1,
                0,
                &[Run {
                    texture: 1,
                    first: 4 * q as u32,
                    count: 4,
                }],
            );
        }
        assert_eq!((packets.len(), calls.len()), (3, 3));
        let original = split([0..0, 0..1, 1..13, 13..13, 13..13], &packets);
        let segments = profile_segments(original, &[0..1, 1..2, 2..6, 9..11, 6..8]);
        assert!(segments.iter().flat_map(|(_, r, _)| r.clone()).eq(0..13));
        assert!(segments.iter().filter_map(|(_, _, p)| *p).eq(0..3));
        assert!(
            segments
                .iter()
                .filter(|(_, _, p)| p.is_none())
                .map(|(_, r, _)| r.clone())
                .eq([3..6, 6..8, 8..9, 9..11, 11..13])
        );
    }

    #[test]
    fn body_bakes_live_diffuse_once_and_retains_glow_flags() {
        let v = Vertex {
            pos: [0.; 3],
            uv: [0.; 2],
            layer: 1 << 16,
            color: u32::MAX,
            light: 0,
            normal: [0, 127, 0, -127],
            glint_uv: [0.; 2],
        };
        for nether in [true, false] {
            let body = ShelfTemplate::frame_body(vec![v; 4], nether);
            assert!(body.eligible);
            assert_eq!(body.kind, Kind::Body);
            assert_eq!(
                body.vertices[0].color,
                shade_normal(v.color, Vec3::Y, nether)
            );
            assert_eq!(body.vertices[0].normal, [0; 4]);
            assert_eq!(body.vertices[0].layer, v.layer);
            assert!(!ShelfTemplate::framed_item(vec![v; 4]).eligible);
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
