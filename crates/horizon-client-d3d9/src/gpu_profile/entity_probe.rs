//! Only active during warehouse_check diagnostics. Sample every 16th frame.
//! Read queries without a flush. Defer pending results to later frames.
use super::*;
use crate::SubmitPass;

#[derive(Default, Clone, Copy)]
pub struct EntitySample {
    pub end_scene_ns: u64,
    pub present_call_ns: u64,
    pub present_cpu_ns: u64,
    pub present_cpu_n: u64,
    pub gpu_issued: u64,
    pub gpu_ready: u64,
    pub gpu_frame_ns: u64,
    pub gpu_entity_n: u64,
    pub gpu_entity_ns: u64,
    pub gpu_bad: u64,
    pub gpu_unsupported: u64,
    pub event_issued: u64,
    pub event_n: u64,
    pub event_pending: u64,
    pub event_later: u64,
    pub event_bad: u64,
}

pub(crate) struct Probe {
    pub(crate) sample: EntitySample,
    pub(crate) measuring: bool,
    was_measuring: bool,
    frame: u64,
    stamps: Option<Queries>,
    event: Option<Queries>,
    active: bool,
    marks: u8,
    waiting: Option<u64>,
    check_event: bool,
}

impl Probe {
    pub(crate) fn new(device: &IDirect3DDevice9) -> Self {
        // SAFETY: optional query on the device's owner thread.
        let event = unsafe { device.CreateQuery(D3DQUERYTYPE_EVENT) }
            .ok()
            .map(Queries::Event);
        Self {
            sample: EntitySample::default(),
            measuring: false,
            was_measuring: false,
            frame: 0,
            stamps: Queries::timestamps(device).ok(),
            event,
            active: false,
            marks: 0,
            waiting: None,
            check_event: false,
        }
    }

    pub(crate) fn begin(&mut self) {
        self.sample = EntitySample::default();
        // Warm up query creation, then sample only measured frames. A late
        // result must never be attributed to the next arm.
        if !self.measuring {
            self.was_measuring = false;
            return;
        }
        if !self.was_measuring {
            self.frame = 0;
            self.waiting = None;
            self.check_event = false;
            self.was_measuring = true;
        }
        self.frame += 1;
        if self.check_event {
            self.poll_event(false);
        }
        if let Some(first) = self.waiting
            && self.frame - first >= 2
        {
            self.poll_timestamps(first);
        }
        if !self.frame.is_multiple_of(16) {
            return;
        }
        if let Some(q) = &self.stamps {
            if self.waiting.is_none() {
                self.active = q.begin().is_ok();
                self.marks = 0;
                if !self.active {
                    self.sample.gpu_bad += 1;
                    self.stamps = None;
                }
            }
        } else {
            self.sample.gpu_unsupported = 1;
        }
    }

    pub(crate) fn pass(&mut self, pass: SubmitPass) {
        if !self.active {
            return;
        }
        // Reuse the optional pair of inner timestamps for the opaque
        // entity interval (after solid and before translucent terrain).
        if let Some(Queries::Timestamps {
            solid_first,
            solid_last,
            ..
        }) = &self.stamps
        {
            let q = match (self.marks, pass) {
                (0, SubmitPass::DynamicEntities) => solid_first,
                (1, SubmitPass::Translucent) => solid_last,
                _ => return,
            };
            if issue(q, D3DISSUE_END).is_ok() {
                self.marks += 1;
            }
        }
    }

    pub(crate) fn end(&mut self) {
        if !self.measuring || !self.frame.is_multiple_of(16) {
            return;
        }
        if self.active {
            self.active = false;
            if self.stamps.as_ref().is_some_and(|q| q.end().is_ok()) {
                self.waiting = Some(self.frame);
                self.sample.gpu_issued = 1;
            } else {
                self.sample.gpu_bad += 1;
                self.stamps = None;
            }
        }
        if let Some(q) = &self.event {
            if q.end().is_ok() {
                self.sample.event_issued = 1;
            } else {
                self.sample.event_bad = 1;
                self.event = None;
            }
        }
    }

    pub(crate) fn after_present(&mut self) {
        if self.sample.event_issued == 1 {
            self.poll_event(true);
        }
    }

    fn poll_event(&mut self, immediate: bool) {
        self.check_event = false;
        let Some(q) = &self.event else { return };
        match q.read(false) {
            Ok(value) => {
                if immediate {
                    self.sample.event_n = 1;
                    self.sample.event_pending = u64::from(value.is_none());
                    self.check_event = value.is_none();
                } else {
                    self.sample.event_later = u64::from(value.is_none());
                }
            }
            Err(_) => {
                self.sample.event_bad += 1;
                self.event = None;
            }
        }
    }

    fn poll_timestamps(&mut self, first: u64) {
        let Some(q) = &self.stamps else { return };
        match q.read(self.marks == 2) {
            Ok(Some(Sample::Timestamp { frame_ms, solid_ms })) => {
                self.sample.gpu_ready = 1;
                self.sample.gpu_frame_ns = (frame_ms * 1e6) as u64;
                if let Some(ms) = solid_ms.filter(|&ms| ms <= frame_ms) {
                    self.sample.gpu_entity_n = 1;
                    self.sample.gpu_entity_ns = (ms * 1e6) as u64;
                }
            }
            Ok(None) if self.frame - first < 64 => return,
            Ok(Some(Sample::Disjoint)) => self.sample.gpu_bad += 1,
            _ => {
                self.sample.gpu_bad += 1;
                self.stamps = None;
            }
        }
        self.waiting = None;
    }
}
