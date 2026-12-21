//! CPU-side pacing of successful Present calls. Never infer scanout from a return.
use std::{
    fmt::Write,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Cadence {
    last: Option<Instant>,
    last_view: Option<([f64; 3], [f32; 2], [f32; 2])>,
    pub(crate) pending_vb: MeshTimes,
    frames: Vec<Sample>,
}

struct Sample {
    interval: Option<u64>,
    call: u64,
    end_scene: u64,
    changes: u8,
    turn: f32,
    upload_us: u64,
    encode_us: u64,
    mesh_bytes: u64,
    vb_us: [u64; 4],
}

/// Time all immutable mesh VBs before BeginScene and inside draw submission.
/// Pacing drains this at Present. Walk reads running totals until a block ends.
#[derive(Default)]
pub(crate) struct MeshTimes([Duration; 4]);

impl MeshTimes {
    pub fn micros(&self) -> [u64; 4] {
        self.0.map(|t| t.as_micros() as u64)
    }

    pub fn take(&mut self) -> [u64; 4] {
        std::mem::take(self).micros()
    }

    // Time create, lock, copy and unlock in order, accumulating before rounding.
    pub fn timer<'a>(
        trace: Option<&'a mut Self>,
        mut clock: impl FnMut() -> Instant + 'a,
    ) -> impl FnMut() + 'a {
        let mut timer = trace.map(|t| (clock(), t.0.iter_mut()));
        move || {
            if let Some((start, laps)) = &mut timer
                && let Some(lap) = laps.next()
            {
                let now = clock();
                *lap += now.duration_since(*start);
                *start = now;
            }
        }
    }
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
            upload_us: 0,
            encode_us: 0,
            mesh_bytes: 0,
            vb_us: self.pending_vb.take(),
        });
    }

    pub fn work(&mut self, upload: Duration, encode: Duration, mesh_bytes: u64) {
        if let Some(f) = self.frames.last_mut() {
            f.upload_us = upload.as_micros() as u64;
            f.encode_us = encode.as_micros() as u64;
            f.mesh_bytes = mesh_bytes;
        }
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
        // Both streams have one entry per successful Present. The four VB
        // laps overlap the upload or encode interval that performed the work.
        let mut result = String::from("work=");
        for f in &self.frames {
            let [create, lock, copy, unlock] = f.vb_us;
            let _ = write!(
                result,
                "{},{},{},{create},{lock},{copy},{unlock};",
                f.upload_us, f.encode_us, f.mesh_bytes
            );
        }
        let _ = write!(result, " presents={} trace=", self.frames.len());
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
    #[test]
    fn trace_preserves_cross_window_gaps_ticks_and_wrapped_yaw() {
        let mut trace = Cadence::default();
        let t = Instant::now();
        trace.present(t, 550, 21);
        trace.view([0.; 3], [179., 2.], [1., 0.5]);
        assert_eq!(
            trace.take(),
            "work=0,0,0,0,0,0,0; presents=1 trace=0,550,21,0,0;"
        );
        trace.present(t + Duration::from_micros(8300), 400, 50);
        trace.view([0.; 3], [-179., 2.], [1., 0.75]);
        trace.present(t + Duration::from_micros(49300), 39750, 40);
        trace.view([0.; 3], [-179., 2.], [2., 0.75]);
        assert_eq!(
            trace.take(),
            "work=0,0,0,0,0,0,0;0,0,0,0,0,0,0; presents=2 trace=8300,400,50,21,20000;41000,39750,40,9,0;"
        );
        assert_eq!(trace.take(), "work= presents=0 trace=");
    }

    fn simulate_mesh_upload(times: &mut MeshTimes) {
        let t = Instant::now();
        let mut stamps = [0, 500, 2000, 4500, 8000].into_iter();
        let mut lap = MeshTimes::timer(Some(times), || {
            t + Duration::from_nanos(stamps.next().unwrap())
        });
        for _ in 0..4 {
            lap();
        }
    }

    #[test]
    fn work_tracks_the_first_pose_and_sums_each_vb_step_until_present() {
        let mut trace = Cadence::default();
        let t = Instant::now();
        simulate_mesh_upload(&mut trace.pending_vb);
        simulate_mesh_upload(&mut trace.pending_vb);
        trace.present(t, 100, 1);
        trace.work(Duration::from_micros(33), Duration::from_micros(85), 8192);
        trace.present(t + Duration::from_micros(8000), 200, 2);
        trace.work(Duration::ZERO, Duration::from_micros(6000), 0);
        assert_eq!(
            trace.take(),
            "work=33,85,8192,1,3,5,7;0,6000,0,0,0,0,0; presents=2 trace=0,100,1,0,0;8000,200,2,0,0;"
        );
    }

    #[test]
    fn walk_totals_are_monotone_until_the_block_is_drained() {
        let mut totals = MeshTimes::default();
        simulate_mesh_upload(&mut totals);
        assert_eq!(totals.micros(), [0, 1, 2, 3]);
        simulate_mesh_upload(&mut totals);
        assert_eq!(totals.micros(), [1, 3, 5, 7]);
        assert_eq!(totals.take(), [1, 3, 5, 7]);
        assert_eq!(totals.micros(), [0; 4]);
    }

    #[test]
    fn disabled_vb_timer_never_reads_the_clock() {
        let mut lap = MeshTimes::timer(None, || panic!("unexpected clock read"));
        for _ in 0..4 {
            lap();
        }
    }
}
