//! Sample compositor counters at profiler boundaries. Never pace the renderer
//! with DwmFlush or change presentation parameters. Even window counters do
//! not establish which scan lines of a tearing frame reached the display.
use std::time::Instant;
use windows::{
    Win32::{
        Foundation::{DWM_E_COMPOSITIONDISABLED, E_INVALIDARG, HMODULE, HWND, S_OK},
        Graphics::Dwm::DWM_TIMING_INFO,
        System::LibraryLoader::{GetModuleHandleExW, GetProcAddress},
    },
    core::{HRESULT, Owned, s, w},
};

type Timing = unsafe extern "system" fn(HWND, *mut DWM_TIMING_INFO) -> HRESULT;

// Available in the SDK via Urlmon, which the Win7 client does not need.
const E_PENDING: HRESULT = HRESULT(0x8000_000a_u32 as i32);

struct Api {
    _module: Owned<HMODULE>,
    timing: Timing,
}

impl Api {
    fn resolve() -> Option<Self> {
        let mut module = HMODULE::default();
        // SAFETY: winit already imports dwmapi. Acquire a counted reference
        // to the loaded module without searching for or loading any DLL.
        unsafe {
            GetModuleHandleExW(0, w!("dwmapi.dll"), &mut module).ok()?;
            let module = Owned::new(module);
            let proc = GetProcAddress(*module, s!("DwmGetCompositionTimingInfo"))?;
            // This export has the documented WINAPI signature above. Keep
            // the module alive for as long as the function pointer is used.
            let timing = std::mem::transmute::<unsafe extern "system" fn() -> isize, Timing>(proc);
            Some(Self {
                _module: module,
                timing,
            })
        }
    }

    fn read(&self, hwnd: HWND) -> Result<DWM_TIMING_INFO, HRESULT> {
        let mut info = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the window belongs to this device or is null. The SDK's
        // packed record is writable for the duration of the call.
        let hr = unsafe { (self.timing)(hwnd, &mut info) };
        if hr == S_OK { Ok(info) } else { Err(hr) }
    }
}

struct Snapshot {
    time: Instant,
    window: HWND,
    info: DWM_TIMING_INFO,
    primed: bool,
}

impl Snapshot {
    fn matches(&self, window: HWND, hz: (u32, u32)) -> bool {
        // Win7 can adjust the measured QPC period on every sample even at
        // a fixed display mode. Match the nominal refresh rate instead.
        let prev = self.info.rateRefresh;
        let old = (prev.uiNumerator, prev.uiDenominator);
        self.window == window
            && (old == hz
                || (old.1 != 0
                    && hz.1 != 0
                    && u64::from(old.0) * u64::from(hz.1) == u64::from(hz.0) * u64::from(old.1)))
    }
}

fn delta(now: u64, previous: u64) -> String {
    now.checked_sub(previous)
        .map_or_else(|| "reset".into(), |v| v.to_string())
}

pub(super) struct Composition {
    api: Option<Api>,
    previous: Option<Snapshot>,
}

impl Composition {
    pub(super) fn new() -> Self {
        Self {
            api: Api::resolve(),
            previous: None,
        }
    }

    pub(super) fn sample(&mut self, hwnd: HWND) -> String {
        let Some(api) = &self.api else {
            return "dwm=unavailable".into();
        };
        let mut window = hwnd;
        let mut result = api.read(window);
        // Windows 8.1 and later only accept NULL. Never attribute these
        // desktop-wide counters to the game's swap chain.
        if matches!(result, Err(E_INVALIDARG)) && !window.0.is_null() {
            window = HWND::default();
            result = api.read(window);
        }
        match result {
            Ok(info) => self.record(window, info, Instant::now()),
            Err(hr) => self.unavailable(hr),
        }
    }

    fn unavailable(&mut self, hr: HRESULT) -> String {
        // Avoid reporting a multi-second difference as a single interval
        // when the compositor misses a reading. Never wait or retry here.
        self.previous = None;
        let status = match hr {
            E_PENDING => "pending",
            DWM_E_COMPOSITIONDISABLED => "disabled",
            _ => "failed",
        };
        format!("dwm={status} dwm_hr={:#010x}", hr.0)
    }

