//! Reuse ordinary entity face attributes across instances and animation frames.
//! Positions and draw state belong to the live quad. Only an uncut four-corner
//! polygon has a one-to-one correspondence with those live positions.
use super::*;
use atlas::FaceTile;

const ENTRIES: usize = 512;
const MAX_HISTORY: usize = 4096;

#[derive(Default)]
pub(in crate::renderer::legacy) struct FaceCache {
    entries: Vec<Option<Face>>,
    history: Vec<Option<Face>>,
    #[cfg(feature = "legacy-d3d9-dev")]
    blocks: Blocks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Corner {
    uv: [u32; 2],
    color: u32,
    normal: [i8; 4],
    light: u32,
}

impl From<&Vertex> for Corner {
    fn from(v: &Vertex) -> Self {
        Self {
            uv: v.uv.map(f32::to_bits),
            color: v.color,
            normal: v.normal,
            light: v.light,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::renderer::legacy) struct Face {
    corners: [Corner; 4],
    nether: bool,
    tile: FaceTile,
    vertices: [dx::Vertex; 4],
}

impl FaceCache {
    pub fn bytes(&self) -> usize {
        #[cfg(feature = "legacy-d3d9-dev")]
        let extra = self.blocks.slots.capacity() * size_of::<Option<Block>>();
        #[cfg(not(feature = "legacy-d3d9-dev"))]
        let extra = 0;
        extra + (self.entries.capacity() + self.history.capacity()) * size_of::<Option<Face>>()
    }

    /// Called once per pass. Limit optional storage even for unusually large crowds.
    /// The shared table still handles every quad beyond the retained prefix.
    pub(in crate::renderer::legacy) fn prepare_history(&mut self, count: usize) -> usize {
        let count = count.min(MAX_HISTORY);
        if count > self.history.len() {
            let capacity = count.next_power_of_two();
            if self
                .history
                .try_reserve_exact(capacity - self.history.len())
                .is_ok()
            {
                self.history.resize(capacity, None);
            }
        }
        count.min(self.history.len())
    }

    /// The scalar path has just appended the leading face to this batch.
    /// Replay its ordered neighbors only while that same draw state and page apply.
    pub(in crate::renderer::legacy) fn append_run(
        &self,
        ordinal: usize,
        tail: &[[Vertex; 4]],
        lead: &Vertex,
        nether: bool,
        pixels: atlas::PixelView<'_>,
        batch: &mut Batch,
        stats: &mut HistoryStats,
    ) -> usize {
        let count = self.append_history(ordinal, tail, lead, nether, pixels, batch, stats);
        stats.finish_run(count);
        count
    }

    fn append_history(
        &self,
        ordinal: usize,
        tail: &[[Vertex; 4]],
        lead: &Vertex,
        nether: bool,
        pixels: atlas::PixelView<'_>,
        batch: &mut Batch,
        stats: &mut HistoryStats,
    ) -> usize {
        let mut pinned = None;
        let mut count = 0;
        for (entry, quad) in self
            .history
            .get(ordinal..)
            .unwrap_or_default()
            .iter()
            .zip(tail)
        {
            // The leading face already selected an ordinary overlay. Its low
            // layer bits and culling flag determine every per-quad state input.
            if quad[0].layer as u16 != lead.layer as u16 || quad[0].normal[3] != lead.normal[3] {
                stats.state_stops += 1;
                break;
            }
            stats.probes += 1;
            let Some(face) = entry else {
                stats.empty_stops += 1;
                break;
            };
            if !face.matches(quad, nether) {
                stats.attribute_stops += 1;
                break;
            }
            if face.tile.page != batch.page {
                stats.tile_stops += 1;
                break;
            }
            if pinned != Some(face.tile) {
                stats.run_tile_checks += 1;
                if !pixels.touch_face_tile(face.tile) {
                    stats.tile_stops += 1;
                    break;
                }
                // A run only reads history and appends vertices. No atlas
                // placement or eviction can intervene before the next face.
                pinned = Some(face.tile);
            }
            batch.vertices.extend_from_slice(&face.live_vertices(quad));
            count += 1;
        }
        count
    }

    pub(in crate::renderer::legacy) fn slots(
        &mut self,
        quad: &[Vertex; 4],
        ordinal: usize,
        history_len: usize,
    ) -> FaceSlots<'_> {
        if self.entries.is_empty() {
            self.entries.resize_with(ENTRIES, || None);
        }
        // Texture rectangles repeat in many orientations. Fold both end points
        // before mixing; all four corners are checked on a candidate hit.
        let [u, v] = quad[0].uv.map(f32::to_bits);
        let [s, t] = quad[2].uv.map(f32::to_bits);
        let key = u ^ v.rotate_left(7) ^ s.rotate_left(13) ^ t.rotate_left(19);
        let index = key.wrapping_mul(0x9e37_79b9) >> (32 - ENTRIES.ilog2());
        FaceSlots {
            shared: &mut self.entries[index as usize],
            previous: self.history[..history_len].get_mut(ordinal),
        }
    }
}

pub(in crate::renderer::legacy) struct FaceSlots<'a> {
    shared: &'a mut Option<Face>,
    previous: Option<&'a mut Option<Face>>,
}

#[derive(Default)]
pub(in crate::renderer::legacy) struct HistoryStats {
    pub probes: u64,
    pub hits: u64,
    pub run_attempts: u64,
    pub runs: u64,
    pub run_faces: u64,
    pub run_tile_checks: u64,
    pub state_stops: u64,
    pub empty_stops: u64,
    pub attribute_stops: u64,
    pub tile_stops: u64,
    #[cfg(feature = "legacy-d3d9-dev")]
    pub block_probes: u64,
    #[cfg(feature = "legacy-d3d9-dev")]
    pub block_faces: u64,
    #[cfg(feature = "legacy-d3d9-dev")]
    pub block_stores: u64,
}

impl HistoryStats {
    fn finish_run(&mut self, count: usize) {
        self.run_attempts += 1;
        self.hits += count as u64;
        self.run_faces += count as u64;
        self.runs += u64::from(count != 0);
    }
}

#[cfg(feature = "legacy-d3d9-dev")]
#[path = "face_blocks.rs"]
mod face_blocks;
#[cfg(feature = "legacy-d3d9-dev")]
use face_blocks::{Block, Blocks};

impl FaceSlots<'_> {
    pub(in crate::renderer::legacy) fn replay(
        &mut self,
        quad: &[Vertex; 4],
        nether: bool,
        pixels: atlas::PixelView<'_>,
        stats: &mut HistoryStats,
    ) -> Option<(usize, [dx::Vertex; 4])> {
        if let Some(hit) = self
            .shared
            .as_ref()
            .and_then(|f| f.replay(quad, nether, pixels))
        {
            if let Some(slot) = self.previous.as_deref_mut() {
                *slot = *self.shared;
            }
            return Some(hit);
        }
        let previous = self.previous.as_deref()?;
        stats.probes += 1;
        // The ordinal is only a lookup hint. Reordering entities, changing a pose,
        // or recycling an atlas slot must pass the same checks as a shared hit.
        let hit = previous.as_ref()?.replay(quad, nether, pixels)?;
        stats.hits += 1;
        Some(hit)
    }

