//! Temporary DX9 trials. Frame work is charged before switching the renderer.
use super::*;
use crate::game::dx9_scene::Work;
use horizon_client::graphics::EntityCullingMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    A,
    B,
    C,
    D,
    E,
}
impl Variant {
    fn walls(self) -> bool {
        matches!(self, Self::B | Self::D)
    }
    fn mobile(self) -> bool {
        matches!(self, Self::C | Self::D)
    }
}

impl Profile {
    pub(in crate::game) fn coverage_rules(&self) -> [bool; 2] {
        self.coverage_trial
            .as_ref()
            .map_or([true, true], Run::rules)
    }

    pub(in crate::game) fn culling_override(&self) -> Option<EntityCullingMode> {
        self.coverage_trial.as_ref().and_then(Run::mode)
    }
}

pub(super) const SCENES: [&str; 3] = ["walls", "culling", "roof"];
const MODES: usize = 1;
const ROOF: usize = 2;
const ROOF_ORDER: [usize; 5] = [0, 1, 2, 3, 4];
const ROOF_SECONDS: f64 = 5.;
const AMPLITUDE: f64 = 0.18;
const CYCLES: f64 = 2.0;
const TURN: f32 = 6.;
type Pose = ([f64; 3], f32, f32);
const VARIANTS: [Variant; 5] = [Variant::A, Variant::B, Variant::C, Variant::D, Variant::E];
// Each arm occupies each position once. Within the four rounds, every
// ordered pair of different arms occurs once as a transition.
const ORDER: [usize; 16] = [0, 1, 3, 2, 1, 2, 0, 3, 2, 3, 1, 0, 3, 0, 2, 1];
// All six permutations, twice per directed pair within rounds.
const MODE_ORDER: [usize; 18] = [0, 1, 2, 1, 2, 0, 2, 0, 1, 2, 1, 0, 1, 0, 2, 0, 2, 1];
const WARMUP: f64 = 0.5;
const MEASURE: f64 = 4.5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Warmup,
    First,
    Second,
}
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
    moving: u64,
    translated: u64,
    translated_clipped: u64,
    translated_hidden: u64,
    geometry: f64,
    prep: f64,
    scan: f64,
    items: f64,
    stands: f64,
    paintings: f64,
    carts: f64,
    block_entities: f64,
    convert: f64,
    buffers: f64,
    submit: f64,
    static_submit: f64,
    solid: f64,
    hud: f64,
    work: Work,
}
impl Counts {
    fn record(&mut self, seconds: f64, spans: &[Span], work: Work, moving: bool, translated: bool) {
        self.frames += 1;
        self.seconds += seconds;
        self.moving += u64::from(moving);
        if translated {
            self.translated += 1;
            self.translated_clipped += work.static_skipped;
            self.translated_hidden += work.shelf_wall_vertices;
        }
        self.work.add(work);
        for span in spans {
            let ms = f64::from(span.ms);
            match span.name {
                "entity_geometry" => self.geometry += ms,
                "eg_shelves" => self.prep += ms,
                "eg_frame_scan" => self.scan += ms,
                "eg_armor_stands" => self.stands += ms,
                "eg_paintings" => self.paintings += ms,
                "eg_minecarts" => self.carts += ms,
                "eg_block_entities" => self.block_entities += ms,
                "eg_frame_items" => self.items += ms,
                "d3d9_dynamic_entity_convert" => self.convert += ms,
                "d3d9_shelf_buffers" => self.buffers += ms,
                "d3d9_dynamic_entity_submit" => self.submit += ms,
                "d3d9_static_entity_submit" => self.static_submit += ms,
                "terrain solid" => self.solid += ms,
                "hud" => self.hud += ms,
                _ => {}
            }
        }
    }
    fn report(&self) -> String {
        let n = self.frames.max(1) as f64;
        format!(
            "frames={} measured_s={:.3} fps={:.3} geometry_ms={:.4} shelves_ms={:.4} frame_scan_ms={:.4} frame_items_ms={:.4} stands_ms={:.4} paintings_ms={:.4} carts_ms={:.4} block_entities_ms={:.4} convert_ms={:.4} buffers_ms={:.4} submit_ms={:.4} static_submit_ms={:.4} hud_ms={:.4} solid_ms={:.4} moving_frames={} translated_frames={} translated_clipped={} translated_hidden={}{}",
            self.frames,
            self.seconds,
            self.frames as f64 / self.seconds.max(1e-6),
            self.geometry / n,
            self.prep / n,
            self.scan / n,
            self.items / n,
            self.stands / n,
            self.paintings / n,
            self.carts / n,
            self.block_entities / n,
            self.convert / n,
            self.buffers / n,
            self.submit / n,
            self.static_submit / n,
            self.hud / n,
            self.solid / n,
            self.moving,
            self.translated,
            self.translated_clipped,
            self.translated_hidden,
            self.work.report()
        )
    }
}
pub(super) struct Run {
    scene: usize,
    reverse: bool,
    block: usize,
    started: f64,
    phase: Phase,
    previous: f64,
    previous_anchor: Option<Pose>,
    raw: Option<Pose>,
    anchor: Option<Pose>,
    interrupted: bool,
    first: Option<View>,
    last: Option<View>,
    warm: Counts,
    slot: Counts,
    first_totals: [Counts; VARIANTS.len()],
    totals: [Counts; VARIANTS.len()],
}

