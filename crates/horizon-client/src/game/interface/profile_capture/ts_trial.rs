//! A client-only standing capture, with one active terrain layout at a time.
use super::*;

pub(super) struct Trial {
    started: f64,
    slot: Option<usize>,
    measuring: bool,
}

// Give every arm one window per repeat. Reverse alternate rounds to limit drift.
// Keep within the profiler's ten-minute cap when adding another implementation.
#[derive(Clone, Copy)]
enum Arm {
    Pages,
    Spatial,
}
impl Arm {
    fn label(self) -> char {
        match self {
            Self::Pages => 'A',
            Self::Spatial => 'B',
        }
    }
}
const ARMS: &[Arm] = &[Arm::Pages, Arm::Spatial];
const REPEATS: usize = 3;
const SECONDS: u32 = 600;
const SLOT_SECONDS: u32 = SECONDS / (REPEATS * ARMS.len()) as u32;
const WARMUP: u32 = 25;

impl Game<'_> {
    pub(super) fn start_ts_trial(&mut self) {
        if self.profile_busy() {
            self.profiler_status();
            return;
        }
        let options = StartOptions {
            seconds: Some(SLOT_SECONDS * (REPEATS * ARMS.len()) as u32),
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
                });
                self.advance_ts_trial(started);
                self.notify(lines::started(Some(ProfileSide::Client)));
                self.notify(lines::marked("ts_ab"));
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
        if slot >= REPEATS * ARMS.len() {
            return;
        }
        let pos = slot % ARMS.len();
        let arm = ARMS[if (slot / ARMS.len()).is_multiple_of(2) {
            pos
        } else {
            ARMS.len() - 1 - pos
        }];
        let phase = if trial.slot != Some(slot) {
            trial.slot = Some(slot);
            trial.measuring = false;
            if let Some(renderer) = &mut self.renderer {
                renderer.set_ts_reference(matches!(arm, Arm::Pages));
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
            "measure"
        } else {
            return;
        };
        self.profile.perf.mark(
            now,
            &format!(
                "DX9 TS slot={} arm={} phase={}",
                slot + 1,
                arm.label(),
                phase
            ),
        );
    }

    pub(super) fn end_ts_trial(&mut self) {
        if self.profile.ts_trial.take().is_some()
            && let Some(renderer) = &mut self.renderer
            && renderer.set_ts_reference(false)
        {
            self.all_sections_changed();
        }
    }
}