    pub(in crate::renderer::legacy) fn store(&mut self, face: Face) {
        if let Some(slot) = self.previous.as_deref_mut() {
            *slot = Some(face);
        }
        *self.shared = Some(face);
    }
}

impl Face {
    pub(in crate::renderer::legacy) fn new(
        quad: &[Vertex; 4],
        nether: bool,
        tile: FaceTile,
        vertices: &[dx::Vertex; 4],
    ) -> Self {
        Self {
            corners: quad.each_ref().map(Corner::from),
            nether,
            tile,
            vertices: *vertices,
        }
    }

    pub(in crate::renderer::legacy) fn replay(
        &self,
        quad: &[Vertex; 4],
        nether: bool,
        pixels: atlas::PixelView<'_>,
    ) -> Option<(usize, [dx::Vertex; 4])> {
        if !self.matches(quad, nether) || !pixels.touch_face_tile(self.tile) {
            return None;
        }
        Some((self.tile.page, self.live_vertices(quad)))
    }

    fn matches(&self, quad: &[Vertex; 4], nether: bool) -> bool {
        self.nether == nether
            && self
                .corners
                .iter()
                .zip(quad)
                .all(|(a, b)| *a == Corner::from(b))
    }

    fn live_vertices(&self, quad: &[Vertex; 4]) -> [dx::Vertex; 4] {
        let mut vertices = self.vertices;
        for (dst, src) in vertices.iter_mut().zip(quad) {
            dst.pos = src.pos;
        }
        vertices
    }
}

/// Record per-pass deltas once, outside the face loop. The standard client
/// capture samples these totals alongside process/system CPU and frame times.
pub(super) fn record(counts: [u64; 21]) {
    use horizon_perf_format::{Counter, counter};
    static COUNTERS: std::sync::OnceLock<[Counter; 21]> = std::sync::OnceLock::new();
    let counters = COUNTERS.get_or_init(|| {
        [
            "dx9.entity.input_quads",
            "dx9.entity.face_cache_hits",
            "dx9.entity.draws",
            "dx9.entity.texture_binds",
            "dx9.entity.stream_bytes",
            "dx9.entity.stream_locks",
            "dx9.entity.foil_ranges",
            "dx9.entity.foil_vertices",
            "dx9.entity.uv_plan_lookups",
            "dx9.entity.uv_plan_hits",
            "dx9.entity.uv_split_hits",
            "dx9.entity.history_probes",
            "dx9.entity.history_hits",
            "dx9.entity.run_attempts",
            "dx9.entity.runs",
            "dx9.entity.run_faces",
            "dx9.entity.run_tile_checks",
            "dx9.entity.run_state_stops",
            "dx9.entity.run_empty_stops",
            "dx9.entity.run_attribute_stops",
            "dx9.entity.run_tile_stops",
        ]
        .map(|name| counter(name, &[]))
    });
    for (counter, n) in counters.iter().zip(counts) {
        counter.add(n);
    }
}

#[cfg(feature = "legacy-d3d9-dev")]
pub(super) fn record_blocks(stats: &HistoryStats) {
    use horizon_perf_format::{Counter, counter};
    static COUNTERS: std::sync::OnceLock<[Counter; 3]> = std::sync::OnceLock::new();
    let counters = COUNTERS.get_or_init(|| {
        [
            "dx9.entity.block_probes",
            "dx9.entity.block_faces",
            "dx9.entity.block_stores",
        ]
        .map(|name| counter(name, &[]))
    });
    for (counter, count) in
        counters
            .iter()
            .zip([stats.block_probes, stats.block_faces, stats.block_stores])
    {
        counter.add(count);
    }
}

#[cfg(feature = "legacy-d3d9-dev")]
pub(super) fn record_user_memory(counts: [u64; 3]) {
    use horizon_perf_format::{Counter, counter};
    static COUNTERS: std::sync::OnceLock<[Counter; 3]> = std::sync::OnceLock::new();
    let counters = COUNTERS.get_or_init(|| {
        [
            "dx9.entity.user_memory_draws",
            "dx9.entity.user_memory_vertices",
            "dx9.entity.user_memory_fallback_draws",
        ]
        .map(|name| counter(name, &[]))
    });
    for (counter, n) in counters.iter().zip(counts) {
        counter.add(n);
    }
}
