//! Exact reuse when a resident section is replaced (e.g. lighting updates).
//! Positions and the ordered page layout are the only inputs to the partition.
//! Re-read all other attributes, including atlas UVs, from the incoming mesh.
use super::{AlphaPlan, Quad, Vertex};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

// No entries for fresh streaming jobs, sheets or tiny/exceptionally large
// plans. The budget bounds extra metadata, never what is built or drawn.
const BUDGET: usize = 4 << 20;

#[derive(Default)]
pub struct AlphaBuilder {
    quads: Vec<Quad>,
    live: Arc<AtomicUsize>,
}

pub(super) struct Replay {
    live: Arc<AtomicUsize>,
    counts: Box<[u32]>,
    positions: Box<[[u32; 3]]>,
    // Original page and vertex offset of each quad in packed output order.
    sources: Box<[(u16, u16)]>,
}

impl Replay {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + size_of_val(&*self.counts)
            + size_of_val(&*self.positions)
            + size_of_val(&*self.sources)
    }

    fn matches(&self, pages: &[Vec<Vertex>]) -> bool {
        self.counts.len() == pages.len()
            && self
                .counts
                .iter()
                .zip(pages)
                .all(|(&len, p)| len as usize == p.len())
            && pages
                .iter()
                .flatten()
                .zip(&self.positions)
                .all(|(v, old)| v.pos.map(f32::to_bits) == *old)
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.live.fetch_sub(self.bytes(), Ordering::Relaxed);
    }
}

impl AlphaPlan {
    pub fn replay_bytes(&self) -> usize {
        self.replay.as_ref().map_or(0, |r| r.bytes())
    }
}

impl AlphaBuilder {
    pub fn scratch_bytes(&self) -> usize {
        self.quads.capacity() * size_of::<Quad>()
    }

    pub fn prepare(
        &mut self,
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
        previous: Option<&mut AlphaPlan>,
    ) -> Result<(AlphaPlan, bool), String> {
        if let Some(old) = previous {
            if let Some(replay) = &old.replay
                && replay.matches(pages)
            {
                let base = vertices.len();
                if !base.is_multiple_of(4)
                    || base
                        .checked_add(replay.positions.len())
                        .is_none_or(|n| n > u32::MAX as usize)
                {
                    return Err("DX9 alpha requires bounded complete quads".into());
                }
                // No cached vertex payload. Preserve even coplanar ties.
                for &(page, first) in &replay.sources {
                    let first = usize::from(first);
                    vertices.extend_from_slice(&pages[usize::from(page)][first..first + 4]);
                }
                // The Solid prefix in this section may have changed length.
                // All stored source ranges start at or beyond the first run.
                let start = old.runs[0].first;
                if start != base as u32 {
                    for run in &mut old.runs {
                        run.first = run.first - start + base as u32;
                    }
                    for level in &mut old.levels {
                        level.end = level.end - start + base as u32;
                    }
                }
                old.cache.get_mut().eye = None;
                old.build_times = None;
                return Ok((std::mem::take(old), true));
            }

            let mut plan = AlphaPlan::build_in(pages, vertices, &mut self.quads)?;
            old.replay = None;
            // build_node partitions in place, then emits low/on/high or
            // inner/shell in that same order. Its final slice is the exact
            // permutation, also for leaves sorted by more than one key.
            if (8..=4096).contains(&self.quads.len()) && pages.len() <= u16::MAX as usize {
                let bytes = size_of::<Replay>()
                    + pages.len() * size_of::<u32>()
                    + self.quads.len() * (4 * size_of::<[u32; 3]>() + size_of::<(u16, u16)>());
                if self.live.load(Ordering::Relaxed) + bytes <= BUDGET {
                    let replay = Box::new(Replay {
                        live: self.live.clone(),
                        counts: pages.iter().map(|p| p.len() as u32).collect(),
                        positions: pages
                            .iter()
                            .flatten()
                            .map(|v| v.pos.map(f32::to_bits))
                            .collect(),
                        sources: self
                            .quads
                            .iter()
                            .map(|q| (q.page as u16, q.first as u16))
                            .collect(),
                    });
                    debug_assert_eq!(bytes, replay.bytes());
                    // Only this builder admits entries, drops can only free space.
                    self.live.fetch_add(bytes, Ordering::Relaxed);
                    plan.replay = Some(replay);
                }
            }
            Ok((plan, false))
        } else {
            AlphaPlan::build_in(pages, vertices, &mut self.quads).map(|p| (p, false))
        }
    }
}
