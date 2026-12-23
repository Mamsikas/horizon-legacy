//! Opt-in terrain counters. Only HWVP requests non-blocking GPU samples.
use super::*;

#[derive(Default)]
pub(super) struct Window {
    frames: u64,
    hidden: u64,
    weather: u64,
    cpu_frames: u64,
    cpu: Duration,
    encode_cycle_frames: u64,
    encode_cycles: u64,
    encode: Duration,
    present: Duration,
    upload: Duration,
    pub(super) staged: u64,
    pub(super) queue: Duration,
    pub(super) conversion: Duration,
    pub(super) synchronous: u64,
    pub(super) sync_conversion: Duration,
    sections: u64,
    draws: u64,
    binds: u64,
    mesh: u64,
    indices: u64,
    pub(super) solid_indices: u64,
    pub(super) ib_builds: u64,
    pub(super) ib_hits: u64,
    pub(super) plain: u64,
    solid: u64,
    hits: u64,
    cold: u64,
    direct: u64,
    faces: u64,
    edge_tests: u64,
    edge_cut: u64,
    detail_tests: u64,
    detail_cut: u64,
    gap_tests: u64,
    gap_cut: u64,
    alpha: [u64; 4],
    pub(super) ts_plans: u64,
    pub(super) ts_plan_ns: u128,
    pub(super) ts_sync_plans: u64,
    pub(super) ts_sync_ns: u128,
    pub(super) ts_quads: u64,
    pub(super) ts_checked: u64,
    pub(super) ts_reused: u64,
    pub(super) ts_reused_ns: u128,
    pub(super) ts_reused_quads: u64,
    pub(super) pack_ns: u128,
    pub(super) pack_calls: u64,
    pub(super) pack_fast: u64,
    pub(super) pack_bytes: u64,
    // Subset of the pack totals above. Worker conversions can overlap
    // render frames and must be separated when evaluating a streaming walk.
    pub(super) pack_sync_ns: u128,
    pub(super) pack_sync_calls: u64,
    pub(super) pack_sync_vertices: u64,
    pub(super) pack_sync_bytes: u64,
    pub(super) pack20: u64,
    pub(super) pack28: u64,
    pub(super) pack32: u64,
    pub(super) shadow_copied: u64,
    pub(super) page_copied: u64,
    pub(super) page_eligible: u64,
    pub(super) shadow_saved: u64,
    pub(super) page_saved: u64,
}

impl Renderer {
    pub(super) fn record_terrain_frame(
        &mut self,
        shown: bool,
        cpu: Option<Duration>,
        encode_cycles: Option<u64>,
        weather: usize,
    ) {
        let Some(w) = &mut self.terrain_probe else {
            return;
        };
        w.frames += 1;
        w.weather += weather as u64;
        w.hidden += u64::from(!shown);
        if let Some(cpu) = cpu {
            w.cpu_frames += 1;
            w.cpu += cpu;
        }
        if let Some(cycles) = encode_cycles {
            w.encode_cycle_frames += 1;
            w.encode_cycles += cycles;
        }
        w.encode += self.last_encode;
        w.present += self.last_wait;
        w.upload += self.upload_cpu;
        w.sections += self.drawn_sections as u64;
        w.draws += self.device.draws;
        w.binds += self.device.binds;
        w.mesh += self.device.mesh_uploads;
        w.indices += self.device.index_uploads;
        w.solid += self.solid_draws;
        w.hits += u64::from(self.solid_reused);
        w.cold += u64::from(self.uncached_mesh_bytes > 0);
        let c = &self.solid_cache;
        w.direct += u64::from(c.direct);
        w.faces += c.face_trimmed;
        w.edge_tests += c.edge_tests;
        w.edge_cut += c.edge_trimmed;
        w.detail_tests += c.detail_tests;
        w.detail_cut += c.detail_trimmed;
        w.gap_tests += c.gap_tests;
        w.gap_cut += c.interior_trimmed;
        for (total, sample) in w.alpha.iter_mut().zip(self.translucent_stats) {
            *total += sample;
        }
    }

    pub fn set_walk_trace(&mut self, enabled: bool) {
        self.device.set_walk_trace(enabled);
    }

    /// Monotone totals since the start of the current terrain block. Read only
    /// during a manual walk, after the frame and before the window reset.
    /// The four VB times overlap uploads and encoding.
    pub fn walk_totals(&self) -> Option<[u64; 18]> {
        let w = self.terrain_probe.as_ref()?;
        let [create, lock, copy, unlock] = self.device.walk_vb_totals()?;
        Some([
            w.frames,
            w.hidden,
            w.upload.as_micros() as u64,
            w.mesh,
            w.staged,
            w.synchronous,
            w.sync_conversion.as_micros() as u64,
            w.encode.as_micros() as u64,
            w.present.as_micros() as u64,
            w.draws,
            w.alpha[0],
            w.alpha[3],
            w.encode_cycle_frames,
            w.encode_cycles,
            create,
            lock,
            copy,
            unlock,
        ])
    }

    // Read and reset in one operation. Only allocate the marker once per block.
    pub fn take_pacing(&mut self, enable: bool) -> Option<String> {
        self.device.take_pacing(enable)
    }

