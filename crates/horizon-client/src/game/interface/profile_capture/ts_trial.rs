//! A client-only standing capture, with one active terrain layout at a time.
use super::*;
use horizon_client::renderer::TsMode;

#[derive(Clone, Copy)]
pub(super) enum Experiment {
    Ts1,
    Ts2,
}
impl Experiment {
    pub(super) fn parse(command: &str) -> Option<Self> {
        match command {
            "ts_ab" => Some(Self::Ts1),
            "ts2_ab" => Some(Self::Ts2),
            _ => None,
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Ts1 => "ts_ab",
            Self::Ts2 => "ts2_ab",
        }
    }
    fn modes(self) -> [TsMode; 2] {
        match self {
            Self::Ts1 => [TsMode::Pages, TsMode::Spatial],
            Self::Ts2 => [TsMode::Spatial, TsMode::ViewTrim],
        }
    }
}

pub(super) struct Trial {
    started: f64,
    slot: Option<usize>,
    measuring: bool,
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

impl Game<'_> {
    pub(super) fn start_ts_trial(&mut self, experiment: Experiment) {
        if self.profile_busy() {
            self.profiler_status();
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
                    measuring: false,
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
            trial.measuring = false;
            if let Some(renderer) = &mut self.renderer {
                renderer.set_ts_mode(experiment.modes()[index]);
            }
            // Invalidate the old worker epoch and resident VBs, including when the
            // same arm repeats. Keep reload, compaction and warmup out of the sample.
            self.all_sections_changed();
            "warmup"
        } else if !trial.measuring
            && elapsed % SLOT_SECONDS >= WARMUP
            && self.pending_uploads.is_empty()
            && !self.streaming.busy()
            && self.renderer.as_ref().is_some_and(|r| r.ts_uploads_ready())
        {
            trial.measuring = true;
            trial.next_sample = elapsed + 1;
            "measure"
        } else {
            if trial.measuring && elapsed >= trial.next_sample {
                trial.next_sample = elapsed + 5;
                if let Some(renderer) = &self.renderer {
                    let [draws, binds, ranges, vertices] = renderer.ts_workload();
                    let sample = format!(
                        "DX9 TS work trial={} slot={} arm={arm} draws={draws} binds={binds} ranges={ranges} vertices={vertices}",
                        experiment.command(),
                        slot + 1
                    );
                    log::info!("{sample}");
                    self.profile.perf.mark(now, &sample);
                }
            }
            return;
        };
        let marker = format!(
            "DX9 TS slot={} arm={arm} phase={phase} trial={}",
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
            if let Some(renderer) = &mut self.renderer
                && renderer.set_ts_mode(TsMode::ViewTrim)
            {
                self.all_sections_changed();
            }
        }
    }
}
