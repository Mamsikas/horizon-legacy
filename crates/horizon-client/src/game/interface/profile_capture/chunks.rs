//! Manual server walk or automatic scene, one DX9 policy per binary. Each interval
//! includes this frame's streaming and draw work, even on an upload spike.
use super::*;
use horizon_client::renderer::{ChunkArm, memory_headroom, thread_cycles};
use horizon_client::streaming::job_stats;
use std::fmt::Write;

// Registration, dispatch and the recorded name all use this list.
pub(super) const COMMANDS: [(&str, ChunkArm); 2] =
    [("walk", ChunkArm::Walk), ("scene", ChunkArm::Scene)];

const VARIANT: &str = if horizon_client::renderer::EDIT_VB {
    "edit"
} else if horizon_client::renderer::CHUNK_OPTIMIZED {
    "chunks"
} else {
    "main"
};
const SCENE_S: f64 = 120.;
const QUICK_DEGREES: [f32; 5] = [90., 0., -90., 180., 0.];

// Use elapsed time for the phase and yaw across different frame rates.
// Always offset this frame's real view so interrupted captures need no restore.
fn scene_pose(elapsed: f64) -> (u64, f32) {
    if elapsed < 5. {
        return (1, 0.);
    }
    if elapsed >= SCENE_S - 10. {
        return (11, 0.);
    }
    let active = elapsed - 5.;
    let phase = 2 + 3 * (active / 35.) as u64;
    let t = active % 35.;
    if t < 15. {
        (phase, 0.)
    } else if t < 30. {
        (phase + 1, ((t - 15.) * 24.) as f32)
    } else {
        (phase + 2, QUICK_DEGREES[(t - 30.) as usize])
    }
}

const BLOCK_S: f64 = 5.0;
const FIELDS: &str = "gap_us,distance_mm,entities,cycles,frame_cpu_us,chunks,pending_uploads,remote,arriving,cap,flags,update_us,stream_plan_us,stream_us,upload_queue_us,poll_us,tick_us,prepare_us,entities_us,block_entities_us,armor_stands_us,dynamic_submit_us,translucent_us,animate_us,dynamic_convert_us,static_build_us,static_fallback_us,static_submit_us,sync_atlas_us,sync_pack_us,unihex_us,hex_lookup_n,hex_lookup_us,item_prepare_us,item_vb_n,item_vb_us,admit_before_n,admit_n,admit_auto_us,admit_drain_n,admit_room_n,admit_time_n,admit_count_n,admit_bytes_n,scene_phase";
const COST_COUNT: usize = 25;
const ADMISSION_COUNT: usize = 8;
const DX_COUNT: usize = horizon_client::renderer::DX9_CHUNK_FIELDS;
// Stay below the 64 KiB mark limit including header and 21 bytes per value.
const PART: usize = (64 * 1024 - 128) / (21 * (12 + COST_COUNT + ADMISSION_COUNT + DX_COUNT));

// Only the frame thread contributes here. Background conversions have
// separate renderer counters and can overlap the spans below.
fn span_costs<'a>(spans: impl IntoIterator<Item = (&'a str, f32)>) -> [u64; COST_COUNT] {
    let mut costs = [0u64; COST_COUNT];
    for (name, ms) in spans {
        let at = match name {
            "update_world" => 0,
            "streaming_plan" => 1,
            "streaming" => 2,
            "upload_queue" => 3,
            "poll_remote" => 4,
            "tick" => 5,
            "prepare" => 6,
            "entities" => 7,
            "eg_block_entities" => 8,
            "eg_armor_stands" => 9,
            "d3d9_dynamic_entity_submit" => 10,
            "terrain translucent" => 11,
            "tp_animate" => 12,
            "d3d9_dynamic_entity_convert" => 13,
            "d3d9_static_entity_build" => 14,
            "d3d9_static_entity_fallback" => 15,
            "d3d9_static_entity_submit" => 16,
            "d3d9_mesh_atlas" => 17,
            "d3d9_mesh_pack" => 18,
            "dx9_walk_unihex" => 19,
            "dx9_walk_hex_lookup" => {
                costs[20] += 1;
                21
            }
            "d3d9_shelf_buffers" => 22,
            "dx9_walk_item_vb" => {
                costs[23] += 1;
                24
            }
            _ => continue,
        };
        costs[at] += (ms * 1000.).round() as u64;
    }
    costs
}