    pub fn take_terrain_window(&mut self, enable: bool) -> Option<String> {
        let vb = self.device.take_walk_vb();
        let gpu = self
            .hardware_vp()
            .then(|| self.device.take_terrain_gpu(enable));
        let w = std::mem::replace(&mut self.terrain_probe, enable.then(Window::default))?;
        let walk = vb.map_or_else(String::new, |[create, lock, copy, unlock]| {
            format!(
                " vb_create_us={create} vb_lock_us={lock} vb_copy_us={copy} vb_unlock_us={unlock}"
            )
        });
        let hw = gpu.map_or_else(String::new, |gpu| {
            format!(
                " ib_builds={} ib_hits={} plain={} {gpu}",
                w.ib_builds, w.ib_hits, w.plain
            )
        });
        let alpha = format!(
            "ts_plans={} ts_plan_ns={} ts_sync_plans={} ts_sync_ns={} ts_quads={} ts_checked={} ts_reused={} ts_reused_ns={} ts_reused_quads={} pack_ns={} pack_calls={} pack_fast={} pack_bytes={} pack_sync_ns={} pack_sync_calls={} pack_sync_vertices={} pack_sync_bytes={} pack20={} pack28={} pack32={} shadow_copied={} page_copied={} page_eligible={} shadow_saved={} page_saved={}",
            w.ts_plans,
            w.ts_plan_ns,
            w.ts_sync_plans,
            w.ts_sync_ns,
            w.ts_quads,
            w.ts_checked,
            w.ts_reused,
            w.ts_reused_ns,
            w.ts_reused_quads,
            w.pack_ns,
            w.pack_calls,
            w.pack_fast,
            w.pack_bytes,
            w.pack_sync_ns,
            w.pack_sync_calls,
            w.pack_sync_vertices,
            w.pack_sync_bytes,
            w.pack20,
            w.pack28,
            w.pack32,
            w.shadow_copied,
            w.page_copied,
            w.page_eligible,
            w.shadow_saved,
            w.page_saved,
        );
        Some(format!(
            "frames={} hidden={} cpu_frames={} cpu_ns={} encode_cycle_frames={} encode_cycles={} encode_ns={} present_ns={} upload_ns={} staged={} queue_ns={} convert_ns={} sync={} sync_ns={} sections={} draws={} binds={} mesh_bytes={} index_bytes={} solid_ib={} solid_draws={} hits={} cold={} direct={} faces={} edge_tests={} edge_cut={} detail_tests={} detail_cut={} gap_tests={} gap_cut={} ts_draws={} ts_binds={} ts_ranges={} ts_vertices={} resets={}{hw}{walk} weather_vertices={} {alpha}",
            w.frames,
            w.hidden,
            w.cpu_frames,
            w.cpu.as_nanos(),
            w.encode_cycle_frames,
            w.encode_cycles,
            w.encode.as_nanos(),
            w.present.as_nanos(),
            w.upload.as_nanos(),
            w.staged,
            w.queue.as_nanos(),
            w.conversion.as_nanos(),
            w.synchronous,
            w.sync_conversion.as_nanos(),
            w.sections,
            w.draws,
            w.binds,
            w.mesh,
            w.indices,
            w.solid_indices,
            w.solid,
            w.hits,
            w.cold,
            w.direct,
            w.faces,
            w.edge_tests,
            w.edge_cut,
            w.detail_tests,
            w.detail_cut,
            w.gap_tests,
            w.gap_cut,
            w.alpha[0],
            w.alpha[1],
            w.alpha[2],
            w.alpha[3],
            self.device.resets,
            w.weather,
        ))
    }

    /// Called outside measurement, after pending uploads have drained.
    pub fn terrain_inventory(&self) -> String {
        use std::sync::atomic::Ordering;
        let expected = [
            self.convert_scratch.ts_mode.load(Ordering::Relaxed),
            dx::SolidMode::load(&self.convert_scratch.solid_mode).mesh_layout() as u8,
        ];
        let mut stale = 0usize;
        let mut pages = 0usize;
        let mut spatial = 0usize;
        let mut bounds = 0usize;
        let mut solid = 0usize;
        let mut replay = 0usize;
        for section in self.sections.values() {
            stale += usize::from(section.modes != expected);
            solid += usize::from(!section.solid.is_empty());
            bounds += usize::from(section.solid_bounds.is_some());
            match &section.translucent {
                mesh::Alpha::Pages(_) => pages += 1,
                mesh::Alpha::Spatial(plan) => {
                    spatial += 1;
                    replay += plan.replay_bytes();
                }
                mesh::Alpha::Empty => {}
            }
        }
        let (clip, timed, order, index) = self.ts_plan_inventory();
        format!(
            "stale={stale} ts_mode={} ts_replay_bytes={replay} solid={solid} bounds={bounds} pages={pages} spatial={spatial} clip_bytes={clip} timed={timed} order_ns={} clip_ns={} face_bytes={} edge_bytes={} detail_bytes={} mesh_bytes={} gpu_bytes={} plan_bytes={} resets={}",
            expected[0],
            order.as_nanos(),
            index.as_nanos(),
            self.solid_face_bytes(),
            self.solid_edge_bytes(),
            self.solid_detail_bytes(),
            self.mesh_bytes,
            self.gpu_mesh_bytes,
            self.solid_cache.bytes(),
            self.device.resets,
        )
    }
}
