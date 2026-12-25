//! The policy travels with each job. All arms have the same input permits,
//! frustum, geometry and device upload path.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMIT: usize = 24 << 20;
// Leave 4 MiB for bursts. At long view distances, old sections may stay
// resident long after the last use of their uncompressed vertices.
const HIGH_WATER: usize = 20 << 20;

pub(super) struct Run {
    pub stream: bool,
    pub budget: Option<Arc<dx::ShadowBudget>>,
    pub send_us: AtomicU64,
}

/// Per-capture timestamps only. A client mesh may supersede a submitted mesh
/// with the same key, so the backlog and admitted work have separate clocks.
#[derive(Default)]
pub(super) struct Latency {
    waiting: HashMap<SectionKey, Instant>,
    submitted: HashMap<SectionKey, Instant>,
    applied: Vec<(SectionKey, Instant)>,
}

impl Latency {
    pub fn submit(&mut self, key: SectionKey) {
        if let Some(start) = self.waiting.remove(&key) {
            self.submitted.insert(key, start);
        } else {
            self.submitted.remove(&key);
        }
    }

    pub fn cancel_submission(&mut self, key: SectionKey) {
        self.waiting.remove(&key);
        self.submitted.remove(&key);
    }

    pub fn installed(&mut self, key: SectionKey, sample: &mut Sample) {
        if let Some(start) = self.submitted.remove(&key) {
            let elapsed = us(start.elapsed());
            sample.pipeline_n += 1;
            sample.pipeline_us += elapsed;
            sample.pipeline_max_us = sample.pipeline_max_us.max(elapsed);
            self.applied.push((key, start));
        }
    }

    pub fn finish(&mut self, resident: &FxHashSet<SectionKey>, sample: &mut Sample) {
        // Only completely uploaded arrivals count. Hidden, partial and failed
        // uploads are excluded, even if a later demand upload succeeds.
        let end = Instant::now();
        for (key, start) in self.applied.drain(..) {
            if resident.contains(&key) {
                let elapsed = us(end.duration_since(start));
                sample.resident_n += 1;
                sample.resident_us += elapsed;
                sample.resident_max_us = sample.resident_max_us.max(elapsed);
            }
        }
    }

    pub fn forget(&mut self, columns: &FxHashSet<(i32, i32)>) {
        if !columns.is_empty() {
            self.waiting.retain(|k, _| !columns.contains(&(k.0, k.2)));
            self.submitted.retain(|k, _| !columns.contains(&(k.0, k.2)));
        }
    }
}

pub(super) struct Trial {
    pub latency: Latency,
    budget: Arc<dx::ShadowBudget>,
    // Only live, retained revisions. No independent ownership of mesh payloads.
    pub retained: BTreeMap<u64, SectionKey>,
    pub run: Option<Arc<Run>>,
    pub frame: Option<Sample>,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            budget: Arc::new(dx::ShadowBudget::new(LIMIT)),
            retained: BTreeMap::new(),
            latency: Latency::default(),
            run: None,
            frame: None,
        }
    }
}

impl Trial {
    pub fn oldest_under_pressure(&self) -> Option<(u64, SectionKey)> {
        if self.run.as_ref()?.budget.as_ref()?.used() <= HIGH_WATER {
            return None;
        }
        self.retained
            .first_key_value()
            .map(|(&rev, &key)| (rev, key))
    }
}

// Keep the serialized order and the profile's field names in one place.
macro_rules! sample {
    ($($key:ident),+ $(,)?) => {
        #[derive(Default)]
        pub(super) struct Sample { $(pub $key: u64),+ }
        impl Sample {
            fn fields() -> String { [$(stringify!($key)),+].join(",") }
            fn values(self) -> [u64; 48] { [$(self.$key),+] }
        }
    };
}

sample!(
    shown,
    encode_us,
    encode_cycles,
    present_us,
    upload_us,
    staged,
    queue_us,
    convert_us,
    shadow_us,
    install_us,
    install_max_us,
    sync,
    sync_us,
    sync_shadow_us,
    converted_bytes,
    retained_bytes,
    compact_bytes,
    prefetch_bytes,
    decode_us,
    decode_raw_bytes,
    demand_bytes,
    demand_us,
    arrival_bytes,
    vb_us,
    mesh_cpu_bytes,
    gpu_bytes,
    budget_used,
    pending,
    stale,
    send_us,
    pruned,
    reach,
    draws,
    solid_us,
    deferred_us,
    resets,
    decoded_mesh_bytes,
    retained_sections,
    fallback_sections,
    fallback_bytes,
    pressure_us,
    pressure_bytes,
    pipeline_n,
    pipeline_us,
    pipeline_max_us,
    resident_n,
    resident_us,
    resident_max_us,
);

pub(super) fn us(d: Duration) -> u64 {
    d.as_micros() as u64
}

pub(super) enum UploadKind {
    Arrival,
    Demand,
    Compact,
    Prefetch,
}

impl Renderer {
    pub fn dx9_chunk_arrivals(
        &mut self,
        dropped: &[(SectionKey, SectionMesh)],
        fresh: &[(SectionKey, SectionMesh)],
    ) {
        if self.chunks.frame.is_none() {
            return;
        }
        let waiting = &mut self.chunks.latency.waiting;
        for (key, _) in dropped {
            waiting.remove(key);
        }
        if !fresh.is_empty() {
            let now = Instant::now();
            for (key, mesh) in fresh {
                if !mesh.solid.is_empty() || !mesh.translucent.is_empty() {
                    waiting.insert(*key, now);
                }
            }
        }
    }

