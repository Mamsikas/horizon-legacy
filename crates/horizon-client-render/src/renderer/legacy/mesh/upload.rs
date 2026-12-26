//! Bulk sections share the compaction thread. A charged permit bounds queued
//! input/results; edits to present/pending sections use the synchronous path.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
// L only changes the aggregate quota. Keep the baseline eligibility of
// oversized individual meshes and the same number of outstanding jobs.
const LIMIT: usize = chunks::STAGING_BASE;
pub(super) const MAX_JOBS: usize = chunks::STAGING_SLOTS;

fn staging_limit(run: Option<&chunks::Run>) -> usize {
    run.map_or(LIMIT, |r| r.policy.staging_limit)
}
pub(super) struct Job {
    key: SectionKey,
    ticket: u64,
    input: Input,
    permit: Permit,
    epoch: usize,
    submitted: Instant,
    recording: bool,
}
impl Job {
    pub(super) fn trial(&self) -> Option<&Arc<chunks::Run>> {
        self.permit.trial.as_ref()
    }
}
struct Input {
    mesh: Option<SectionMesh>,
    recycler: Option<crate::streaming::MeshRecycler>,
}
impl Drop for Input {
    fn drop(&mut self) {
        if let Some(recycler) = &self.recycler
            && let Some(mesh) = self.mesh.take()
        {
            recycler.recycle(mesh);
        }
    }
}
struct Permit {
    quota: Arc<AtomicUsize>,
    jobs: Arc<AtomicUsize>,
    bytes: usize,
    initial: usize,
    trial: Option<Arc<chunks::Run>>,
    admitted: usize,
    nominal: usize,
}
impl Permit {
    // The worker owns the permit exclusively until publication. Only the
    // byte quota can be credited early. The slot always follows the result.
    fn shrink(&mut self, charge: usize) {
        if charge < self.bytes {
            self.quota.fetch_sub(self.bytes - charge, Ordering::Relaxed);
            self.bytes = charge;
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(run) = &self.trial {
            run.nominal.fetch_sub(self.initial, Ordering::Relaxed);
        }
        self.quota.fetch_sub(self.bytes, Ordering::Relaxed);
        self.jobs.fetch_sub(1, Ordering::Relaxed);
    }
}
pub(in super::super) struct Ready {
    pub key: SectionKey,
    pub ticket: u64,
    pub result: std::result::Result<convert::Converted, String>,
    pub submitted: Instant,
    pub queue: Duration,
    pub conversion: Duration,
    permit: Permit,
}
impl Ready {
    pub(super) fn record_charge(&self, run: &Arc<chunks::Run>, sample: &mut chunks::Sample) {
        let p = &self.permit;
        if !p
            .trial
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, run))
        {
            return;
        }
        sample.ready_charge_n += 1;
        sample.ready_before_bytes += p.initial as u64;
        sample.ready_after_bytes += p.bytes as u64;
        sample.ready_credit_n += u64::from(p.initial > p.bytes);
        sample.ready_advanced_n += u64::from(p.nominal > LIMIT);
        sample.ready_charge_peak = sample.ready_charge_peak.max(p.admitted as u64);
        sample.ready_nominal_peak = sample.ready_nominal_peak.max(p.nominal as u64);
    }
}

