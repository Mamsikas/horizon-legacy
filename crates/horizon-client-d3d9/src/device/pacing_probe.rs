//! Optional probes for dx9_pacing. No waits, flushes, screen copies or changes
//! to the swap chain. An event covers GPU work submitted *before* Present.
use super::{Device, composition::Composition, terrain_gpu};
use crate::pacing::{Cadence, MeshTimes};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D9::*;

pub(super) struct Probe {
    composition: Composition,
    display: String,
    pub(super) trace: Cadence,
    event: Option<IDirect3DQuery9>,
    issued: Option<(u64, Instant)>,
    frame: u64,
    failures: u32,
    samples: String,
}

impl Probe {
    #[inline]
    pub(super) fn vb_timer<'a>(
        probe: Option<&'a mut Self>,
        walk: Option<&'a mut MeshTimes>,
    ) -> impl FnMut() + 'a {
        // The two capture commands are mutually exclusive.
        MeshTimes::timer(
            walk.or_else(|| probe.map(|p| &mut p.trace.pending_vb)),
            Instant::now,
        )
    }

    fn new(device: &Device) -> Self {
        let display = device.presentation_info();
        // SAFETY: optional query on this device. Unsupported drivers keep CPU tracing.
        let event = unsafe { device.inner.device.CreateQuery(D3DQUERYTYPE_EVENT) }.ok();
        Self {
            composition: Composition::new(),
            display,
            trace: Cadence::default(),
            event,
            issued: None,
            frame: 0,
            failures: 0,
            samples: String::new(),
        }
    }
    pub(super) fn before_present(&mut self) {
        self.frame += 1;
        let Some(q) = &self.event else { return };
        if self.issued.is_none() && self.frame.is_multiple_of(11) {
            // SAFETY: one event can be pending. Never reissue before completion.
            if unsafe { q.Issue(D3DISSUE_END) }.is_ok() {
                self.issued = Some((self.frame, Instant::now()));
            } else {
                self.fail_event();
            }
        }
    }
    fn fail_event(&mut self) {
        self.issued = None;
        self.event = None;
        self.failures += 1;
    }
    pub(super) fn after_present(&mut self, started: Instant, ended: u64) {
        use std::fmt::Write;
        let returned = Instant::now();
        self.trace.present(
            returned,
            returned.duration_since(started).as_micros() as u64,
            ended,
        );
        let (Some(q), Some((first, at))) = (&self.event, self.issued) else {
            return;
        };
        let age = self.frame - first;
        // The first observed completion gives an upper bound, quantized to
        // return intervals. It cannot identify when a swap was displayed.
        match terrain_gpu::read::<i32>(q) {
            Ok(Some(done)) if done != 0 => {
                let _ = write!(self.samples, "{first},{age},{};", at.elapsed().as_micros());
                self.issued = None;
            }
            Ok(_) if age < 120 => (),
            _ => self.fail_event(),
        }
    }
}

impl Device {
    /// CPU only on both VP paths. There are no query objects to recreate
    /// after Reset, and already measured work still belongs to this block.
    pub fn set_walk_trace(&mut self, enabled: bool) {
        self.walk_vb = enabled.then(MeshTimes::default);
    }
    pub fn walk_vb_totals(&self) -> Option<[u64; 4]> {
        self.walk_vb.as_ref().map(MeshTimes::micros)
    }
    pub fn take_walk_vb(&mut self) -> Option<[u64; 4]> {
        self.walk_vb.as_mut().map(MeshTimes::take)
    }

    pub fn record_pacing_frame(
        &mut self,
        eye: [f64; 3],
        angles: [f32; 2],
        tick: [f32; 2],
        upload: Duration,
        encode: Duration,
    ) {
        if let Some(p) = &mut self.pacing {
            p.trace.view(eye, angles, tick);
            p.trace.work(upload, encode, self.mesh_uploads);
        }
    }
    pub fn take_pacing(&mut self, enable: bool) -> Option<String> {
        if self.lost || self.inner.reset_prepared.get() {
            self.pacing = None;
            return Some("chain=lost event=unavailable".into());
        }
        let enable = enable && !self.caps.software_vertices;
        if self.pacing.is_none() && enable {
            self.pacing = Some(Box::new(Probe::new(self)));
        }
        let p = self.pacing.as_mut()?;
        let dwm_start = Instant::now();
        let dwm = p.composition.sample(self.present.hDeviceWindow);
        let dwm_cost = dwm_start.elapsed().as_micros();
        let status = if p.failures > 0 {
            "failed"
        } else if p.event.is_some() {
            "ready"
        } else {
            "unsupported"
        };
        let line = format!(
            "{} {dwm} dwm_poll_us={dwm_cost} event={status} pending={} done={} seq={} {}",
            p.display,
            p.issued.is_some(),
            p.samples,
            p.frame,
            p.trace.take()
        );
        p.samples.clear();
        if !enable {
            self.pacing = None;
        }
        Some(line)
    }
}