#[derive(Default)]
struct Block {
    n: usize,
    parts: usize,
    wall_us: u64,
    worst_us: u64,
    peak_pending: usize,
    max_rain: f32,
    max_thunder: f32,
    crossings: u32,
    stream_frames: u32,
}

// Sum every nonempty pass until the next frame row. Requeued meshes can
// appear in multiple before counts. The admitted count includes empty meshes.
#[derive(Default)]
struct Admission {
    before: u64,
    admitted: u64,
    auto_us: u64,
    stops: [u64; 5],
}

impl Admission {
    fn observe(
        &mut self,
        before: usize,
        admitted: usize,
        auto: Option<std::time::Duration>,
        stop: usize,
    ) {
        self.before += before as u64;
        self.admitted += admitted as u64;
        self.auto_us += auto.map_or(0, |d| d.as_micros() as u64);
        self.stops[stop] += 1;
    }

    fn values(self) -> [u64; ADMISSION_COUNT] {
        let [drain, room, time, count, bytes] = self.stops;
        [
            self.before,
            self.admitted,
            self.auto_us,
            drain,
            room,
            time,
            count,
            bytes,
        ]
    }
}

pub(super) struct Walk {
    arm: &'static str,
    started: f64,
    phase: u64,
    last: f64,
    last_cycles: Option<u64>,
    eye: Option<glam::DVec3>,
    distance: f64,
    limit: Option<i32>,
    admission: Admission,
    block: Block,
    number: u32,
    lines: String,
}

impl Walk {
    fn new(arm: &'static str, now: f64) -> Self {
        Self {
            arm,
            started: now,
            phase: 0,
            last: now,
            last_cycles: thread_cycles(),
            eye: None,
            distance: 0.,
            limit: None,
            admission: Admission::default(),
            block: Block::default(),
            number: 1,
            lines: String::with_capacity(12 * 1024),
        }
    }

    fn scene_done(&self, now: f64) -> bool {
        self.arm == "scene" && now - self.started >= SCENE_S
    }

    fn moved(&mut self, eye: glam::DVec3) {
        if let Some(prev) = self.eye.replace(eye) {
            self.distance += prev.distance(eye);
            self.block.crossings += u32::from((prev / 16.).floor() != (eye / 16.).floor());
        }
    }

    fn row(&mut self, game: [u64; 11], costs: [u64; COST_COUNT], renderer: [u64; DX_COUNT]) {
        let b = &mut self.block;
        if self.lines.is_empty() {
            let _ = write!(
                self.lines,
                "DX9 chunks frames arm={} block={} part={} samples=",
                self.arm, self.number, b.parts
            );
        }
        // Spread formatting over frames. Only the profiler file gets these rows.
        let admission = std::mem::take(&mut self.admission).values();
        for value in game
            .into_iter()
            .chain(costs)
            .chain(admission)
            .chain([self.phase])
            .chain(renderer)
        {
            let _ = write!(self.lines, "{value},");
        }
        self.lines.pop();
        self.lines.push(';');
        b.n += 1;
        b.wall_us += game[0];
        b.worst_us = b.worst_us.max(game[0]);
        b.peak_pending = b.peak_pending.max(game[6] as usize);
    }

    fn flush(&mut self, mut mark: impl FnMut(&str)) {
        if !self.lines.is_empty() {
            mark(&self.lines);
            self.lines.clear();
            self.block.parts += 1;
        }
    }
}

