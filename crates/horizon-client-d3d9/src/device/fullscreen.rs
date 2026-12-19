//! Winit owns the HWND and its saved placement. Only D3D9 changes the display
//! mode. Keep the cheap resize path for a window or a borderless fullscreen.
use super::*;
use winit::{platform::windows::MonitorHandleExtWindows, window::Fullscreen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Windowed,
    Desktop,
    Mode(u32, u32, u32),
}

#[derive(Clone, Copy)]
pub(super) struct Display {
    pub(super) windowed: D3DPRESENT_PARAMETERS,
    desktop: D3DDISPLAYMODE,
    color: crate::ColorDepth,
    request: Request,
    dirty: bool,
}

impl Display {
    pub(super) fn new(
        windowed: D3DPRESENT_PARAMETERS,
        desktop: D3DDISPLAYMODE,
        color: crate::ColorDepth,
    ) -> Self {
        Self {
            windowed,
            desktop,
            color,
            request: Request::Windowed,
            dirty: false,
        }
    }

    fn select(&mut self, exclusive: bool, preferred: Option<(u32, u32, u32)>) {
        let request = match (exclusive, preferred) {
            (false, _) => Request::Windowed,
            (true, None) => Request::Desktop,
            (true, Some((w, h, mhz))) => Request::Mode(w, h, mhz.saturating_add(500) / 1000),
        };
        // Reapplying unrelated settings must not repeatedly probe a refused mode.
        if self.request != request {
            self.request = request;
            self.dirty = true;
        }
    }
}

pub(super) fn primary(mut params: D3DPRESENT_PARAMETERS) -> D3DPRESENT_PARAMETERS {
    if params.Windowed.as_bool() {
        params.BackBufferWidth = 1;
        params.BackBufferHeight = 1;
        params.PresentationInterval = D3DPRESENT_INTERVAL_IMMEDIATE as u32;
    }
    params
}

impl Device {
    pub fn set_fullscreen(&mut self, exclusive: bool, preferred: Option<(u32, u32, u32)>) {
        self.display.select(exclusive, preferred);
    }

    pub fn exclusive_active(&self) -> bool {
        !self.lost
            && self
                .inner
                .presentation
                .borrow()
                .as_ref()
                .is_some_and(|surface| !surface.params.Windowed.as_bool())
    }

    fn exclusive_parameters(&mut self) -> Result<D3DPRESENT_PARAMETERS> {
        let d3d = &self.inner._d3d;
        let monitor = self
            .inner
            ._window
            .current_monitor()
            .ok_or("missing monitor")?;
        // SAFETY: read-only query of the adapter used to create this device.
        if unsafe { d3d.GetAdapterMonitor(0) }.0 as isize != monitor.hmonitor() as isize {
            return Err("fullscreen monitor is on a different D3D9 adapter".into());
        }
        if self.inner.primary.get().Windowed.as_bool() {
            // Retain the original desktop mode across transitions between two
            // exclusive modes. Querying it while exclusive returns the game mode.
            unsafe { d3d.GetAdapterDisplayMode(0, &mut self.display.desktop)? };
        }
        let desktop = self.display.desktop;
        let (width, height, hz) = match self.display.request {
            Request::Desktop => (desktop.Width, desktop.Height, desktop.RefreshRate),
            Request::Mode(w, h, hz) => (w, h, hz),
            Request::Windowed => unreachable!(),
        };
        let (color, depth, hz) =
            presentation_formats::exclusive(d3d, width, height, hz, self.display.color)?;
        Ok(D3DPRESENT_PARAMETERS {
            Windowed: BOOL(0),
            BackBufferWidth: width,
            BackBufferHeight: height,
            BackBufferFormat: color,
            AutoDepthStencilFormat: depth,
            FullScreen_RefreshRateInHz: hz,
            ..self.display.windowed
        })
    }

    pub(super) fn reject_exclusive(&mut self, error: &dyn std::fmt::Display) {
        log::warn!(
            "D3D9 exclusive {:?} unavailable ({error}), using borderless",
            self.display.request
        );
        self.present = self.display.windowed;
        self.surface_pending = true;
    }

