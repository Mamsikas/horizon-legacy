//! Compress immediate updates on the existing worker without delaying their GPU geometry.
use super::*;
use smallvec::SmallVec;

impl Compactor {
    pub(in super::super) fn shadow_status(&self) -> (usize, usize, bool, [u64; 3]) {
        (
            self.shadow_queue.len(),
            self.shadow_queue.bytes(),
            self.shadow_busy,
            self.shadow_stats,
        )
    }
}

struct Job {
    key: SectionKey,
    source: Arc<dx::MeshData>,
}

#[derive(Default)]
pub(super) struct Batch {
    jobs: SmallVec<[Job; chunks::MAX_RECLAIM]>,
    reads: Option<Arc<dx::ShadowReads>>,
}

struct Ready {
    job: Job,
    compressed: Option<Arc<dx::MeshData>>,
    elapsed: Duration,
}

pub(super) struct Finished {
    results: SmallVec<[Ready; chunks::MAX_RECLAIM]>,
    skipped: usize,
}

pub(super) type Released = SmallVec<[Arc<dx::MeshData>; chunks::MAX_RECLAIM]>;

pub(super) fn prepare(
    batch: Batch,
    scratch: &mut convert::Scratch,
    mut interrupted: impl FnMut() -> bool,
) -> Finished {
    let selected = batch.jobs.len();
    let mut results = SmallVec::new();
    for job in batch.jobs {
        // Check for higher-priority work between sections. Any unprocessed
        // revisions stay in the renderer's ordered map for retry.
        if !results.is_empty() && interrupted() {
            break;
        }
        let start = Instant::now();
        let mut compressed = scratch.compress(&job.source);
        if let (Some(output), Some(reads)) = (&mut compressed, &batch.reads) {
            output.track_pressure_reads(reads);
        }
        results.push(Ready {
            job,
            compressed: compressed.map(Arc::new),
            elapsed: start.elapsed(),
        });
    }
    Finished {
        skipped: selected - results.len(),
        results,
    }
}

// One section always makes progress even if larger than the batch allowance.
// Extra sections are limited by both spare work per frame and actual pressure.
fn can_add(accumulated: usize, next: usize, over: usize) -> bool {
    accumulated == 0 || accumulated.saturating_add(next) <= over.min(chunks::RECLAIM_BYTES)
}

impl Renderer {
    fn collect_shadows(&mut self) {
        let Some(worker) = &mut self.compactor else {
            return;
        };
        if let Ok(done) = worker.shadow_done.try_recv() {
            worker.shadow_busy = false;
            if let Some(s) = &mut self.chunks.frame {
                s.pressure_skipped += done.skipped as u64;
            }
            let mut released = Released::new();
            for ready in done.results {
                let pressure = ready.job.source.retained();
                if let Some(s) = &mut self.chunks.frame {
                    if pressure {
                        s.pressure_n += 1;
                        s.pressure_us += chunks::us(ready.elapsed);
                        s.pressure_bytes += ready.job.source.bytes();
                        s.pressure_output_bytes +=
                            ready.compressed.as_ref().map_or(0, |m| m.bytes());
                    } else {
                        s.deferred_us += chunks::us(ready.elapsed);
                    }
                }
                let ns = ready.elapsed.as_nanos().min(u128::from(u64::MAX)) as u64;
                worker.shadow_stats[0] += 1;
                worker.shadow_stats[1] += ns;
                worker.shadow_stats[2] = worker.shadow_stats[2].max(ns);
                if let Some(section) = self.sections.get_mut(&ready.job.key)
                    && Arc::ptr_eq(&section.vertices, &ready.job.source)
                    && let Some(compressed) = ready.compressed
                {
                    if pressure {
                        self.chunks.retained.remove(&section.revision);
                        if let Some(s) = &mut self.chunks.frame {
                            s.pressure_installed_n += 1;
                            s.pressure_installed_bytes += ready.job.source.bytes();
                        }
                    }
                    self.mesh_bytes -= section.bytes;
                    section.bytes -= section.vertices.bytes();
                    section.bytes += compressed.bytes();
                    section.vertices = compressed;
                    self.mesh_bytes += section.bytes;
                    // Geometry/revision/native buffers are unchanged by lossless storage compression.
                }
                released.push(ready.job.source);
            }
            // Release obsolete allocations off the frame thread in one slot.
            let _ = worker.jobs.try_send(compact::Work::ReleaseShadow(released));
        }
    }