impl Run {
    fn new(scene: usize, reverse: bool, now: f64) -> Self {
        Self {
            scene,
            reverse,
            block: 0,
            started: now,
            phase: Phase::Warmup,
            previous: now,
            previous_anchor: None,
            raw: None,
            anchor: None,
            interrupted: false,
            first: None,
            last: None,
            warm: Counts::default(),
            slot: Counts::default(),
            first_totals: [Counts::default(); VARIANTS.len()],
            totals: [Counts::default(); VARIANTS.len()],
        }
    }

    fn order(&self) -> &'static [usize] {
        match self.scene {
            ROOF => &ROOF_ORDER,
            MODES => &MODE_ORDER,
            _ => &ORDER,
        }
    }

    fn variant_count(&self) -> usize {
        match self.scene {
            ROOF => 5,
            MODES => 3,
            _ => 4,
        }
    }

    fn duration(&self) -> f64 {
        if self.scene == ROOF {
            ROOF_SECONDS
        } else {
            MEASURE
        }
    }

    fn rules(&self) -> [bool; 2] {
        if self.scene == MODES {
            return [false, false];
        }
        let variant = self.variant();
        if self.scene == ROOF {
            return [matches!(variant, Variant::D | Variant::E), false];
        }
        [variant.walls(), variant.mobile()]
    }

    fn mode(&self) -> Option<EntityCullingMode> {
        if !matches!(self.scene, MODES | ROOF) {
            return None;
        }
        Some(match self.variant() {
            Variant::A => EntityCullingMode::Off,
            Variant::B | Variant::D => EntityCullingMode::Synchronous,
            Variant::C | Variant::E => EntityCullingMode::Asynchronous,
        })
    }

    fn arm(&self) -> usize {
        let order = self.order();
        order[if self.reverse {
            order.len() - 1 - self.block
        } else {
            self.block
        }]
    }
    fn variant(&self) -> Variant {
        VARIANTS[self.arm()]
    }

    // Move the render eye across the player's width. Each measured block
    // starts from the same pose and repeats the same time-based path.
    fn camera(&mut self, live: Pose, now: f64) -> Pose {
        if self.interrupted {
            return live;
        }
        let ([px, py, pz], _, _) = *self.raw.get_or_insert(live);
        let [cx, cy, cz] = live.0;
        if (cx - px).abs().max((cy - py).abs()).max((cz - pz).abs()) > 0.05 {
            // Do not leave a fixed eye behind when the player moves or teleports.
            self.interrupted = true;
            return live;
        }
        // A small mouse adjustment after a visual check should not change
        // the sweep. Never move the player or reuse a different viewpoint.
        let ([x, y, z], yaw, pitch) = *self.anchor.get_or_insert_with(|| {
            self.previous_anchor
                .filter(|&(last, yaw, pitch)| {
                    let dy = (live.1 - yaw + 180.).rem_euclid(360.) - 180.;
                    last.into_iter()
                        .zip(live.0)
                        .all(|(a, b)| (a - b).abs() <= 0.01)
                        && dy.abs() <= 5.
                        && (live.2 - pitch).abs() <= 5.
                })
                .unwrap_or(live)
        });
        if self.scene == ROOF {
            return (
                [x, y, z],
                yaw,
                if self.phase == Phase::Second {
                    -90.
                } else {
                    90.
                },
            );
        }
        let t = if self.phase != Phase::Warmup {
            ((now - self.started) / MEASURE).clamp(0., 1.)
        } else {
            0.
        };
        let shift = if self.phase == Phase::Second {
            AMPLITUDE * (std::f64::consts::TAU * CYCLES * t).sin()
        } else {
            0.
        };
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        let turn = TURN * (std::f64::consts::TAU * t).sin() as f32;
        ([x + cos * shift, y, z + sin * shift], yaw + turn, pitch)
    }

    fn phase(&self, phase: &str) -> String {
        format!(
            "DX9 coverage scene={} block={} variant={:?} phase={phase}",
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
        let roof = self.scene == ROOF;
        let elapsed = now - std::mem::replace(&mut self.previous, now);
        let translated = self.last.is_some_and(|last| last.0 != view.0);
        let moving = self.last.replace(view).is_some_and(|last| last != view);
        if self.phase == Phase::Warmup {
            self.warm.record(elapsed, spans, work, moving, translated);
            if now - self.started >= WARMUP {
                self.phase = Phase::First;
                self.started = now;
                // Keep cold setup visible, separate from the steady-state totals.
                mark(format!(
                    "{} warm_frames={} warm_s={:.3} warm_upload={} warm_buffers_ms={:.4} warm_recycled={} warm_queries={} warm_tested={}",
                    self.phase(if roof { "down" } else { "yaw" }),
                    self.warm.frames,
                    self.warm.seconds,
                    self.warm.work.shelf_uploaded
                        + self.warm.work.item_uploaded
                        + self.warm.work.body_uploaded,
                    self.warm.buffers,
                    self.warm.work.stale_pages,
                    self.warm.work.shelf_wall_queries,
                    self.warm.work.static_tested
                ));
                self.warm = Counts::default();
            }
            return false;
        }
        self.first.get_or_insert(view);
        let arm = self.arm();
        let totals = if self.phase == Phase::First {
            &mut self.first_totals
        } else {
            &mut self.totals
        };
        self.slot.record(elapsed, spans, work, moving, translated);
        totals[arm].record(elapsed, spans, work, moving, translated);
        if now - self.started < self.duration() {
            return false;
        }
        if self.phase == Phase::First {
            mark(format!(
                "{} {}",
                self.phase(if roof { "down_end" } else { "yaw_end" }),
                self.slot.report()
            ));
            self.phase = Phase::Second;
            self.started = now;
            self.slot = Counts::default();
            mark(self.phase(if roof { "up" } else { "measure" }));
            return false;
        }
        mark(format!(
            "{} {}",
            self.phase(if roof { "up_end" } else { "end" }),
            self.slot.report()
        ));
        self.block += 1;
        if self.block == self.order().len() {
            return true;
        }
        self.slot = Counts::default();
        self.phase = Phase::Warmup;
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
    pub(in crate::game) fn coverage_camera(
        &mut self,
        pose: (glam::DVec3, f32, f32),
    ) -> (glam::DVec3, f32, f32) {
        let Some(run) = self.profile.coverage_trial.as_mut() else {
            return pose;
        };
        let (xyz, yaw, pitch) =
            run.camera((pose.0.to_array(), pose.1, pose.2), self.profile.perf.now());
        (glam::DVec3::from_array(xyz), yaw, pitch)
    }

    pub(super) fn start_coverage_trial(&mut self, scene: usize) {
        if self.profile_busy()
            || self.player.is_none()
            || !self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            return self.profiler_status();
        }
        if !self
            .renderer
            .as_ref()
            .is_some_and(|r| r.dx9_direct_items_available())
        {
            return self.notify(lines::error(
                "This trial requires DX9 software vertex processing with direct item draws.",
            ));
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
        let mut run = Run::new(scene, self.profile.reverse_coverage[scene], now);
        run.previous_anchor = self.profile.coverage_anchor;
        self.profile.reverse_coverage[scene] = !run.reverse;
        let sha = option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown");
        let vanilla = self.model_packs_are_vanilla();
        let cave = self.settings.horizon.cave_culling;
        let labels = match scene {
            MODES => "base=fa3809ec2b A=off B=sync C=async",
            ROOF => "base=fa3809ec2b A=off B=sync C=async D=sync_shelves E=async_shelves",
            _ => "A=fa3809ec2b B=shelf_grid C=async_moving D=both",
        };
        let motion = if scene == ROOF {
            format!("camera=down_up down_s={ROOF_SECONDS} up_s={ROOF_SECONDS}")
        } else {
            format!(
                "camera=lateral_yaw yaw_s={MEASURE} measure_s={MEASURE} amplitude={AMPLITUDE} cycles={CYCLES} yaw_deg={TURN}"
            )
        };
        mark(
            &mut self.profile.perf,
            now,
            format!(
                "DX9 coverage scene={} sha={sha} warmup_s={WARMUP} blocks={} {motion} {labels} saved_culling={} vanilla={} cave={cave} adapter={}",
                SCENES[scene],
                run.order().len(),
                self.settings.horizon.entity_culling.name(),
                vanilla,
                self.renderer.as_ref().unwrap().export_adapter_name()
            ),
        );
        mark(&mut self.profile.perf, now, run.phase("warmup"));
        self.profile.coverage_trial = Some(run);
        self.notify(lines::started(Some(ProfileSide::Client)));
        self.notify(lines::marked(SCENES[scene]));
    }

    pub(super) fn advance_coverage_trial(&mut self, now: f64, spans: &[Span]) {
        let Some(run) = &mut self.profile.coverage_trial else {
            return;
        };
        if !self.profile.perf.capturing() {
            return self.finish_coverage_trial(now);
        }
        if let Some(view) = self.locator_camera
            && !run.interrupted
            && self.player.is_some()
            && self.renderer.as_ref().is_some_and(|r| r.is_d3d9())
        {
            // Sampling the finished list is diagnostic only. No terrain
            // list walk or logging on the indoor benchmark path.
            if run.scene == ROOF
                && run.phase != Phase::Warmup
                && now - run.started >= run.duration()
                && let Some(snapshot) = self.renderer.as_ref().and_then(|r| r.dx9_roof_snapshot())
            {
                let direction = if run.phase == Phase::First {
                    "down"
                } else {
                    "up"
                };
                mark(
                    &mut self.profile.perf,
                    now,
                    format!(
                        "DX9 roof_solid variant={:?} direction={direction} eye_y={:.3} {snapshot}",
                        run.variant(),
                        view.0[1]
                    ),
                );
            }
            let work = self.dx9_scene.get_mut().current;
            if !run.frame(now, view, spans, work, |s| {
                mark(&mut self.profile.perf, now, s)
            }) {
                return;
            }
        }
        if let Err(err) = self.stop_profile(StopReason::Normal) {
            self.notify(lines::error(&err.to_string()));
        }
    }

    pub(super) fn finish_coverage_trial(&mut self, now: f64) {
        let Some(run) = self.profile.coverage_trial.take() else {
            return;
        };
        let scene = SCENES[run.scene];
        let complete = run.block == run.order().len() && !run.interrupted;
        if complete {
            self.profile.coverage_anchor = run.anchor;
        }
        mark(
            &mut self.profile.perf,
            now,
            format!(
                "DX9 coverage camera scene={scene} anchor={:?} player_moved={} first={:?} last={:?} raw={:?} aligned={}",
                run.anchor,
                run.interrupted,
                run.first,
                run.last,
                run.raw,
                run.raw != run.anchor
            ),
        );
        let labels = if run.scene == ROOF {
            ["down_result", "up_result"]
        } else {
            ["yaw_result", "result"]
        };
        for (name, totals) in labels.into_iter().zip([run.first_totals, run.totals]) {
            for (variant, total) in VARIANTS.into_iter().zip(totals).take(run.variant_count()) {
                mark(
                    &mut self.profile.perf,
                    now,
                    format!(
                        "DX9 coverage {name} scene={scene} variant={variant:?} complete={complete} {}",
                        total.report()
                    ),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_two_switches_are_independent() {
        assert_eq!(
            VARIANTS.map(Variant::walls),
            [false, true, false, true, false]
        );
        assert_eq!(
            VARIANTS.map(Variant::mobile),
            [false, false, true, true, false]
        );
    }

    #[test]
    fn balanced_trials_include_the_last_frame_exclude_warmup_and_measure_each_arm() {
        for reverse in [false, true] {
            let mut run = Run::new(0, reverse, 0.);
            let mut positions = [[0; 4]; 4];
            let mut pairs = [[0; 4]; 4];
            let mut last = 0;
            for n in 1..=1520 {
                let arm = run.arm();
                if n % 95 == 1 {
                    positions[arm][run.block % 4] += 1;
                    if run.block % 4 != 0 {
                        pairs[last][arm] += 1;
                    }
                    last = arm;
                }
                let work = Work {
                    shelf_wall_vertices: if arm % 2 == 1 { 4 } else { 0 },
                    static_skipped: if arm >= 2 { 16 } else { 0 },
                    ..Work::default()
                };
                let done = run.frame(
                    f64::from(n) / 10.,
                    ([f64::from(n); 3], 0., 0., 70.),
                    &[],
                    work,
                    |_| {},
                );
                assert_eq!(done, n == 1520);
            }
            assert_eq!(positions, [[1; 4]; 4]);
            for (i, row) in pairs.iter().enumerate() {
                for (j, v) in row.iter().enumerate() {
                    assert_eq!(*v, i32::from(i != j));
                }
            }
            for (arm, total) in run.totals.iter().take(4).enumerate() {
                assert_eq!(run.first_totals[arm].frames, 180);
                assert!((run.first_totals[arm].seconds - 18.).abs() < 1e-6);
                assert_eq!(total.frames, 180);
                assert!((total.seconds - 18.).abs() < 1e-6);
                assert_eq!(total.translated, 180);
                assert_eq!(total.translated_hidden, total.work.shelf_wall_vertices);
                assert_eq!(total.translated_clipped, total.work.static_skipped);
                assert_eq!(
                    total.work.shelf_wall_vertices,
                    if arm % 2 == 1 { 720 } else { 0 }
                );
                assert_eq!(total.work.static_skipped, if arm >= 2 { 2880 } else { 0 });
            }
        }
    }

    #[test]
    fn all_culling_modes_use_the_same_renderer_and_both_motion_phases() {
        for reverse in [false, true] {
            let mut run = Run::new(MODES, reverse, 0.);
            let mut positions = [[0; 3]; 3];
            let mut pairs = [[0; 3]; 3];
            let mut last = 0usize;
            let mut marks = Vec::new();
            for n in 1..=1710 {
                let arm = run.arm();
                if n % 95 == 1 {
                    positions[arm][run.block % 3] += 1;
                    if run.block % 3 != 0 {
                        pairs[last][arm] += 1;
                    }
                    last = arm;
                }
                assert_eq!(run.rules(), [false; 2]);
                assert_eq!(run.mode().unwrap().name(), ["off", "sync", "async"][arm]);
                let now = f64::from(n) / 10.;
                let (p, yaw, pitch) = run.camera(([0.; 3], 0., 0.), now - 0.05);
                let done = run.frame(now, (p, yaw, pitch, 70.), &[], Work::default(), |s| {
                    marks.push(s)
                });
                assert_eq!(done, n == 1710);
            }
            assert_eq!(positions, [[2; 3]; 3]);
            for (i, row) in pairs.iter().enumerate() {
                for (j, v) in row.iter().enumerate() {
                    assert_eq!(*v, if i == j { 0 } else { 2 });
                }
            }
            assert_eq!(
                marks.iter().filter(|s| s.contains("phase=yaw_end")).count(),
                18
            );
            for i in 0..3 {
                assert_eq!(run.first_totals[i].frames, 270);
                assert_eq!(run.first_totals[i].translated, 0);
                assert_eq!(run.totals[i].frames, 270);
                assert!(run.totals[i].translated > 255);
            }
            assert_eq!(run.totals[3].frames, 0);
        }
        assert!(Run::new(0, false, 0.).mode().is_none());
    }

    #[test]
    fn roof_looks_both_ways_without_moving_the_eye_or_mixing_modes() {
        let pose = ([2., 83., -5.], -41., 22.);
        for reverse in [false, true] {
            let mut run = Run::new(ROOF, reverse, 0.);
            for n in 1..=525 {
                let arm = run.arm();
                assert_eq!(
                    run.mode().unwrap().name(),
                    ["off", "sync", "async", "sync", "async"][arm]
                );
                assert_eq!(run.rules(), [arm >= 3, false]);
                let now = n as f64 / 10.;
                let (p, yaw, pitch) = run.camera(pose, now - 0.05);
                assert_eq!((p, yaw), (pose.0, pose.1));
                assert_eq!(pitch, if (n - 1) % 105 < 55 { 90. } else { -90. });
                assert_eq!(
                    run.frame(now, (p, yaw, pitch, 70.), &[], Work::default(), |_| {}),
                    n == 525
                );
            }
            for totals in [run.first_totals, run.totals] {
                for c in totals {
                    assert_eq!((c.frames, c.translated), (50, 0));
                    assert!((c.seconds - 5.).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn repeated_camera_only_snaps_similar_poses_and_handles_yaw_wrap() {
        let first = ([14., 70., -192.], 179., -1.);
        for (live, expected) in [
            ((first.0, -179., -4.), first),
            ((first.0, 170., -1.), (first.0, 170., -1.)),
            ((first.0, 179., 9.), (first.0, 179., 9.)),
            (
                ([14.2, 70., -192.], 179., -1.),
                ([14.2, 70., -192.], 179., -1.),
            ),
        ] {
            let mut run = Run::new(0, false, 0.);
            run.previous_anchor = Some(first);
            assert_eq!(run.camera(live, 0.), expected);
            assert_eq!(run.raw, Some(live));
            assert!(!run.interrupted);
        }
    }

    #[test]
    fn coverage_is_counted_separately_from_the_measurement() {
        let mut run = Run::new(0, false, 0.);
        let view = ([0.; 3], 0., 0., 70.);
        let mut marks = Vec::new();
        for t in 1..=20 {
            let work = Work {
                shelf_wall_queries: t * 4,
                static_tested: 8,
                ..Default::default()
            };
            assert!(!run.frame(t as f64 * 0.5, view, &[], work, |m| marks.push(m)));
        }
        assert_eq!(marks.len(), 6);
        assert!(marks[0].contains("warm_queries=4 warm_tested=8"));
        assert!(marks[5].contains("warm_queries=80 warm_tested=8"));
        assert_eq!(run.first_totals[0].work.shelf_wall_queries, 216);
        assert_eq!(run.totals[0].work.shelf_wall_queries, 540);
        assert_eq!(run.totals[1].work.shelf_wall_queries, 0);
    }

    #[test]
    fn lateral_path_is_identical_across_blocks_orders_and_frame_rates() {
        let start = ([-697.5, 74.404, -3486.260], 37., 15.);
        for reverse in [false, true] {
            let mut run = Run::new(0, reverse, 0.);
            assert_eq!(run.camera(start, 0.), start);
            for block in 0..ORDER.len() {
                run.block = block;
                run.phase = Phase::Second;
                run.started = 100. + block as f64 * 8.;
                for step in 0..=40 {
                    let time = step as f64 * MEASURE / 40.;
                    let (p, yaw, pitch) = run.camera(start, run.started + time);
                    run.phase = Phase::First;
                    assert_eq!(run.camera(start, run.started + time), (start.0, yaw, pitch));
                    run.phase = Phase::Second;
                    let dx = p[0] - start.0[0];
                    let dz = p[2] - start.0[2];
                    assert_eq!((p[1], pitch), (start.0[1], start.2));
                    let expected =
                        start.1 + TURN * (std::f64::consts::TAU * time / MEASURE).sin() as f32;
                    assert!((yaw - expected).abs() < 1e-5);
                    assert!(dx.hypot(dz) <= AMPLITUDE + 1e-10);
                    let (s, c) = 37_f64.to_radians().sin_cos();
                    assert!((dz * c - dx * s).abs() < 1e-10);
                    if step % 10 == 5 {
                        assert!((dx.hypot(dz) - AMPLITUDE).abs() < 1e-10);
                    }
                    if step % 10 == 0 {
                        assert!(dx.hypot(dz) < 1e-10);
                    }
                    if block % 2 == 1 {
                        run.camera(start, run.started + time + 0.01);
                    }
                }
            }
            let teleported = ([11., 22., 33.], 0., 0.);
            assert_eq!(run.camera(teleported, 133.), teleported);
            assert!(run.interrupted);
        }
    }
    #[test]
    fn variable_frames_never_shorten_a_measurement() {
        let mut run = Run::new(0, false, 0.);
        let mut time = 0.;
        let view = ([0.; 3], 0., -90., 70.);
        for i in 0..4000 {
            time += if i % 6 == 0 { 0.110 } else { 0.042 };
            if run.frame(time, view, &[], Work::default(), |_| {}) {
                break;
            }
        }
        assert_eq!(run.block, ORDER.len());
        assert!((152.0..158.).contains(&time));
        assert!(
            run.totals[..4]
                .iter()
                .all(|t| t.seconds >= 18. && t.moving == 0)
        );
    }
}
