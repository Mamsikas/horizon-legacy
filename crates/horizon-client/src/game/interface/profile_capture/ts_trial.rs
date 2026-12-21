//! A client-only standing or moving-camera capture, with one active terrain layout at a time.
use super::*;
use horizon_client::renderer::{SolidMode, TsMode};
use std::fmt::Write;

#[derive(Clone, Copy)]
pub(super) enum Experiment {
    Ts1,
    Ts2,
    Turn,
    Strafe,
    SolidFaces,
    SolidGaps,
    SolidEdges,
    SolidContained,
    SolidFog,
    SolidDetail,
    SolidSweep,
}
impl Experiment {
    pub(super) fn parse(command: &str) -> Option<Self> {
        match command {
            "ts_ab" => Some(Self::Ts1),
            "ts2_ab" => Some(Self::Ts2),
            "ts2_turn" => Some(Self::Turn),
            "ts2_strafe" => Some(Self::Strafe),
            "solid5_fog_ab" | "solid5_ab" => Some(Self::SolidFog),
            "solid6_ab" => Some(Self::SolidDetail),
            "solid7_abc" => Some(Self::SolidSweep),
            "solid4_ab" => Some(Self::SolidContained),
            "solid3_ab" => Some(Self::SolidEdges),
            "solid2_abc" => Some(Self::SolidGaps),
            "solid1_ab" => Some(Self::SolidFaces),
            _ => None,
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Ts1 => "ts_ab",
            Self::Ts2 => "ts2_ab",
            Self::Turn => "ts2_turn",
            Self::Strafe => "ts2_strafe",
            Self::SolidFaces => "solid1_ab",
            Self::SolidGaps => "solid2_abc",
            Self::SolidEdges => "solid3_ab",
            Self::SolidContained => "solid4_ab",
            Self::SolidFog => "solid5_fog_ab",
            Self::SolidDetail => "solid6_ab",
            Self::SolidSweep => "solid7_abc",
        }
    }
    fn solid(self) -> bool {
        matches!(
            self,
            Self::SolidFaces
                | Self::SolidGaps
                | Self::SolidEdges
                | Self::SolidContained
                | Self::SolidFog
                | Self::SolidDetail
                | Self::SolidSweep
        )
    }

    fn moving_solid(self) -> bool {
        matches!(self, Self::SolidFog) || self.detail()
    }

    fn detail(self) -> bool {
        matches!(self, Self::SolidDetail | Self::SolidSweep)
    }

    fn warmup(self) -> u32 {
        // Solid7 can use the normal resident mesh from the first slot.
        if matches!(self, Self::SolidSweep) {
            15
        } else {
            WARMUP
        }
    }

    fn modes(self, index: usize) -> (TsMode, SolidMode) {
        match self {
            Self::Ts1 => ([TsMode::Pages, TsMode::Spatial][index], SolidMode::Fine),
            Self::Ts2 | Self::Turn | Self::Strafe => {
                ([TsMode::Spatial, TsMode::ViewTrim][index], SolidMode::Fine)
            }
            Self::SolidFaces => (TsMode::ViewTrim, [SolidMode::Fine, SolidMode::Faces][index]),
            Self::SolidSweep => (
                TsMode::ViewTrim,
                [
                    SolidMode::DetailEdges,
                    SolidMode::ScreenGap,
                    SolidMode::DirectPlan,
                ][index],
            ),
            Self::SolidDetail => (
                TsMode::ViewTrim,
                [SolidMode::EdgeControl, SolidMode::DetailEdges][index],
            ),
            Self::SolidFog => (
                TsMode::ViewTrim,
                [SolidMode::Edges, SolidMode::DrawFog][index],
            ),
            Self::SolidContained => (
                TsMode::ViewTrim,
                [SolidMode::Edges, SolidMode::Contained][index],
            ),
            Self::SolidEdges => (
                TsMode::ViewTrim,
                [SolidMode::Tight, SolidMode::Edges][index],
            ),
            Self::SolidGaps => (
                TsMode::ViewTrim,
                [SolidMode::Faces, SolidMode::Tight, SolidMode::Interior][index],
            ),
        }
    }

