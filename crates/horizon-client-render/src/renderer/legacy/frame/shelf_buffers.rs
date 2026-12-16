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

// Source ranges use the original vertex stream. Only the first three sources
// (shelves, frame bodies and framed items) can use a resident buffer.
#[derive(Clone, Copy, Default)]
pub struct ItemBufferStats {
    pub dynamic_draws: u64,
    pub dynamic_binds: u64,
    pub dynamic_input: u64,
    pub present_gap_us: u64,
    pub static_inside: u64,
    pub empty_passes: u64,
    pub end_scene_ns: u64,
    pub present_call_ns: u64,
    pub present_cpu_ns: u64,
    pub present_cpu_n: u64,
    pub gpu_issued: u64,
    pub gpu_ready: u64,
    pub gpu_frame_ns: u64,
    pub gpu_entity_n: u64,
    pub gpu_entity_ns: u64,
    pub gpu_bad: u64,
    pub gpu_unsupported: u64,
    pub event_issued: u64,
    pub event_n: u64,
    pub event_pending: u64,
    pub event_later: u64,
    pub event_poll1: u64,
    pub event_poll2: u64,
    pub event_poll3: u64,
    pub event_pending2: u64,
    pub event_pending3: u64,
    pub event_bad: u64,
    pub replay_quads: u64,
    pub uv_calls: u64,
    pub uv_hits: u64,
    pub compact_foil: u64,
    pub scratch_batches: u64,
    pub up_vertices: u64,
    pub up_fallbacks: u64,
    pub static_all_draws: u64,
    pub static_binds: u64,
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
    pub joined: [u64; 3],
    pub compact: [u64; 3],
    pub texture_breaks: [u64; 3],
    pub origin_breaks: [u64; 3],
    pub both_breaks: [u64; 3],
    pub cross_page: [u64; 3],
    pub packets: [u64; 3],
    pub compact_available: u64,
    pub stale_pages: u64,
    pub shared_origin_vertices: u64,
    pub layout_fallbacks: u64,
    pub deferred: [u64; 3],
    pub restored: [u64; 3],
    pub convert_ns: [u64; 7],
    pub flat_quads: u64,
    pub flat_hits: u64,
    pub flat_by_source: [u64; 7],
    pub static_sections: u64,
    pub static_models: u64,
    pub static_fallback_sections: u64,
    pub static_ranges: u64,
    pub static_draws: u64,
    pub static_input: u64,
    pub static_tested: u64,
    pub static_skipped: u64,
    pub static_sent: u64,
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
    // Extrema in the exact orientation used by replay, before camera translation.
    bounds: Option<[Vec3; 2]>,
}

impl ShelfTemplate {
    pub fn replay(template: &[Vertex], translation: Vec3, light: u32, out: &mut Vec<Vertex>) {
        out.extend(template.iter().map(|&v| Vertex {
            pos: (Vec3::from(v.pos) + translation).to_array(),
            // At light zero WorldSink records just the quad's emission floor.
            light: (light & 0xff) | (light & 0xff00).max(v.light),
            ..v
        }));
    }

    pub fn can_defer(&self) -> bool {
        self.eligible
            && self.vertices.len() > 4
            && (self.kind == Kind::Shelf || self.bounds.is_some())
    }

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
        let bounds = if eligible && vertices.len() > 4 {
            vertices
                .iter()
                .try_fold([Vec3::MAX, Vec3::MIN], |[lo, hi], v| {
                    let p = Vec3::from(v.pos);
                    p.is_finite().then(|| [lo.min(p), hi.max(p)])
                })
        } else {
            None
        };
        Self {
            kind,
            bounds,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            vertices: vertices.into_boxed_slice(),
            eligible,
        }
    }
}

pub struct ShelfDraw {
    /// Exact camera-relative translation to replay a deferred model on a miss.
    pub deferred: Option<Vec3>,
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
    pub fn source_len(&self) -> usize {
        if self.deferred.is_some() {
            4
        } else {
            self.template.vertices.len()
        }
    }

    /// Query the same mesh culler as a full replay. Translation by a fixed
    /// f32 is monotonic on each axis, including its rounding. Keep the f32
    /// addition here, before the culler adds the camera in f64.
    pub fn occlusion_vertices(&self) -> Option<[Vertex; 2]> {
        let delta = self.deferred?;
        Some(self.template.bounds?.map(|p| Vertex {
            pos: (p + delta).to_array(),
            ..self.template.vertices[0]
        }))
    }

