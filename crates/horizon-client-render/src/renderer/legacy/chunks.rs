//! The policy travels with each job. All arms have the same initial input charge,
//! frustum, geometry and device upload path.
use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(super) const STAGING_BASE: usize = 8 << 20;
pub(super) const STAGING_SLOTS: usize = 64;

const LIMIT: usize = 24 << 20;
const ROOMY_LIMIT: usize = 48 << 20;
const HEADROOM: usize = 4 << 20;
pub(super) const MAX_RECLAIM: usize = 4;
pub(super) const RECLAIM_BYTES: usize = 256 << 10;

#[derive(Clone, Copy)]
pub(super) struct Policy {
    pub limit: usize,
    pub batch: usize,
    pub direct_pages: bool,
    pub grouped_tiles: bool,
    pub sparse_tiles: bool,
    pub fused_solid: bool,
    pub stream_page: bool,
    pub ready_charge: bool,
    pub staging_limit: usize,
}
impl Policy {
    fn new(mode: ChunkArm) -> Self {
        let ready_charge = mode == ChunkArm::ReadyCharge;
        let wide = mode == ChunkArm::WideStaging;
        let stream_page = mode == ChunkArm::StreamPage || ready_charge || wide;
        let fused_solid = mode == ChunkArm::FusedSolid || stream_page;
        let sparse_tiles = mode == ChunkArm::SparseTiles || fused_solid;
        let grouped_tiles = mode == ChunkArm::GroupedTiles || sparse_tiles;
        let direct_pages = mode == ChunkArm::DirectPages || grouped_tiles;
        Self {
            direct_pages,
            grouped_tiles,
            sparse_tiles,
            fused_solid,
            stream_page,
            ready_charge,
            staging_limit: if wide { 2 * STAGING_BASE } else { STAGING_BASE },
            limit: if mode == ChunkArm::Roomy || direct_pages {
                ROOMY_LIMIT
            } else {
                LIMIT
            },
            batch: if mode == ChunkArm::Reclaim {
                MAX_RECLAIM
            } else {
                1
            },
        }
    }

    pub fn high(self) -> usize {
        self.limit - HEADROOM
    }
}

pub(super) struct Run {
    pub stream: bool,
    pub policy: Policy,
    pub reads: Arc<dx::ShadowReads>,
    pub budget: Option<Arc<dx::ShadowBudget>>,
    pub send_us: AtomicU64,
    pub nominal: AtomicUsize,
    pub admission: Admission,
}

#[derive(Default)]
pub(super) struct Admission {
    pub jobs_peak: AtomicUsize,
    pub bytes_stops: AtomicUsize,
    pub slots_stops: AtomicUsize,
    pub required_peak: AtomicUsize,
}

/// Per-capture timestamps only. A client mesh may supersede a submitted mesh
/// with the same key, so the backlog and admitted work have separate clocks.
#[derive(Default)]
pub(super) struct Latency {
    waiting: HashMap<SectionKey, Instant>,
    submitted: HashMap<SectionKey, Instant>,
    applied: Vec<(SectionKey, Instant)>,
    sync_keys: FxHashSet<SectionKey>,
}

impl Latency {
    pub fn sample_waiting(&self, sample: &mut Sample) {
        sample.waiting_n = self.waiting.len() as u64;
        sample.waiting_oldest_us = self
            .waiting
            .values()
            .min()
            .map_or(0, |first| us(first.elapsed()));
    }

    pub fn submit(&mut self, key: SectionKey, now: Instant, sample: &mut Sample) {
        if let Some(start) = self.waiting.remove(&key) {
            let delay = us(now.duration_since(start));
            sample.dispatch_n += 1;
            sample.dispatch_wait_us += delay;
            sample.dispatch_max_us = sample.dispatch_max_us.max(delay);
            self.submitted.insert(key, start);
        } else {
            self.submitted.remove(&key);
        }
    }

    pub fn cancel_submission(&mut self, key: SectionKey) {
        self.waiting.remove(&key);
        self.submitted.remove(&key);
    }

    pub fn sync_update(&mut self, key: SectionKey, sample: &mut Sample) {
        if !self.sync_keys.insert(key) {
            sample.sync_repeat_n += 1;
        }
    }

