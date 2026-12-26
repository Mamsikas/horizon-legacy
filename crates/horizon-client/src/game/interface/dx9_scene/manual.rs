//! Compare at one viewpoint. Stock and shared paths in balanced windows, then a separate
//! queue diagnostic. Only relative distance and registry IDs are recorded.
use super::{ClientPerf, Scene, Work, Write};
use MobArm::*;
use horizon_client::renderer::{MobArm, MobRequest, MobSample};

pub(in crate::game) const MOB_COMMANDS: [&str; 3] = ["mob_a", "mob_g", "mob_compare"];
// AGGA GAAG gives both arms equal time and mean position in each cycle.
// Preserve the original arm IDs (0 and 6) in the recorded rows.
const CYCLE: [MobArm; 8] = [
    Baseline, Shared, Shared, Baseline, Shared, Baseline, Baseline, Shared,
];
const SLOTS: u64 = 3 * CYCLE.len() as u64;
const DIAGNOSTIC: [MobArm; 2] = [Shared, Baseline];
const SLOT_US: u64 = 5_000_000;
const COMPARE_US: u64 = SLOT_US * SLOTS;
pub(in crate::game) const COMPARE_SECONDS: u32 =
    (COMPARE_US / 1_000_000) as u32 + DIAGNOSTIC.len() as u32;
// In v5 A skips the eligibility scan. Its eligible=0 means unmeasured.
const FIELDS: &str = "gap_us,shown,width,height,mobs,mob_vertices,nearest_type,nearest_mm,input,eligible,unknown,skipped,projected,in_px,skip_px,probe_us,filter_us,dynamic_us,dynamic_draws,batch_vertices,encode_us,end_scene_us,present_us,present_cpu_us,arm,slot,age_us,steady,unfogged,no_blend,plain_px,binary_px,fog_available,env_start_bits,distance_start_bits,fence_status,prior_us,empty_us,tail_us,checked,layouts,layout_hits,reused";
const ROWS: usize = 64;

#[derive(Clone, Copy)]
struct Window {
    arm: MobArm,
    slot: u64,
    age: u64,
    steady: bool,
    event: Option<u64>,
}

impl Window {
    fn request(self, next_event: u64) -> MobRequest {
        let fence = self.event.is_some_and(|key| key >= next_event);
        MobRequest {
            arm: self.arm,
            project: fence,
            fence,
        }
    }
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
            arm: CYCLE[slot as usize % CYCLE.len()],
            slot,
            age,
            steady: age >= 400_000,
            event: None,
        };
    }
    // No forced completion during the throughput windows. At most three
    // isolated samples per arm in the final two seconds, even at high FPS.
    let t = elapsed - COMPARE_US;
    let i = t / 1_000_000;
    let age = t % 1_000_000;
    let arm = DIAGNOSTIC.get(i as usize).copied();
    let key = (arm.is_some() && age >= 100_000).then(|| i * 3 + (age - 100_000) / 300_000);
    Window {
        arm: arm.unwrap_or(Baseline),
        slot: SLOTS + i,
        age,
        steady: false,
        event: key,
    }
}

// Diagnostic keys increase over the capture. A timeout skips the other
// markers in this arm. Device or API errors end all queue diagnostics.
fn next_event(key: u64, status: u8) -> u64 {
    match status {
        5 => key + 1,
        12..=14 => (key / 3 + 1) * 3,
        _ => u64::MAX,
    }
}

// Index zero counts unrecognised or excess IDs. Only committed rows contribute
// to totals so they can be cross-checked against the recorded mob counts.
struct Submissions {
    types: Vec<String>,
    frame: Vec<u64>,
    totals: Vec<u64>,
}
impl Submissions {
    fn new() -> Self {
        Self {
            types: Vec::new(),
            frame: vec![0],
            totals: vec![0],
        }
    }

    fn note(&mut self, id: &str) -> usize {
        let index = if let Some(i) = self.types.iter().position(|s| s == id) {
            i + 1
        } else if self.types.len() < 128
            && (1..=192).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-:/".contains(&b))
        {
            self.types.push(id.to_owned());
            self.frame.push(0);
            self.totals.push(0);
            self.types.len()
        } else {
            0
        };
        self.frame[index] += 1;
        index
    }

    fn commit(&mut self) {
        for (total, n) in self.totals.iter_mut().zip(&self.frame) {
            *total += *n;
        }
    }
}

pub(super) struct Trial {
    manual: Option<MobArm>,
    label: &'static str,
    started: f64,
    last: f64,
    count: usize,
    missing: usize,
    submitted: Submissions,
    nearest: Option<(usize, f64)>,
    rows: Vec<[u64; 43]>,
    next_event: u64,
}

impl Scene {
    pub(in crate::game) fn start_mob_trial(
        &mut self,
        perf: &mut ClientPerf,
        now: f64,
        mode: &str,
        settings: &str,
    ) {
        let (manual, label) = match mode {
            "mob_a" => (Some(Baseline), "A"),
            "mob_g" => (Some(Shared), "G"),
            "mob_compare" => (None, "compare"),
            _ => unreachable!("unregistered mob command"),
        };
        perf.mark(
            now,
            &format!(
                "DX9 mob start v=5 arm={label} arms=A:stock,G:shared projection=fence_only eligible_A=unmeasured {settings} fields={FIELDS}"
            ),
        );
        self.trial = Some(Trial {
            manual,
            label,
            started: now,
            last: now,
            count: 0,
            missing: 0,
            submitted: Submissions::new(),
            nearest: None,
            rows: Vec::with_capacity(ROWS),
            next_event: 0,
        });
    }

