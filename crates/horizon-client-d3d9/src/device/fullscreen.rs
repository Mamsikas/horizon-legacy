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
    probed_color: crate::ColorDepth,
    // Only commit a format pair after the real chain and depth surface bind.
    // Windowed and exclusive drivers can accept different pairs.
    pub(super) windowed_fallback: (D3DFORMAT, D3DFORMAT),
    last_exclusive: Option<D3DPRESENT_PARAMETERS>,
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
            probed_color: color,
            windowed_fallback: (windowed.BackBufferFormat, windowed.AutoDepthStencilFormat),
            last_exclusive: None,
            request: Request::Windowed,
            dirty: false,
        }
    }

    fn select_color(&mut self, color: crate::ColorDepth) {
        if self.color != color {
            self.color = color;
            self.dirty = true;
        }
    }

    pub(super) fn accept(&mut self, params: D3DPRESENT_PARAMETERS) {
        if params.Windowed.as_bool() {
            self.windowed_fallback = (params.BackBufferFormat, params.AutoDepthStencilFormat);
            self.last_exclusive = None;
        } else {
            self.last_exclusive = Some(params);
        }
    }

    fn exclusive_formats(
        &self,
        width: u32,
        height: u32,
        hz: u32,
    ) -> Option<(D3DFORMAT, D3DFORMAT)> {
        self.last_exclusive
            .filter(|old| {
                old.BackBufferWidth == width
                    && old.BackBufferHeight == height
                    && old.FullScreen_RefreshRateInHz == hz
            })
            .map(|old| (old.BackBufferFormat, old.AutoDepthStencilFormat))
    }

    // After a failed Reset we may only retry Reset, so keep the fallback
    // ready. Restore just the pair, retaining the latest size and VSync.
    fn restore_formats(&mut self, params: &mut D3DPRESENT_PARAMETERS) -> bool {
        let fallback = if params.Windowed.as_bool() {
            self.windowed_fallback
        } else if let Some(formats) = self.exclusive_formats(
            params.BackBufferWidth,
            params.BackBufferHeight,
            params.FullScreen_RefreshRateInHz,
        ) {
            formats
        } else {
            return false;
        };
        if (params.BackBufferFormat, params.AutoDepthStencilFormat) == fallback {
            return false;
        }
        (params.BackBufferFormat, params.AutoDepthStencilFormat) = fallback;
        if params.Windowed.as_bool() {
            (
                self.windowed.BackBufferFormat,
                self.windowed.AutoDepthStencilFormat,
            ) = fallback;
        }
        true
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
    pub fn set_color_depth(&mut self, color: crate::ColorDepth) {
        self.display.select_color(color);
    }

    pub fn set_fullscreen(&mut self, exclusive: bool, preferred: Option<(u32, u32, u32)>) {
        self.display.select(exclusive, preferred);
    }

    /// The background limiter needs the last successful device mode even
    /// when Alt+Tab has temporarily detached the presentation surface.
    pub fn exclusive_active(&self) -> bool {
        !self.inner.primary.get().Windowed.as_bool()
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
            match presentation_formats::exclusive(d3d, width, height, hz, self.display.color) {
                Ok(formats) => formats,
                Err(e) => {
                    // A failed color probe alone should not kick the player out
                    // of a working exclusive mode on this adapter.
                    let Some((color, depth)) = self.display.exclusive_formats(width, height, hz)
                    else {
                        return Err(e);
                    };
                    log::warn!(
                        "D3D9 exclusive color change unavailable ({e}), keeping previous formats"
                    );
                    (color, depth, hz)
                }
            };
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

    fn select_windowed_color(&mut self) -> Result<()> {
        let d3d = &self.inner._d3d;
        if self.inner.primary.get().Windowed.as_bool() {
            // SAFETY: read the desktop only while the game does not own its mode.
            unsafe { d3d.GetAdapterDisplayMode(0, &mut self.display.desktop)? };
        }
        let (color, depth) =
            presentation_formats::choose(d3d, self.display.desktop.Format, self.display.color)?;
        self.display.windowed.BackBufferFormat = color;
        self.display.windowed.AutoDepthStencilFormat = depth;
        Ok(())
    }

    pub(super) fn retry_color(&mut self, error: &dyn std::fmt::Display) -> bool {
        if !self.display.restore_formats(&mut self.present) {
            return false;
        }
        log::warn!("D3D9 color change failed ({error}), restoring previous formats");
        self.surface_pending = true;
        true
    }

    pub(super) fn select_presentation(&mut self) {
        if self.display.dirty && !self.inner.reset_prepared.get() {
            // The startup window can still be hidden. Wait for focus without
            // blocking menu/loading draws or stealing the foreground.
            if self.display.request != Request::Windowed && !self.inner._window.has_focus() {
                return;
            }
            self.display.dirty = false;
            let previous = self.present;
            if self.display.probed_color != self.display.color {
                self.display.probed_color = self.display.color;
                if let Err(e) = self.select_windowed_color() {
                    log::warn!(
                        "D3D9 windowed color change unavailable ({e}), keeping previous formats"
                    );
                }
            }
            if self.display.request == Request::Windowed {
                self.present = self.display.windowed;
            } else {
                match self.exclusive_parameters() {
                    Ok(params) => self.present = params,
                    Err(e) => self.reject_exclusive(&e),
                }
            }
            self.surface_pending |= self.present != previous;
        }
        if self.surface_pending && self.inner.primary.get() != primary(self.present) {
            self.reset_pending = true;
        }
    }

    // A pack reload can retain the suspended renderer while the new owner
    // starts presenting. Neither owner may hold DEFAULT streams across Reset.
    pub fn release_frame_resources(&mut self) {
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
        self.clear_walk_indices();
        self.index_ring.reset();
    }

    pub(super) fn reset_presentation(&mut self) -> Result<bool> {
        if !self.present.Windowed.as_bool() && !self.inner._window.has_focus() {
            return Ok(false);
        }
        if !self.inner.reset_prepared.get() {
            self.release_frame_resources();
            self.detach_presentation();
            self.inner.stream_pages.release_all()?;
            // Other textures and static indices use MANAGED. The caller retains
            // CPU shadows to restore visible meshes after the mode switch.
            for handle in self.inner.default_meshes.borrow_mut().drain(..) {
                if let Some(buffer) = handle.upgrade() {
                    buffer.borrow_mut().take();
                }
            }
            self.inner.edit_mesh_bytes.set(0);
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
                Err(e) => {
                    if self.retry_color(&e) {
                        continue;
                    }
                    if self.present.Windowed.as_bool() {
                        return Err(e.into());
                    }
                    self.reject_exclusive(&e);
                }
            }
        }
        self.inner.reset_prepared.set(false);
        self.inner.primary.set(primary(self.present));
        self.reset_pending = false;
        self.lost = false;
        self.resets += 1;
        self.surface_pending = true;
        if was_exclusive || !self.present.Windowed.as_bool() {
            self.fit_fullscreen_window();
        }
        log::info!("D3D9 Reset completed");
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
    fn color_is_independent_of_the_requested_mode_and_does_not_retry_on_replay() {
        use crate::ColorDepth::{Bits16, Bits32};
        let mut d = Display::new(Default::default(), Default::default(), Bits32);
        let mode = Some((1366, 768, 60_000));
        d.select(true, mode);
        d.dirty = false;
        d.select_color(Bits16);
        assert!(d.dirty);
        assert_eq!(d.request, Request::Mode(1366, 768, 60));
        d.dirty = false;
        d.select_color(Bits16);
        d.select(true, mode);
        assert!(!d.dirty);
        d.select_color(Bits32);
        assert!(d.dirty);
    }

    #[test]
    fn a_saved_16_bit_choice_can_fall_back_before_the_first_real_surface() {
        let mut target = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(1),
            BackBufferFormat: D3DFMT_R5G6B5,
            AutoDepthStencilFormat: D3DFMT_D24X8,
            ..Default::default()
        };
        let mut d = Display::new(target, Default::default(), crate::ColorDepth::Bits16);
        d.windowed_fallback = (D3DFMT_X8R8G8B8, D3DFMT_D24X8);
        assert!(d.restore_formats(&mut target));
        assert_eq!(target.BackBufferFormat, D3DFMT_X8R8G8B8);
        d.accept(target);
        d.select_color(crate::ColorDepth::Bits16);
        assert!(!d.dirty);
        assert!(!d.restore_formats(&mut target));
    }

    #[test]
    fn failed_windowed_color_restores_only_the_last_bound_pair_once() {
        let window = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(1),
            BackBufferFormat: D3DFMT_X8R8G8B8,
            AutoDepthStencilFormat: D3DFMT_D24X8,
            ..Default::default()
        };
        let mut d = Display::new(window, Default::default(), crate::ColorDepth::Bits32);
        d.windowed = D3DPRESENT_PARAMETERS {
            BackBufferWidth: 1024,
            BackBufferHeight: 600,
            PresentationInterval: D3DPRESENT_INTERVAL_ONE as u32,
            BackBufferFormat: D3DFMT_R5G6B5,
            AutoDepthStencilFormat: D3DFMT_D16,
            ..window
        };
        let mut failed = d.windowed;
        assert!(d.restore_formats(&mut failed));
        assert_eq!(failed, d.windowed);
        assert_eq!(failed.BackBufferFormat, D3DFMT_X8R8G8B8);
        assert_eq!(failed.AutoDepthStencilFormat, D3DFMT_D24X8);
        assert_eq!(
            (failed.BackBufferWidth, failed.BackBufferHeight),
            (1024, 600)
        );
        assert_eq!(failed.PresentationInterval, D3DPRESENT_INTERVAL_ONE as u32);
        assert!(!d.restore_formats(&mut failed));

        // A later successful switch becomes the fallback for the reverse change.
        d.windowed.BackBufferFormat = D3DFMT_R5G6B5;
        d.accept(d.windowed);
        assert!(d.restore_formats(&mut failed));
        assert_eq!(failed.BackBufferFormat, D3DFMT_R5G6B5);
    }

    #[test]
    fn a_previous_exclusive_format_is_valid_only_in_the_same_mode() {
        let window = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(1),
            BackBufferFormat: D3DFMT_X8R8G8B8,
            ..Default::default()
        };
        let mut d = Display::new(window, Default::default(), crate::ColorDepth::Bits32);
        let exclusive = D3DPRESENT_PARAMETERS {
            Windowed: BOOL(0),
            BackBufferWidth: 1366,
            BackBufferHeight: 768,
            FullScreen_RefreshRateInHz: 60,
            BackBufferFormat: D3DFMT_R5G6B5,
            ..window
        };
        d.accept(exclusive);
        assert_eq!(d.exclusive_formats(1366, 768, 60).unwrap().0, D3DFMT_R5G6B5);
        assert_eq!(d.exclusive_formats(1280, 720, 60), None);
        assert_eq!(d.exclusive_formats(1366, 768, 75), None);
        let mut failed = D3DPRESENT_PARAMETERS {
            BackBufferFormat: D3DFMT_X8R8G8B8,
            FullScreen_RefreshRateInHz: 75,
            ..exclusive
        };
        assert!(!d.restore_formats(&mut failed));
        failed.FullScreen_RefreshRateInHz = 60;
        assert!(d.restore_formats(&mut failed));
        assert_eq!(failed, exclusive);
        assert!(!d.restore_formats(&mut failed));
        assert_eq!(d.windowed, window);
        d.accept(window);
        failed.BackBufferFormat = D3DFMT_X8R8G8B8;
        assert!(!d.restore_formats(&mut failed));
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
