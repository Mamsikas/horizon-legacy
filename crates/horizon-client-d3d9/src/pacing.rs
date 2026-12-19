//! CPU-side pacing of successful Present calls. Never infer scanout from a return.
use std::{fmt::Write, time::Instant};

#[derive(Default)]
pub(crate) struct Cadence {
    last: Option<Instant>,
    last_view: Option<([f64; 3], [f32; 2], [f32; 2])>,
    frames: Vec<Sample>,
}

struct Sample {
    interval: Option<u64>,
    call: u64,
    end_scene: u64,
    changes: u8,
    turn: f32,
}

impl Cadence {
    pub fn present(&mut self, returned: Instant, call: u64, end_scene: u64) {
        let interval = self
            .last
            .replace(returned)
            .map(|prev| returned.duration_since(prev).as_micros() as u64);
        self.frames.push(Sample {
            interval,
            call,
            end_scene,
            changes: 0,
            turn: 0.0,
        });
    }

    pub fn view(&mut self, eye: [f64; 3], angles: [f32; 2], tick: [f32; 2]) {
        if let Some(frame) = self.frames.last_mut()
            && let Some((p, a, t)) = self.last_view.replace((eye, angles, tick))
        {
            let yaw = (angles[0] - a[0] + 180.0).rem_euclid(360.) - 180.;
            frame.turn = yaw.hypot(angles[1] - a[1]);
            frame.changes = 1
                | (u8::from(p != eye) << 1)
                | (u8::from(a != angles) << 2)
                | (u8::from(t[0] != tick[0]) << 3)
                | (u8::from(t[1] != tick[1]) << 4);
        }
    }

    pub fn take(&mut self) -> String {
        // Preserve order to expose alternating long/short frames and repeated
        // camera poses. Only record differences, never absolute coordinates.
        let mut result = format!("presents={} trace=", self.frames.len());
        for f in self.frames.drain(..) {
            let _ = write!(
                result,
                "{},{},{},{},{};",
                f.interval.unwrap_or(0),
                f.call,
                f.end_scene,
                f.changes,
                (f.turn * 10000.).round() as u32
            );
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn trace_preserves_cross_window_gaps_ticks_and_wrapped_yaw() {
        let mut trace = Cadence::default();
        let t = Instant::now();
        trace.present(t, 550, 21);
        trace.view([0.; 3], [179., 2.], [1., 0.5]);
        assert_eq!(trace.take(), "presents=1 trace=0,550,21,0,0;");
        trace.present(t + Duration::from_micros(8300), 400, 50);
        trace.view([0.; 3], [-179., 2.], [1., 0.75]);
        trace.present(t + Duration::from_micros(49300), 39750, 40);
        trace.view([0.; 3], [-179., 2.], [2., 0.75]);
        assert_eq!(
            trace.take(),
            "presents=2 trace=8300,400,50,21,20000;41000,39750,40,9,0;"
        );
        assert_eq!(trace.take(), "presents=0 trace=");
    }
}
