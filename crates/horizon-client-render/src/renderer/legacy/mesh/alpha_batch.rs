//! HWVP trial D. Only the final section-local sequence is batched. Never sort
//! runs by material or include an intervening quad, even a back-facing one.
use super::*;
use std::cell::Ref;

pub(in super::super) struct Batch {
    pub placement: GpuSlice,
    draws: Box<[dx::AlphaDraw]>,
    pub pages: Box<[usize]>,
    pub indices: dx::Indices,
    pub vertices: u64,
}

fn same_draws(a: &[dx::AlphaDraw], b: &[dx::AlphaDraw]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.first == b.first && a.count == b.count && a.page == b.page)
}

// draw_cached_group also binds an IB. Require at least two original draws
// per group on average, and reject sections without savings before allocation.
fn group_count(draws: &[dx::AlphaDraw]) -> Option<usize> {
    let groups = draws.chunk_by(|a, b| a.page == b.page).count();
    (groups > 0 && groups <= draws.len() / 2).then_some(groups)
}

fn pack(
    slice: &GpuSlice,
    draws: &[dx::AlphaDraw],
    groups: usize,
    scratch: &mut dx::IndexBatch,
) -> Option<Box<[usize]>> {
    scratch.clear();
    let mut pages = Vec::with_capacity(groups);
    for group in draws.chunk_by(|a, b| a.page == b.page) {
        for draw in group {
            if draw.count == 0 || draw.first.checked_add(draw.count)? > slice.source.end {
                return None;
            }
            let first = slice
                .first
                .checked_add(draw.first.checked_sub(slice.source.start)?)?;
            scratch.append(first, draw.count).ok()?;
        }
        scratch.finish_group()?;
        pages.push(group[0].page);
    }
    Some(pages.into_boxed_slice())
}

impl Section {
    pub(in super::super) fn ts_batch_bytes(&self) -> (usize, u64) {
        self.ts_batch.borrow().as_deref().map_or((0, 0), |b| {
            (
                size_of_val(b)
                    + size_of_val(b.draws.as_ref())
                    + size_of_val(b.pages.as_ref())
                    + b.indices.cpu_bytes(),
                b.indices.bytes(),
            )
        })
    }

    pub(in super::super) fn ordered_batch(
        &self,
        device: &mut dx::Device,
        scratch: &mut dx::IndexBatch,
        draws: &[dx::AlphaDraw],
        profile: Option<&mut terrain_probe::Window>,
    ) -> Option<Ref<'_, Batch>> {
        if draws.len() < 2 || device.caps.software_vertices {
            return None;
        }
        // Material compaction can split Solid into several slices. All TS
        // ranges must lie inside the same last slice, or use draw_range.
        let placement = self.gpu.last()?;
        if let Ok(batch) = Ref::filter_map(self.ts_batch.borrow(), |slot| {
            slot.as_deref()
                .filter(|b| b.placement == *placement && same_draws(&b.draws, draws))
        }) {
            if let Some(w) = profile {
                w.ts_batch_hits += 1;
                w.ts_batch_saved += (draws.len() - batch.pages.len()) as u64;
            }
            return Some(batch);
        }

        let groups = group_count(draws)?;
        // Preflight the entire sequence before any draw. Failed allocation
        // or an unsupported range must not result in partial double drawing.
        let start = profile.as_ref().map(|_| std::time::Instant::now());
        let packed = pack(placement, draws, groups, scratch).and_then(|pages| {
            device
                .cache_indices(scratch)
                .ok()
                .map(|indices| (pages, indices))
        });
        let Some((pages, indices)) = packed else {
            if let (Some(w), Some(start)) = (profile, start) {
                w.ts_batch_build_ns += start.elapsed().as_nanos();
                w.ts_batch_fallback += 1;
            }
            return None;
        };
        if let (Some(w), Some(start)) = (profile, start) {
            w.ts_batch_build_ns += start.elapsed().as_nanos();
            w.ts_batch_builds += 1;
            w.ts_batch_bytes += indices.bytes();
            w.ts_batch_saved += (draws.len() - pages.len()) as u64;
        }
        *self.ts_batch.borrow_mut() = Some(Box::new(Batch {
            placement: placement.clone(),
            draws: draws.into(),
            pages,
            vertices: draws.iter().map(|d| u64::from(d.count)).sum(),
            indices,
        }));
        Some(Ref::map(self.ts_batch.borrow(), |slot| {
            slot.as_deref().unwrap()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draw(page: usize, first: u32, count: u32) -> dx::AlphaDraw {
        dx::AlphaDraw { page, first, count }
    }
    fn placement() -> GpuSlice {
        GpuSlice {
            arena: 7,
            first: 20,
            source: 100..160,
        }
    }
    #[test]
    fn descending_spans_and_repeated_pages_keep_the_exact_triangle_stream() {
        let draws = [
            draw(2, 136, 8),
            draw(2, 112, 4),
            draw(2, 128, 4),
            draw(0, 120, 4),
            draw(2, 148, 4),
            draw(2, 100, 8),
        ];
        let mut batch = dx::IndexBatch::default();
        let groups = group_count(&draws).unwrap();
        let pages = pack(&placement(), &draws, groups, &mut batch).unwrap();
        assert_eq!(&*pages, &[2, 0, 2]);
        let mut expected = Vec::<u16>::new();
        for v in [56, 60, 32, 48, 40, 68, 20, 24] {
            expected.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
        }
        assert_eq!(batch.indices(), &expected);
        assert!(same_draws(&draws, &draws));
        let mut reordered = draws;
        reordered.swap(0, 1);
        assert!(!same_draws(&draws, &reordered));
        let mut changed = draws;
        changed[3].page = 2;
        assert!(!same_draws(&draws, &changed));
    }

    #[test]
    fn reject_cross_slice_overflow_and_no_gain() {
        let mut batch = dx::IndexBatch::default();
        let a = draw(0, 100, 4);
        assert_eq!(group_count(&[a, draw(1, 104, 4)]), None);
        for b in [
            draw(0, 96, 4),
            draw(0, 156, 8),
            draw(0, 104, 2),
            draw(0, 104, 0),
            draw(0, u32::MAX, 4),
        ] {
            assert!(pack(&placement(), &[a, b], 1, &mut batch).is_none());
        }
        let mut moved = placement();
        moved.first = 65532;
        assert!(moved != placement());
        assert!(pack(&moved, &[a, draw(0, 104, 4)], 1, &mut batch).is_none());
        moved = placement();
        moved.arena += 1;
        assert!(moved != placement());
    }
}
