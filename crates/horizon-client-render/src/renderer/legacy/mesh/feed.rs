//! During a burst of edits the automatic pass can repeatedly spend all its
//! time on replacements while there is no terrain work queued on the worker.
//! Offer only bulk jobs that the worker can take immediately. No inline fallback.
use super::*;

// Walk 24 trial allowance. Limit time spent *submitting* more work to
// a fraction of the adaptive automatic budget. Never used with user limits.
pub(in super::super) const FEED_DIVISOR: u32 = 4;

enum Action {
    Sent,
    Skip,
    Stop,
}

// Walk the non-urgent prefix from nearest to farthest. Compact skipped
// entries toward the right as we go. A single drain closes the holes and
// leaves all unsent items, including the urgent suffix, in original order.
fn offer_nearest<T>(
    pending: &mut Vec<(SectionKey, T)>,
    end: usize,
    mut offer: impl FnMut(SectionKey, &mut T) -> Action,
) -> usize {
    let mut kept = end;
    let mut cursor = end;
    while cursor != 0 {
        let i = cursor - 1;
        let (key, mesh) = &mut pending[i];
        match offer(*key, mesh) {
            Action::Sent => {}
            Action::Skip => {
                kept -= 1;
                if kept != i {
                    pending.swap(i, kept);
                }
            }
            Action::Stop => break,
        }
        cursor = i;
    }
    if cursor != kept {
        pending.drain(cursor..kept);
    }
    kept - cursor
}

impl Renderer {
    pub fn dx9_feed_worker(
        &mut self,
        pending: &mut Vec<(SectionKey, SectionMesh)>,
        recycler: crate::streaming::MeshRecycler,
        auto: Duration,
    ) -> usize {
        let (Some(worker), Some(run), Some(sample)) =
            (&self.compactor, &self.chunks.run, &mut self.chunks.frame)
        else {
            return 0;
        };
        if sample.sync == 0 || worker.reserved_uploads() != 0 {
            return 0;
        }
        sample.feed_idle_n += 1;
        if !self.chunks.feed {
            return 0;
        }
        let start = Instant::now();
        let allowance = auto / FEED_DIVISOR;
        sample.feed_budget_us += chunks::us(allowance);
        // Same ordering as the pending sort in update_world. Recheck each key
        // below in case a duplicate has since gained a pending ticket.
        let end = pending.partition_point(|(key, _)| {
            !self.sections.contains_key(key) && !self.pending_sections.contains_key(key)
        });
        sample.feed_candidate_n += end as u64;
        let sent = offer_nearest(pending, end, |key, mesh| {
            let now = Instant::now();
            if now.duration_since(start) >= allowance {
                sample.feed_limit_n += 1;
                return Action::Stop;
            }
            if (mesh.solid.is_empty() && mesh.translucent.is_empty())
                || self.sections.contains_key(&key)
                || self.pending_sections.contains_key(&key)
            {
                sample.feed_skip_n += 1;
                return Action::Skip;
            }
            // Keep the main pass's room-stop counts independent of this probe.
            if !worker.upload_room(mesh, Some(run), false) {
                sample.feed_full_n += 1;
                return Action::Stop;
            }
            let bytes = (mesh.solid.len() + mesh.translucent.len()) * size_of::<TerrainVertex>();
            let ticket = self.upload_ticket.wrapping_add(1);
            // The normal worker path checks repeating UVs, job slots and
            // byte quota, then uses try_send. Restore ownership on rejection.
            if let Some(unsent) = worker.try_upload_owned(
                key,
                ticket,
                std::mem::take(mesh),
                Some(recycler.clone()),
                Some(run),
            ) {
                *mesh = unsent;
                sample.feed_rejected_n += 1;
                return Action::Stop;
            }
            self.upload_ticket = ticket;
            self.pending_sections.insert(key, ticket);
            self.chunks.latency.dispatch(key, now, sample, true);
            sample.feed_send_n += 1;
            sample.feed_send_bytes += bytes as u64;
            Action::Sent
        });
        let elapsed = start.elapsed();
        self.upload_cpu += elapsed;
        sample.feed_work_us += chunks::us(elapsed);
        sample.feed_peak_us = sample.feed_peak_us.max(chunks::us(elapsed));
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_order_and_ownership_for_every_short_queue() {
        // Every combination of empty, eligible and rejected jobs, with each
        // possible urgent suffix. Sent payloads move exactly once.
        for mask in 0..3usize.pow(6) {
            for end in 0..=6 {
                let mut queue: Vec<_> = (0..6).map(|i| ((i, 0, 0), Some(i))).collect();
                let kind = |i: i32| mask / 3usize.pow(i as u32) % 3;
                let expected: Vec<_> = (0..end as i32)
                    .rev()
                    .take_while(|&i| kind(i) != 2)
                    .filter(|&i| kind(i) == 1)
                    .collect();
                let mut actual = Vec::new();
                let count = offer_nearest(&mut queue, end, |(i, _, _), item| {
                    assert_eq!(*item, Some(i));
                    match kind(i) {
                        0 => Action::Skip,
                        1 => {
                            actual.push(item.take().unwrap());
                            Action::Sent
                        }
                        _ => Action::Stop,
                    }
                });
                assert_eq!(actual, expected);
                assert_eq!(count, expected.len());
                let kept: Vec<_> = (0..6)
                    .filter(|i| !expected.contains(i))
                    .map(|i| ((i, 0, 0), Some(i)))
                    .collect();
                assert_eq!(queue, kept);
            }
        }
    }
}