    fn schedule(self) -> (&'static [usize], u32) {
        match self {
            // Four matched triples. Both experiments share A. Reverse each
            // order once so every arm has the same mean time in the run.
            Self::SolidSweep => (&[1, 0, 2, 2, 0, 1, 0, 2, 1, 1, 2, 0], 60),
            // Rotate the three arms through early, middle and late positions.
            // All slots start at the same phase of the five-second profiler blocks.
            Self::SolidGaps => (&[0, 1, 2, 1, 2, 0, 2, 0, 1], 65),
            // Four matched pairs. Both arms have the same mean slot position.
            // Start with B so that an inactive optimization is caught during warmup.
            Self::SolidFog | Self::SolidDetail => (&[1, 0, 0, 1, 0, 1, 1, 0], 90),
            Self::SolidEdges | Self::SolidContained => (&[0, 1, 1, 0, 1, 0, 0, 1], 90),
            _ => (&[0, 1, 1, 0, 0, 1], 100),
        }
    }
}

pub(super) type Pose = (glam::DVec3, f32, f32);

pub(super) fn sweep(elapsed: f64, base: Pose) -> Pose {
    route(Experiment::SolidSweep, elapsed, base)
}

fn route(experiment: Experiment, elapsed: f64, (mut eye, yaw, pitch): Pose) -> Pose {
    // Every moving slot spans whole ten-second cycles, independent of frame rate.
    let phase = std::f64::consts::TAU * elapsed.rem_euclid(10.0) / 10.0;
    let wave = phase.sin();
    if matches!(experiment, Experiment::Strafe) || experiment.moving_solid() {
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        eye += glam::DVec3::new(cos, 0.0, sin) * (1.5 * wave);
    }
    (
        eye,
        yaw + 55.0 * wave as f32,
        (pitch + 6.0 * (2.0 * phase).sin() as f32).clamp(-90., 90.),
    )
}

#[derive(Clone, Copy)]
enum Phase {
    Warmup,
    Detail(f64),
    Measure,
}

#[derive(Default)]
struct SolidProbe {
    samples: u32,
    eligible: u64,
    changed: u64,
    detail_tests: u64,
    passed: bool,
}

#[derive(Default)]
struct Motion {
    last: Option<Pose>,
    frames: u32,
    shifted: u32,
    turned: u32,
    work: [u64; 4],
    detail_frames: u32,
    detail_tests: u64,
    detail_removed: u64,
    gap_tests: u64,
    gap_removed: u64,
    direct_frames: u64,
}

pub(super) struct Trial {
    started: f64,
    slot: Option<usize>,
    phase: Phase,
    experiment: Experiment,
    next_sample: u32,
    probe: SolidProbe,
    motion: Motion,
}

const WARMUP: u32 = 25;
const DETAIL_SECONDS: f64 = 20.0;