    pub(in crate::game) fn mob_request(&self) -> Option<MobRequest> {
        let t = self.trial.as_ref()?;
        self.active.then(|| t.window().request(t.next_event))
    }

    pub(in crate::game) fn mob_trial_active(&self) -> bool {
        self.trial.is_some()
    }

    pub(in crate::game) fn note_mob(&mut self, id: &str, x: f64, z: f64) {
        let Some(trial) = &mut self.trial else { return };
        let index = trial.submitted.note(id);
        let squared = x * x + z * z;
        if trial.nearest.is_some_and(|(_, d)| d <= squared) || !squared.is_finite() {
            return;
        }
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
        self.submitted.frame.fill(0);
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
        self.submitted.commit();
        if s.fence_status != 0
            && let Some(key) = wslot.event
        {
            self.next_event = next_event(key, s.fence_status);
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
            s.checked as u64,
            s.layouts as u64,
            s.layout_hits as u64,
            s.reused as u64,
        ]);
    }

    pub(super) fn flush(&mut self, perf: &mut ClientPerf, now: f64, end: bool) {
        let arm = self.label;
        if !self.rows.is_empty() && (self.rows.len() >= ROWS || end) {
            let mut buf = format!(
                "DX9 mob frames v=5 arm={arm} first={} samples=",
                self.count - self.rows.len()
            );
            buf.reserve(self.rows.len() * 196);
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
            let types = self.submitted.types.join(",");
            let counts = self.submitted.totals[1..]
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let other = self.submitted.totals[0];
            perf.mark(
                now,
                &format!(
                    "DX9 mob stop v=5 arm={arm} frames={} missing={} submitted={counts} submitted_other={other} types={types}",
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
    fn balanced_windows_keep_diagnostics_out_of_throughput_samples() {
        assert_eq!(FIELDS.split(',').count(), 43);
        assert!(FIELDS.ends_with(",checked,layouts,layout_hits,reused"));
        assert_eq!(COMPARE_SECONDS, 122);
        let mut schedule = String::new();
        let mut counts = [0; 7];
        let mut order = [0; 7];
        let mut diagnostics = Vec::new();
        let mut next = 0;
        for ms in 0..COMPARE_SECONDS as u64 * 1000 {
            let w = select(None, ms * 1000);
            let r = w.request(next);
            assert_eq!(r.project, r.fence);
            if ms < 120_000 {
                assert!(!r.fence);
                assert_eq!(w.steady, ms % 5000 >= 400);
                if ms.is_multiple_of(5000) {
                    schedule.push((b'A' + r.arm as u8) as char);
                }
                if w.steady {
                    counts[r.arm as usize] += 1;
                    order[r.arm as usize] += w.slot;
                }
            } else {
                assert!(!w.steady);
                if r.fence {
                    diagnostics.push(r.arm as u8);
                    assert_eq!(w.event, Some(next));
                    next = next_event(next, 5);
                }
            }
        }
        assert_eq!(schedule, "AGGAGAAG".repeat(3));
        assert_eq!(counts, [55_200, 0, 0, 0, 0, 0, 55_200]);
        assert_eq!(order[0], order[6]);
        assert_eq!(diagnostics, [6, 6, 6, 0, 0, 0]);
        assert!(select(None, 122_000_000).event.is_none());
    }

    #[test]
    fn manual_trials_do_not_request_projections_or_fences() {
        for arm in [Baseline, Shared] {
            for t in [0, 120_200_000, 121_500_000, 125_000_000] {
                let w = select(Some(arm), t);
                let r = w.request(0);
                assert_eq!(r.arm, arm);
                assert!(w.steady && !r.project && !r.fence);
            }
        }
    }

    #[test]
    fn timeout_skips_one_arm_and_errors_disable_later_markers() {
        for key in 0..6 {
            assert_eq!(next_event(key, 5), key + 1);
            for status in 12..=14 {
                assert_eq!(next_event(key, status), key - key % 3 + 3);
            }
            for status in 1..=4 {
                assert_eq!(next_event(key, status), u64::MAX);
            }
        }
    }

    #[test]
    fn totals_follow_the_type_dictionary_and_ignore_missing_rows() {
        let mut s = Submissions::new();
        assert_eq!(s.note("minecraft:villager"), 1);
        assert_eq!(s.note("minecraft:cow"), 2);
        assert_eq!(s.note("minecraft:cow"), 2);
        assert_eq!(s.note("not a registry id"), 0);
        s.commit();
        s.frame.fill(0);
        s.note("minecraft:cow");
        s.frame.fill(0); // No sample from the renderer for the previous frame.
        s.note("minecraft:villager");
        s.commit();
        assert_eq!(s.types, ["minecraft:villager", "minecraft:cow"]);
        assert_eq!(s.totals, [1, 2, 2]);
    }
}
