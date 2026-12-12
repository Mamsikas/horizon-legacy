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
    blocks: Blocks,
    #[cfg(feature = "legacy-d3d9-shelf-test")]
    pub(in crate::renderer::legacy) ee9: [u64; 2],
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
        let extra = self.blocks.slots.capacity() * size_of::<Option<Block>>();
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
                break;
            }
            let Some(face) = entry else {
                break;
            };
            if !face.matches(quad, nether) {
                break;
            }
            if face.tile.page != batch.page {
                break;
            }
            if pinned != Some(face.tile) {
                if !pixels.touch_face_tile(face.tile) {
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

#[path = "face_blocks.rs"]
mod face_blocks;
use face_blocks::{Block, Blocks};

impl FaceSlots<'_> {
    pub(in crate::renderer::legacy) fn replay(
        &mut self,
        quad: &[Vertex; 4],
        nether: bool,
        pixels: atlas::PixelView<'_>,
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
        // The ordinal is only a lookup hint. Reordering entities, changing a pose,
        // or recycling an atlas slot must pass the same checks as a shared hit.
        self.previous
            .as_deref()?
            .as_ref()?
            .replay(quad, nether, pixels)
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