impl Game<'_> {
    // The override lives only as long as this DX9 capture. Never edit or save options.
    pub(in crate::game) fn dx9_trial_fog(&self) -> bool {
        self.profile
            .ts_trial
            .as_ref()
            .is_some_and(|t| matches!(t.experiment, Experiment::SolidFog))
            && self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
    }

    pub(super) fn record_dx9_graphics(&mut self, now: f64, phase: &str) {
        let Some(device) = self
            .renderer
            .as_ref()
            .and_then(|r| r.dx9_profile_graphics())
        else {
            return;
        };
        let s = &self.settings;
        let fog = s.horizon.fog;
        let forced = !fog && self.dx9_trial_fog();
        let msg = format!(
            "DX9 graphics phase={phase} fog_setting={fog} fog_override={forced} fog_effective={} render_chunks={} effective_chunks={} terrain_chunks={} fov={} vsync={} max_fps={} mipmaps={} resolution_scale={} cave_culling={} animated_textures={} entity_culling={} async_motion={} async_mobs={} battery={} pacing={:?} dx9_build={} {device}",
            fog || forced,
            s.render_distance,
            self.effective_render_distance(),
            self.terrain_distance(),
            s.fov,
            s.vsync,
            s.max_fps,
            s.mipmap_levels,
            s.horizon.resolution_scale,
            s.horizon.cave_culling,
            s.horizon.animated_textures,
            s.horizon.entity_culling.name(),
            s.horizon.d3d9_async_motion_culling,
            s.horizon.d3d9_async_mob_culling,
            s.horizon.battery,
            s.horizon.pacing,
            option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown"),
        );
        log::info!("{msg}");
        self.profile.perf.mark(now, &msg);
    }

    /// A render-only offset. Dropping the trial on completion or cancellation
    /// restores the ordinary camera without moving or rotating the player.
    pub(in crate::game) fn ts_trial_view(&mut self, base: Pose) -> Pose {
        if let Some(trial) = &mut self.profile.terrain {
            return trial.view(self.profile.perf.now(), base);
        }
        if let Some(trial) = &mut self.profile.ts_trial
            && (matches!(trial.experiment, Experiment::Turn | Experiment::Strafe)
                || trial.experiment.moving_solid())
            && self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            let pose = route(
                trial.experiment,
                self.profile.perf.now() - trial.started,
                base,
            );
            if trial.experiment.moving_solid() && matches!(trial.phase, Phase::Measure) {
                let m = &mut trial.motion;
                if let Some(prev) = m.last.replace(pose) {
                    m.frames += 1;
                    m.shifted += u32::from(prev.0 != pose.0);
                    m.turned += u32::from(prev.1 != pose.1 || prev.2 != pose.2);
                }
            }
            return pose;
        }
        base
    }

    pub(in crate::game) fn finish_ts_on_logout(&mut self) {
        if self.profile.ts_trial.is_some() || self.profile.terrain.is_some() {
            let _ = self.stop_profile(StopReason::Disconnected);
        }
    }

    pub(super) fn start_ts_trial(&mut self, experiment: Experiment) {
        if self.profile_busy() {
            self.profiler_status();
            return;
        }
        if experiment.solid()
            && !self
                .renderer
                .as_ref()
                .is_some_and(|r| r.supports_solid_faces())
        {
            self.notify(lines::error(
                "Solid face trial requires DX9 software vertex processing and block face culling",
            ));
            return;
        }
        let (order, slot_seconds) = experiment.schedule();
        let options = StartOptions {
            seconds: Some(slot_seconds * order.len() as u32),
            samples: false,
            ..Default::default()
        };
        match self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            Ok(_) => {
                let started = self.profile.perf.now();
                self.profile.ts_trial = Some(Trial {
                    started,
                    slot: None,
                    phase: Phase::Warmup,
                    experiment,
                    next_sample: 0,
                    probe: SolidProbe::default(),
                    motion: Motion::default(),
                });
                self.advance_ts_trial(started);
                self.notify(lines::started(Some(ProfileSide::Client)));
                self.notify(lines::marked(experiment.command()));
                if matches!(experiment, Experiment::SolidFog) {
                    self.notify(lines::dx9_fog_start());
                } else if matches!(experiment, Experiment::SolidDetail) {
                    self.notify(lines::dx9_detail_start());
                } else if matches!(experiment, Experiment::SolidSweep) {
                    self.notify(lines::dx9_sweep_start());
                }
            }
            Err(error) => self.notify(lines::error(&error.to_string())),
        }
    }

    // Verify that the actual B path ran across a camera cycle.
    // Warmup runs in B. Keep a short diagnostic profile when a comparison is impossible.
    fn check_solid_trial(&mut self, now: f64) -> bool {
        let Some(trial) = &mut self.profile.ts_trial else {
            return true;
        };
        if !trial.experiment.moving_solid() || trial.probe.passed || trial.slot.is_none() {
            return true;
        }
        let elapsed = (now - trial.started) as u32;
        let sweep = matches!(trial.experiment, Experiment::SolidSweep);
        if elapsed < if sweep { 2 } else { 10 } {
            return false;
        }
        let detail = trial.experiment.detail();
        let probe = &mut trial.probe;
        if let Some(r) = &self.renderer
            && self.pending_uploads.is_empty()
            && !self.streaming.busy()
            && r.ts_uploads_ready()
        {
            let [_, cold, _, changed] = r.solid_motion_workload();
            if cold == 0 {
                if detail {
                    probe.detail_tests += r.solid_detail_workload()[0];
                } else {
                    probe.changed += changed;
                }
                if elapsed >= trial.next_sample {
                    probe.samples += 1;
                    if !detail {
                        probe.eligible += r.solid_fog_workload()[0];
                    }
                    trial.next_sample = elapsed + 1;
                }
            }
        }
        if elapsed < trial.experiment.warmup()
            || (probe.samples < 10 && elapsed < if sweep { 19 } else { 70 })
        {
            return false;
        }
        let status = if probe.samples < 10 || elapsed >= trial.experiment.schedule().1 {
            "unready"
        } else if detail {
            if probe.detail_tests > 0 {
                "ok"
            } else {
                "no_detail_tests"
            }
        } else if probe.changed > 0 {
            "ok"
        } else if probe.eligible == 0 {
            "no_eligible"
        } else {
            "no_switches"
        };
        let passed = status == "ok";
        probe.passed = passed;
        let msg = if detail {
            format!(
                "DX9 detail probe status={status} samples={} detail_tests={}",
                probe.samples, probe.detail_tests
            )
        } else {
            format!(
                "DX9 fog probe status={status} samples={} sampled_eligible={} changed_draws={}",
                probe.samples, probe.eligible, probe.changed
            )
        };
        log::info!("{msg}");
        self.profile.perf.mark(now, &msg);
        self.record_dx9_graphics(now, "probe");
        if !passed {
            let _ = self.stop_profile(StopReason::Normal);
            self.notify(if sweep {
                lines::dx9_sweep_stopped(status)
            } else if detail {
                lines::dx9_detail_stopped(status)
            } else {
                lines::dx9_fog_stopped(status)
            });
        }
        passed
    }

    pub(super) fn advance_ts_trial(&mut self, now: f64) {
        if self.profile.terrain.is_some() {
            self.advance_terrain_trial(now);
            return;
        }
        if !self.check_solid_trial(now) {
            return;
        }
        let Some(trial) = &mut self.profile.ts_trial else {
            return;
        };
        let elapsed = (now - trial.started) as u32;
        let experiment = trial.experiment;
        let (order, slot_seconds) = experiment.schedule();
        let slot = (elapsed / slot_seconds) as usize;
        let Some(&index) = order.get(slot) else {
            return;
        };
        let arm = ['A', 'B', 'C'][index];
        let phase = if trial.slot != Some(slot) {
            trial.slot = Some(slot);
            trial.phase = Phase::Warmup;
            trial.motion = Motion::default();
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                let (ts, solid) = experiment.modes(index);
                renderer.set_ts_mode(ts);
                renderer.set_solid_mode(solid);
            }
            // These trials use the same mesh in both arms. Keep arena
            // placement paired after the initial load; ordinary world edits still apply.
            if !experiment.detail()
                && (slot == 0
                    || !matches!(
                        experiment,
                        Experiment::SolidContained | Experiment::SolidFog
                    ))
            {
                self.all_sections_changed();
            }
            "warmup"
        } else if matches!(trial.phase, Phase::Warmup)
            && elapsed % slot_seconds >= experiment.warmup()
            && self.pending_uploads.is_empty()
            && !self.streaming.busy()
            && self.renderer.as_ref().is_some_and(|r| r.ts_uploads_ready())
        {
            if matches!(experiment, Experiment::Ts1) || experiment.solid() {
                if experiment.solid()
                    && let Some(r) = &self.renderer
                {
                    let mut msg = format!(
                        "DX9 Solid index slot={} arm={arm} bytes={} edge_bytes={}",
                        slot + 1,
                        r.solid_face_bytes(),
                        r.solid_edge_bytes()
                    );
                    if experiment.detail() {
                        write!(msg, " detail_bytes={}", r.solid_detail_bytes()).unwrap();
                    }
                    log::info!("{msg}");
                    self.profile.perf.mark(now, &msg);
                }
                trial.phase = Phase::Measure;
                trial.next_sample = elapsed + 1;
                "measure"
            } else {
                trial.phase = Phase::Detail(now);
                if let Some(r) = &mut self.renderer {
                    r.take_ts_timing(true);
                }
                "detail"
            }
        } else if let Phase::Detail(began) = trial.phase
            && now - began >= DETAIL_SECONDS
        {
            if let Some(r) = &mut self.renderer {
                let t = r.take_ts_timing(false);
                let costs = format!(
                    "DX9 TS timing slot={} arm={arm} frames={} pass_ns={} prepare_ns={} order_ns={} clip_ns={} orders={} clips={} draws={} vertices={}",
                    slot + 1,
                    t.frames,
                    t.pass.as_nanos(),
                    t.prepare.as_nanos(),
                    t.order.as_nanos(),
                    t.clip.as_nanos(),
                    t.orders,
                    t.clips,
                    t.draws,
                    t.vertices
                );
                log::info!("{costs}");
                self.profile.perf.mark(now, &costs);
                let (bytes, timed, build, index) = r.ts_plan_inventory();
                let inventory = format!(
                    "DX9 TS plans slot={} arm={arm} clip_bytes={bytes} timed_sections={timed} plan_ns={} index_ns={}",
                    slot + 1,
                    build.as_nanos(),
                    index.as_nanos()
                );
                log::info!("{inventory}");
                self.profile.perf.mark(now, &inventory);
            }
            trial.phase = Phase::Measure;
            trial.next_sample = elapsed + 1;
            "measure"
        } else {
            if experiment.moving_solid()
                && matches!(trial.phase, Phase::Measure)
                && let Some(renderer) = &self.renderer
            {
                for (sum, count) in trial
                    .motion
                    .work
                    .iter_mut()
                    .zip(renderer.solid_motion_workload())
                {
                    *sum += count;
                }
                if experiment.detail() {
                    // These existing counters are O(1). Sampling only the middle
                    // of each second would miss some frustum crossings at low FPS.
                    let [tests, removed, gap_tests, gap_removed, direct] =
                        renderer.solid_detail_workload();
                    let m = &mut trial.motion;
                    m.detail_frames += 1;
                    m.detail_tests += tests;
                    m.detail_removed += removed;
                    m.gap_tests += gap_tests;
                    m.gap_removed += gap_removed;
                    m.direct_frames += direct;
                }
            }
            if matches!(trial.phase, Phase::Measure) && elapsed >= trial.next_sample {
                // Avoid sampling just the two centre crossings of a ten-second sweep.
                trial.next_sample = elapsed + if experiment.moving_solid() { 1 } else { 5 };
                if let Some(renderer) = &mut self.renderer {
                    let sample = if experiment.solid() {
                        let [
                            draws,
                            vertices,
                            plane_removed,
                            cold_bytes,
                            interior_removed,
                            bridged,
                            edge_removed,
                            edge_tests,
                            parent_tests,
                            contained_packets,
                        ] = renderer.solid_workload();
                        let mut msg = format!(
                            "DX9 Solid work slot={} arm={arm} draws={draws} vertices={vertices} plane_removed={plane_removed} cold_bytes={cold_bytes} interior_removed={interior_removed} bridged={bridged} edge_removed={edge_removed} edge_tests={edge_tests} parent_tests={parent_tests} contained_packets={contained_packets}",
                            slot + 1
                        );
                        if matches!(experiment, Experiment::SolidFog) {
                            let [
                                eligible,
                                eligible_vertices,
                                changed,
                                changed_vertices,
                                plan_bytes,
                            ] = renderer.solid_fog_workload();
                            write!(msg, " fog_eligible={eligible} fog_eligible_vertices={eligible_vertices} fog_changed={changed} fog_changed_vertices={changed_vertices} fog_plan_bytes={plan_bytes}").unwrap();
                        }
                        if experiment.detail() {
                            let m = &mut trial.motion;
                            write!(
                                msg,
                                " detail_frames={} detail_tests_sum={} detail_removed_sum={}",
                                m.detail_frames, m.detail_tests, m.detail_removed
                            )
                            .unwrap();
                            if matches!(experiment, Experiment::SolidSweep) {
                                write!(
                                    msg,
                                    " gap_tests_sum={} gap_removed_sum={} direct_frames={}",
                                    std::mem::take(&mut m.gap_tests),
                                    std::mem::take(&mut m.gap_removed),
                                    std::mem::take(&mut m.direct_frames),
                                )
                                .unwrap();
                            }
                            m.detail_frames = 0;
                            m.detail_tests = 0;
                            m.detail_removed = 0;
                        }
                        if experiment.moving_solid() {
                            let m = &mut trial.motion;
                            write!(
                                msg,
                                " view_steps={} shifted={} turned={}",
                                m.frames, m.shifted, m.turned
                            )
                            .unwrap();
                            let [reused, cold, uploads, changed] = std::mem::take(&mut m.work);
                            write!(msg, " reused_frames={reused} cold_frames={cold} mesh_upload_bytes={uploads} changed_draws={changed}").unwrap();
                            m.frames = 0;
                            m.shifted = 0;
                            m.turned = 0;
                        }
                        msg
                    } else {
                        let [draws, binds, ranges, vertices] = renderer.ts_workload();
                        format!(
                            "DX9 TS work trial={} slot={} arm={arm} draws={draws} binds={binds} ranges={ranges} vertices={vertices}",
                            experiment.command(),
                            slot + 1
                        )
                    };
                    log::info!("{sample}");
                    self.profile.perf.mark(now, &sample);
                }
            }
            return;
        };
        let pass = if experiment.solid() { "Solid" } else { "TS" };
        let marker = format!(
            "DX9 {pass} slot={} arm={arm} phase={phase} trial={}",
            slot + 1,
            experiment.command()
        );
        log::info!("{marker}");
        self.profile.perf.mark(now, &marker);
        if phase == "measure" {
            self.record_dx9_graphics(now, &format!("measure slot={} arm={arm}", slot + 1));
        }
    }

    pub(super) fn end_ts_trial(&mut self) {
        self.end_terrain_trial();
        if let Some(trial) = self.profile.ts_trial.take() {
            self.profile
                .stopped_after
                .get_or_insert_with(|| self.profile.perf.now() - trial.started);
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                if renderer.restore_terrain_modes() {
                    self.all_sections_changed();
                }
            }
        }
    }
}