    /// Bound both possible placements. A resident draw uses a page-local
    /// shift, while a fallback adds the camera-relative translation directly.
    /// Restrict the test to ordinary small coordinates and pad for f32
    /// rounding in the page origin, atlas splits and driver matrix.
    pub fn wall_bounds(&self, camera: DVec3) -> Option<[[f64; 3]; 2]> {
        let [lo, hi] = self.template.bounds?;
        let delta = self.deferred?;
        if !camera.is_finite()
            || [lo, hi, delta, self.offset]
                .iter()
                .any(|v| !v.is_finite() || v.abs().max_element() > 128.)
        {
            return None;
        }
        let at = DVec3::from_array(self.at.map(f64::from)) + self.offset.as_dvec3();
        let lower = (at + lo.as_dvec3()).min(camera + (lo + delta).as_dvec3());
        let upper = (at + hi.as_dvec3()).max(camera + (hi + delta).as_dvec3());
        if (upper - lower).max_element() > 4. {
            return None;
        }
        let pad = DVec3::splat(1. / 16.);
        Some([(lower - pad).to_array(), (upper + pad).to_array()])
    }

    pub fn emit_source(&self, translation: Vec3, out: &mut Vec<Vertex>) {
        ShelfTemplate::replay(
            &self.template.vertices[..self.source_len()],
            translation,
            self.light,
            out,
        );
    }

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

// An origin belongs to a page for its entire lifetime. Prefer one from
// a nearby page, keeping the first slot within one section on every axis.
// Otherwise centre a new group on the nearest section boundary. No vertex
// is translated a second time, even when the submission crosses buffers.
fn nearby_origin(at: [i32; 3], candidates: impl Iterator<Item = [i32; 3]>) -> ([i32; 3], bool) {
    let nearest = candidates
        .map(|p| {
            let distance = p.iter().zip(at).map(|(&a, b)| a.abs_diff(b)).max().unwrap();
            (distance, p)
        })
        .min_by_key(|&(distance, _)| distance);
    if let Some((0..=16, origin)) = nearest {
        (origin, true)
    } else {
        (at.map(|x| x.saturating_add(8) & !15), false)
    }
}

struct Page {
    origin: [i32; 3],
    shared_origin: bool,
    tiles: Vec<atlas::FaceTile>,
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
    // An unbuffered delayed model occupies one quad in the source. Expand
    // the full template in its original position in the live converter.
    restore: Option<usize>,
    kind: Kind,
    quads: Range<usize>,
    calls: Range<usize>,
    before: usize,
}

impl Packet {
    fn live(index: usize, kind: Kind, first: usize, current: usize) -> Self {
        Self {
            restore: Some(index),
            kind,
            quads: first..first + 1,
            calls: current..current,
            before: 0,
        }
    }
}

type Segments = SmallVec<[(usize, Range<usize>, Option<usize>); 5]>;

#[derive(Default)]
pub(in crate::renderer::legacy) struct Cache {
    input: Vec<ShelfDraw>,
    profile: Option<[Range<usize>; 7]>,
    pub(in crate::renderer::legacy) stats: ItemBufferStats,
    direct_items: bool,
    context: Option<(u64, u64, bool)>,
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
        profile: Option<[Range<usize>; 7]>,
    ) {
        self.profile = profile.map(|ranges| ranges.map(|r| r.start / 4..r.end / 4));
        if self.profile.is_some() {
            self.stats = ItemBufferStats::default();
        }
        self.input.clear();
        std::mem::swap(items, &mut self.input);
    }