impl Profile {
    pub(in crate::game) fn chunk_admission(
        &mut self,
        before: usize,
        admitted: usize,
        auto: Option<std::time::Duration>,
        stop: crate::game::world_update::UploadStop,
    ) {
        if let Some(walk) = &mut self.chunks {
            walk.admission
                .observe(before, admitted, auto, stop as usize);
        }
    }

    pub(in crate::game) fn recording_chunks(&self) -> bool {
        self.chunks.is_some()
    }

    pub(in crate::game) fn chunk_view(&mut self, eye: glam::DVec3, yaw: f32) -> f32 {
        let Some(w) = &mut self.chunks else {
            return yaw;
        };
        w.moved(eye);
        if w.arm != "scene" {
            return yaw;
        }
        let now = self.perf.now();
        let elapsed = now - w.started;
        let (phase, offset) = scene_pose(elapsed);
        if phase != w.phase {
            w.phase = phase;
            let line = format!(
                "DX9 chunks phase arm=scene id={phase} elapsed={elapsed:.6} base_yaw={yaw} offset_deg={offset}"
            );
            log::info!("{line}");
            self.perf.mark(now, &line);
        }
        yaw + offset
    }

    // Use the actual limiter decision, including AFK, battery and mod hooks.
    pub(in crate::game) fn chunk_limit(&mut self, cap: i32) {
        if let Some(walk) = &mut self.chunks {
            walk.limit = Some(cap);
        }
    }
}

