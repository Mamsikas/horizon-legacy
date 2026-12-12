//! Temporary DX9 trials. Frame work is charged before switching the renderer.
use super::*;
use crate::game::shelf_dx9::{Variant, Work};

pub(super) const SCENES: [&str; 2] = ["shelf_ab", "shelf_bc"];
const PAIRS: [[Variant; 2]; 2] = [[Variant::A, Variant::B], [Variant::B, Variant::C]];
const ORDER: [usize; 4] = [0, 1, 1, 0];
const WARMUP: f64 = 0.5;
const MEASURE: f64 = 7.0;
type View = ([f64; 3], f32, f32, f32);

pub(crate) fn commands(mut tree: Dispatcher) -> Dispatcher {
    if tree.has_horizon_profiler() {
        let profiler = tree.find("profiler").unwrap();
        let start = tree.literal(profiler, "start");
        let client = tree.literal(start, "client");
        for scene in SCENES {
            let node = tree.literal(client, scene);
            tree.executes(node, horizon_client::command::PROFILER_COMMAND);
        }
    }
    tree
}

#[derive(Clone, Copy, Default)]
struct Counts {
    frames: u64,
    seconds: f64,
    prep: f64,
    convert: f64,
    submit: f64,
    shelf_spans: u64,
    changed: u64,
    moving: u64,
    moving_hits: u64,
    work: Work,
}

impl Counts {
    fn record(&mut self, seconds: f64, spans: &[Span], work: Work, changed: bool, moving: bool) {
        self.frames += 1;
        self.seconds += seconds;
        self.changed += u64::from(changed);
        if moving {
            self.moving += 1;
            self.moving_hits += work.hits;
        }
        self.work.shelves += work.shelves;
        self.work.columns += work.columns;
        self.work.items += work.items;
        self.work.culled += work.culled;
        self.work.early += work.early;
        self.work.resolved += work.resolved;
        self.work.hits += work.hits;
        self.work.built += work.built;
        self.work.vertices += work.vertices;
        self.work.reused_vertices += work.reused_vertices;
        for span in spans {
            match span.name {
                "eg_shelves" => {
                    self.prep += f64::from(span.ms);
                    self.shelf_spans += 1;
                }
                "d3d9_dynamic_entity_convert" => self.convert += f64::from(span.ms),
                "d3d9_dynamic_entity_submit" => self.submit += f64::from(span.ms),
                _ => {}
            }
        }
    }

    fn report(&self) -> String {
        let n = self.frames.max(1) as f64;
        let w = self.work;
        format!(
            "frames={} measured_s={:.3} fps={:.3} prep_ms={:.4} convert_ms={:.4} submit_ms={:.4} shelf_spans={} changed_view_frames={} moving_frames={} moving_hits={} shelves={} items={} column_skips={} frustum_skips={} early={} resolved={} built={} hits={} reused_vertices={} vertices={}",
            self.frames,
            self.seconds,
            self.frames as f64 / self.seconds.max(1e-6),
            self.prep / n,
            self.convert / n,
            self.submit / n,
            self.shelf_spans,
            self.changed,
            self.moving,
            self.moving_hits,
            w.shelves,
            w.items + w.columns,
            w.columns,
            w.culled,
            w.early,
            w.resolved,
            w.built,
            w.hits,
            w.reused_vertices,
            w.vertices
        )
    }
}

pub(super) struct Run {
    scene: usize,
    reverse: bool,
    block: usize,
    started: f64,
    measuring: bool,
    previous: f64,
    first: Option<View>,
    last: Option<View>,
    slot: Counts,
    totals: [Counts; 2],
}

impl Run {
    fn new(scene: usize, reverse: bool, now: f64) -> Self {
        Self {
            scene,
            reverse,
            block: 0,
            started: now,
            measuring: false,
            previous: now,
            first: None,
            last: None,
            slot: Counts::default(),
            totals: [Counts::default(); 2],
        }
    }

    fn arm(&self) -> usize {
        ORDER[self.block] ^ usize::from(self.reverse)
    }

    fn variant(&self) -> Variant {
        PAIRS[self.scene][self.arm()]
    }

    fn phase(&self, phase: &str) -> String {
        format!(
            "DX9 shelves scene={} block={} variant={:?} phase={phase}",
            SCENES[self.scene],
            self.block + 1,
            self.variant()
        )
    }

    fn frame(
        &mut self,
        now: f64,
        view: View,
        spans: &[Span],
        work: Work,
        mut mark: impl FnMut(String),
    ) -> bool {
        let elapsed = now - std::mem::replace(&mut self.previous, now);
        let moving = self.last.replace(view).is_some_and(|last| last != view);
        if !self.measuring {
            if now - self.started >= WARMUP {
                self.measuring = true;
                self.started = now;
                mark(self.phase("measure"));
            }
            return false;
        }
        let changed = *self.first.get_or_insert(view) != view;
        let arm = self.arm();
        for counts in [&mut self.slot, &mut self.totals[arm]] {
            counts.record(elapsed, spans, work, changed, moving);
        }
        if now - self.started < MEASURE {
            return false;
        }
        mark(format!("{} {}", self.phase("end"), self.slot.report()));
        self.block += 1;
        if self.block == ORDER.len() {
            return true;
        }
        self.slot = Counts::default();
        self.measuring = false;
        self.started = now;
        mark(self.phase("warmup"));
        false
    }
}