    pub fn installed(&mut self, key: SectionKey, sample: &mut Sample, staged: bool) {
        if let Some(start) = self.submitted.remove(&key) {
            let elapsed = us(start.elapsed());
            sample.pipeline_n += 1;
            sample.pipeline_us += elapsed;
            sample.pipeline_max_us = sample.pipeline_max_us.max(elapsed);
            if staged {
                sample.staged_pipeline_max_us = sample.staged_pipeline_max_us.max(elapsed);
                sample.staged_over100_n += u64::from(elapsed > 100_000);
                sample.staged_over250_n += u64::from(elapsed > 250_000);
                sample.staged_over500_n += u64::from(elapsed > 500_000);
            } else {
                sample.sync_pipeline_n += 1;
                sample.sync_pipeline_us += elapsed;
                sample.sync_pipeline_max_us = sample.sync_pipeline_max_us.max(elapsed);
            }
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
            self.sync_keys.retain(|k| !columns.contains(&(k.0, k.2)));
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
    // Full live terrain at its native stride, including compressed shadows
    // and sections loaded before the walk. No rescan on a busy frame.
    pub live_encoded_bytes: u64,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            budget: Arc::new(dx::ShadowBudget::new(LIMIT)),
            retained: BTreeMap::new(),
            latency: Latency::default(),
            run: None,
            frame: None,
            live_encoded_bytes: 0,
        }
    }
}