    pub(super) fn select_presentation(&mut self) {
        if self.display.dirty {
            // The startup window can still be hidden. Wait for focus without
            // blocking menu/loading draws or stealing the foreground.
            if self.display.request != Request::Windowed && !self.inner._window.has_focus() {
                return;
            }
            self.display.dirty = false;
            if self.display.request == Request::Windowed {
                self.present = self.display.windowed;
            } else {
                match self.exclusive_parameters() {
                    Ok(params) => self.present = params,
                    Err(e) => self.reject_exclusive(&e),
                }
            }
            self.surface_pending = true;
        }
        if self.surface_pending && self.inner.primary.get() != primary(self.present) {
            self.reset_pending = true;
        }
    }

    // A pack reload can retain the suspended renderer while the new owner
    // starts presenting. Neither owner may hold DEFAULT streams across Reset.
    pub fn release_frame_resources(&mut self) {
        self.terrain_gpu = None;
        self.pacing = None;
        #[cfg(feature = "dev-diagnostics")]
        if let Some(probe) = &mut self.gpu_probe {
            *probe = Default::default();
        }
        self.state_cache.stream.invalidate();
        self.transient = None;
        self.transient_capacity = 0;
        self.transient_ring.reset();
        self.transient_serial = 0;
        self.screen = gui_device::Stream::default();
        self.dynamic_indices = None;
        self.index_ring.reset();
    }

    pub(super) fn reset_presentation(&mut self) -> Result<bool> {
        if !self.present.Windowed.as_bool() && !self.inner._window.has_focus() {
            return Ok(false);
        }
        if !self.inner.reset_prepared.get() {
            self.release_frame_resources();
            self.detach_presentation();
            // Textures and static indices use MANAGED. The caller retains
            // CPU shadows to restore visible meshes after the mode switch.
            for handle in self.inner.default_meshes.borrow_mut().drain(..) {
                if let Some(buffer) = handle.upgrade() {
                    buffer.borrow_mut().take();
                }
            }
            // SAFETY: on the owning thread, outside a scene, before Reset.
            unsafe {
                profile_call!(
                    self.inner,
                    SetStreamSource,
                    self.inner.device.SetStreamSource(0, None, 0, 0)
                )?;
                profile_call!(self.inner, SetIndices, self.inner.device.SetIndices(None))?;
                profile_call!(
                    self.inner,
                    SetTexture,
                    self.inner.device.SetTexture(0, None)
                )?;
                profile_call!(
                    self.inner,
                    SetTexture,
                    self.inner.device.SetTexture(1, None)
                )?;
            }
            self.inner.reset_prepared.set(true);
        }
        let was_exclusive = !self.inner.primary.get().Windowed.as_bool();
        loop {
            // Reset may overwrite its input. On a failed Reset only retry
            // Reset or TestCooperativeLevel, never unbind or query surfaces.
            let mut params = primary(self.present);
            // SAFETY: the owning thread released all DEFAULT resources above.
            match unsafe { self.inner.device.Reset(&mut params) } {
                Ok(()) => break,
                Err(e) if e.code() == D3DERR_DEVICELOST || e.code() == D3DERR_DEVICENOTRESET => {
                    self.lost = true;
                    return Ok(false);
                }
                Err(e) if !self.present.Windowed.as_bool() => self.reject_exclusive(&e),
                Err(e) => return Err(e.into()),
            }
        }
        self.inner.reset_prepared.set(false);
        self.inner.primary.set(primary(self.present));
        self.caps.color_bits = if self.present.BackBufferFormat == D3DFMT_R5G6B5 {
            16
        } else {
            32
        };
        self.reset_pending = false;
        self.lost = false;
        self.resets += 1;
        self.surface_pending = true;
        if was_exclusive || !self.present.Windowed.as_bool() {
            self.fit_fullscreen_window();
        }
        log::info!(
            "D3D9 Reset completed, exclusive={} size={}x{} hz={}",
            !self.present.Windowed.as_bool(),
            self.present.BackBufferWidth,
            self.present.BackBufferHeight,
            self.present.FullScreen_RefreshRateInHz
        );
        Ok(true)
    }

