//! Manual, one arm per capture. Store relative distance only and registry IDs,
//! never player names, absolute coordinates or stack data.
use super::{ClientPerf, Range, Scene, Work, Write};
use horizon_client::renderer::MobSample;

const FIELDS: &str = "gap_us,shown,width,height,mobs,mob_vertices,nearest_type,nearest_mm,input,eligible,unknown,skipped,projected,in_px,skip_px,probe_us,filter_us,dynamic_us,dynamic_draws,batch_vertices,encode_us,end_scene_us,present_us,present_cpu_us";
const ROWS: usize = 64;

pub(super) struct Trial {
    skip: bool,
    last: f64,
    count: usize,
    missing: usize,
    types: Vec<String>,
    nearest: Option<(usize, f64)>,
    rows: Vec<[u64; 24]>,
}

impl Scene {
    pub(in crate::game) fn start_mob_trial(
        &mut self,
        perf: &mut ClientPerf,
        now: f64,
        skip: bool,
        settings: &str,
    ) {
        let arm = if skip { 'B' } else { 'A' };
        perf.mark(
            now,
            &format!("DX9 mob start v=1 arm={arm} projection_step=4 {settings} fields={FIELDS}"),
        );
        self.trial = Some(Trial {
            skip,
            last: now,
            count: 0,
            missing: 0,
            types: Vec::new(),
            nearest: None,
            rows: Vec::with_capacity(ROWS),
        });
    }

    pub(in crate::game) fn mob_request(&self) -> Option<(bool, bool, Range<usize>)> {
        let trial = self.trial.as_ref()?;
        self.active.then(|| {
            (
                trial.skip,
                trial.count.is_multiple_of(4),
                self.mob_range.clone(),
            )
        })
    }

    pub(in crate::game) fn mob_trial_active(&self) -> bool {
        self.trial.is_some()
    }

    pub(in crate::game) fn note_mob(&mut self, id: &str, x: f64, z: f64) {
        let Some(trial) = &mut self.trial else { return };
        let squared = x * x + z * z;
        if trial.nearest.is_some_and(|(_, d)| d <= squared) || !squared.is_finite() {
            return;
        }
        let index = if let Some(i) = trial.types.iter().position(|s| s == id) {
            i + 1
        } else if trial.types.len() < 128
            && id.len() <= 192
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-:/".contains(&b))
        {
            trial.types.push(id.to_owned());
            trial.types.len()
        } else {
            0
        };
        trial.nearest = Some((index, squared));
    }
}

impl Trial {
    pub(super) fn begin_frame(&mut self) {
        self.nearest = None;
    }

    pub(super) fn record(&mut self, now: f64, w: &Work, sample: Option<MobSample>) {
        let Some(s) = sample else {
            self.missing += 1;
            return;
        };
        let (kind, dist) = self.nearest.unwrap_or_default();
        let gap = ((now - self.last) * 1e6).round() as u64;
        self.last = now;
        self.count += 1;
        self.rows.push([
            gap,
            u64::from(s.shown),
            u64::from(s.size[0]),
            u64::from(s.size[1]),
            w.mob_sent,
            w.mob_vertices,
            kind as u64,
            (dist.sqrt() * 1000.).round() as u64,
            s.input as u64,
            s.eligible as u64,
            s.unknown as u64,
            s.skipped as u64,
            u64::from(s.projected),
            s.input_px,
            s.skipped_px,
            s.probe_us,
            s.filter_us,
            s.dynamic_us,
            s.dynamic_draws,
            s.batch_vertices as u64,
            s.encode_us,
            s.times.end_scene_us,
            s.times.present_us,
            s.times.present_cpu_us.unwrap_or(u64::MAX),
        ]);
    }

    pub(super) fn flush(&mut self, perf: &mut ClientPerf, now: f64, end: bool) {
        let arm = if self.skip { 'B' } else { 'A' };
        if !self.rows.is_empty() && (self.rows.len() >= ROWS || end) {
            let mut buf = format!(
                "DX9 mob frames v=1 arm={arm} first={} samples=",
                self.count - self.rows.len()
            );
            buf.reserve(self.rows.len() * 112);
            for row in self.rows.drain(..) {
                for n in row {
                    let _ = write!(buf, "{n},");
                }
                buf.pop();
                buf.push(';');
            }
            perf.mark(now, &buf);
        }
        if end {
            let types = self.types.join(",");
            perf.mark(
                now,
                &format!(
                    "DX9 mob stop v=1 arm={arm} frames={} missing={} types={types}",
                    self.count, self.missing
                ),
            );
        }
    }
}
