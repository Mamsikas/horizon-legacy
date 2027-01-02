//! The policy travels with each job. All arms have the same initial input charge,
//! frustum, geometry and device upload path.
use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(super) const STAGING_BASE: usize = 8 << 20;
pub(super) const STAGING_SLOTS: usize = 64;

const SHADOW_LIMIT: usize = 48 << 20;
pub(super) const SHADOW_HIGH: usize = SHADOW_LIMIT - (4 << 20);
pub(super) const SHADOW_BATCH: usize = 1;
pub(super) const MAX_RECLAIM: usize = 4;
pub(super) const RECLAIM_BYTES: usize = 256 << 10;

// Walk 12 used this grace period. Walk 13 keeps the same byte allowance
// and measures returns beyond the old deadline.
const HOLD_MS: u64 = 8000;

fn hold_limit(mesh_budget: u64) -> u64 {
    (mesh_budget / 8).min(40 << 20)
}

pub(super) fn hold_room(limit: u64, used: u64, budget: u64) -> u64 {
    if used >= budget - budget / 4 {
        0
    } else {
        limit
    }
}

// Stored on the revision itself. A new revision starts fresh. Compaction
// moves an unchanged section between pages without restarting its timer.
#[derive(Default, Clone, Copy)]
pub(super) enum GpuHistory {
    #[default]
    Fresh,
    // Only the eager VB upload was skipped. The CPU revision is current.
    Deferred(Instant),
    Held(Instant),
    Pruned,
    Evicted,
    Reset,
}

impl GpuHistory {
    pub fn returned(&mut self, now: Instant, bytes: u64, s: &mut Sample) {
        if let Self::Held(since) = *self {
            if now.duration_since(since) >= Duration::from_millis(HOLD_MS) {
                s.held_late_return_bytes += bytes;
            }
            s.held_return_bytes += bytes;
            *self = Self::Fresh;
        }
    }
    pub fn demand(self, bytes: u64, s: &mut Sample) {
        match self {
            Self::Pruned => s.demand_pruned_bytes += bytes,
            Self::Evicted => s.demand_evicted_bytes += bytes,
            Self::Reset => s.demand_reset_bytes += bytes,
            _ => s.demand_other_bytes += bytes,
        }
    }
}

// Scratch for a single visibility census. Store only keys and weights, never
// an extra reference to a section, its CPU shadow or the underlying DX9 page.
#[derive(Default)]
pub(super) struct HiddenSet {
    items: Vec<(Instant, SectionKey, u64)>,
    bytes: u64,
}

impl HiddenSet {
    pub fn observe(&mut self, key: SectionKey, mark: &mut GpuHistory, now: Instant, bytes: u64) {
        let since = match *mark {
            GpuHistory::Held(start) => start,
            _ => now,
        };
        *mark = GpuHistory::Held(since);
        self.bytes += bytes;
        self.items.push((since, key, bytes));
    }

    // No ordering work when everything fits. Under pressure, reclaim the
    // oldest hidden intervals first. Ties are independent of dense slot order.
    pub fn trim(&mut self, room: u64, s: &mut Sample, release: &mut Vec<SectionKey>) {
        let prior = release.len();
        if self.bytes > room {
            s.held_overflow_scans += 1;
            self.items.sort_unstable();
            for &(_, key, bytes) in &self.items {
                if self.bytes <= room {
                    break;
                }
                self.bytes -= bytes;
                s.held_denied_bytes += bytes;
                s.prune_bytes += bytes;
                release.push(key);
            }
        }
        s.held_n += (self.items.len() - (release.len() - prior)) as u64;
        s.held_bytes += self.bytes;
        self.bytes = 0;
        self.items.clear();
    }
}

