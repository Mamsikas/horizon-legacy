//! Append-only HWVP index pages. Only the device holds strong references.
//! A batch's Weak reference pins its slice against DISCARD, but never pins a
//! DEFAULT resource across Reset. No frame age or guessed GPU latency is used.
use std::rc::Rc;

const PAGE: usize = 64 << 10;
// A full INDEX16 quad batch (65,536 vertices) needs three units.
const MAX_BATCH: usize = 3 * PAGE;

/// Keep the Pages ceiling as the control, including custom mesh budgets.
/// Only Walk Pool supplies a nonzero growth basis. Doubling the 1/64
/// share tests a second tier without reserving it or changing page layout.
pub fn walk_index_limit(software: bool, mesh_budget: u64, growth_basis: u64) -> usize {
    if software {
        return 0;
    }
    let control = (mesh_budget / 64).min(8 << 20);
    let trial = mesh_budget.min(growth_basis) / 32;
    let ceiling = control.max(trial).min(usize::MAX as u64);
    ceiling as usize / PAGE * PAGE
}

struct Page<T> {
    raw: Rc<T>,
    capacity: usize,
    used: usize,
}

pub(crate) struct Pages<T> {
    buffers: Vec<Page<T>>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Spill {
    pub reusable_bytes: u64,
    pub largest_bytes: u64,
    pub free_pages: u64,
    pub fragmented: bool,
}

impl<T> Default for Pages<T> {
    fn default() -> Self {
        Self {
            buffers: Vec::new(),
            bytes: 0,
        }
    }
}

impl<T> Pages<T> {
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes as u64
    }

    // Inspect allocated pages only after a miss. One surviving handle pins
    // the entire written prefix, even if earlier slices have been released.
    // A recyclable page contributes its full size exactly once.
    pub(crate) fn spill(&self, len: usize) -> Spill {
        let mut stats = Spill::default();
        for page in &self.buffers {
            let span = if Rc::weak_count(&page.raw) == 0 {
                stats.free_pages += 1;
                page.capacity
            } else {
                page.capacity - page.used
            } as u64;
            stats.reusable_bytes += span;
            stats.largest_bytes = stats.largest_bytes.max(span);
        }
        stats.fragmented = len <= MAX_BATCH
            && stats.largest_bytes < len as u64
            && len as u64 <= stats.reusable_bytes;
        stats
    }