    fn record(&mut self, window: HWND, info: DWM_TIMING_INFO, time: Instant) -> String {
        let global = window.0.is_null();
        let scope = if global { "global" } else { "window" };
        // Copy packed fields before formatting them.
        let refresh = info.rateRefresh;
        let compose = info.rateCompose;
        let hz = (refresh.uiNumerator, refresh.uiDenominator);
        let rate = (compose.uiNumerator, compose.uiDenominator);
        let period = info.qpcRefreshPeriod;
        let (refreshes, composed, late) = (info.cRefresh, info.cFrame, info.cFramesLate);
        let (displayed, dropped, missed) = (
            info.cFramesDisplayed,
            info.cFramesDropped,
            info.cFramesMissed,
        );
        let mut clock = format!(
            "dwm_scope={scope} dwm_refresh={}/{} dwm_compose={}/{} dwm_period_qpc={period} dwm_raw_refreshes={refreshes} dwm_raw_composed={composed} dwm_raw_late={late}",
            hz.0, hz.1, rate.0, rate.1
        );
        let prev = self.previous.take().filter(|p| p.matches(window, hz));
        // cFramesDisplayed and cFramesDropped first become valid on call
        // two. Only use a difference between two valid readings.
        self.previous = Some(Snapshot {
            time,
            window,
            info,
            primed: prev.is_some(),
        });
        let Some(prev) = prev else {
            return format!("dwm=warmup {clock}");
        };
        if !global {
            clock.push_str(&format!(
                " dwm_raw_displayed={displayed} dwm_raw_dropped={dropped} dwm_raw_missed={missed}"
            ));
        }
        if !prev.primed {
            return format!("dwm=baseline {clock}");
        }
        let us = time.duration_since(prev.time).as_micros();
        let old = prev.info;
        // A restarted per-window counter need not invalidate the desktop
        // timeline, or any of the other independent counters.
        let mut counters = format!(
            "{clock} dwm_us={us} dwm_refreshes={} dwm_composed={} dwm_late={}",
            delta(refreshes, old.cRefresh),
            delta(composed, old.cFrame),
            delta(late, old.cFramesLate),
        );
        if !global {
            counters.push_str(&format!(
                " dwm_displayed={} dwm_dropped={} dwm_missed={}",
                delta(displayed, old.cFramesDisplayed),
                delta(dropped, old.cFramesDropped),
                delta(missed, old.cFramesMissed),
            ));
        }
        format!("dwm=ok {counters}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_exclude_first_two_readings_scope_changes_and_resets() {
        let mut c = Composition {
            api: None,
            previous: None,
        };
        let w = HWND(std::ptr::dangling_mut());
        let start = Instant::now();
        let mut sample = |window, sec, count| {
            c.record(
                window,
                DWM_TIMING_INFO {
                    cRefresh: sec * 100,
                    cFrame: sec * 25,
                    cFramesDisplayed: count,
                    cFramesDropped: count / 5,
                    ..Default::default()
                },
                start + std::time::Duration::from_secs(sec),
            )
        };
        let first = sample(w, 0, 0);
        assert!(first.contains("dwm=warmup"));
        assert!(!first.contains("dwm_raw_displayed"));
        let base = sample(w, 1, 100);
        assert!(base.contains("dwm=baseline"));
        assert!(base.contains("dwm_raw_displayed=100"));
        assert!(!base.contains("dwm_displayed="));
        let delta = sample(w, 2, 110);
        assert!(delta.contains("dwm_us=1000000"));
        assert!(delta.contains("dwm_displayed=10 dwm_dropped=2"));
        let reset = sample(w, 3, 1);
        assert!(reset.contains("dwm_displayed=reset dwm_dropped=reset dwm_missed=0"));
        assert!(reset.contains("dwm_refreshes=100 dwm_composed=25"));
        let global = HWND::default();
        assert!(sample(global, 4, 1).contains("dwm=warmup"));
        assert!(sample(global, 5, 2).contains("dwm=baseline"));
        let desktop = sample(global, 6, 3);
        assert!(desktop.contains("dwm=ok dwm_scope=global"));
        assert!(!desktop.contains("dwm_displayed"));
        assert!(!desktop.contains("dwm_raw_displayed"));
    }

    #[test]
    fn period_drift_preserves_history_but_mode_changes_and_missing_samples_restart_it() {
        let mut c = Composition {
            api: None,
            previous: None,
        };
        let w = HWND(std::ptr::dangling_mut());
        let start = Instant::now();
        let sample = |c: &mut Composition, sec, num, den| {
            let mut info = DWM_TIMING_INFO {
                qpcRefreshPeriod: 100_000 + sec,
                cRefresh: sec * 100,
                cFrame: sec * 25,
                cFramesLate: 10 - sec,
                cFramesDisplayed: sec * 22,
                ..Default::default()
            };
            info.rateRefresh.uiNumerator = num;
            info.rateRefresh.uiDenominator = den;
            c.record(w, info, start + std::time::Duration::from_secs(sec))
        };
        assert!(sample(&mut c, 0, 100, 1).contains("dwm=warmup"));
        assert!(sample(&mut c, 1, 200, 2).contains("dwm=baseline"));
        let delta = sample(&mut c, 2, 100, 1);
        assert!(delta.contains("dwm=ok"));
        assert!(delta.contains("dwm_period_qpc=100002 dwm_raw_refreshes=200 dwm_raw_composed=50"));
        assert!(delta.contains("dwm_composed=25 dwm_late=reset dwm_displayed=22"));
        assert!(sample(&mut c, 3, 60, 1).contains("dwm=warmup"));
        assert!(sample(&mut c, 4, 60, 1).contains("dwm=baseline"));
        assert_eq!(c.unavailable(E_PENDING), "dwm=pending dwm_hr=0x8000000a");
        assert!(sample(&mut c, 6, 60, 1).contains("dwm=warmup"));
        assert!(sample(&mut c, 7, 60, 1).contains("dwm=baseline"));
        assert!(sample(&mut c, 8, 60, 1).contains("dwm=ok"));
        assert!(
            c.unavailable(DWM_E_COMPOSITIONDISABLED)
                .contains("dwm=disabled")
        );
        assert!(c.previous.is_none());
    }
}