    pub(super) fn profiling(&self) -> bool {
        self.profile.is_some()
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
            self.remove_page(old);
        }
        true
    }

    fn remove_page(&mut self, old: usize) {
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

    fn upload(&mut self, device: &mut dx::Device, atlas: &Pixels) -> Result<()> {
        let limit = device
            .max_vertices()
            .min(self.budget.min(UPLOAD_BYTES) / size_of::<dx::Vertex>());
        let mut vertices = std::mem::take(&mut self.scratch);
        vertices.clear();
        let mut slots = Vec::new();
        let mut runs = Vec::new();
        let mut origin = None;
        let mut shared_origin = false;
        let mut tiles = Vec::new();
        let main = atlas.view();
        let items = atlas.entity_or_main(self.direct_items);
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
            let base = *origin.get_or_insert_with(|| {
                if self.direct_items {
                    let (base, reused) =
                        nearby_origin(item.at, self.pages.iter().map(|p| p.origin));
                    shared_origin = reused;
                    base
                } else {
                    item.at.map(|x| x & !15)
                }
            });
            let tile_start = tiles.len();
            let pixels = if item.template.kind == Kind::Body {
                main
            } else {
                items
            };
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
                // Use the ordinary clipper for both layouts. Compact tiles
                // may move later, so remember all of them, even on seams.
                pixels.polygon_parts(&source, |tile, poly, _| {
                    let texture = tile.page;
                    if texture == atlas::ENTITY_PAGE && !tiles.contains(&tile) {
                        tiles.push(tile);
                    }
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
                tiles.truncate(tile_start);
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
        // Only SWVP has a user-memory index table. Always retain the
        // resident mesh for an adapter refusing a direct draw.
        let shadow = if device.has_user_quad_indices()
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
            shared_origin,
            tiles,
            mesh,
            shadow,
            runs,
            last: self.frame,
        });
        Ok(())
    }

    pub(super) fn begin_frame(&mut self) {
        self.packets.clear();
        self.calls.clear();
        self.frame = self.frame.wrapping_add(1);
    }

    pub(super) fn prepare(
        &mut self,
        device: &mut dx::Device,
        atlas: &Pixels,
        len: usize,
        #[cfg(feature = "legacy-d3d9-coverage-test")] trial: EntityTrial,
    ) -> Result<()> {
        self.begin_frame();
        self.direct_items = device.has_user_quad_indices();
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if trial == EntityTrial::NoItemLayout {
            self.direct_items = false;
        }
        if self.input.is_empty() {
            return Ok(());
        }
        let _time = crate::spans::guard("d3d9_shelf_buffers");
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if trial == EntityTrial::NoResident {
            // Keep the template and all visibility decisions. Expand
            // every ordered marker exactly as for a residency miss.
            self.restore_all(len);
            return Ok(());
        }
        let compact = self.direct_items && atlas.entity_view().is_some();
        let context = Some((device.resets, atlas.revision(), compact));
        if self.profile.is_some() {
            self.stats.compact_available = u64::from(atlas.entity_view().is_some());
        }
        if self.context != context || self.pages.iter().any(|p| !p.mesh.resident()) {
            self.pages.clear();
            self.slots.clear();
            self.context = context;
            self.retry = 0;
        }
        let mut missing = false;
        let pixels = atlas.entity_or_main(compact);
        const _: () = assert!(MAX_PAGES <= u64::BITS as usize);
        let mut stale = 0u64;
        let mut end = 0;
        for item in &self.input {
            if !item.template.eligible
                || item.first < end
                || !item.first.is_multiple_of(4)
                || item.first.saturating_add(item.source_len()) > len
            {
                // An invalid ordinary range already has all its live
                // vertices. Keep every delayed model independently.
                self.restore_all(len);
                return Ok(());
            }
            end = item.first + item.source_len();
            if self.profile.is_some() {
                self.stats.eligible[item.template.kind as usize] +=
                    item.template.vertices.len() as u64;
            }
            if let Some(s) = self.slots.get(&item.key()) {
                let page = &mut self.pages[s.page];
                if page.last != self.frame {
                    // Pin only pages used by this frame. Validate before
                    // uploading new slots or converting any live geometry.
                    if !pixels.pin_resident(&page.tiles) {
                        stale |= 1 << s.page;
                        missing = true;
                    }
                    page.last = self.frame;
                }
            } else {
                missing = true;
            }
        }
        if self.profile.is_some() {
            self.stats.stale_pages = u64::from(stale.count_ones());
        }
        // Remove in descending order so swap_remove cannot move a stale
        // page into a slot that we have already checked.
        while stale != 0 {
            let old = stale.ilog2() as usize;
            stale ^= 1 << old;
            self.remove_page(old);
        }
        if missing && self.budget > 0 && self.frame >= self.retry {
            self.upload(device, atlas)?;
        }
        for (index, item) in self.input.iter().enumerate() {
            let count = item.template.vertices.len();
            let saved = (count - item.source_len()) as u64;
            if self.profile.is_some() {
                self.stats.deferred[item.template.kind as usize] += saved;
            }
            let Some(slot) = self.slots.get(&item.key()) else {
                if item.deferred.is_some() {
                    self.packets.push(Packet::live(
                        index,
                        item.template.kind,
                        item.first / 4,
                        self.calls.len(),
                    ));
                    if self.profile.is_some() {
                        self.stats.restored[item.template.kind as usize] += saved;
                    }
                }
                continue;
            };
            if self.profile.is_some() {
                self.stats.resident[item.template.kind as usize] += count as u64;
                if item.template.kind != Kind::Body && self.pages[slot.page].shared_origin {
                    self.stats.shared_origin_vertices += count as u64;
                }
            }
            append(
                &mut self.packets,
                &mut self.calls,
                item.template.kind,
                item.first / 4..(item.first + item.source_len()) / 4,
                slot.page,
                &self.pages[slot.page].runs[slot.runs.clone()],
            );
        }
        Ok(())
    }

    pub(super) fn uses_compact_items(&self) -> bool {
        self.direct_items
    }

    pub(super) fn texture_breaks(&self) -> usize {
        if !self.direct_items {
            return 0;
        }
        self.packets
            .iter()
            .filter(|p| p.kind != Kind::Body)
            .map(|p| {
                self.calls[p.calls.clone()]
                    .windows(2)
                    .filter(|w| w[0].1.texture != w[1].1.texture)
                    .count()
            })
            .sum()
    }

    /// The compact upload failed before any draw. Rebuild from the live
    /// source and the deferred templates using only the main atlas.
    pub(super) fn compact_failed(&mut self, len: usize) {
        if self.direct_items && self.has_packets() {
            self.context = None;
            self.restore_all(len);
            if self.profile.is_some() {
                self.stats.layout_fallbacks += 1;
                self.stats.resident = [0; 3];
                self.stats.shared_origin_vertices = 0;
            }
        }
    }

    fn restore_all(&mut self, len: usize) {
        // The first conversion may already have inserted packets. Rebuild
        // the source list from scratch before switching atlas layouts.
        self.calls.clear();
        self.packets.clear();
        if self.profile.is_some() {
            self.stats.deferred = [0; 3];
            self.stats.restored = [0; 3];
        }
        for (index, item) in self.input.iter().enumerate() {
            if item.deferred.is_some()
                && item.first.is_multiple_of(4)
                && item.first.saturating_add(4) <= len
            {
                self.packets
                    .push(Packet::live(index, item.template.kind, item.first / 4, 0));
                if self.profile.is_some() {
                    let saved = item.template.vertices.len().saturating_sub(4) as u64;
                    self.stats.deferred[item.template.kind as usize] += saved;
                    self.stats.restored[item.template.kind as usize] += saved;
                }
            }
        }
        self.packets.sort_unstable_by_key(|p| p.quads.start);
        self.packets.dedup_by_key(|p| p.quads.start);
    }

    pub(super) fn delayed(&self, index: usize) -> bool {
        self.packets[index].restore.is_some()
    }

    pub(super) fn restore(&self, index: usize, out: &mut Vec<Vertex>) {
        let slot = self.packets[index]
            .restore
            .expect("expected a live model packet");
        let item = &self.input[slot];
        let translation = item
            .deferred
            .expect("live model packet without a translation");
        out.clear();
        ShelfTemplate::replay(&item.template.vertices, translation, item.light, out);
    }

    pub(super) fn has_packets(&self) -> bool {
        !self.calls.is_empty()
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
    pub(super) fn record_flat(&mut self, source: Option<usize>, quads: u64, hits: u64) {
        if self.profile.is_some() {
            self.stats.flat_quads += quads;
            self.stats.flat_hits += hits;
            if let Some(i) = source {
                self.stats.flat_by_source[i] += hits;
            }
        }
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
fn profile_segments(segments: Segments, sources: &[Range<usize>]) -> Segments {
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
        .is_none_or(|p| p.restore.is_some() || p.quads.end != quads.start || p.kind != kind)
    {
        packets.push(Packet {
            restore: None,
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

// Within one packet, direct submission can cross gaps in page storage
// and use different buffers. Never cross a live draw, a change of atlas
// texture or a change of world transform.
fn batch_prefix(
    calls: &[(usize, Run)],
    limit: usize,
    origin: [i32; 3],
    direct_origin: impl Fn(usize) -> Option<[i32; 3]>,
) -> (usize, u32) {
    let (_, run) = calls[0];
    let mut count = run.count;
    let mut len = 1;
    for &(page, next) in &calls[1..] {
        if next.texture != run.texture
            || direct_origin(page) != Some(origin)
            || next.count as usize > limit.saturating_sub(count as usize)
        {
            break;
        }
        count += next.count;
        len += 1;
    }
    (len, count)
}

fn select_batch<'a>(
    pages: &'a [Page],
    group: &[(usize, Run)],
    count: u32,
    eye: Option<sides::Eye>,
    scratch: &'a mut Vec<dx::Vertex>,
) -> Option<&'a [dx::Vertex]> {
    if let &[(page, run)] = group {
        return pages[page].shadow.as_ref()?.select(run, eye, scratch);
    }
    scratch.clear();
    scratch.try_reserve_exact(count as usize).ok()?;
    for &(page, run) in group {
        if let Some(whole) = pages[page]
            .shadow
            .as_ref()?
            .append(run, eye, scratch)
            .ok()?
        {
            scratch.extend_from_slice(whole);
        }
    }
    Some(scratch)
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
        let eye = if self.device.has_user_quad_indices() {
            sides::eye(view, projection)
        } else {
            None
        };
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        let eye = eye.filter(|_| self.trial != EntityTrial::NoItemFilter);
        let batch_limit = self
            .device
            .max_vertices()
            .min(UPLOAD_BYTES / size_of::<dx::Vertex>());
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
            if self.shelf_buffers.packets[i].restore.is_some() {
                continue;
            }
            let before = self.shelf_buffers.packets[i].before;
            self.draw_live_pixels(&batches[first..before], compact)?;
            first = before;
            let start = (self.entity_timing.is_some() || self.shelf_buffers.profile.is_some())
                .then(Instant::now);
            let textures = self
                .hud
                .atlas
                .entity_or_main(self.shelf_buffers.uses_compact_items())
                .draw_textures();
            let cache = &mut self.shelf_buffers;
            let kind = cache.packets[i].kind;
            let state = DrawState {
                cull: kind != Kind::Body,
                ..state
            };
            let mut active = None;
            let mut local_eye = None;
            let direct = state.cull && self.device.caps.software_vertices;
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            let direct = direct && self.trial != EntityTrial::ResidentItems;
            let profile = cache.profile.is_some();
            let index = kind as usize;
            if profile {
                cache.stats.packets[index] += 1;
            }
            let mut calls = &cache.calls[cache.packets[i].calls.clone()];
            while let Some(&(page, run)) = calls.first() {
                let buffer = &cache.pages[page];
                let use_shadow =
                    direct && self.device.has_user_quad_indices() && buffer.shadow.is_some();
                #[cfg(feature = "legacy-d3d9-coverage-test")]
                let join = use_shadow && self.trial != EntityTrial::NoItemJoin;
                #[cfg(not(feature = "legacy-d3d9-coverage-test"))]
                let join = use_shadow;
                let (len, count) = if join {
                    batch_prefix(calls, batch_limit, buffer.origin, |page| {
                        let p = &cache.pages[page];
                        p.shadow.as_ref().map(|_| p.origin)
                    })
                } else {
                    (1, run.count)
                };
                let (group, rest) = calls.split_at(len);
                calls = rest;
                if active != Some(buffer.origin) {
                    let offset =
                        (DVec3::from_array(buffer.origin.map(f64::from)) - camera).as_vec3();
                    self.device.transform(
                        Mat4::from_translation(offset).to_cols_array(),
                        view.to_cols_array(),
                        projection.to_cols_array(),
                    )?;
                    if direct {
                        local_eye = eye.and_then(|p| sides::Eye::local(p - offset));
                    }
                    active = Some(buffer.origin);
                }
                if profile
                    && use_shadow
                    && let Some(&(next, next_run)) = rest.first()
                {
                    let texture = next_run.texture != run.texture;
                    let origin = cache.pages[next].origin != buffer.origin;
                    cache.stats.texture_breaks[index] += u64::from(texture);
                    cache.stats.origin_breaks[index] += u64::from(origin);
                    cache.stats.both_breaks[index] += u64::from(texture && origin);
                }
                if let Some(texture) = textures.get(run.texture) {
                    self.device.state(state, texture, Some(&self.lightmap))?;
                    let time = (profile && direct).then(Instant::now);
                    let vertices = if use_shadow {
                        select_batch(&cache.pages, group, count, local_eye, &mut cache.scratch)
                    } else {
                        None
                    };
                    if let Some(t) = time {
                        let ns = t.elapsed().as_nanos() as u64;
                        if local_eye.is_some() && use_shadow {
                            cache.stats.filter_ns[index] += ns;
                            cache.stats.tested[index] += u64::from(count);
                        }
                    }
                    if let Some(vertices) = vertices
                        && self.device.try_draw_user_quads(vertices)?
                    {
                        if profile {
                            cache.stats.submitted(
                                index,
                                count,
                                direct,
                                Some(vertices.len() as u32),
                            );
                            cache.stats.joined[index] += (len - 1) as u64;
                            cache.stats.cross_page[index] +=
                                group.windows(2).filter(|w| w[0].0 != w[1].0).count() as u64;
                            if run.texture == atlas::ENTITY_PAGE {
                                cache.stats.compact[index] += vertices.len() as u64;
                            }
                        }
                    } else {
                        // An unsuccessful grouped draw consumes no geometry.
                        // Reissue all original ranges, not just the first.
                        for &(p, original) in group {
                            self.device.draw(
                                &cache.pages[p].mesh,
                                original.first,
                                original.count,
                            )?;
                            if profile {
                                cache.stats.submitted(index, original.count, direct, None);
                            }
                        }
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
    fn origins_reuse_only_nearby_section_boundaries() {
        let origins = [[0, 0, -16], [16, 0, -32]];
        assert_eq!(
            nearby_origin([15, 3, -27], origins.into_iter()),
            (origins[1], true)
        );
        assert_eq!(
            nearby_origin([10, 1, -1], origins.into_iter()),
            (origins[0], true)
        );
        assert_eq!(
            nearby_origin([32, 0, -16], origins.into_iter()),
            (origins[1], true)
        );
        assert_eq!(
            nearby_origin([33, -5, -46], origins.into_iter()),
            ([32, 0, -48], false)
        );
        assert_eq!(
            nearby_origin([i32::MIN; 3], [[i32::MAX; 3]].into_iter()),
            ([i32::MIN; 3], false)
        );
        assert_eq!(
            nearby_origin([i32::MAX; 3], std::iter::empty()),
            ([i32::MAX & !15; 3], false)
        );
    }

    #[test]
    fn empty_pass_retires_both_resident_and_delayed_draws() {
        let mut cache = Cache::new(4096);
        let runs = [Run {
            texture: 0,
            first: 0,
            count: 4,
        }];
        append(
            &mut cache.packets,
            &mut cache.calls,
            Kind::Shelf,
            0..1,
            0,
            &runs,
        );
        cache.packets.push(Packet::live(0, Kind::Item, 1, 1));
        assert!(cache.has_packets());
        let frame = cache.frame;
        cache.begin_frame();
        assert_eq!(cache.frame, frame + 1);
        assert!(cache.calls.is_empty() && cache.packets.is_empty());
    }

    #[test]
    fn compact_failure_restores_delayed_geometry_before_submission() {
        let v = Vertex {
            pos: [0., 0.25, -0.5],
            uv: [0.25, 0.5],
            layer: 0,
            normal: crate::mesher::CULL_BACK,
            color: 0x11223344,
            light: 0x8000,
            glint_uv: [0.; 2],
        };
        let mut c = Cache::new(4096);
        c.direct_items = true;
        let delayed = ShelfDraw {
            deferred: Some(Vec3::new(3., 1., -12.)),
            first: 4,
            at: [3, 1, -12],
            offset: Vec3::ZERO,
            light: 0x4007,
            template: Arc::new(ShelfTemplate::new(vec![v; 8])),
        };
        let live = ShelfDraw {
            first: 8,
            deferred: None,
            template: Arc::new(ShelfTemplate::new(vec![v; 4])),
            ..delayed
        };
        c.stage(&mut vec![delayed, live], Some(Default::default()));
        c.context = Some((1, 2, true));
        c.stats.deferred = [4, 0, 0];
        c.stats.resident = [12, 0, 0];
        let runs = [0, atlas::ENTITY_PAGE, 0].map(|texture| Run {
            texture,
            first: 0,
            count: 4,
        });
        append(&mut c.packets, &mut c.calls, Kind::Shelf, 1..3, 0, &runs);
        assert_eq!(c.texture_breaks(), 2);
        c.compact_failed(12);
        assert_eq!(c.context, None);
        assert!(!c.has_packets());
        assert_eq!(c.stats.layout_fallbacks, 1);
        assert_eq!(c.stats.deferred, [4, 0, 0]);
        assert_eq!(c.stats.restored, c.stats.deferred);
        assert_eq!(c.stats.resident, [0; 3]);
        assert_eq!(c.packets.len(), 1);
        assert_eq!(c.packets[0].quads, 1..2);
        let mut out = Vec::new();
        c.restore(0, &mut out);
        assert_eq!(out.len(), 8);
        assert!(
            out.iter()
                .all(|v| v.pos == [3., 1.25, -12.5] && v.light == 0x8007)
        );
        c.direct_items = false;
        assert_eq!(c.texture_breaks(), 0);
    }

    #[test]
    fn direct_batches_preserve_texture_origin_capacity_and_order() {
        let run = Run {
            first: 64,
            count: 8,
            texture: 2,
        };
        let origin = |page| match page {
            0 | 1 => Some([0; 3]),
            2 => Some([16, 0, 0]),
            _ => None,
        };
        let prefix = |last, cap| {
            batch_prefix(
                &[(0, run), (1, Run { first: 0, ..run }), last],
                cap,
                [0; 3],
                origin,
            )
        };
        assert_eq!(prefix((0, run), 24), (3, 24));
        assert_eq!(prefix((0, run), 20), (2, 16));
        assert_eq!(prefix((2, run), 24), (2, 16));
        assert_eq!(prefix((3, run), 24), (2, 16));
        assert_eq!(prefix((1, Run { texture: 3, ..run }), 24), (2, 16));
    }

    #[test]
    fn a_live_shelf_rebuilds_every_vertex_and_separates_neighboring_draws() {
        let v = Vertex {
            pos: [0.375, -0.5, 0.25],
            uv: [0.25, 0.75],
            layer: 0,
            normal: crate::mesher::CULL_BACK,
            color: u32::MAX,
            light: 0x8000,
            glint_uv: [0.; 2],
        };
        let source: Vec<_> = (0..12).map(|n| Vertex { color: n, ..v }).collect();
        let translation = Vec3::new(-7.25, 0.5, 11.);
        let draw = ShelfDraw {
            first: 4,
            at: [100, 80, -300],
            offset: Vec3::ZERO,
            deferred: Some(translation),
            light: 0x5020,
            template: Arc::new(ShelfTemplate::new(source)),
        };
        let mut out = Vec::new();
        draw.emit_source(translation, &mut out);
        assert_eq!(out.len(), 4);
        let mut cache = Cache::new(0);
        cache.stage(&mut vec![draw], Some(Default::default()));
        let run = Run {
            first: 0,
            count: 4,
            texture: 0,
        };
        append(
            &mut cache.packets,
            &mut cache.calls,
            Kind::Shelf,
            0..1,
            0,
            &[run],
        );
        cache.packets.push(Packet::live(0, Kind::Shelf, 1, 1));
        append(
            &mut cache.packets,
            &mut cache.calls,
            Kind::Shelf,
            2..3,
            0,
            &[Run { first: 4, ..run }],
        );
        assert_eq!((cache.packets.len(), cache.calls.len()), (3, 2));
        assert!(!cache.delayed(0) && cache.delayed(1) && !cache.delayed(2));
        cache.restore(1, &mut out);
        assert_eq!(out.len(), 12);
        for (n, p) in out.iter().enumerate() {
            assert_eq!(p.pos, [-6.875, 0., 11.25]);
            assert_eq!(
                (p.color, p.light, p.uv, p.normal),
                (n as u32, 0x8020, v.uv, v.normal)
            );
        }
        cache.packets.clear();
        cache.calls.clear();
        cache.restore_all(12);
        assert!(!cache.has_packets() && cache.delayed(0));
        assert_eq!((cache.stats.deferred[0], cache.stats.restored[0]), (8, 8));
    }

    #[test]
    fn wall_bounds_cover_local_page_and_live_placements() {
        let v = Vertex {
            pos: [0.; 3],
            uv: [0.; 2],
            layer: 0,
            normal: crate::mesher::CULL_BACK,
            color: u32::MAX,
            light: 0,
            glint_uv: [0.; 2],
        };
        let mut model = vec![v; 8];
        model[6].pos = [-0.2, 0.8, 0.1];
        model[7].pos = [0.3, -0.4, -0.18];
        let mut draw = ShelfDraw {
            first: 0,
            at: [29000000, -40, -29000000],
            offset: Vec3::new(0.5, 0.25, 0.125),
            deferred: None,
            light: 0,
            template: Arc::new(ShelfTemplate::new(model.clone())),
        };
        let center = DVec3::from_array(draw.at.map(f64::from));
        assert!(draw.wall_bounds(center).is_none());
        for step in -32..=32 {
            let camera = center + DVec3::new(0.181, 0.5, -1.25) * f64::from(step);
            let delta = (center - camera).as_vec3() + draw.offset;
            draw.deferred = Some(delta);
            let [lo, hi] = draw.wall_bounds(camera).unwrap().map(DVec3::from_array);
            for v in &model {
                for shift in [Vec3::splat(64.), Vec3::splat(-96.), Vec3::ZERO] {
                    let page = center - shift.as_dvec3();
                    let local = Vec3::from(v.pos) + (shift + draw.offset);
                    let resident = camera + ((page - camera).as_vec3() + local).as_dvec3();
                    let live = camera + (Vec3::from(v.pos) + delta).as_dvec3();
                    for p in [resident, live] {
                        assert!(lo.cmple(p).all() && hi.cmpge(p).all());
                    }
                }
            }
        }
        draw.deferred = Some(Vec3::ZERO);
        draw.template = Arc::new(ShelfTemplate::framed_item(model.clone()));
        assert!(draw.wall_bounds(center).is_some());
        model[5].pos[0] = f32::INFINITY;
        draw.template = Arc::new(ShelfTemplate::new(model));
        assert!(draw.wall_bounds(center).is_none());
    }

    #[test]
    fn deferred_frames_keep_full_mesh_extrema_and_replay_on_miss() {
        // None of the extrema lie on the ordering quad. Check both signs
        // and fractional eye motion, including positions near f32 boundaries.
        let v = Vertex {
            pos: [0.; 3],
            uv: [0.25, 0.75],
            layer: 0,
            normal: crate::mesher::CULL_BACK,
            color: u32::MAX,
            light: 0x4000,
            glint_uv: [0.; 2],
        };
        let mut model = vec![v; 8];
        model[4].pos = [0.13, -0.98, 0.125];
        model[5].pos = [-0.47, 0.31, 0.27];
        model[6].pos = [0.85, 0.27, -0.298];
        model[7].pos = [0.01, 0.49, 0.53];
        for template in [
            ShelfTemplate::frame_body(model.clone(), false),
            ShelfTemplate::framed_item(model.clone()),
        ] {
            assert!(template.can_defer());
            let kind = template.kind;
            let template = Arc::new(template);
            for step in -64..=64 {
                let delta = Vec3::new(0.181, -0.125, 0.497) * step as f32;
                let draw = ShelfDraw {
                    first: 0,
                    at: [1, 2, 3],
                    offset: Vec3::splat(0.5),
                    deferred: Some(delta),
                    light: 0x3050,
                    template: template.clone(),
                };
                let mut full = Vec::new();
                ShelfTemplate::replay(&template.vertices, delta, draw.light, &mut full);
                let bounds = full.iter().fold([Vec3::MAX, Vec3::MIN], |[lo, hi], v| {
                    let p = Vec3::from(v.pos);
                    [lo.min(p), hi.max(p)]
                });
                assert_eq!(
                    draw.occlusion_vertices()
                        .unwrap()
                        .map(|v| Vec3::from(v.pos)),
                    bounds
                );
                let mut out = Vec::new();
                draw.emit_source(delta, &mut out);
                assert_eq!(out.len(), 4);
                let mut cache = Cache::new(0);
                cache.stage(&mut vec![draw], Some(Default::default()));
                cache.restore_all(out.len());
                assert_eq!(cache.packets[0].kind, kind);
                assert_eq!(cache.stats.deferred[kind as usize], 4);
                assert_eq!(cache.stats.restored[kind as usize], 4);
                cache.restore(0, &mut out);
                assert_eq!(out.len(), full.len());
                for (a, b) in out.iter().zip(&full) {
                    assert_eq!(
                        (a.pos, a.uv, a.color, a.light),
                        (b.pos, b.uv, b.color, b.light)
                    );
                }
            }
        }
        assert!(!ShelfTemplate::framed_item(vec![v; 4]).can_defer());
        model[6].pos[2] = f32::NAN;
        assert!(!ShelfTemplate::framed_item(model).can_defer());
    }

    #[test]
    fn savings_require_accepted_draws() {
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
            deferred: None,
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