pub(super) struct Run {
    pub optimized: bool,
    pub block_decode: bool,
    pub index_limit: usize,
    pub index_basis: u64,
    pub coalesce: bool,
    pub copy_bounds: bool,
    pub ready_charge: bool,
    pub hold_limit: u64,
    pub reads: Arc<dx::ShadowReads>,
    pub budget: Arc<dx::ShadowBudget>,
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
    // First seen in backlog, wait until admission (us), and submission path.
    submitted: HashMap<SectionKey, (Instant, u64, bool)>,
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
        self.dispatch(key, now, sample, false);
    }

    pub(super) fn dispatch(
        &mut self,
        key: SectionKey,
        now: Instant,
        sample: &mut Sample,
        feed: bool,
    ) {
        if let Some(start) = self.waiting.remove(&key) {
            let delay = us(now.duration_since(start));
            sample.dispatch_n += 1;
            sample.dispatch_wait_us += delay;
            sample.dispatch_max_us = sample.dispatch_max_us.max(delay);
            self.submitted.insert(key, (start, delay, feed));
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
        if let Some(start) = self.delivered(key, sample, staged) {
            self.applied.push((key, start));
        }
    }

    // A confirmed unchanged revision completes the CPU delivery clock
    // without starting the separate clock for a fresh VB upload.
    pub(super) fn delivered(
        &mut self,
        key: SectionKey,
        sample: &mut Sample,
        staged: bool,
    ) -> Option<Instant> {
        self.submitted.remove(&key).map(|(start, wait, feed)| {
            let elapsed = us(start.elapsed());
            sample.pipeline_n += 1;
            sample.pipeline_us += elapsed;
            sample.pipeline_max_us = sample.pipeline_max_us.max(elapsed);
            if staged {
                sample.staged_dispatch_us += wait;
                sample.staged_dispatch_max_us = sample.staged_dispatch_max_us.max(wait);
                sample.staged_dispatch_over100_n += u64::from(wait > 100_000);
                sample.staged_dispatch_over250_n += u64::from(wait > 250_000);
                if feed {
                    sample.feed_installed_n += 1;
                    sample.feed_pipeline_us += elapsed;
                    sample.feed_pipeline_max_us = sample.feed_pipeline_max_us.max(elapsed);
                }
                sample.staged_pipeline_max_us = sample.staged_pipeline_max_us.max(elapsed);
                sample.staged_over100_n += u64::from(elapsed > 100_000);
                sample.staged_over250_n += u64::from(elapsed > 250_000);
                sample.staged_over500_n += u64::from(elapsed > 500_000);
            } else {
                sample.sync_pipeline_n += 1;
                sample.sync_pipeline_us += elapsed;
                sample.sync_pipeline_max_us = sample.sync_pipeline_max_us.max(elapsed);
                sample.sync_over100_n += u64::from(elapsed > 100_000);
                sample.sync_over250_n += u64::from(elapsed > 250_000);
                sample.sync_over500_n += u64::from(elapsed > 500_000);
            }
            start
        })
    }

    pub fn finish(&mut self, resident: &FxHashSet<SectionKey>, sample: &mut Sample) {
        // Only completely resident arrivals count. Hidden, partial and failed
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
    pub check_inputs: bool,
    pub feed: bool,
    pub inputs: mesh::RecentInputs,
    pub hidden: HiddenSet,
    pub route_origin: Option<[f64; 3]>,
    pub upload_view: Option<mesh::UploadView>,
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
            budget: Arc::new(dx::ShadowBudget::new(SHADOW_LIMIT)),
            retained: BTreeMap::new(),
            latency: Latency::default(),
            check_inputs: false,
            feed: false,
            inputs: Default::default(),
            hidden: HiddenSet::default(),
            route_origin: None,
            upload_view: None,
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
            fn values(self) -> [u64; crate::renderer::DX9_CHUNK_FIELDS] { [$(self.$key),+] }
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
    prune_scans,
    prune_us,
    prune_bytes,
    held_n,
    held_bytes,
    held_return_bytes,
    held_denied_bytes,
    demand_pruned_bytes,
    demand_evicted_bytes,
    demand_reset_bytes,
    demand_other_bytes,
    prefetch_pruned_bytes,
    vb_calls,
    vb_peak_us,
    vb_create_us,
    vb_lock_us,
    vb_copy_us,
    vb_unlock_us,
    vb_cycles,
    vb_arrival_us,
    vb_compact_us,
    vb_prefetch_us,
    vb_demand_us,
    held_late_return_bytes,
    held_overflow_scans,
    vb_direct_calls,
    vb_direct_bytes,
    vb_direct_us,
    vb_direct_cycles,
    vb_direct_create_us,
    vb_direct_lock_us,
    vb_direct_copy_us,
    vb_direct_unlock_us,
    vb_direct_lock_peak_us,
    sync_apply_us,
    demand_prepare_us,
    demand_prepare_cycles,
    demand_compressed_bytes,
    worker_compressed_bytes,
    worker_decode_cycles,
    view_n,
    relative_x_mm,
    relative_y_mm,
    relative_z_mm,
    yaw_mdeg,
    pitch_mdeg,
    present_cycles,
    solid_cycles,
    translucent_cycles,
    begin_us,
    texture_us,
    sky_us,
    visibility_us,
    terrain_cache_us,
    terrain_plan_us,
    entity_pass_us,
    effects_us,
    resolve_us,
    gui_us,
    visible_sections,
    arena_count,
    uncached_mesh_bytes,
    solid_plan_hits,
    solid_draws,
    translucent_draws,
    index_upload_bytes,
    ib_build_ns,
    ib_create_ns,
    ib_lock_ns,
    ib_copy_ns,
    ib_unlock_ns,
    ib_release_ns,
    ib_first_draw_ns,
    ib_managed_n,
    ib_stream_n,
    ib_stream_bytes,
    ib_reuse_n,
    ib_overflow_n,
    ib_overflow_bytes,
    ib_alloc_n,
    ib_pool_ns,
    ib_stream_visible_bytes,
    ib_managed_visible_bytes,
    ib_discard_n,
    ib_fallback_n,
    ib_live_bytes,
    ib_overflow_reusable_bytes,
    ib_overflow_largest_bytes,
    ib_overflow_free_pages,
    ib_overflow_fragmented_n,
    ib_overflow_fragmented_bytes,
    vb_sync_calls,
    vb_sync_bytes,
    vb_sync_us,
    vb_sync_lock_us,
    vb_sync_cycles,
    vb_lock_peak_us,
    vb_lock_peak_kind,
    vb_lock_peak_bytes,
    ib_overflow_create_ns,
    ib_overflow_lock_ns,
    ib_overflow_first_draw_ns,
    texture_live_bytes,
    vb_deferred_n,
    vb_deferred_bytes,
    vb_superseded_n,
    vb_superseded_bytes,
    vb_unloaded_bytes,
    vb_return_demand_n,
    vb_return_demand_bytes,
    vb_return_prefetch_n,
    vb_return_prefetch_bytes,
    vb_return_demand_peak_us,
    vb_return_prefetch_peak_us,
    vb_defer_test_ns,
    staged_solid_build_ns,
    sync_solid_build_ns,
    input_n,
    input_bytes,
    input_hot_n,
    input_compare_n,
    input_hit_n,
    input_hit_bytes,
    input_hit_resident_n,
    input_check_ns,
    input_save_ns,
    input_saved_bytes,
    input_live_bytes,
    input_peak_bytes,
    input_evict_n,
    input_bypass_n,
    sync_over100_n,
    sync_over250_n,
    sync_over500_n,
    staged_dispatch_us,
    staged_dispatch_max_us,
    staged_dispatch_over100_n,
    staged_dispatch_over250_n,
    feed_idle_n,
    feed_candidate_n,
    feed_skip_n,
    feed_send_n,
    feed_send_bytes,
    feed_limit_n,
    feed_full_n,
    feed_rejected_n,
    feed_budget_us,
    feed_work_us,
    feed_peak_us,
    feed_installed_n,
    feed_pipeline_us,
    feed_pipeline_max_us,
    hud_patch_us,
    hud_patch_cycles,
    hud_patch_n,
    hud_patch_bytes,
    hud_animation_us,
    hud_animation_n,
    hud_animation_bytes,
    atlas_dirty_n,
    atlas_unchanged_n,
    new_main_up_n,
    new_main_up_us,
    gui_draws,
    clouds_us,
    edit_eligible_n,
    edit_eligible_bytes,
    edit_eligible_us,
    edit_eligible_lock_us,
    edit_eligible_peak_us,
    edit_dynamic_n,
    edit_reused_n,
    edit_reused_bytes,
    edit_fallback_n,
    edit_live_bytes,
    edit_same_size_n,
    edit_reused_lock_us,
);

impl Sample {
    pub(super) fn view(
        &mut self,
        origin: &mut Option<[f64; 3]>,
        camera: [f64; 3],
        yaw: f32,
        pitch: f32,
    ) {
        // The walk row is unsigned. Zigzag keeps small offsets compact and
        // avoids recording the absolute location of the server base.
        fn signed_milli(value: f64) -> u64 {
            let n = (value * 1000.).round() as i64;
            ((n << 1) ^ (n >> 63)) as u64
        }
        let [x, y, z] = *origin.get_or_insert(camera);
        self.view_n += 1;
        self.relative_x_mm = signed_milli(camera[0] - x);
        self.relative_y_mm = signed_milli(camera[1] - y);
        self.relative_z_mm = signed_milli(camera[2] - z);
        self.yaw_mdeg = signed_milli(f64::from(yaw).rem_euclid(360.));
        self.pitch_mdeg = signed_milli(f64::from(pitch));
    }

    // Reuse the disjoint F3 stage stamps. The client already records
    // translucent_us from the corresponding DX9 lap.
    pub(super) fn stages(&mut self, timings: &[(&str, f32)]) {
        for &(name, ms) in timings {
            let counter = match name {
                "begin/reset" => &mut self.begin_us,
                "lightmap" | "sprite animation" | "GUI patches" => &mut self.texture_us,
                "sky" => &mut self.sky_us,
                "clouds" => &mut self.clouds_us,
                "visibility" => &mut self.visibility_us,
                "terrain cache" => &mut self.terrain_cache_us,
                "terrain indices/cold draws" => &mut self.terrain_plan_us,
                "terrain solid" => &mut self.solid_us,
                "entities" | "block entities" | "shared entity submit" => &mut self.entity_pass_us,
                "effects/hand" => &mut self.effects_us,
                "world resolve" => &mut self.resolve_us,
                "GUI draw" => &mut self.gui_us,
                _ => continue,
            };
            *counter += (ms * 1000.) as u64;
        }
    }
}

pub(super) fn us(d: Duration) -> u64 {
    d.as_micros() as u64
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum UploadKind {
    // Single synchronous HWVP pages are still part of arrival totals.
    Direct = 1,
    // SWVP and multi-page synchronous uploads use the ordinary batch path.
    SyncBatch,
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

    pub(super) fn init_dx9_chunks(&mut self) {
        let optimized = crate::renderer::CHUNK_OPTIMIZED;
        let caps = &self.device.caps;
        let sw = optimized && caps.software_vertices;
        let hw = optimized && !caps.software_vertices;
        self.hud
            .atlas
            .set_walk_pages(Some(optimized), optimized, optimized, optimized, optimized);
        self.chunks.frame = Some(Sample::default());
        self.chunks.check_inputs = sw;
        self.chunks.feed = sw;
        // Sample headroom once. Workers, retained revisions and the live
        // renderer share this same quota across all recordings.
        let index_basis = if hw {
            caps.adapter_memory
                .index_growth_basis(dx::memory_headroom())
        } else {
            0
        };
        self.chunks.run = Some(Arc::new(Run {
            optimized,
            ready_charge: sw,
            hold_limit: if optimized {
                hold_limit(self.mesh_budget)
            } else {
                0
            },
            block_decode: optimized && dx::EncodedVertices::BLOCK_DECODE,
            coalesce: hw,
            copy_bounds: sw,
            index_basis,
            index_limit: if hw {
                dx::walk_index_limit(false, self.mesh_budget, index_basis)
            } else {
                0
            },
            reads: Arc::default(),
            budget: Arc::clone(&self.chunks.budget),
            send_us: AtomicU64::new(0),
            nominal: Default::default(),
            admission: Admission::default(),
        }));
    }

    pub fn set_dx9_chunks(&mut self, arm: Option<ChunkArm>) {
        // Only reset measurement windows, never invalidate live renderer state.
        crate::renderer::DX9_WALK_ACTIVE.set(arm.is_some());
        self.chunks.latency = Latency::default();
        self.chunks.route_origin = None;
        let _ = self.take_dx9_chunk_sample();
    }

    pub fn dx9_chunk_atlas(&self) -> &'static str {
        self.hud.atlas.compact_state().0
    }

    pub fn dx9_chunk_info(&self) -> String {
        let (compact_state, compact_slots) = self.hud.atlas.compact_state();
        let active = crate::renderer::CHUNK_OPTIMIZED;
        let edit_vb = crate::renderer::EDIT_VB && !self.device.caps.software_vertices;
        let ready_charge = self.chunks.run.as_ref().is_some_and(|run| run.ready_charge);
        let hold_limit = self.chunks.run.as_ref().map_or(0, |run| run.hold_limit);
        let block_decode = self.chunks.run.as_ref().is_some_and(|run| run.block_decode);
        let index_limit = self.chunks.run.as_ref().map_or(0, |r| r.index_limit);
        let stream_indices = index_limit != 0;
        let index_basis = self.chunks.run.as_ref().map_or(0, |r| r.index_basis);
        let coalesce = self.chunks.run.as_ref().is_some_and(|r| r.coalesce);
        let copy_bounds = self.chunks.run.as_ref().is_some_and(|r| r.copy_bounds);
        let check_inputs = self.chunks.check_inputs;
        let feed = self.chunks.feed;
        let patch_rows = self.hud.atlas.walk_rows();
        let feed_divisor = mesh::FEED_DIVISOR;
        let input_limit = mesh::INPUT_LIMIT;
        let input_slots = mesh::INPUT_SLOTS;
        let quiet_ms = mesh::QUIET.as_millis();
        let guard_blocks = mesh::GUARD_BLOCKS;
        let driver_memory_at_init = self.device.caps.available_texture_bytes;
        let adapter_memory = self.device.caps.adapter_memory;
        let hold_policy = if active { "pressure" } else { "off" };
        let (delivery, policy) = if active {
            ("stream", "retain")
        } else {
            ("batch", "off")
        };
        format!(
            "dx9_build={} main=20ff77e4c8cf51d8002320c547ef06974aa15946 optimized={active} edit_vb={edit_vb} software_vp={} gpu_vendor={:#06x} gpu_device={:#06x} size={}x{} color_bits={} sides={} world_scale={} exclusive={} worker={} mesh_budget={} hold_limit={hold_limit} hold_policy={hold_policy} block_decode={block_decode} stream_indices={stream_indices} index_limit={index_limit} index_basis={index_basis} coalesce={coalesce} copy_bounds={copy_bounds} check_inputs={check_inputs} feed={feed} patch_rows={patch_rows} feed_divisor={feed_divisor} input_limit={input_limit} input_slots={input_slots} quiet_ms={quiet_ms} guard_blocks={guard_blocks} driver_memory_at_init={driver_memory_at_init} {adapter_memory} reference_hold_ms={HOLD_MS} delivery={delivery} shadow_policy={policy} shadow_limit={SHADOW_LIMIT} shadow_high={SHADOW_HIGH} shadow_batch={SHADOW_BATCH} shadow_batch_bytes={RECLAIM_BYTES} shadow_used={} direct_pages={active} grouped_tiles={active} sparse_tiles={active} fused_solid={active} stream_page={active} ready_charge={ready_charge} staging_limit={STAGING_BASE} staging_slots={STAGING_SLOTS} staging_single={STAGING_BASE} compact_state={compact_state} compact_slots={compact_slots} main_pages={} dx_fields={}",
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
            self.hud.atlas.live_main_pages(),
            Sample::fields()
        )
    }

    pub fn take_dx9_chunk_sample(&mut self) -> [u64; crate::renderer::DX9_CHUNK_FIELDS] {
        let (Some(run), Some(frame)) = (&self.chunks.run, &mut self.chunks.frame) else {
            return [0; crate::renderer::DX9_CHUNK_FIELDS];
        };
        self.device.walk_submit = None;
        let mut out = std::mem::take(frame);
        out.mesh_cpu_bytes = self.mesh_bytes;
        out.gpu_bytes = self.gpu_mesh_bytes;
        out.edit_live_bytes = self.device.edit_mesh_bytes();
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
        out.input_live_bytes = self.chunks.inputs.bytes() as u64;
        out.input_peak_bytes = out.input_peak_bytes.max(out.input_live_bytes);
        self.hud.atlas.take_walk_pages(&mut out);
        out.values()
    }

    pub(super) fn upload_terrain_page(
        &mut self,
        vertices: &dx::EncodedVertices,
        source: UploadKind,
    ) -> Result<dx::Mesh> {
        self.upload_replacement(vertices, source, None)
    }

    pub(super) fn upload_replacement(
        &mut self,
        vertices: &dx::EncodedVertices,
        source: UploadKind,
        previous: Option<mesh::RetiredEdit>,
    ) -> Result<dx::Mesh> {
        let Some(frame) = &mut self.chunks.frame else {
            return self.device.mesh_encoded(vertices);
        };
        let direct = source == UploadKind::Direct;
        let sync = direct || source == UploadKind::SyncBatch;
        let mut times = dx::MeshUploadTimes::default();
        let cycles = dx::thread_cycles();
        let start = Instant::now();
        let eligible = direct && previous.is_some() && !self.device.caps.software_vertices;
        let bytes = vertices.bytes().len() as u64;
        let same_size = previous.as_ref().is_some_and(|old| old.bytes == bytes);
        let result = if eligible && crate::renderer::EDIT_VB {
            self.device.edit_mesh_encoded_timed(
                vertices,
                previous.and_then(|old| old.page),
                &mut times,
            )
        } else {
            self.device.mesh_encoded_timed(vertices, &mut times)
        };
        let elapsed = us(start.elapsed());
        if eligible {
            frame.edit_eligible_n += 1;
            frame.edit_eligible_bytes += bytes;
            frame.edit_same_size_n += u64::from(same_size);
            frame.edit_eligible_us += elapsed;
            frame.edit_eligible_lock_us += times.lock_us;
            frame.edit_eligible_peak_us = frame.edit_eligible_peak_us.max(times.lock_us);
            frame.edit_fallback_n += u64::from(times.edit_fallback);
            frame.edit_dynamic_n += u64::from(times.edit_dynamic);
            if times.edit_reused {
                frame.edit_reused_n += 1;
                frame.edit_reused_bytes += bytes;
                frame.edit_reused_lock_us += times.lock_us;
            }
        }
        if let (Some(before), Some(after)) = (cycles, dx::thread_cycles()) {
            let spent = after.saturating_sub(before);
            frame.vb_cycles += spent;
            if sync {
                frame.vb_sync_cycles += spent;
            }
            if direct {
                frame.vb_direct_cycles += spent;
            }
        }
        if direct {
            frame.vb_direct_calls += 1;
            frame.vb_direct_us += elapsed;
            frame.vb_direct_create_us += times.create_us;
            frame.vb_direct_lock_us += times.lock_us;
            frame.vb_direct_copy_us += times.copy_us;
            frame.vb_direct_unlock_us += times.unlock_us;
            frame.vb_direct_lock_peak_us = frame.vb_direct_lock_peak_us.max(times.lock_us);
            if result.is_ok() {
                frame.vb_direct_bytes += vertices.bytes().len() as u64;
            }
        }
        if sync {
            frame.vb_sync_calls += 1;
            frame.vb_sync_us += elapsed;
            frame.vb_sync_lock_us += times.lock_us;
            if result.is_ok() {
                frame.vb_sync_bytes += vertices.bytes().len() as u64;
            }
        }
        frame.vb_us += elapsed;
        frame.vb_calls += 1;
        frame.vb_peak_us = frame.vb_peak_us.max(elapsed);
        frame.vb_create_us += times.create_us;
        frame.vb_lock_us += times.lock_us;
        if times.lock_us > frame.vb_lock_peak_us {
            frame.vb_lock_peak_us = times.lock_us;
            frame.vb_lock_peak_kind = source as u64;
            frame.vb_lock_peak_bytes = vertices.bytes().len() as u64;
        }
        frame.vb_copy_us += times.copy_us;
        frame.vb_unlock_us += times.unlock_us;
        match source {
            UploadKind::Direct | UploadKind::SyncBatch | UploadKind::Arrival => {
                frame.vb_arrival_us += elapsed
            }
            UploadKind::Compact => frame.vb_compact_us += elapsed,
            UploadKind::Prefetch => frame.vb_prefetch_us += elapsed,
            UploadKind::Demand => frame.vb_demand_us += elapsed,
        }
        if result.is_ok() {
            let bytes = vertices.bytes().len() as u64;
            match source {
                UploadKind::Direct | UploadKind::SyncBatch | UploadKind::Arrival => {
                    frame.arrival_bytes += bytes
                }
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
    fn walk_view_is_relative_signed_and_resets_with_the_route() {
        let mut origin = None;
        let mut a = Sample::default();
        a.view(&mut origin, [4500., 64., -800.], -90., -10.);
        assert_eq!([a.relative_x_mm, a.relative_y_mm, a.relative_z_mm], [0; 3]);
        assert_eq!((a.view_n, a.yaw_mdeg, a.pitch_mdeg), (1, 540000, 19999));
        let mut b = Sample::default();
        b.view(&mut origin, [4485., 64.25, -800.], 270., 0.);
        assert_eq!(
            [b.relative_x_mm, b.relative_y_mm, b.relative_z_mm],
            [29999, 500, 0]
        );
        assert_eq!(a.yaw_mdeg, b.yaw_mdeg);
        origin = None;
        b.view(&mut origin, [4485., 64.25, -800.], 0., 0.);
        assert_eq!(b.relative_x_mm, 0);
    }

    #[test]
    fn walk_stages_group_split_passes_without_counting_nested_work_again() {
        let mut s = Sample::default();
        s.stages(&[
            ("terrain solid", 1.),
            ("entities", 1.5),
            ("block entities", 0.5),
            ("shared entity submit", 0.25),
            ("terrain indices/cold draws", 0.5),
            ("d3d9_shelf_buffers", 1.),
            ("Present", 5.),
        ]);
        assert_eq!(
            (
                s.solid_us,
                s.entity_pass_us,
                s.terrain_plan_us,
                s.present_us
            ),
            (1000, 2250, 500, 0)
        );
    }

    #[test]
    fn pressure_hold_preserves_age_and_releases_oldest_only_on_overflow() {
        let t = Instant::now();
        let late = t + Duration::from_secs(20);
        let mut set = HiddenSet::default();
        let mut old = GpuHistory::default();
        let mut recent = GpuHistory::default();
        let mut release = vec![(0, 0, 0)]; // another section already exceeded the entire quota
        let mut s = Sample::default();
        set.observe((3, 0, 0), &mut old, t, 60);
        set.trim(60, &mut s, &mut release);
        assert_eq!((s.held_n, s.held_bytes, s.held_overflow_scans), (1, 60, 0));

        let mut s = Sample::default();
        set.observe((1, 0, 0), &mut recent, late, 40);
        set.observe((3, 0, 0), &mut old, late, 60);
        set.trim(99, &mut s, &mut release);
        assert_eq!(release, [(0, 0, 0), (3, 0, 0)]);
        assert_eq!((s.held_n, s.held_bytes, s.held_overflow_scans), (1, 40, 1));
        assert_eq!((s.prune_bytes, s.held_denied_bytes), (60, 60));
        assert!(set.items.is_empty());
        assert_eq!(set.bytes, 0);
    }

    #[test]
    fn pressure_hold_can_return_after_the_old_deadline() {
        let mut set = HiddenSet::default();
        let mut s = Sample::default();
        let mut history = GpuHistory::default();
        let t = Instant::now();
        let mut release = Vec::new();
        for seconds in [0, 8, 30] {
            set.observe(
                (0, 0, 1),
                &mut history,
                t + Duration::from_secs(seconds),
                80,
            );
            set.trim(100, &mut s, &mut release);
            assert!(release.is_empty());
        }
        history.returned(t + Duration::from_secs(31), 80, &mut s);
        history.returned(t + Duration::from_secs(32), 80, &mut s);
        assert_eq!((s.held_late_return_bytes, s.held_return_bytes), (80, 80));
        assert!(matches!(history, GpuHistory::Fresh));
    }

    #[test]
    fn return_and_replacement_start_new_visibility_intervals() {
        let t = Instant::now();
        let mut mark = GpuHistory::default();
        let mut s = Sample::default();
        let mut set = HiddenSet::default();
        set.observe((0, 0, 0), &mut mark, t, 100);
        set.trim(300, &mut s, &mut Vec::new());
        mark.returned(t, 100, &mut s);
        mark.returned(t, 100, &mut s);
        assert_eq!(s.held_return_bytes, 100);
        let later = t + Duration::from_secs(10);
        set.observe((0, 0, 0), &mut mark, later, 100);
        assert!(matches!(mark, GpuHistory::Held(since) if since == later));
        GpuHistory::default().demand(50, &mut s);
        GpuHistory::Evicted.demand(20, &mut s);
        GpuHistory::Reset.demand(10, &mut s);
        assert_eq!(s.demand_pruned_bytes, 0);
        assert_eq!(
            (
                s.demand_other_bytes,
                s.demand_evicted_bytes,
                s.demand_reset_bytes
            ),
            (50, 20, 10)
        );
    }

    #[test]
    fn hidden_payload_yields_to_mesh_pressure_and_the_control() {
        let small = 64 << 20;
        let limit = hold_limit(small);
        assert_eq!(limit, 8 << 20);
        assert_eq!(hold_limit(1 << 30), 40 << 20);
        assert_eq!(hold_room(0, 0, small), 0);
        assert_eq!(hold_room(limit, 0, 0), 0);
        assert_eq!(hold_room(limit, 47 << 20, small), limit);
        assert_eq!(hold_room(limit, 48 << 20, small), 0);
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