    pub fn dx9_chunks_baseline_ready(&self) -> bool {
        // A queued B/C job may reserve storage even after the recording ends.
        Arc::strong_count(&self.chunks.budget) == 1 && self.chunks.budget.used() == 0
    }

    pub fn set_dx9_chunks(&mut self, arm: Option<ChunkArm>) {
        self.chunks.latency = Latency::default();
        self.chunks.frame = arm.map(|_| Sample::default());
        self.chunks.run = arm.map(|mode| {
            Arc::new(Run {
                stream: mode == ChunkArm::Stream,
                budget: (mode != ChunkArm::Main).then(|| Arc::clone(&self.chunks.budget)),
                send_us: AtomicU64::new(0),
            })
        });
    }

    pub fn dx9_chunk_info(&self) -> String {
        let delivery = if self.chunks.run.as_ref().is_some_and(|run| run.stream) {
            "stream"
        } else {
            "batch"
        };
        let policy = match &self.chunks.run {
            Some(run) if run.budget.is_some() => "retain",
            Some(_) => "baseline",
            None => "off",
        };
        format!(
            "dx9_build={} main=fa9104b3791bbc68563db4f9dfa0ac49c2d98864 software_vp={} gpu_vendor={:#06x} gpu_device={:#06x} size={}x{} color_bits={} sides={} world_scale={} exclusive={} worker={} mesh_budget={} delivery={delivery} shadow_policy={policy} shadow_limit={LIMIT} shadow_high={HIGH_WATER} shadow_used={} dx_fields={}",
            option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown"),
            self.device.caps.software_vertices,
            self.device.caps.vendor,
            self.device.caps.device,
            self.config.width,
            self.config.height,
            self.device.caps.color_bits,
            self.sides,
            self.world_scale,
            self.device.exclusive_active(),
            self.compactor.is_some(),
            self.mesh_budget,
            self.chunks.budget.used(),
            Sample::fields()
        )
    }

    pub fn take_dx9_chunk_sample(&mut self) -> [u64; 48] {
        let (Some(run), Some(frame)) = (&self.chunks.run, &mut self.chunks.frame) else {
            return [0; 48];
        };
        let mut out = std::mem::take(frame);
        out.mesh_cpu_bytes = self.mesh_bytes;
        out.gpu_bytes = self.gpu_mesh_bytes;
        out.decoded_mesh_bytes = self.decoded_mesh_bytes;
        out.budget_used = self.chunks.budget.used() as u64;
        out.pending = self.pending_sections.len() as u64;
        out.reach = u64::from(self.occlusion.reach().is_some());
        out.resets = self.device.resets;
        out.send_us = run.send_us.swap(0, Ordering::Relaxed);
        out.values()
    }

    pub(super) fn upload_terrain_page(
        &mut self,
        vertices: &dx::EncodedVertices,
        source: UploadKind,
    ) -> Result<dx::Mesh> {
        let Some(frame) = &mut self.chunks.frame else {
            return self.device.mesh_encoded(vertices);
        };
        let start = Instant::now();
        let result = self.device.mesh_encoded(vertices);
        frame.vb_us += us(start.elapsed());
        if result.is_ok() {
            let bytes = vertices.bytes().len() as u64;
            match source {
                UploadKind::Arrival => frame.arrival_bytes += bytes,
                UploadKind::Compact => frame.compact_bytes += bytes,
                UploadKind::Prefetch => frame.prefetch_bytes += bytes,
                UploadKind::Demand => frame.demand_bytes += bytes,
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_replacement_cannot_change_the_age_of_an_older_result() {
        let mut timing = Latency::default();
        let mut frame = Sample::default();
        let key = (1, 4, -5);
        let now = Instant::now();
        let earlier = now - Duration::from_millis(30);
        timing.waiting.insert(key, earlier);
        timing.submit(key);
        timing.waiting.insert(key, now);
        timing.installed(key, &mut frame);
        assert_eq!(timing.applied, [(key, earlier)]);
        timing.finish(&FxHashSet::default(), &mut frame);
        assert_eq!((frame.pipeline_n, frame.resident_n), (1, 0));
        timing.submit(key);
        timing.installed(key, &mut frame);
        assert_eq!(timing.applied, [(key, now)]);
        let resident = [key].into_iter().collect();
        timing.finish(&resident, &mut frame);
        timing.finish(&resident, &mut frame);
        assert_eq!((frame.pipeline_n, frame.resident_n), (2, 1));
        assert!(frame.pipeline_max_us >= 30_000);
        assert_eq!(frame.resident_max_us, frame.resident_us);
    }

    #[test]
    fn unload_and_direct_edit_discard_abandoned_measurements() {
        let mut timing = Latency::default();
        let mut frame = Sample::default();
        let key = (-1, 1, 2);
        timing.waiting.insert(key, Instant::now());
        timing.submit(key);
        timing.waiting.insert(key, Instant::now());
        timing.forget(&[(-1, 2)].into_iter().collect());
        assert!(timing.waiting.is_empty() && timing.submitted.is_empty());
        timing.waiting.insert(key, Instant::now());
        timing.submit(key);
        timing.waiting.insert(key, Instant::now());
        timing.cancel_submission(key);
        assert!(timing.waiting.is_empty());
        timing.installed(key, &mut frame);
        assert_eq!(frame.pipeline_n, 0);
    }
}
