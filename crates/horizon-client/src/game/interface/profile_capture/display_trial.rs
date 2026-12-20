//! Opt-in DX9 presentation changes only. No writes to options, changes to
//! player pose, forced sleeps, or assumptions about successful scanout.
use super::*;
use Output::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Output {
    Exclusive,
    Borderless,
    Window,
    Hz60,
}

// A repeated exclusive control brackets the other modes. All transitions
// are recorded, including device reset and the first five seconds of settling.
const SECONDS: u32 = 20;
const STAGES: &[(Output, bool, i32)] = &[
    (Exclusive, false, 260),
    (Exclusive, true, 260),
    (Exclusive, false, 100),
    (Borderless, false, 260),
    (Borderless, true, 260),
    (Borderless, false, 100),
    (Borderless, false, 260), // same pan at a two-chunk terrain radius
    (Window, false, 260),
    (Window, true, 260),
    (Window, false, 100),
    (Hz60, false, 260),
    (Hz60, true, 260),
    (Exclusive, false, 260),
];
pub(super) const NEAR: usize = 6;
pub(super) const DURATION: u32 = SECONDS * STAGES.len() as u32;

pub(super) struct Display {
    original: Option<winit::window::Fullscreen>,
    maximized: bool,
    mode: Option<(u32, u32, u32)>,
    hz60: Option<(u32, u32, u32)>,
}

pub(super) fn cap(slot: usize) -> Option<i32> {
    STAGES.get(slot).map(|s| s.2)
}

impl Game<'_> {
    pub(in crate::game) fn dx9_display_active(&self) -> bool {
        self.profile
            .terrain
            .as_ref()
            .is_some_and(|t| t.test == Test::Display)
    }

    pub(in crate::game) fn cancel_dx9_display(&mut self) {
        if self.dx9_display_active() {
            let _ = self.stop_profile(StopReason::Normal);
        }
    }

    pub(super) fn display_setup(&self) -> Option<Display> {
        let window = self.window.as_ref()?;
        let monitor = window.current_monitor()?;
        let size = monitor.size();
        let mode = monitor
            .refresh_rate_millihertz()
            .map(|hz| (size.width, size.height, hz));
        let hz60 = monitor
            .video_modes()
            .any(|m| m.size() == size && m.refresh_rate_millihertz() == 60_000)
            .then_some((size.width, size.height, 60_000));
        Some(Display {
            original: window.fullscreen(),
            maximized: window.is_maximized(),
            mode,
            hz60,
        })
    }

    fn switch_output(&mut self, output: Output, vsync: bool, display: &Display) {
        let (Some(window), Some(r)) = (&self.window, &mut self.renderer) else {
            return;
        };
        if output == Window {
            if window.fullscreen().is_some() {
                window.set_fullscreen(None);
            }
        } else if window.fullscreen().is_none() {
            horizon_client::window::enter_fullscreen(
                window,
                horizon_client::window::borderless_fullscreen(window),
            );
        }
        let mode = if output == Hz60 {
            display.hz60
        } else {
            display.mode
        };
        r.set_dx9_fullscreen(matches!(output, Exclusive | Hz60), mode);
        r.set_present_mode(vsync, self.settings.horizon.present_mode);
    }

    pub(super) fn restore_display(&mut self, display: Display) {
        if let Some(window) = &self.window {
            window.set_fullscreen(display.original);
            if display.maximized && window.fullscreen().is_none() {
                window.set_maximized(true);
            }
        }
        if let Some(r) = &mut self.renderer {
            r.set_present_mode(self.settings.vsync, self.settings.horizon.present_mode);
        }
        self.apply_fullscreen();
    }

    pub(super) fn advance_display(&mut self, now: f64, mut t: Trial) {
        let elapsed = now - t.started;
        let second = elapsed as u32;
        let stage = (second / SECONDS) as usize;
        let change = stage != t.slot;
        if !change && t.prepared && second < t.next {
            self.profile.terrain = Some(t);
            return;
        }
        if t.slot != usize::MAX {
            let (output, vsync, cap) = STAGES[t.slot];
            let slot = t.slot + 1;
            let warm = t.next.saturating_sub(1) % SECONDS < BLOCK;
            let prime = !t.prepared;
            let skip = output == Hz60 && t.display.as_ref().unwrap().hz60.is_none();
            let limits = t.limit.as_mut().unwrap().drain();
            let (trace, gpu) = if let Some(r) = &mut self.renderer {
                // Begin probes only after the first frame of the new mode.
                // A native Reset releases the old chain and its queries.
                let trace = r.take_pacing(!change).unwrap_or_default();
                let gpu = if prime || change || second.is_multiple_of(BLOCK) {
                    r.take_terrain_window(!change).unwrap_or_default()
                } else {
                    String::new()
                };
                (trace, gpu)
            } else {
                Default::default()
            };
            let timer_requested = self.dx9_timer.requested();
            let line = format!(
                "DX9 display sample slot={slot} target={output:?} vsync_target={vsync} cap={cap} skip={skip} at={elapsed:.6} prime={prime} warm={warm} timer_requested={timer_requested} {limits} {trace} {gpu}"
            );
            self.profile.perf.mark(now, &line);
            t.prepared = true;
        }
        t.next = second + 1;
        if change {
            let Some(&(output, vsync, cap)) = STAGES.get(stage) else {
                self.profile.terrain = Some(t);
                let _ = self.stop_profile(StopReason::Normal);
                return;
            };
            let display = t.display.as_ref().unwrap();
            let skip = output == Hz60 && display.hz60.is_none();
            // Leave a missing 60 Hz slot labelled, never change resolution
            // or substitute an unadvertised refresh rate.
            if !skip {
                self.switch_output(output, vsync, display);
            }
            self.terrain_mark(
                now,
                format!("DX9 display switch slot={} target={output:?} vsync_target={vsync} cap={cap} skip={skip}", stage+1)
            );
            t.slot = stage;
            t.prepared = false;
        }
        let (output, vsync, cap) = STAGES[stage];
        let active = self
            .renderer
            .as_ref()
            .is_some_and(|r| r.dx9_exclusive_active());
        let label = match output {
            Hz60 if t.display.as_ref().unwrap().hz60.is_none() => "skip",
            Exclusive | Hz60 if t.prepared && !active => "fallback",
            Exclusive => "exclusive",
            Hz60 => "hz60",
            Borderless if stage == NEAR => "near",
            Borderless => "borderless",
            Window => "window",
        };
        self.profile.terrain = Some(t);
        self.notify(lines::dx9_stage(
            stage + 1,
            STAGES.len(),
            second % SECONDS,
            label,
            cap,
            vsync,
        ));
        if !change && second % SECONDS <= 1 {
            self.record_dx9_graphics(now, &format!("display slot={}", stage + 1));
        }
    }
}

#[test]
fn display_schedule_tests_all_three_modes_and_keeps_refresh_controls_separate() {
    for output in [Window, Borderless, Exclusive] {
        for (vsync, cap) in [(true, 260), (false, 260), (false, 100)] {
            assert!(STAGES.contains(&(output, vsync, cap)));
        }
    }
    assert_eq!(STAGES[NEAR], (Borderless, false, 260));
    assert_eq!(STAGES.first(), STAGES.last());
    assert!(SECONDS.is_multiple_of(5));
    assert_eq!(cap(STAGES.len()), None);
}
