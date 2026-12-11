//! Same-session DX9 regression captures. The closing frame belongs to the
//! renderer that drew it. Switches and report formatting happen afterwards.
use super::*;
use horizon_perf_format::TimingRecorder;

pub(crate) const SCENES: [&str; 4] = [
    "server_standing",
    "single_standing",
    "server_walk_a",
    "server_walk_b",
];
const WARMUP: f64 = 3.;
const MEASURE: f64 = 75.;
const BLOCKS: usize = 8;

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

type View = ([f64; 3], f32, f32, f32);

#[derive(Clone, Copy, Default)]
struct Counts {
    frames: u64,
    seconds: f64,
    convert: f64,
    submit: f64,
    solid: f64,
    present: f64,
    moved: u64,
    no_world: u64,
}

impl Counts {
    fn add(&mut self, other: Self) {
        self.frames += other.frames;
        self.seconds += other.seconds;
        self.convert += other.convert;
        self.submit += other.submit;
        self.solid += other.solid;
        self.present += other.present;
        self.moved += other.moved;
        self.no_world += other.no_world;
    }
    fn report(self) -> String {
        let per = self.frames.max(1) as f64;
        format!(
            "frames={} measured_s={:.3} fps={:.3} convert_ms={:.4} submit_ms={:.4} solid_ms={:.4} present_ms={:.4} changed_view_frames={} no_world_frames={}",
            self.frames,
            self.seconds,
            self.frames as f64 / self.seconds.max(0.000_001),
            self.convert / per,
            self.submit / per,
            self.solid / per,
            self.present / per,
            self.moved,
            self.no_world
        )
    }
}

pub(super) struct Run {
    scene: &'static str,
    vp: &'static str,
    reverse: bool,
    interrupted: bool,
    block: usize,
    started: f64,
    measuring: Option<f64>,
    previous: f64,
    first_view: Option<View>,
    last_view: Option<View>,
    slot: Counts,
    totals: [Counts; 2],
    timings: [TimingRecorder; 2],
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Continue,
    Switch,
    Done,
}

fn mark(perf: &mut ClientPerf, t: f64, message: String) {
    log::info!("{message}");
    perf.mark(t, &message);
}

impl Run {
    fn new(scene: &'static str, vp: &'static str, now: f64, reverse: bool) -> Self {
        Self {
            scene,
            vp,
            reverse,
            interrupted: false,
            block: 0,
            started: now,
            measuring: None,
            previous: now,
            first_view: None,
            last_view: None,
            slot: Default::default(),
            totals: Default::default(),
            timings: Default::default(),
        }
    }
    fn walking(&self) -> bool {
        self.scene.starts_with("server_walk")
    }
    fn arm(&self) -> usize {
        if self.walking() {
            return usize::from(self.scene == "server_walk_b");
        }
        usize::from(matches!(self.block % 4, 1 | 2) ^ self.reverse)
    }
    fn label(&self) -> &'static str {
        ["A_0.1", "B_EE"][self.arm()]
    }
    fn phase_mark(&self, phase: &str) -> String {
        format!(
            "DX9 control scene={} vp={} block={} variant={} phase={phase}",
            self.scene,
            self.vp,
            self.block + 1,
            self.label()
        )
    }

    fn frame(
        &mut self,
        now: f64,
        wall: f32,
        spans: &[Span],
        view: Option<View>,
        mut emit: impl FnMut(String),
    ) -> Step {
        let previous = std::mem::replace(&mut self.previous, now);
        let Some(measuring) = self.measuring else {
            if self.walking() || now - self.started >= WARMUP {
                self.measuring = Some(now);
                emit(self.phase_mark("measure"));
            }
            return Step::Continue;
        };
        let mut frame = Counts {
            frames: 1,
            seconds: now - previous,
            ..Default::default()
        };
        if let Some(view) = view {
            self.last_view = Some(view);
            frame.moved = u64::from(*self.first_view.get_or_insert(view) != view);
        } else {
            frame.no_world = 1;
        }
        for span in spans {
            match span.name {
                "d3d9_dynamic_entity_convert" => frame.convert += f64::from(span.ms),
                "d3d9_dynamic_entity_submit" => frame.submit += f64::from(span.ms),
                "terrain solid" => frame.solid += f64::from(span.ms),
                "d3d9_present" => frame.present += f64::from(span.ms),
                _ => {}
            }
        }
        let arm = self.arm();
        self.slot.add(frame);
        self.totals[arm].add(frame);
        self.timings[arm].record(wall);
        if self.walking() || now - measuring < MEASURE {
            return Step::Continue;
        }
        emit(format!("{} {}", self.phase_mark("end"), self.slot.report()));
        self.block += 1;
        if self.block == BLOCKS {
            return Step::Done;
        }
        self.started = now;
        self.slot = Counts::default();
        self.measuring = None;
        emit(self.phase_mark("warmup"));
        Step::Switch
    }
    fn finish(self, perf: &mut ClientPerf, now: f64) {
        let complete = !self.interrupted && (self.walking() || self.block == BLOCKS);
        mark(
            perf,
            now,
            format!(
                "DX9 control camera scene={} first={:?} last={:?}",
                self.scene, self.first_view, self.last_view
            ),
        );
        for (arm, (count, timing)) in self.totals.into_iter().zip(self.timings).enumerate() {
            if count.frames == 0 {
                continue;
            }
            let timing = timing
                .finish()
                .map(|v| {
                    format!(
                        " slowest_1pct_ms={:.3} slowest_01pct_ms={:.3}",
                        v.slowest_1pct_ms, v.slowest_01pct_ms
                    )
                })
                .unwrap_or_default();
            mark(
                perf,
                now,
                format!(
                    "DX9 control result scene={} vp={} variant={} complete={complete} {}{timing}",
                    self.scene,
                    self.vp,
                    ["A_0.1", "B_EE"][arm],
                    count.report()
                ),
            );
        }
    }
}