    fn fit_fullscreen_window(&mut self) {
        let window = &self.inner._window;
        // Winit keeps the saved windowed placement across Borderless -> Borderless.
        // Resize the cover window after D3D9 changed the monitor's resolution.
        if matches!(window.fullscreen(), Some(Fullscreen::Borderless(_)))
            && let Some(monitor) = window.current_monitor()
        {
            let size = monitor.size();
            if window.inner_size() != size {
                let _ = window.request_inner_size(size);
            }
        }
        if self.present.Windowed.as_bool() {
            let size = window.inner_size();
            self.resize(size.width, size.height);
        }
    }

    pub fn presentation_info(&self) -> String {
        let window = match self.inner._window.fullscreen() {
            Some(Fullscreen::Borderless(_)) => "borderless",
            Some(Fullscreen::Exclusive(_)) => "exclusive",
            None => "window",
        };
        let requested = self.display.request != Request::Windowed;
        if self.lost || self.inner.reset_prepared.get() {
            return format!("window={window} exclusive_requested={requested} chain=lost");
        }
        let info = self.inner.presentation.borrow();
        let Some(surface) = info.as_ref() else {
            return format!("window={window} exclusive_requested={requested} chain=unavailable");
        };
        let p = surface.params;
        let mut mode = D3DDISPLAYMODE::default();
        // SAFETY: the visible chain owns a reference to this device.
        let hz = unsafe { surface.chain.GetDisplayMode(&mut mode) }.map_or(0, |_| mode.RefreshRate);
        let chain = if p.Windowed.as_bool() {
            "additional"
        } else {
            "implicit"
        };
        format!(
            "window={window} exclusive_requested={requested} chain={chain} windowed={} backbuffer={}x{} hz={hz} fullscreen_hz={} interval={} buffers={}",
            p.Windowed.as_bool(),
            p.BackBufferWidth,
            p.BackBufferHeight,
            p.FullScreen_RefreshRateInHz,
            p.PresentationInterval,
            p.BackBufferCount
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_resize_and_vsync_keep_the_reset_anchor_but_exclusive_owns_it() {
        let window = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(1),
            BackBufferWidth: 1366,
            BackBufferHeight: 768,
            PresentationInterval: D3DPRESENT_INTERVAL_ONE as u32,
            ..Default::default()
        };
        let anchor = primary(window);
        assert_eq!((anchor.BackBufferWidth, anchor.BackBufferHeight), (1, 1));
        assert_eq!(
            primary(D3DPRESENT_PARAMETERS {
                BackBufferWidth: 854,
                BackBufferHeight: 480,
                PresentationInterval: D3DPRESENT_INTERVAL_IMMEDIATE as u32,
                ..window
            }),
            anchor
        );
        let exclusive = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(0),
            FullScreen_RefreshRateInHz: 100,
            ..window
        };
        assert_eq!(primary(exclusive), exclusive);
        assert_ne!(primary(exclusive), anchor);
        assert_ne!(
            primary(D3DPRESENT_PARAMETERS {
                FullScreen_RefreshRateInHz: 60,
                ..exclusive
            }),
            primary(exclusive)
        );
        assert_ne!(
            primary(D3DPRESENT_PARAMETERS {
                PresentationInterval: D3DPRESENT_INTERVAL_IMMEDIATE as u32,
                ..exclusive
            }),
            primary(exclusive)
        );
    }

    #[test]
    fn a_refused_mode_retries_only_after_a_change() {
        let mut d = Display::new(
            Default::default(),
            Default::default(),
            crate::ColorDepth::Bits32,
        );
        let mode = Some((1366, 768, 100_000));
        d.select(false, mode);
        assert!(!d.dirty);
        d.select(true, mode);
        assert!(d.dirty);
        assert_eq!(d.request, Request::Mode(1366, 768, 100));
        d.dirty = false;
        d.select(true, mode);
        assert!(!d.dirty);
        d.select(true, None);
        assert!(d.dirty);
        assert_eq!(d.request, Request::Desktop);
        d.select(false, None);
        assert_eq!(d.request, Request::Windowed);
    }
}