impl Game<'_> {
    fn chunks_mark(&mut self, now: f64, line: String) {
        log::info!("{line}");
        self.profile.perf.mark(now, &line);
    }

    fn chunks_graphics(&mut self, now: f64, phase: &str, arm: &'static str) {
        let Some(r) = self.renderer.as_ref().filter(|r| r.is_d3d9()) else {
            return;
        };
        let s = &self.settings;
        let h = &s.horizon;
        let cloud_mode = match s.clouds.as_str() {
            "false" => "off",
            "fast" => "fast",
            _ => "fancy",
        };
        let (hex_glyphs, hex_bytes, hex_build_us) = self.gui.atlas.font.dx9_walk_font();
        self.chunks_mark(now, format!(
            "DX9 chunks graphics phase={phase} arm={arm} variant={VARIANT} render_chunks={} effective_chunks={} terrain_chunks={} chunk_updates={} upload_budget_kib={} fov={} vsync={} max_fps={} battery={} pacing={:?} fog={} weather={} cloud_mode={cloud_mode} cloud_range_chunks={} mipmaps={} resolution_scale={} cave_culling={} animated_textures={} entity_culling={} async_motion={} async_mobs={} hex_glyphs={hex_glyphs} hex_bytes={hex_bytes} hex_build_us={hex_build_us} {}",
            s.render_distance, self.effective_render_distance(), self.terrain_distance(),
            h.chunk_updates, h.upload_budget_kib, s.fov, s.vsync, s.max_fps, h.battery,
            h.pacing, h.fog, h.weather, s.cloud_range, s.mipmap_levels, h.resolution_scale, h.cave_culling,
            h.animated_textures, h.entity_culling.name(), h.d3d9_async_motion_culling,
            h.d3d9_async_mob_culling, r.dx9_chunk_info(),
        ));
    }

    pub(super) fn start_chunks(&mut self, arm: &'static str, candidate: ChunkArm) {
        if self.profile_busy() {
            self.profiler_status();
            return;
        }
        if !self.renderer.as_ref().is_some_and(|r| r.is_d3d9()) {
            return;
        }
        // Exclude the one-time Win64 thread clock calibration from all arms.
        let _ = spans::thread_cpu();
        let options = StartOptions {
            samples: false,
            ..Default::default()
        };
        if let Err(e) = self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            self.notify(lines::error(&e.to_string()));
            return;
        }
        if let Some(r) = &mut self.renderer {
            r.set_dx9_chunks(Some(candidate));
        }
        let now = self.profile.perf.now();
        self.chunks_mark(
            now,
            format!("DX9 chunks suite v=27 arm={arm} variant={VARIANT} block_s={BLOCK_S} fields={FIELDS} dx_count={DX_COUNT} phases=walk,warmup,static,smooth,quick,static,smooth,quick,static,smooth,quick,recovery scene_s={SCENE_S} quick_deg=90,0,-90,180,0"),
        );
        self.chunks_graphics(now, "start", arm);
        let _ = job_stats::take();
        job_stats::enable(true);
        self.profile.chunks = Some(Walk::new(arm, self.profile.perf.now()));
        let atlas = self
            .renderer
            .as_ref()
            .map_or("absent", |r| r.dx9_chunk_atlas());
        self.notify(lines::chunks_started(arm, VARIANT, atlas));
    }

    pub(super) fn poll_chunk_scene(&mut self) {
        if self
            .profile
            .chunks
            .as_ref()
            .is_some_and(|w| w.scene_done(self.profile.perf.now()))
            && let Err(error) = self.stop_profile(StopReason::Normal)
        {
            log::warn!("D3D9 scene stop: {error}");
        }
    }

    pub(super) fn record_chunk_frame(
        &mut self,
        now: f64,
        cpu_ms: f32,
        entities: u32,
        spans: &[Span],
    ) {
        let Some(r) = self.renderer.as_mut().filter(|r| r.is_d3d9()) else {
            self.stop_chunks_on_logout();
            return;
        };
        let dx = r.take_dx9_chunk_sample();
        let remote = self.remote_backlog();
        let Some(w) = self.profile.chunks.as_mut() else {
            return;
        };
        let current = thread_cycles();
        let cycles = current
            .zip(w.last_cycles)
            .and_then(|(a, b)| a.checked_sub(b));
        w.last_cycles = current;
        let flags = u64::from(!self.focused)
            | (u64::from(self.settings.vsync) << 1)
            | (u64::from(self.screen != crate::game::Screen::Playing) << 2)
            | (u64::from(w.limit.is_none()) << 3)
            | (u64::from(cycles.is_none()) << 4)
            | (u64::from(w.last == w.started) << 5);
        let costs = span_costs(spans.iter().map(|s| (s.name, s.ms)));
        let (rain, thunder) = self.world.weather.levels(1.);
        w.block.max_rain = w.block.max_rain.max(rain);
        w.block.max_thunder = w.block.max_thunder.max(thunder);
        w.block.stream_frames += u32::from(self.audio.engine.used_channels()[1] != 0);
        let gap = ((now - w.last) * 1e6).round() as u64;
        let cap = w.limit.take().unwrap_or_default() as u64;
        w.last = now;
        w.row(
            [
                gap,
                (w.distance * 1000.).round() as u64,
                u64::from(entities),
                cycles.unwrap_or_default(),
                (cpu_ms * 1000.).round() as u64,
                self.world.chunks.len() as u64,
                self.pending_uploads.len() as u64,
                remote as u64,
                u64::from(self.view_arriving),
                cap,
                flags,
            ],
            costs,
            dx,
        );
        if now - w.started >= f64::from(w.number) * BLOCK_S {
            self.end_chunk_block(now, false);
        } else if w.block.n.is_multiple_of(PART) {
            w.flush(|s| {
                self.profile.perf.mark(now, s);
            });
        }
    }

    fn end_chunk_block(&mut self, now: f64, partial: bool) {
        let Some(w) = &mut self.profile.chunks else {
            return;
        };
        if w.block.n == 0 {
            return;
        }
        w.flush(|s| {
            self.profile.perf.mark(now, s);
        });
        let b = std::mem::take(&mut w.block);
        let elapsed = w.last - w.started;
        let arm = w.arm;
        let distance_mm = (w.distance * 1000.).round() as u64;
        let number = w.number;
        w.number += 1;
        let (_, cpu_ns, jobs) = job_stats::take()
            .into_iter()
            .find(|(k, _, _)| *k == "mesh")
            .expect("mesh counter");
        let ns = if cfg!(target_arch = "x86_64") && (jobs == 0 || cpu_ns > 0) {
            i128::from(cpu_ns)
        } else {
            -1
        };
        let rss = horizon_threads::process_memory::resident_bytes().map_or(-1, i128::from);
        let [phys, commit, address] = memory_headroom().unwrap_or_default();
        // Streamed buffers are separate and not counted by the static sound cache.
        let audio_streams = self.audio.engine.used_channels()[1];
        let audio_cache_bytes = self.audio.cache_stats().1;
        let mut line = format!(
            "DX9 chunks block arm={arm} block={number} partial={partial} elapsed={elapsed:.6} n={} parts={} wall_us={} worst_us={} distance_mm={distance_mm} crossings={} peak_pending={} mesh_jobs={jobs} worker_ns={ns} dirty={} rss={rss} available_phys_bytes={phys} available_commit_bytes={commit} available_virtual_bytes={address} rain={:.3} thunder={:.3} audio_streams={audio_streams} stream_frames={} audio_cache_bytes={audio_cache_bytes} effective_chunks={} terrain_chunks={}",
            b.n,
            b.parts,
            b.wall_us,
            b.worst_us,
            b.crossings,
            b.peak_pending,
            self.world.dirty_sections.len(),
            b.max_rain,
            b.max_thunder,
            b.stream_frames,
            self.effective_render_distance(),
            self.terrain_distance(),
        );
        for (stage, count) in self.streaming.stages() {
            let _ = write!(line, " {stage}={count}");
        }
        self.chunks_mark(now, line);
    }

    pub(super) fn finish_chunks(&mut self) {
        if self.profile.chunks.is_none() {
            return;
        }
        let now = self.profile.perf.now();
        job_stats::enable(false);
        self.end_chunk_block(now, true);
        if let Some(w) = self.profile.chunks.take() {
            self.chunks_graphics(now, "stop", w.arm);
        }
        if let Some(r) = &mut self.renderer {
            r.set_dx9_chunks(None);
        }
    }

    pub(in crate::game) fn stop_chunks_on_logout(&mut self) {
        if self.profile.chunks.is_some() {
            let _ = self.stop_profile(StopReason::Disconnected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_follows_elapsed_time_and_returns_to_the_real_view() {
        let start = 64.;
        let scene = Walk::new("scene", start);
        assert!(!scene.scene_done(start + 119.99));
        assert!(scene.scene_done(start + 120.));
        assert!(!Walk::new("walk", start).scene_done(start + 3600.));
        assert_eq!(scene_pose(4.999), (1, 0.));
        for cycle in 0..3 {
            let t = 5. + cycle as f64 * 35.;
            let id = 2 + 3 * cycle;
            assert_eq!(scene_pose(t), (id, 0.));
            assert_eq!(scene_pose(t + 15.), (id + 1, 0.));
            assert_eq!(scene_pose(t + 22.5), (id + 1, 180.));
            for (second, offset) in [90., 0., -90., 180., 0.].into_iter().enumerate() {
                assert_eq!(scene_pose(t + 30. + second as f64), (id + 2, offset));
            }
        }
        for t in [110., 120., 121.] {
            assert_eq!(scene_pose(t), (11, 0.));
        }
    }

    #[test]
    fn bounded_parts_and_partial_tail_keep_every_row() {
        let mut w = Walk::new(COMMANDS[1].0, 0.);
        let mut parts = Vec::new();
        w.phase = 7;
        for i in 0..PART + 1 {
            let mut game = [u64::MAX; 11];
            game[0] = i as u64;
            w.row(game, [u64::MAX; COST_COUNT], [u64::MAX; DX_COUNT]);
            if w.block.n.is_multiple_of(PART) {
                w.flush(|s| parts.push(s.to_owned()));
            }
        }
        w.flush(|s| parts.push(s.to_owned()));
        w.flush(|_| panic!("duplicate tail"));
        assert_eq!(parts.len(), 2);
        for (part, data) in parts.iter().enumerate() {
            assert!(data.len() < 64 * 1024);
            let (header, rows) = data.split_once(" samples=").unwrap();
            assert!(header.starts_with("DX9 chunks frames arm=scene "));
            assert!(header.ends_with(&format!("block=1 part={part}")));
            assert_eq!(rows.matches(';').count(), if part == 0 { PART } else { 1 });
            for (i, row) in rows.split_terminator(';').enumerate() {
                assert_eq!(row.split(',').count(), FIELDS.split(',').count() + DX_COUNT);
                assert!(row.starts_with(&format!("{},", part * PART + i)));
                assert_eq!(row.split(',').nth(FIELDS.split(',').count() - 1), Some("7"));
            }
        }
    }

    #[test]
    fn frame_costs_are_summed_in_the_declared_columns() {
        let mut w = Walk::new(COMMANDS[1].0, 0.);
        let costs = span_costs([
            ("d3d9_static_entity_submit", 1.0),
            ("d3d9_mesh_pack", 0.125),
            ("d3d9_dynamic_entity_convert", 0.5),
            ("d3d9_static_entity_build", 0.25),
            ("d3d9_static_entity_fallback", 2.0),
            ("d3d9_mesh_atlas", 1.5),
            ("d3d9_dynamic_entity_convert", 0.25),
            ("dx9_walk_unihex", 332.125),
            ("dx9_walk_hex_lookup", 0.0),
            ("dx9_walk_hex_lookup", 0.007),
            ("d3d9_shelf_buffers", 0.5),
            ("dx9_walk_item_vb", 0.125),
            ("dx9_walk_item_vb", 0.062),
            ("unrelated", 20.0),
        ]);
        w.row([0; 11], costs, [0; DX_COUNT]);
        let (_, row) = w.lines.split_once(" samples=").unwrap();
        let values: Vec<_> = FIELDS
            .split(',')
            .zip(row.split(','))
            .filter(|(_, v)| *v != "0")
            .collect();
        assert_eq!(
            values,
            [
                ("dynamic_convert_us", "750"),
                ("static_build_us", "250"),
                ("static_fallback_us", "2000"),
                ("static_submit_us", "1000"),
                ("sync_atlas_us", "1500"),
                ("sync_pack_us", "125"),
                ("unihex_us", "332125"),
                ("hex_lookup_n", "2"),
                ("hex_lookup_us", "7"),
                ("item_prepare_us", "500"),
                ("item_vb_n", "2"),
                ("item_vb_us", "187"),
            ]
        );
    }

    #[test]
    fn admission_counts_each_pass_then_resets_for_the_next_row() {
        let mut w = Walk::new(COMMANDS[1].0, 0.);
        w.admission
            .observe(6, 0, Some(std::time::Duration::from_millis(2)), 1);
        w.admission
            .observe(7, 3, Some(std::time::Duration::from_millis(6)), 2);
        w.admission.observe(4, 4, None, 0);
        for _ in 0..2 {
            w.row([0; 11], [0; COST_COUNT], [0; DX_COUNT]);
        }
        let (_, samples) = w.lines.split_once(" samples=").unwrap();
        let rows: Vec<_> = samples
            .split_terminator(';')
            .map(|row| {
                FIELDS
                    .split(',')
                    .zip(row.split(','))
                    .filter_map(|(key, v)| key.starts_with("admit_").then_some(v))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(rows[0], ["17", "7", "8000", "1", "1", "1", "0", "0"]);
        assert_eq!(rows[1], ["0"; ADMISSION_COUNT]);
    }

    #[test]
    fn distance_is_relative_and_includes_the_first_step_of_a_new_block() {
        let mut w = Walk::new(COMMANDS[1].0, 0.);
        w.moved(glam::DVec3::new(257., 60., -1.));
        w.moved(glam::DVec3::new(260., 60., -1.));
        assert_eq!(w.distance, 3.);
        w.block = Block::default();
        for _ in 0..10 {
            w.moved(glam::DVec3::new(260., 60., 1.));
        }
        assert_eq!(w.distance, 5.);
        assert_eq!(w.block.crossings, 1);
    }
}