impl Game<'_> {
    pub(super) fn start_dx9_regression(&mut self, scene: &str) {
        if self.profile_busy() {
            return self.profiler_status();
        }
        let Some(scene) = SCENES.into_iter().find(|&s| s == scene) else {
            return;
        };
        let Some(vp) = self
            .renderer
            .as_ref()
            .and_then(|r| r.dx9_vertex_processing())
        else {
            return;
        };
        let options = StartOptions {
            samples: false,
            gpu: GpuSwitch::Off,
            ..StartOptions::default()
        };
        match self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            Ok(_) => {
                self.profile.perf.use_manual_stop();
                let now = self.profile.perf.now();
                let run = Run::new(scene, vp, now, self.profile.reverse_regression);
                if !run.walking() {
                    self.profile.reverse_regression = !self.profile.reverse_regression;
                }
                self.renderer
                    .as_mut()
                    .unwrap()
                    .set_reference_entities(run.arm() == 0);
                let sha = option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown");
                mark(
                    &mut self.profile.perf,
                    now,
                    format!(
                        "DX9 control scene={scene} vp={vp} reference=e976bb861b candidate={sha}"
                    ),
                );
                mark(
                    &mut self.profile.perf,
                    now,
                    run.phase_mark(if run.walking() { "start" } else { "warmup" }),
                );
                self.profile.regression = Some(run);
                self.notify(lines::started(Some(ProfileSide::Client)));
                self.notify(lines::marked(scene));
            }
            Err(error) => self.notify(lines::error(&error.to_string())),
        }
    }
    pub(super) fn advance_regression(&mut self, now: f64, wall: f32, spans: &[Span]) {
        let Some(run) = &mut self.profile.regression else {
            return;
        };
        if !self.profile.perf.capturing() {
            return self.finish_regression(now);
        }
        if self
            .renderer
            .as_ref()
            .and_then(|r| r.dx9_vertex_processing())
            != Some(run.vp)
        {
            run.interrupted = true;
            mark(
                &mut self.profile.perf,
                now,
                "DX9 control interrupted: renderer changed".into(),
            );
            let _ = self.stop_profile(StopReason::Normal);
            return;
        }
        let step = run.frame(now, wall, spans, self.locator_camera, |s| {
            mark(&mut self.profile.perf, now, s)
        });
        match step {
            Step::Continue => {}
            Step::Switch => self
                .renderer
                .as_mut()
                .unwrap()
                .set_reference_entities(run.arm() == 0),
            Step::Done => {
                if let Err(e) = self.stop_profile(StopReason::Normal) {
                    self.notify(lines::error(&e.to_string()));
                }
            }
        }
    }
    pub(super) fn finish_regression(&mut self, now: f64) {
        if let Some(run) = self.profile.regression.take() {
            run.finish(&mut self.profile.perf, now);
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.set_reference_entities(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_standing_measures_four_full_windows_per_arm_in_both_orders() {
        for reverse in [false, true] {
            let mut run = Run::new(SCENES[0], "hwvp", 0., reverse);
            let mut marks = Vec::new();
            let mut t = 0.;
            for block in 0..BLOCKS {
                assert_eq!(run.arm(), usize::from(matches!(block % 4, 1 | 2) ^ reverse));
                t += WARMUP;
                assert_eq!(
                    run.frame(t, 20., &[], None, |s| marks.push(s)),
                    Step::Continue
                );
                t += MEASURE;
                assert_eq!(
                    run.frame(t, 20., &[], None, |s| marks.push(s)),
                    if block + 1 == BLOCKS {
                        Step::Done
                    } else {
                        Step::Switch
                    }
                );
            }
            assert_eq!(run.totals.map(|c| c.seconds), [300., 300.]);
            assert_eq!(t, 624.);
        }
    }
    #[test]
    fn walking_holds_its_arm_until_manual_stop() {
        for (arm, scene) in SCENES[2..].iter().enumerate() {
            let mut run = Run::new(scene, "swvp", 0., false);
            run.frame(1., 20., &[], None, |_| {});
            assert_eq!(run.frame(999., 20., &[], None, |_| {}), Step::Continue);
            assert_eq!(run.arm(), arm);
        }
    }
}