    // A zero offset requires DISCARD, including on a freshly created page.
    // Any other offset points at previously unwritten space for NOOVERWRITE.
    // A full pool only spills this request. A driver error is handled separately.
    pub(crate) fn reserve<E>(
        &mut self,
        len: usize,
        limit: usize,
        create: impl FnOnce(usize) -> Result<T, E>,
    ) -> Result<Option<(&Rc<T>, usize)>, E> {
        if len == 0 || len > MAX_BATCH {
            return Ok(None);
        }
        let mut tail = None;
        let mut free = None;
        let mut best_tail = usize::MAX;
        let mut best_free = usize::MAX;
        // Prefer an exact or small tail to avoid splitting the free space.
        // Keep whole free pages available for large, contiguous batches.
        for (i, page) in self.buffers.iter().enumerate() {
            let remaining = page.capacity - page.used;
            if remaining >= len && remaining < best_tail {
                tail = Some(i);
                best_tail = remaining;
                if remaining == len {
                    break;
                }
            } else if page.capacity >= len
                && page.capacity < best_free
                && Rc::weak_count(&page.raw) == 0
            {
                free = Some(i);
                best_free = page.capacity;
            }
        }
        let i = if let Some(i) = tail {
            i
        } else if let Some(i) = free {
            // All CPU references are gone. DISCARD lets D3D9 keep any
            // outstanding GPU reads alive while we reuse the buffer.
            self.buffers[i].used = 0;
            i
        } else {
            let capacity = len.next_multiple_of(PAGE);
            if capacity > limit.saturating_sub(self.bytes) {
                return Ok(None);
            }
            let raw = Rc::new(create(capacity)?);
            self.buffers.push(Page {
                raw,
                capacity,
                used: 0,
            });
            self.bytes += capacity;
            self.buffers.len() - 1
        };
        let page = &mut self.buffers[i];
        let offset = page.used;
        page.used += len;
        Ok(Some((&page.raw, offset)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Weak;

    fn upload(pages: &mut Pages<usize>, len: usize, limit: usize) -> Option<(Weak<usize>, usize)> {
        pages
            .reserve(len, limit, Ok::<_, ()>)
            .unwrap()
            .map(|(p, offset)| (Rc::downgrade(p), offset))
    }

    #[test]
    fn growth_is_optional_and_limited_by_each_budget() {
        let mib = 1 << 20;
        assert_eq!(walk_index_limit(true, 1024 * mib, 512 * mib), 0);
        assert_eq!(walk_index_limit(false, 1024 * mib, 0), 8 << 20);
        assert_eq!(
            walk_index_limit(false, 512 * mib - 1, 0),
            8 * 1024 * 1024 - PAGE
        );
        assert_eq!(walk_index_limit(false, 1024 * mib, 64 * mib), 8 << 20);
        assert_eq!(walk_index_limit(false, 1024 * mib, 489095168), 233 * PAGE);
        assert_eq!(walk_index_limit(false, 512 * mib, 529534976), 252 * PAGE);
        assert_eq!(walk_index_limit(false, 128 * mib, 512 * mib), 4 << 20);
        assert_eq!(walk_index_limit(false, 1024 * mib, 2048 * mib), 32 << 20);
    }

    #[test]
    fn growth_happens_only_on_a_miss_and_never_replaces_a_live_page() {
        let mut pool = Pages::default();
        let control = walk_index_limit(false, 4 << 20, 0);
        let trial = walk_index_limit(false, 4 << 20, 1 << 30);
        let (first, _) = upload(&mut pool, PAGE - 12, trial).unwrap();
        assert_eq!(pool.bytes(), PAGE as u64);
        assert!(upload(&mut pool, 24, control).is_none());
        let (second, _) = upload(&mut pool, 24, trial).unwrap();
        assert!(!first.ptr_eq(&second));
        assert!(first.upgrade().is_some());
        assert_eq!(pool.bytes(), trial as u64);
        assert!(upload(&mut pool, PAGE, trial).is_none());
        drop(first);
        assert_eq!(upload(&mut pool, PAGE, trial).unwrap().1, 0);
        assert!(second.upgrade().is_some());
    }

    #[test]
    fn live_slices_survive_pressure_until_last_batch_is_released() {
        let mut pages = Pages::default();
        let (first, at) = upload(&mut pages, 12, PAGE).unwrap();
        assert_eq!(at, 0);
        let (last, at) = upload(&mut pages, PAGE - 12, PAGE).unwrap();
        assert_eq!(at, 12);
        assert!(first.ptr_eq(&last));
        drop(first);
        assert!(upload(&mut pages, 12, PAGE).is_none());
        assert!(last.upgrade().is_some());
        drop(last);
        let (page, at) = pages.reserve(12, PAGE, |_| Err(())).unwrap().unwrap();
        assert_eq!(at, 0);
        let handle = Rc::downgrade(page);
        assert_eq!(pages.bytes(), PAGE as u64);
        pages = Pages::default();
        assert!(handle.upgrade().is_none());
        assert_eq!(pages.bytes(), 0);
    }

    #[test]
    fn spill_distinguishes_pinned_prefixes_from_disjoint_free_spans() {
        let mut pages = Pages::default();
        let limit = 2 * PAGE;
        let (first, _) = upload(&mut pages, 7 * PAGE / 8, limit).unwrap();
        let (second, _) = upload(&mut pages, 3 * PAGE / 4, limit).unwrap();
        assert!(upload(&mut pages, 3 * PAGE / 8, limit).is_none());
        let split = pages.spill(3 * PAGE / 8);
        assert_eq!(split.free_pages, 0);
        assert_eq!(split.largest_bytes, (PAGE / 4) as u64);
        assert_eq!(split.reusable_bytes, (3 * PAGE / 8) as u64);
        assert!(split.fragmented);
        assert!(!pages.spill(PAGE).fragmented);

        drop(first);
        let recycled = pages.spill(PAGE + 8);
        assert_eq!(recycled.free_pages, 1);
        assert_eq!(recycled.largest_bytes, PAGE as u64);
        assert_eq!(recycled.reusable_bytes, (5 * PAGE / 4) as u64);
        assert!(recycled.fragmented);
        // Sampling must not consume the remaining tail or retire live ranges.
        let (tail, at) = upload(&mut pages, PAGE / 4, limit).unwrap();
        assert!(second.ptr_eq(&tail));
        assert_eq!(at, 3 * PAGE / 4);
    }

    #[test]
    fn unsupported_sizes_are_not_fragmentation() {
        let mut pages = Pages::default();
        let limit = 4 * PAGE;
        let first = upload(&mut pages, MAX_BATCH, limit).unwrap();
        let second = upload(&mut pages, PAGE, limit).unwrap();
        drop((first, second));
        assert!(upload(&mut pages, MAX_BATCH + 12, limit).is_none());
        let spill = pages.spill(MAX_BATCH + 12);
        assert_eq!(spill.reusable_bytes, limit as u64);
        assert!(!spill.fragmented);
    }

    #[test]
    fn best_fit_preserves_large_tails_and_creation_failures_leave_no_charge() {
        let mut pages = Pages::default();
        let limit = 3 * PAGE;
        assert!(pages.reserve(12, limit, |_| Err(())).is_err());
        assert_eq!(pages.bytes(), 0);
        let (large, _) = upload(&mut pages, PAGE + 8, limit).unwrap();
        let (small, _) = upload(&mut pages, PAGE - 4, limit).unwrap();
        let (exact, offset) = upload(&mut pages, 4, limit).unwrap();
        assert!(small.ptr_eq(&exact));
        assert_eq!(offset, PAGE - 4);
        let (tail, offset) = upload(&mut pages, PAGE - 8, limit).unwrap();
        assert!(large.ptr_eq(&tail));
        assert_eq!(offset, PAGE + 8);
        assert_eq!(pages.bytes(), limit as u64);
        assert!(upload(&mut pages, 0, limit).is_none());
        assert!(upload(&mut pages, MAX_BATCH + 1, limit).is_none());
        let mut empty = Pages::default();
        assert!(upload(&mut empty, MAX_BATCH, limit - 1).is_none());
        assert_eq!(
            *upload(&mut empty, MAX_BATCH, limit)
                .unwrap()
                .0
                .upgrade()
                .unwrap(),
            limit
        );
    }
}