    pub(in super::super) fn progress_shadows(&mut self) {
        self.collect_shadows();
        let Some(worker) = &mut self.compactor else {
            return;
        };
        if worker.shadow_busy {
            return;
        }
        while let Some(key) = worker.shadow_queue.pop() {
            let Some(section) = self.sections.get(&key) else {
                continue;
            };
            if !section.vertices.compression_pending() {
                continue;
            }
            let bytes = section.bytes as usize;
            let mut batch = Batch::default();
            batch.jobs.push(Job {
                key,
                source: section.vertices.clone(),
            });
            match worker.jobs.try_send(compact::Work::Shadow(batch)) {
                Ok(()) => worker.shadow_busy = true,
                Err(_) => {
                    worker.shadow_queue.admit(key, bytes);
                }
            }
            return;
        }
        // Lowest priority. Only schedule between bursts of staging, after
        // ordinary edits and compaction. No new queue or synchronous eviction.
        if worker.busy || worker.reserved_uploads() != 0 {
            return;
        }
        let Some(run) = self.chunks.run.as_ref() else {
            return;
        };
        let Some(budget) = &run.budget else {
            return;
        };
        let over = budget.used().saturating_sub(run.policy.high());
        if over == 0 {
            return;
        }
        let mut batch = Batch::default();
        let mut bytes = 0;
        for (&revision, &key) in self.chunks.retained.iter().take(run.policy.batch) {
            let Some(section) = self
                .sections
                .get(&key)
                .filter(|s| s.revision == revision && s.vertices.retained())
            else {
                self.chunks.retained.remove(&revision);
                return;
            };
            let size = section.vertices.bytes() as usize;
            if !can_add(bytes, size, over) {
                break;
            }
            bytes += size;
            batch.jobs.push(Job {
                key,
                source: section.vertices.clone(),
            });
        }
        let count = batch.jobs.len();
        if count != 0 {
            batch.reads = Some(run.reads.clone());
            if worker.jobs.try_send(compact::Work::Shadow(batch)).is_ok() {
                worker.shadow_busy = true;
                if let Some(s) = &mut self.chunks.frame {
                    s.pressure_selected += count as u64;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_command_preempts_extra_compression_between_sections() {
        let budget = dx::ShadowBudget::new(1 << 20);
        let mut batch = Batch {
            reads: Some(Arc::default()),
            ..Batch::default()
        };
        let vertex = dx::Vertex {
            pos: [1., 2., 3.],
            color: 1,
            uv: [0., 1.],
            light: [1., 1.],
        };
        for i in 0..4 {
            let gpu = dx::EncodedVertices::new(&[vertex; 4], false);
            let (_, source) = dx::MeshData::try_retain(gpu, &budget).ok().unwrap();
            batch.jobs.push(Job {
                key: (i, 0, 0),
                source: Arc::new(source),
            });
        }
        let mut scratch = convert::Scratch::new(true);
        let mut calls = 0;
        let done = prepare(batch, &mut scratch, || {
            calls += 1;
            calls == 2
        });
        assert_eq!((done.results.len(), done.skipped), (2, 2));
        for (i, ready) in done.results.iter().enumerate() {
            assert_eq!(ready.job.key, (i as i32, 0, 0));
            assert!(ready.compressed.is_some());
        }
        drop(done);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn extras_fit_both_bounds_and_a_large_oldest_section_cannot_starve() {
        let cap = chunks::RECLAIM_BYTES;
        assert!(can_add(0, cap + 1, 1));
        assert!(can_add(1024, 4096, 5120));
        assert!(!can_add(1024, 4096, 5119));
        assert!(can_add(cap - 1, 1, cap * 2));
        assert!(!can_add(cap - 1, 2, cap * 2));
    }
}
