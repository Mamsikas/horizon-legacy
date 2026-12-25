//! Compare at one viewpoint. Five paths in balanced windows, then a separate
//! queue diagnostic. Only relative distance and registry IDs are recorded.
use super::{ClientPerf, Scene, Work, Write};
use MobArm::*;
use horizon_client::renderer::{MobArm, MobRequest, MobSample};

pub(in crate::game) const MOB_COMMANDS: [&str; 6] =
    ["mob_a", "mob_b", "mob_c", "mob_d", "mob_e", "mob_compare"];
const ARMS: [MobArm; 5] = [Baseline, Empty, Fog, Both, Binary];
// Two forward/reverse pairs. Every arm has the same mean position.
const ORDER: [usize; 20] = [0, 1, 2, 3, 4, 4, 3, 2, 1, 0, 2, 4, 0, 3, 1, 1, 3, 0, 4, 2];
const SLOT_US: u64 = 1_500_000;
const COMPARE_US: u64 = SLOT_US * ORDER.len() as u64;
pub(in crate::game) const COMPARE_SECONDS: u32 =
    (COMPARE_US / 1_000_000) as u32 + ARMS.len() as u32;
const FIELDS: &str = "gap_us,shown,width,height,mobs,mob_vertices,nearest_type,nearest_mm,input,eligible,unknown,skipped,projected,in_px,skip_px,probe_us,filter_us,dynamic_us,dynamic_draws,batch_vertices,encode_us,end_scene_us,present_us,present_cpu_us,arm,slot,age_us,steady,unfogged,no_blend,plain_px,binary_px,fog_available,env_start_bits,distance_start_bits,fence_status,prior_us,empty_us,tail_us";
const ROWS: usize = 64;

#[derive(Clone, Copy)]
struct Window {
    arm: MobArm,
    slot: u64,
    age: u64,
    steady: bool,
    event: Option<u64>,
}

fn select(manual: Option<MobArm>, elapsed: u64) -> Window {
    if let Some(arm) = manual {
        return Window {
            arm,
            slot: 0,
            age: elapsed,
            steady: true,
            event: None,
        };
    }
    if elapsed < COMPARE_US {
        let slot = elapsed / SLOT_US;
        let age = elapsed % SLOT_US;
        return Window {
            arm: ARMS[ORDER[slot as usize]],
            slot,
            age,
            steady: age >= 300_000,
            event: None,
        };
    }
    // No forced completion during the throughput windows. At most three
    // isolated samples per arm in the final five seconds, even at high FPS.
    let t = elapsed - COMPARE_US;
    let i = t / 1_000_000;
    let age = t % 1_000_000;
    let key =
        (i < 5 && (100_000..1_000_000).contains(&age)).then(|| i * 3 + (age - 100_000) / 300_000);
    Window {
        arm: ARMS[i.min(4) as usize],
        slot: ORDER.len() as u64 + i,
        age,
        steady: false,
        event: key,
    }
}

pub(super) struct Trial {
    manual: Option<MobArm>,
    label: &'static str,
    started: f64,
    last: f64,
    count: usize,
    missing: usize,
    types: Vec<String>,
    nearest: Option<(usize, f64)>,
    rows: Vec<[u64; 39]>,
    last_event: Option<u64>,
    unavailable: bool,
}

impl Scene {
    pub(in crate::game) fn start_mob_trial(
        &mut self,
        perf: &mut ClientPerf,
        now: f64,
        mode: &str,
        settings: &str,
    ) {
        let i = MOB_COMMANDS.iter().position(|m| *m == mode).unwrap();
        let label = ["A", "B", "C", "D", "E", "compare"][i];
        perf.mark(now,&format!("DX9 mob start v=2 arm={label} arms=A:stock,B:empty,C:fog,D:empty+fog,E:empty+fog+binary projection_step=4 {settings} fields={FIELDS}"));
        self.trial = Some(Trial {
            manual: ARMS.get(i).copied(),
            label,
            started: now,
            last: now,
            count: 0,
            missing: 0,
            types: Vec::new(),
            nearest: None,
            rows: Vec::with_capacity(ROWS),
            last_event: None,
            unavailable: false,
        });
    }

    pub(in crate::game) fn mob_request(&self) -> Option<MobRequest> {
        let t = self.trial.as_ref()?;
        let w = t.window();
        let fence = !t.unavailable && w.event.is_some() && t.last_event != w.event;
        self.active.then_some(MobRequest {
            arm: w.arm,
            project: t.count.is_multiple_of(4) || fence,
            fence,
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
    fn window(&self) -> Window {
        select(
            self.manual,
            ((self.last - self.started) * 1e6).round() as u64,
        )
    }
    pub(super) fn begin_frame(&mut self) {
        self.nearest = None;
    }

    pub(super) fn record(&mut self, now: f64, w: &Work, sample: Option<MobSample>) {
        let wslot = self.window();
        let Some(s) = sample else {
            self.missing += 1;
            self.last = now;
            return;
        };
        let (kind, dist) = self.nearest.unwrap_or_default();
        let gap = ((now - self.last) * 1e6).round() as u64;
        self.last = now;
        self.count += 1;
        if s.fence_status != 0 {
            self.last_event = wslot.event;
            // Give up on unsupported queries or a timeout for the rest of the capture.
            self.unavailable = s.fence_status != 5;
        }
        let fog = s.fog_start.unwrap_or([f32::NAN; 2]);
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
            wslot.arm as u64,
            wslot.slot,
            wslot.age,
            u64::from(wslot.steady),
            s.unfogged as u64,
            s.no_blend as u64,
            s.plain_px,
            s.binary_px,
            u64::from(s.fog_available),
            u64::from(fog[0].to_bits()),
            u64::from(fog[1].to_bits()),
            u64::from(s.fence_status),
            s.prior_us,
            s.empty_us,
            s.tail_us,
        ]);
    }

    pub(super) fn flush(&mut self, perf: &mut ClientPerf, now: f64, end: bool) {
        let arm = self.label;
        if !self.rows.is_empty() && (self.rows.len() >= ROWS || end) {
            let mut buf = format!(
                "DX9 mob frames v=2 arm={arm} first={} samples=",
                self.count - self.rows.len()
            );
            buf.reserve(self.rows.len() * 176);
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
                    "DX9 mob stop v=2 arm={arm} frames={} missing={} types={types}",
                    self.count, self.missing
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equal_time_and_order_with_no_fence_in_the_timed_windows() {
        assert_eq!(FIELDS.split(',').count(), 39);
        assert_eq!(COMPARE_SECONDS, 35);
        let mut counts = [0; 5];
        let mut order = [0; 5];
        let mut keys = std::collections::BTreeSet::new();
        for ms in 0..COMPARE_SECONDS as u64 * 1000 {
            let w = select(None, ms * 1000);
            if ms < 30_000 {
                assert!(w.event.is_none());
                if w.steady {
                    counts[w.arm as usize] += 1;
                    order[w.arm as usize] += w.slot;
                }
            } else {
                assert!(!w.steady);
                if let Some(k) = w.event {
                    assert_eq!(k / 3, w.arm as u64);
                    keys.insert(k);
                }
            }
        }
        assert_eq!(counts, [4800; 5]);
        assert_eq!(order, [45600; 5]);
        assert_eq!(keys.len(), 15);
        for arm in ARMS {
            let w = select(Some(arm), 36_000_000);
            assert_eq!(w.arm, arm);
            assert!(w.steady && w.event.is_none());
        }
    }
}
