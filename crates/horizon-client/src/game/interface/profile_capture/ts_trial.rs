//! A client-only standing or moving-camera capture, with one active terrain layout at a time.
use super::*;
use horizon_client::renderer::{SolidMode, TsMode};
use std::fmt::Write as _;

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
    SolidView,
}
impl Experiment {
    pub(super) fn parse(command: &str) -> Option<Self> {
        match command {
            "ts_ab" => Some(Self::Ts1),
            "ts2_ab" => Some(Self::Ts2),
            "ts2_turn" => Some(Self::Turn),
            "ts2_strafe" => Some(Self::Strafe),
            "solid5_ab" => Some(Self::SolidFog),
            "solid6_abc" => Some(Self::SolidView),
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
            Self::SolidFog => "solid5_ab",
            Self::SolidView => "solid6_abc",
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
                | Self::SolidView
        )
    }

    fn modes(self, index: usize) -> (TsMode, SolidMode) {
        match self {
            Self::Ts1 => ([TsMode::Pages, TsMode::Spatial][index], SolidMode::Fine),
            Self::Ts2 | Self::Turn | Self::Strafe => {
                ([TsMode::Spatial, TsMode::ViewTrim][index], SolidMode::Fine)
            }
            Self::SolidFaces => (TsMode::ViewTrim, [SolidMode::Fine, SolidMode::Faces][index]),
            Self::SolidView => (
                TsMode::ViewTrim,
                [
                    SolidMode::EdgeControl,
                    SolidMode::CachedEdges,
                    SolidMode::DetailEdges,
                ][index],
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
            // CBA, ABC, ACB, BCA. Each comparison has both orders twice.
            Self::SolidView => (&[2, 1, 0, 0, 1, 2, 0, 2, 1, 1, 2, 0], 60),
            // Rotate the three arms through early, middle and late positions.
            // All slots start at the same phase of the five-second profiler blocks.
            Self::SolidGaps => (&[0, 1, 2, 1, 2, 0, 2, 0, 1], 65),
            // Four matched pairs. Both arms have the same mean slot position.
            Self::SolidEdges | Self::SolidContained | Self::SolidFog => {
                (&[0, 1, 1, 0, 1, 0, 0, 1], 90)
            }
            _ => (&[0, 1, 1, 0, 0, 1], 100),
        }
    }
}

type Pose = (glam::DVec3, f32, f32);

fn route(experiment: Experiment, elapsed: f64, (mut eye, yaw, pitch): Pose) -> Pose {
    // Ten seconds divides both the 100 s slot and each usual 70 s measured
    // block sequence. Use wall time so different frame rates traverse the same arc.
    let phase = std::f64::consts::TAU * elapsed.rem_euclid(10.0) / 10.0;
    let wave = phase.sin();
    if matches!(experiment, Experiment::Strafe) {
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
    Turn,
    Settle,
    Detail(f64),
    Measure,
}

#[derive(Default)]
struct ViewSamples {
    frames: u64,
    hits: u64,
    tests: u64,
    removed: u64,
    cold: u64,
}

impl ViewSamples {
    fn record(&mut self, (hit, tests, removed, cold): (bool, u64, u64, bool)) {
        self.frames += 1;
        self.hits += u64::from(hit);
        self.tests += tests;
        self.removed += removed;
        self.cold += u64::from(cold);
    }

    fn take_marker(&mut self, slot: usize, arm: char, phase: &str) -> String {
        let Self {
            frames,
            hits,
            tests,
            removed,
            cold,
        } = std::mem::take(self);
        format!(
            "DX9 Solid view slot={} arm={arm} phase={phase} frames={frames} hits={hits} detail_tests={tests} detail_removed={removed} cold_frames={cold}",
            slot + 1
        )
    }
}

pub(super) struct Trial {
    started: f64,
    slot: Option<usize>,
    phase: Phase,
    experiment: Experiment,
    next_sample: u32,
    view: ViewSamples,
}

const WARMUP: u32 = 25;
const DETAIL_SECONDS: f64 = 20.0;

impl Game<'_> {
    /// A render-only offset. Dropping the trial on completion or cancellation
    /// restores the ordinary camera without moving or rotating the player.
    pub(in crate::game) fn ts_trial_view(&self, base: Pose) -> Pose {
        let Some(trial) = &self.profile.ts_trial else {
            return base;
        };
        if !self.renderer.as_ref().is_some_and(|r| r.is_d3d9()) {
            return base;
        }
        let elapsed = self.profile.perf.now() - trial.started;
        match trial.experiment {
            Experiment::Turn | Experiment::Strafe => route(trial.experiment, elapsed, base),
            Experiment::SolidView => {
                let t = elapsed.rem_euclid(f64::from(trial.experiment.schedule().1));
                if (10.0..20.0).contains(&t) {
                    route(Experiment::Turn, t - 10., base)
                } else {
                    base
                }
            }
            _ => base,
        }
    }

    pub(in crate::game) fn finish_ts_on_logout(&mut self) {
        if self.profile.ts_trial.is_some() {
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
                    view: ViewSamples::default(),
                });
                self.advance_ts_trial(started);
                self.notify(lines::started(Some(ProfileSide::Client)));
                self.notify(lines::marked(experiment.command()));
            }
            Err(error) => self.notify(lines::error(&error.to_string())),
        }
    }

    pub(super) fn advance_ts_trial(&mut self, now: f64) {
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
        let position = elapsed % slot_seconds;
        let view_trial = matches!(experiment, Experiment::SolidView);
        let mut notice = None;
        if view_trial
            && trial.slot == Some(slot)
            && (!matches!(trial.phase, Phase::Turn) || (10..20).contains(&position))
            && let Some(renderer) = &self.renderer
        {
            trial.view.record(renderer.solid_view_workload());
        }
        let phase = if trial.slot != Some(slot) {
            trial.slot = Some(slot);
            trial.phase = Phase::Warmup;
            trial.view = ViewSamples::default();
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                let (ts, solid) = experiment.modes(index);
                renderer.set_ts_mode(ts);
                renderer.set_solid_mode(solid);
            }
            // These trials share a mesh across arms. Keep arena
            // placement paired after the initial load; ordinary world edits still apply.
            if slot == 0
                || !matches!(
                    experiment,
                    Experiment::SolidContained | Experiment::SolidFog | Experiment::SolidView
                )
            {
                self.all_sections_changed();
            }
            "warmup"
        } else if view_trial && matches!(trial.phase, Phase::Warmup) && (9..20).contains(&position)
        {
            // Bracket the two full 5 s blocks of rotation. The standing
            // measurement still starts only after settling and draining uploads.
            trial.phase = Phase::Turn;
            trial.view = ViewSamples::default();
            trial.next_sample = elapsed;
            "turn"
        } else if matches!(trial.phase, Phase::Turn) && position >= 21 {
            let msg = trial.view.take_marker(slot, arm, "turn");
            log::info!("{msg}");
            self.profile.perf.mark(now, &msg);
            trial.phase = Phase::Settle;
            "settle"
        } else if matches!(trial.phase, Phase::Warmup | Phase::Settle)
            && position >= WARMUP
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
                    if view_trial {
                        write!(msg, " detail_bytes={}", r.solid_detail_bytes()).unwrap();
                        if slot == 0 {
                            let v = &trial.view;
                            notice = Some(format!(
                                "Solid6 C | cache={}/{} | detail_removed={}",
                                v.hits,
                                v.frames,
                                v.removed / v.frames.max(1)
                            ));
                        }
                        trial.view = ViewSamples::default();
                    } else if slot == 0 && matches!(experiment, Experiment::SolidFog) {
                        notice = Some(format!(
                            "Solid5 | fog_eligible={}",
                            r.solid_fog_workload()[0]
                        ));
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
            let turning = matches!(trial.phase, Phase::Turn) && (10..20).contains(&position);
            if (turning || matches!(trial.phase, Phase::Measure)) && elapsed >= trial.next_sample {
                trial.next_sample = elapsed + if turning { 1 } else { 5 };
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
                        if view_trial && !turning {
                            let view = trial.view.take_marker(slot, arm, "standing");
                            log::info!("{view}");
                            self.profile.perf.mark(now, &view);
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
        if let Some(message) = notice {
            self.notify(lines::marked(&message));
        }
    }

    pub(super) fn end_ts_trial(&mut self) {
        if let Some(trial) = self.profile.ts_trial.take() {
            self.profile
                .stopped_after
                .get_or_insert_with(|| self.profile.perf.now() - trial.started);
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                let reload_solid = renderer.set_solid_mode(SolidMode::default())
                    && !matches!(
                        trial.experiment,
                        Experiment::SolidContained | Experiment::SolidFog
                    );
                if renderer.set_ts_mode(TsMode::ViewTrim) || reload_solid {
                    self.all_sections_changed();
                }
            }
        }
    }
}