pub(super) fn prepare(
    job: Job,
    layout: &dx::AtlasSet,
    scratch: &mut convert::Scratch,
    epoch: &AtomicUsize,
    hardware: bool,
) -> Ready {
    let queue = job.submitted.elapsed();
    crate::spans::record_here(job.recording);
    let started = Instant::now();
    let result = {
        let _span = crate::spans::guard("d3d9_section_convert");
        if job.epoch == epoch.load(Ordering::Relaxed) {
            scratch.prepare(
                layout,
                job.key,
                job.input.mesh.as_ref().unwrap(),
                hardware,
                false,
                None,
                job.permit.trial.as_deref(),
            )
        } else {
            Err("discarded section from the preceding world".into())
        }
    };
    // Return the source to its recycler before admitting any more input.
    // The shared scratch is reused by the single worker. A result with
    // untracked storage keeps the full charge until it is consumed.
    drop(job.input);
    let mut permit = job.permit;
    if permit
        .trial
        .as_ref()
        .is_some_and(|run| run.policy.ready_charge)
        && let Ok(ready) = &result
        && let Some(charge) = ready.ready_charge()
    {
        permit.shrink(charge);
    }
    let conversion = started.elapsed();
    let _ = crate::spans::take_raw();
    crate::spans::record_here(false);
    Ready {
        submitted: job.submitted,
        key: job.key,
        ticket: job.ticket,
        result,
        queue,
        conversion,
        permit,
    }
}
/// Give fast render loops a bounded group of arrivals, rather than one native
/// VB per completed section followed by decode/reupload compaction. Edits never
/// enter this worker. The existing permit covers results while the group waits.
pub(super) fn prepare_batch(
    first: Job,
    input: &std::sync::mpsc::Receiver<compact::Work>,
    layout: &dx::AtlasSet,
    scratch: &mut convert::Scratch,
    epoch: &AtomicUsize,
    hardware: bool,
) -> (Vec<Ready>, Option<compact::Work>) {
    let mut ready = Vec::new();
    let mut bytes = 0;
    let mut deadline = None;
    let mut next = first;
    loop {
        let value = prepare(next, layout, scratch, epoch, hardware);
        bytes += value.result.as_ref().map_or(0, |v| v.gpu.bytes().len());
        ready.push(value);
        let until = *deadline.get_or_insert_with(|| Instant::now() + Duration::from_millis(2));
        let remaining = until.saturating_duration_since(Instant::now());
        if ready.len() >= 32 || bytes >= 2 << 20 || remaining.is_zero() {
            return (ready, None);
        }
        match input.recv_timeout(remaining) {
            // A capture can start while the preceding batch waits for input.
            Ok(compact::Work::Upload(job)) if !job.trial().is_some_and(|run| run.stream) => {
                next = job
            }
            Ok(work) => return (ready, Some(work)),
            Err(_) => return (ready, None),
        }
    }
}
impl Compactor {
    fn charge(mesh: &SectionMesh) -> usize {
        let count = mesh.solid.len() + mesh.translucent.len();
        count
            .saturating_mul(size_of::<TerrainVertex>() * 8)
            .saturating_add(mesh.block_entities.len() * 64)
            .saturating_add(1024)
    }
    pub(in super::super) fn upload_room(
        &self,
        mesh: &SectionMesh,
        trial: Option<&chunks::Run>,
        record_stop: bool,
    ) -> bool {
        // Oversized jobs must still take the synchronous path: waiting for a
        // job that can never fit would deadlock loading. This check needs only
        // lengths; do not rescan every UV each frame while the quota is full.
        let bytes = Self::charge(mesh);
        if (mesh.solid.is_empty() && mesh.translucent.is_empty()) || bytes > LIMIT {
            return true;
        }
        let slots_full = self.upload_count.load(Ordering::Relaxed) >= MAX_JOBS;
        let required = self
            .upload_quota
            .load(Ordering::Relaxed)
            .saturating_add(bytes);
        if !slots_full && required <= staging_limit(trial) {
            return true;
        }
        // Only classify stops in the game backlog. Direct submissions can
        // probe for space too and must not be counted as admission stalls.
        if record_stop && let Some(run) = trial {
            let counters = &run.admission;
            if slots_full {
                counters.slots_stops.fetch_add(1, Ordering::Relaxed);
            } else {
                counters.bytes_stops.fetch_add(1, Ordering::Relaxed);
                counters
                    .required_peak
                    .fetch_max(required, Ordering::Relaxed);
            }
        }
        false
    }
    pub(in super::super) fn try_upload(
        &self,
        key: SectionKey,
        ticket: u64,
        mesh: &SectionMesh,
        trial: Option<&Arc<chunks::Run>>,
    ) -> bool {
        if !self.upload_room(mesh, trial.map(Arc::as_ref), false) || Self::charge(mesh) > LIMIT {
            return false;
        }
        let input = SectionMesh {
            solid: mesh.solid.clone(),
            translucent: mesh.translucent.clone(),
            sides: mesh.sides,
            bounds: mesh.bounds,
            visibility: mesh.visibility,
            block_entities: mesh.block_entities.clone(),
            ..Default::default()
        };
        self.try_upload_owned(key, ticket, input, None, trial)
            .is_none()
    }
    /// None means accepted; otherwise the caller still owns the input.
    pub(in super::super) fn try_upload_owned(
        &self,
        key: SectionKey,
        ticket: u64,
        mesh: SectionMesh,
        recycler: Option<crate::streaming::MeshRecycler>,
        trial: Option<&Arc<chunks::Run>>,
    ) -> Option<SectionMesh> {
        // The charge covers source, grouped/full vertices, shadow, encoded GPU
        // data and packets. Repeating UVs may expand; those stay synchronous.
        if mesh.solid.is_empty() && mesh.translucent.is_empty()
            || self.upload_count.load(Ordering::Relaxed) >= MAX_JOBS
            || mesh
                .solid
                .iter()
                .chain(&mesh.translucent)
                .any(|v| v.uv.iter().any(|&u| u > crate::mesher::UV_STEPS as u16))
        {
            return Some(mesh);
        }
        let bytes = Self::charge(&mesh);
        if bytes > LIMIT {
            return Some(mesh);
        }
        let limit = staging_limit(trial.map(Arc::as_ref));
        let mut used = self.upload_quota.load(Ordering::Relaxed);
        loop {
            let Some(next) = used.checked_add(bytes).filter(|&n| n <= limit) else {
                return Some(mesh);
            };
            match self.upload_quota.compare_exchange_weak(
                used,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => used = current,
            }
        }
        let permit = Permit {
            quota: self.upload_quota.clone(),
            jobs: self.upload_count.clone(),
            bytes,
            initial: bytes,
            admitted: used + bytes,
            // Observability only. This is the original charge of the same
            // in-flight jobs, never a second source of admission decisions.
            nominal: trial.map_or(0, |r| r.nominal.fetch_add(bytes, Ordering::Relaxed) + bytes),
            trial: trial.cloned(),
        };
        // Submission is render-thread-only; background permit drops only lower
        // this count. Bound job slots too, so small meshes cannot overflow the
        // channel and spill into synchronous conversion despite spare byte quota.
        let jobs = self.upload_count.fetch_add(1, Ordering::Relaxed) + 1;
        match self.jobs.try_send(compact::Work::Upload(Job {
            key,
            ticket,
            input: Input {
                mesh: Some(mesh),
                recycler,
            },
            permit,
            epoch: self.upload_epoch.load(Ordering::Relaxed),
            submitted: Instant::now(),
            recording: crate::spans::recording_here(),
        })) {
            Ok(()) => {
                if let Some(run) = trial {
                    run.admission.jobs_peak.fetch_max(jobs, Ordering::Relaxed);
                }
                None
            }
            Err(
                std::sync::mpsc::TrySendError::Full(compact::Work::Upload(mut job))
                | std::sync::mpsc::TrySendError::Disconnected(compact::Work::Upload(mut job)),
            ) => Some(job.input.mesh.take().unwrap()),
            Err(_) => unreachable!("submitted an upload job"),
        }
    }
    pub(in super::super) fn take_upload(&mut self) -> Option<Ready> {
        if self.upload_ready.is_empty() {
            // Drain both paths even after /profiler stop. The caller always
            // checks the ticket before installing a result from either path.
            if let Ok(ready) = self.streamed.try_recv() {
                self.upload_batches[0] += 1;
                self.upload_batches[1] = self.upload_batches[1].max(1);
                return Some(ready);
            }
            let batch = self.upload_done.try_recv().ok()?;
            self.upload_batches[0] += 1;
            self.upload_batches[1] = self.upload_batches[1].max(batch.len() as u64);
            self.upload_ready.extend(batch);
        }
        self.upload_ready.pop_front()
    }
    pub(in super::super) fn batch_stats(&self) -> [u64; 2] {
        self.upload_batches
    }
    pub(in super::super) fn reserved_uploads(&self) -> usize {
        self.upload_quota.load(Ordering::Relaxed)
    }
    pub(in super::super) fn cancel_uploads(&self) {
        self.upload_epoch.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_credit_releases_only_unused_bytes_and_keeps_its_slot() {
        let quota = Arc::new(AtomicUsize::new(LIMIT));
        let jobs = Arc::new(AtomicUsize::new(2));
        let mut permit = Permit {
            quota: quota.clone(),
            jobs: jobs.clone(),
            bytes: LIMIT / 2,
            initial: LIMIT / 2,
            trial: None,
            admitted: LIMIT,
            nominal: 0,
        };
        permit.shrink(LIMIT);
        assert_eq!(quota.load(Ordering::Relaxed), LIMIT);
        permit.shrink(4096);
        permit.shrink(4096);
        assert_eq!(quota.load(Ordering::Relaxed), LIMIT / 2 + 4096);
        assert_eq!(jobs.load(Ordering::Relaxed), 2);
        drop(permit);
        assert_eq!(quota.load(Ordering::Relaxed), LIMIT / 2);
        assert_eq!(jobs.load(Ordering::Relaxed), 1);
    }
}