fn mark(perf: &mut ClientPerf, t: f64, message: String) {
    log::info!("{message}");
    perf.mark(t, &message);
}

impl Game<'_> {
    pub(super) fn start_shelf_trial(&mut self, scene: usize) {
        if self.profile_busy()
            || self.player.is_none()
            || !self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            return self.profiler_status();
        }
        let options = StartOptions {
            samples: false,
            gpu: GpuSwitch::Off,
            ..StartOptions::default()
        };
        if let Err(err) = self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command)
        {
            return self.notify(lines::error(&err.to_string()));
        }
        let now = self.profile.perf.now();
        let run = Run::new(scene, self.profile.reverse_shelf[scene], now);
        self.profile.reverse_shelf[scene] = !run.reverse;
        self.dx9_shelves.get_mut().variant = run.variant();
        let sha = option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown");
        mark(
            &mut self.profile.perf,
            now,
            format!(
                "DX9 shelves scene={} sha={sha} warmup_s={WARMUP} measure_s={MEASURE} blocks={} adapter={}",
                SCENES[scene],
                ORDER.len(),
                self.renderer.as_ref().unwrap().export_adapter_name()
            ),
        );
        mark(&mut self.profile.perf, now, run.phase("warmup"));
        self.profile.shelf_trial = Some(run);
        self.notify(lines::started(Some(ProfileSide::Client)));
        self.notify(lines::marked(SCENES[scene]));
    }

    pub(super) fn advance_shelf_trial(&mut self, now: f64, spans: &[Span]) {
        let Some(run) = &mut self.profile.shelf_trial else {
            return;
        };
        if !self.profile.perf.capturing() {
            return self.finish_shelf_trial(now);
        }
        if let Some(view) = self.locator_camera
            && self.player.is_some()
            && self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            let cache = self.dx9_shelves.get_mut();
            let work = std::mem::take(&mut cache.work);
            if !run.frame(now, view, spans, work, |s| {
                mark(&mut self.profile.perf, now, s)
            }) {
                cache.variant = run.variant();
                return;
            }
        }
        if let Err(err) = self.stop_profile(StopReason::Normal) {
            self.notify(lines::error(&err.to_string()));
        }
    }

    pub(super) fn finish_shelf_trial(&mut self, now: f64) {
        let Some(run) = self.profile.shelf_trial.take() else {
            return;
        };
        self.dx9_shelves.get_mut().variant = Variant::C;
        let scene = SCENES[run.scene];
        let complete = run.block == ORDER.len();
        mark(
            &mut self.profile.perf,
            now,
            format!(
                "DX9 shelves camera scene={scene} first={:?} last={:?}",
                run.first, run.last
            ),
        );
        for (variant, total) in PAIRS[run.scene].into_iter().zip(run.totals) {
            mark(
                &mut self.profile.perf,
                now,
                format!(
                    "DX9 shelves result scene={scene} variant={variant:?} complete={complete} {}",
                    total.report()
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_trials_charge_closing_frame_and_skip_only_warmup() {
        for scene in 0..2 {
            for reverse in [false, true] {
                let mut run = Run::new(scene, reverse, 0.);
                let mut measured = Vec::new();
                for n in 1..=300 {
                    let variant = run.variant();
                    let work = Work {
                        hits: if variant == Variant::C { 3 } else { 0 },
                        items: 3,
                        vertices: 72,
                        ..Work::default()
                    };
                    let done = run.frame(
                        f64::from(n) / 10.,
                        ([0.; 3], n as f32, 0., 70.),
                        &[],
                        work,
                        |msg| {
                            if msg.ends_with("phase=measure") {
                                measured.push(variant);
                            }
                        },
                    );
                    assert_eq!(done, n == 300);
                }
                let [mut a, mut b] = PAIRS[scene];
                if reverse {
                    std::mem::swap(&mut a, &mut b);
                }
                assert_eq!(measured, [a, b, b, a]);
                for (variant, total) in PAIRS[scene].into_iter().zip(run.totals) {
                    assert_eq!(total.frames, 140);
                    assert!((total.seconds - 14.).abs() < 1e-6);
                    assert_eq!(total.work.vertices, 72 * 140);
                    assert_eq!(total.moving, 140);
                    assert_eq!(
                        total.moving_hits,
                        if variant == Variant::C { 420 } else { 0 }
                    );
                }
            }
        }
    }

    #[test]
    fn variable_frames_never_shorten_a_measurement() {
        let mut run = Run::new(0, false, 0.);
        let mut time = 0.;
        let view = ([0.; 3], 0., -90., 70.);
        for i in 0..1000 {
            time += if i % 6 == 0 { 0.110 } else { 0.042 };
            if run.frame(time, view, &[], Work::default(), |_| {}) {
                break;
            }
        }
        assert_eq!(run.block, 4);
        assert!((30.0..31.).contains(&time));
        assert!(
            run.totals
                .iter()
                .all(|t| t.seconds >= 14. && t.moving == 0 && t.changed == 0)
        );
    }
}
