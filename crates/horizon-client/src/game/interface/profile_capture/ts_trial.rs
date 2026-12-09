//! A client-only standing or moving-camera capture, with one active terrain layout at a time.
use super::*;
use horizon_client::renderer::TsMode;

#[derive(Clone, Copy)]
pub(super) enum Experiment {
    Ts1,
    Ts2,
    Turn,
    Strafe,
    SolidFaces,
}
impl Experiment {
    pub(super) fn parse(command: &str) -> Option<Self> {
        match command {
            "ts_ab" => Some(Self::Ts1),
            "ts2_ab" => Some(Self::Ts2),
            "ts2_turn" => Some(Self::Turn),
            "ts2_strafe" => Some(Self::Strafe),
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
        }
    }
    fn modes(self) -> [TsMode; 2] {
        match self {
            Self::Ts1 => [TsMode::Pages, TsMode::Spatial],
            Self::SolidFaces => [TsMode::ViewTrim; 2],
            Self::Ts2 | Self::Turn | Self::Strafe => [TsMode::Spatial, TsMode::ViewTrim],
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
    Detail(f64),
    Measure,
}

pub(super) struct Trial {
    started: f64,
    slot: Option<usize>,
    phase: Phase,
    experiment: Experiment,
    next_sample: u32,
}

// Give every arm one window per repeat. Reverse alternate rounds to limit drift.
// Keep within the profiler's ten-minute cap when adding another implementation.
const ARM_COUNT: usize = 2;
const REPEATS: usize = 3;
const SECONDS: u32 = 600;
const SLOT_SECONDS: u32 = SECONDS / (REPEATS * ARM_COUNT) as u32;
const WARMUP: u32 = 25;
const DETAIL_SECONDS: f64 = 20.0;

impl Game<'_> {
    /// A render-only offset. Dropping the trial on completion or cancellation
    /// restores the ordinary camera without moving or rotating the player.
    pub(in crate::game) fn ts_trial_view(&self, base: Pose) -> Pose {
        if let Some(trial) = &self.profile.ts_trial
            && matches!(trial.experiment, Experiment::Turn | Experiment::Strafe)
            && self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            return route(
                trial.experiment,
                self.profile.perf.now() - trial.started,
                base,
            );
        }
        base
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
        if matches!(experiment, Experiment::SolidFaces)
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
        let options = StartOptions {
            seconds: Some(SLOT_SECONDS * (REPEATS * ARM_COUNT) as u32),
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
        let slot = (elapsed / SLOT_SECONDS) as usize;
        if slot >= REPEATS * ARM_COUNT {
            return;
        }
        let pos = slot % ARM_COUNT;
        let index = if (slot / ARM_COUNT).is_multiple_of(2) {
            pos
        } else {
            ARM_COUNT - 1 - pos
        };
        let arm = ['A', 'B'][index];
        let experiment = trial.experiment;
        let phase = if trial.slot != Some(slot) {
            trial.slot = Some(slot);
            trial.phase = Phase::Warmup;
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                renderer.set_ts_mode(experiment.modes()[index]);
                renderer
                    .set_solid_faces(matches!(experiment, Experiment::SolidFaces) && index == 1);
            }
            // Invalidate the old worker epoch and resident VBs, including when the
            // same arm repeats. Keep reload, compaction and warmup out of the sample.
            self.all_sections_changed();
            "warmup"
        } else if matches!(trial.phase, Phase::Warmup)
            && elapsed % SLOT_SECONDS >= WARMUP
            && self.pending_uploads.is_empty()
            && !self.streaming.busy()
            && self.renderer.as_ref().is_some_and(|r| r.ts_uploads_ready())
        {
            if matches!(experiment, Experiment::Ts1 | Experiment::SolidFaces) {
                if matches!(experiment, Experiment::SolidFaces)
                    && let Some(r) = &self.renderer
                {
                    let msg = format!(
                        "DX9 Solid index slot={} arm={arm} bytes={}",
                        slot + 1,
                        r.solid_face_bytes()
                    );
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
            if matches!(trial.phase, Phase::Measure) && elapsed >= trial.next_sample {
                trial.next_sample = elapsed + 5;
                if let Some(renderer) = &mut self.renderer {
                    let sample = if matches!(experiment, Experiment::SolidFaces) {
                        let [draws, vertices, plane_removed, cold_bytes] =
                            renderer.solid_workload();
                        format!(
                            "DX9 Solid work slot={} arm={arm} draws={draws} vertices={vertices} plane_removed={plane_removed} cold_bytes={cold_bytes}",
                            slot + 1
                        )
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
        let pass = if matches!(experiment, Experiment::SolidFaces) {
            "Solid"
        } else {
            "TS"
        };
        let marker = format!(
            "DX9 {pass} slot={} arm={arm} phase={phase} trial={}",
            slot + 1,
            experiment.command()
        );
        log::info!("{marker}");
        self.profile.perf.mark(now, &marker);
    }

    pub(super) fn end_ts_trial(&mut self) {
        if let Some(trial) = self.profile.ts_trial.take() {
            self.profile
                .stopped_after
                .get_or_insert_with(|| self.profile.perf.now() - trial.started);
            if let Some(renderer) = &mut self.renderer {
                renderer.take_ts_timing(false);
                let solid_changed = renderer.set_solid_faces(false);
                if renderer.set_ts_mode(TsMode::ViewTrim) || solid_changed {
                    self.all_sections_changed();
                }
            }
        }
    }
}
