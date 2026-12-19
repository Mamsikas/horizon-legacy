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
            Err(hr) => {
                self.previous = None;
                let status = if hr == DWM_E_COMPOSITIONDISABLED {
                    "disabled"
                } else {
                    "failed"
                };
                format!("dwm={status} dwm_hr={:#010x}", hr.0)
            }
        }
    }

    fn record(&mut self, window: HWND, info: DWM_TIMING_INFO, time: Instant) -> String {
        let global = window.0.is_null();
        let scope = if global { "global" } else { "window" };
        // Copy packed fields before formatting them.
        let refresh = info.rateRefresh;
        let compose = info.rateCompose;
        let hz = (refresh.uiNumerator, refresh.uiDenominator);
        let rate = (compose.uiNumerator, compose.uiDenominator);
        let clock = format!(
            "dwm_scope={scope} dwm_refresh={}/{} dwm_compose={}/{}",
            hz.0, hz.1, rate.0, rate.1
        );
        let prev = self
            .previous
            .take()
            .filter(|p| p.window == window && p.info.qpcRefreshPeriod == info.qpcRefreshPeriod);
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
        if !prev.primed {
            return format!("dwm=baseline {clock}");
        }
        let us = time.duration_since(prev.time).as_micros();
        let old = prev.info;
        let (Some(refreshes), Some(composed), Some(late)) = (
            info.cRefresh.checked_sub(old.cRefresh),
            info.cFrame.checked_sub(old.cFrame),
            info.cFramesLate.checked_sub(old.cFramesLate),
        ) else {
            return format!("dwm=reset {clock}");
        };
        let mut counters = format!(
            "{clock} dwm_us={us} dwm_refreshes={refreshes} dwm_composed={composed} dwm_late={late}"
        );
        if !global {
            let (Some(displayed), Some(dropped), Some(missed)) = (
                info.cFramesDisplayed.checked_sub(old.cFramesDisplayed),
                info.cFramesDropped.checked_sub(old.cFramesDropped),
                info.cFramesMissed.checked_sub(old.cFramesMissed),
            ) else {
                return format!("dwm=reset {clock}");
            };
            counters.push_str(&format!(
                " dwm_displayed={displayed} dwm_dropped={dropped} dwm_missed={missed}"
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
                    cFramesDisplayed: count,
                    cFramesDropped: count / 5,
                    ..Default::default()
                },
                start + std::time::Duration::from_secs(sec),
            )
        };
        assert!(sample(w, 0, 0).contains("dwm=warmup"));
        assert!(sample(w, 1, 100).contains("dwm=baseline"));
        let delta = sample(w, 2, 110);
        assert!(delta.contains("dwm_us=1000000"));
        assert!(delta.contains("dwm_displayed=10 dwm_dropped=2"));
        assert!(sample(w, 3, 1).contains("dwm=reset"));
        let global = HWND::default();
        assert!(sample(global, 4, 1).contains("dwm=warmup"));
        assert!(sample(global, 5, 2).contains("dwm=baseline"));
        let desktop = sample(global, 6, 3);
        assert!(desktop.contains("dwm=ok dwm_scope=global"));
        assert!(!desktop.contains("dwm_displayed"));
    }
}