// Keep the serialized order and the profile's field names in one place.
macro_rules! sample {
    ($($key:ident),+ $(,)?) => {
        #[derive(Default)]
        pub(super) struct Sample { $(pub $key: u64),+ }
        impl Sample {
            fn fields() -> String { [$(stringify!($key)),+].join(",") }
            fn values(self) -> [u64; 143] { [$(self.$key),+] }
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
    pressure_n,
    pressure_output_bytes,
    pressure_installed_n,
    pressure_installed_bytes,
    pressure_selected,
    pressure_skipped,
    deferred_pending_bytes,
    upload_reserved_bytes,
    cooled_first_n,
    cooled_first_bytes,
    cooled_read_n,
    cooled_read_bytes,
    page_new_n,
    page_new_bytes,
    page_new_us,
    compact_new_n,
    compact_new_us,
    tile_n,
    tile_bytes,
    tile_decode_us,
    tile_patch_us,
    pixel_prepare_us,
    dynamic_pixel_us,
    dynamic_vertices,
    dynamic_draws,
    dynamic_submit_cycles,
    sync_existing_n,
    sync_pending_n,
    sync_repeat_n,
    sync_bytes,
    sync_pipeline_n,
    sync_pipeline_us,
    sync_pipeline_max_us,
    staged_pipeline_max_us,
    tile_rect_n,
    tile_pack_us,
    main_rect_peak,
    compact_tile_n,
    compact_rect_n,
    dynamic_tile_n,
    dynamic_rect_n,
    dynamic_bind_us,
    dynamic_up_us,
    dynamic_up_n,
    waiting_n,
    waiting_oldest_us,
    dispatch_n,
    dispatch_wait_us,
    dispatch_max_us,
    weather_quads_n,
    weather_draws_n,
    compact_prepare_n,
    compact_run_n,
    sparse_patch_n,
    sparse_extra_bytes,
    sparse_fallback_n,
    sync_solid_n,
    sync_translucent_n,
    staged_solid_n,
    staged_translucent_n,
    stream_page_n,
    stream_page_us,
    stream_restore_n,
    stream_strip_n,
    stream_strip_us,
    stream_strip_bytes,
    stream_fallback_n,
    stream_failure_code,
    stream_live,
    stream_staging_bytes,
    stream_create_us,
    stream_clear_us,
    stream_stage_us,
    ready_charge_n,
    ready_before_bytes,
    ready_after_bytes,
    ready_credit_n,
    ready_advanced_n,
    ready_charge_peak,
    ready_nominal_peak,
    stage_jobs_peak,
    stage_room_bytes_n,
    stage_room_slots_n,
    stage_room_required_peak,
    waiting_discard_n,
    waiting_discard_max_us,
    live_encoded_bytes,
    staged_over100_n,
    staged_over250_n,
    staged_over500_n,
    staged_queue_max_us,
    static_sections,
    static_vertices,
    static_draws,
    static_cycles,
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
        let Some(sample) = &mut self.chunks.frame else {
            return;
        };
        let waiting = &mut self.chunks.latency.waiting;
        for (key, _) in dropped {
            if let Some(start) = waiting.remove(key) {
                sample.waiting_discard_n += 1;
                sample.waiting_discard_max_us =
                    sample.waiting_discard_max_us.max(us(start.elapsed()));
            }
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
        // A queued retention job may reserve storage even after the recording ends.
        Arc::strong_count(&self.chunks.budget) == 1
            && self.chunks.budget.used() == 0
            && !self.hud.atlas.streamed_layout()
    }

    pub fn set_dx9_chunks(&mut self, arm: Option<ChunkArm>) {
        // Never replace a quota while a worker or a live upload still owns it.
        // Stopping keeps the old quota for the rejoin check.
        if let Some(mode) = arm {
            if !self.dx9_chunks_baseline_ready() {
                return;
            }
            self.chunks.budget = Arc::new(dx::ShadowBudget::new(Policy::new(mode).limit));
        }
        let policy = arm.map(Policy::new);
        crate::renderer::DX9_WALK_ACTIVE.set(arm.is_some());
        self.device.walk_submit = None;
        self.hud.atlas.set_walk_pages(
            policy.map(|p| p.direct_pages),
            policy.is_some_and(|p| p.grouped_tiles),
            policy.is_some_and(|p| p.sparse_tiles),
            policy.is_some_and(|p| p.stream_page),
        );
        self.chunks.latency = Latency::default();
        self.chunks.frame = arm.map(|_| Sample::default());
        self.chunks.run = arm.map(|mode| {
            Arc::new(Run {
                stream: !matches!(mode, ChunkArm::Main | ChunkArm::Retain),
                policy: Policy::new(mode),
                reads: Arc::default(),
                budget: (mode != ChunkArm::Main).then(|| Arc::clone(&self.chunks.budget)),
                send_us: AtomicU64::new(0),
                nominal: Default::default(),
                admission: Admission::default(),
            })
        });
    }

    pub fn dx9_chunk_atlas(&self) -> &'static str {
        self.hud.atlas.compact_state().0
    }

    pub fn dx9_chunk_info(&self) -> String {
        let (compact_state, compact_slots) = self.hud.atlas.compact_state();
        let config = self
            .chunks
            .run
            .as_ref()
            .map_or(Policy::new(ChunkArm::Main), |run| run.policy);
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
            "dx9_build={} main=fa9104b3791bbc68563db4f9dfa0ac49c2d98864 software_vp={} gpu_vendor={:#06x} gpu_device={:#06x} size={}x{} color_bits={} sides={} world_scale={} exclusive={} worker={} mesh_budget={} delivery={delivery} shadow_policy={policy} shadow_limit={} shadow_high={} shadow_batch={} shadow_batch_bytes={RECLAIM_BYTES} shadow_used={} direct_pages={} grouped_tiles={} sparse_tiles={} fused_solid={} stream_page={} ready_charge={} staging_limit={} staging_slots={STAGING_SLOTS} staging_single={STAGING_BASE} compact_state={compact_state} compact_slots={compact_slots} main_pages={} dx_fields={}",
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
            config.limit,
            config.high(),
            config.batch,
            self.chunks.budget.used(),
            config.direct_pages,
            config.grouped_tiles,
            config.sparse_tiles,
            config.fused_solid,
            config.stream_page,
            config.ready_charge,
            config.staging_limit,
            self.hud.atlas.live_main_pages(),
            Sample::fields()
        )
    }

    pub fn take_dx9_chunk_sample(&mut self) -> [u64; 143] {
        let (Some(run), Some(frame)) = (&self.chunks.run, &mut self.chunks.frame) else {
            return [0; 143];
        };
        self.device.walk_submit = None;
        let mut out = std::mem::take(frame);
        out.mesh_cpu_bytes = self.mesh_bytes;
        out.gpu_bytes = self.gpu_mesh_bytes;
        out.decoded_mesh_bytes = self.decoded_mesh_bytes;
        out.live_encoded_bytes = self.chunks.live_encoded_bytes;
        out.stage_jobs_peak = run.admission.jobs_peak.swap(0, Ordering::Relaxed) as u64;
        out.stage_room_bytes_n = run.admission.bytes_stops.swap(0, Ordering::Relaxed) as u64;
        out.stage_room_slots_n = run.admission.slots_stops.swap(0, Ordering::Relaxed) as u64;
        out.stage_room_required_peak =
            run.admission.required_peak.swap(0, Ordering::Relaxed) as u64;
        out.budget_used = self.chunks.budget.used() as u64;
        out.pending = self.pending_sections.len() as u64;
        out.reach = u64::from(self.occlusion.reach().is_some());
        out.resets = self.device.resets;
        out.send_us = run.send_us.swap(0, Ordering::Relaxed);
        if let Some(worker) = &self.compactor {
            out.deferred_pending_bytes = worker.shadow_status().1 as u64;
            out.upload_reserved_bytes = worker.reserved_uploads() as u64;
        }
        [
            out.cooled_first_n,
            out.cooled_first_bytes,
            out.cooled_read_n,
            out.cooled_read_bytes,
        ] = run.reads.take();
        self.chunks.latency.sample_waiting(&mut out);
        self.hud.atlas.take_walk_pages(&mut out);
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
    fn policy_changes_only_one_storage_parameter_per_variant() {
        let base = Policy::new(ChunkArm::Stream);
        let reclaim = Policy::new(ChunkArm::Reclaim);
        let roomy = Policy::new(ChunkArm::Roomy);
        assert_eq!(
            (base.limit, base.high(), base.batch),
            (24 << 20, 20 << 20, 1)
        );
        assert_eq!(
            (reclaim.limit, reclaim.high(), reclaim.batch),
            (base.limit, base.high(), 4)
        );
        assert_eq!(
            (roomy.limit, roomy.high(), roomy.batch),
            (48 << 20, 44 << 20, base.batch)
        );
    }

    #[test]
    fn cold_page_trial_keeps_the_same_storage_as_roomy() {
        let old = Policy::new(ChunkArm::Roomy);
        let new = Policy::new(ChunkArm::DirectPages);
        assert_eq!((old.limit, old.batch), (new.limit, new.batch));
        assert!(!old.direct_pages && new.direct_pages);
        let grouped = Policy::new(ChunkArm::GroupedTiles);
        assert_eq!((grouped.limit, grouped.batch), (new.limit, new.batch));
        assert!(grouped.direct_pages && grouped.grouped_tiles);
        assert!(!new.grouped_tiles && !old.grouped_tiles);
        assert!(!grouped.sparse_tiles && !grouped.fused_solid);
        for arm in [
            ChunkArm::SparseTiles,
            ChunkArm::FusedSolid,
            ChunkArm::StreamPage,
            ChunkArm::ReadyCharge,
            ChunkArm::WideStaging,
        ] {
            let p = Policy::new(arm);
            assert_eq!((p.limit, p.batch), (grouped.limit, grouped.batch));
            assert!(p.direct_pages && p.grouped_tiles && p.sparse_tiles);
            assert_eq!(p.fused_solid, arm != ChunkArm::SparseTiles);
            assert_eq!(
                p.stream_page,
                matches!(
                    arm,
                    ChunkArm::StreamPage | ChunkArm::ReadyCharge | ChunkArm::WideStaging
                )
            );
            assert_eq!(p.ready_charge, arm == ChunkArm::ReadyCharge);
            assert_eq!(
                p.staging_limit,
                if arm == ChunkArm::WideStaging {
                    16 << 20
                } else {
                    8 << 20
                }
            );
        }
    }

    #[test]
    fn separate_queue_timers_and_forget_repeated_edits_on_unload() {
        let mut timing = Latency::default();
        let mut frame = Sample::default();
        let key = (-2, 4, 6);
        for staged in [true, false, false] {
            timing
                .waiting
                .insert(key, Instant::now() - Duration::from_millis(1));
            timing.submit(key, Instant::now(), &mut frame);
            if !staged {
                timing.sync_update(key, &mut frame);
            }
            timing.installed(key, &mut frame, staged);
        }
        assert_eq!(
            (frame.pipeline_n, frame.sync_pipeline_n, frame.sync_repeat_n),
            (3, 2, 1)
        );
        assert_eq!(
            frame.pipeline_us - frame.sync_pipeline_us,
            frame.staged_pipeline_max_us
        );
        assert!(frame.sync_pipeline_max_us >= 1000);
        timing.forget(&[(-2, 6)].into_iter().collect());
        timing.sync_update(key, &mut frame);
        assert_eq!(frame.sync_repeat_n, 1);
    }

    #[test]
    fn a_queued_replacement_cannot_change_the_age_of_an_older_result() {
        let mut timing = Latency::default();
        let mut frame = Sample::default();
        let key = (1, 4, -5);
        let now = Instant::now();
        let earlier = now - Duration::from_millis(30);
        timing.waiting.insert(key, earlier);
        timing.sample_waiting(&mut frame);
        assert_eq!(frame.waiting_n, 1);
        assert!(frame.waiting_oldest_us >= 30_000);
        timing.submit(key, now, &mut frame);
        assert_eq!(
            (
                frame.dispatch_n,
                frame.dispatch_wait_us,
                frame.dispatch_max_us
            ),
            (1, 30_000, 30_000)
        );
        timing.sample_waiting(&mut frame);
        assert_eq!((frame.waiting_n, frame.waiting_oldest_us), (0, 0));
        timing.waiting.insert(key, now);
        timing.installed(key, &mut frame, true);
        assert_eq!(timing.applied, [(key, earlier)]);
        timing.finish(&FxHashSet::default(), &mut frame);
        assert_eq!((frame.pipeline_n, frame.resident_n), (1, 0));
        timing.submit(key, Instant::now(), &mut frame);
        timing.installed(key, &mut frame, true);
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
        timing.submit(key, Instant::now(), &mut frame);
        timing.waiting.insert(key, Instant::now());
        timing.forget(&[(-1, 2)].into_iter().collect());
        assert!(timing.waiting.is_empty() && timing.submitted.is_empty());
        timing.waiting.insert(key, Instant::now());
        timing.submit(key, Instant::now(), &mut frame);
        timing.waiting.insert(key, Instant::now());
        timing.cancel_submission(key);
        assert!(timing.waiting.is_empty());
        timing.installed(key, &mut frame, true);
        assert_eq!(frame.pipeline_n, 0);
    }
}
