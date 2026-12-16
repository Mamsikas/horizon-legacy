//! Temporary same-process DX9 regression suite. The measured frame is
//! attributed to the current renderer before the next arm is selected.
use super::*;
use crate::game::dx9_scene::Work;
use horizon_client::renderer::EntityTrial as Arm;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::game) struct Plan {
    pub(in crate::game) defer: bool,
    pub(in crate::game) carts: bool,
    pub(in crate::game) flat: bool,
    pub(in crate::game) shelves: bool,
    pub(in crate::game) motion: bool,
    pub(in crate::game) decor: bool,
    pub(in crate::game) mobs: bool,
}
impl Plan {
    fn for_arm(arm: Arm) -> Self {
        use Arm::*;
        if matches!(arm, Reference | ConvertOnly) {
            // Only the converter changes. Both arms emit complete quads.
            return Self {
                flat: arm == ConvertOnly,
                ..Self::default()
            };
        }
        Self {
            defer: !arm.live_items() && arm != EagerItems,
            carts: arm != NoCartSharing,
            flat: arm != NoFlat,
            shelves: !arm.live_items() && arm != NoShelfWalls,
            motion: arm != NoMotion,
            decor: arm != NoDecorWalls,
            mobs: arm != NoMobWalls,
        }
    }
}

impl Profile {
    pub(in crate::game) fn dx9_arm(&self) -> Arm {
        self.coverage_trial.as_ref().map_or(Arm::Full, Run::arm)
    }
    pub(in crate::game) fn dx9_present_probe(&self) -> Option<bool> {
        self.coverage_trial
            .as_ref()
            .filter(|r| r.probe_enabled())
            .map(|r| r.phase != Phase::Warmup)
    }
    pub(in crate::game) fn dx9_plan(&self) -> Plan {
        Plan::for_arm(self.dx9_arm())
    }
}

pub(super) const SCENES: [&str; 10] = [
    "server_standing",
    "single_standing",
    "mall_standing",
    "server_walk_a",
    "server_walk_b",
    "solid_check",
    "warehouse_check",
    "mall_check",
    "server_walk_p",
    "warehouse_hw",
];
const SOLID_CHECK: usize = 5;
const WAREHOUSE_CHECK: usize = 6;
const MALL_CHECK: usize = 7;
const WALK_P: usize = 8;
const WAREHOUSE_HW: usize = 9;
const MALL_TIME: f64 = 30.;
const CHECK_TIME: f64 = 18.;
const CHECK_WARMUP: f64 = 2.;
const PRESENT_TIME: f64 = 25.;
const SOLID: usize = 1;
const MALL: usize = 2;
const WALK_A: usize = 3;
const WALK_B: usize = 4;
const MAIN: usize = 12;
const WARMUP: f64 = 3.;
const MEASURE: f64 = 50.;
const PROBE_WARMUP: f64 = 2.;
const PROBE: f64 = 10.;
const WALK_SEGMENT: f64 = 10.;
const AMPLITUDE: f64 = 0.18;
const TURN: f32 = 6.;
type Pose = ([f64; 3], f32, f32);
type View = ([f64; 3], f32, f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Warmup,
    Fixed,
    Yaw,
    Move,
    Walk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    arm: Arm,
    round: usize,
    probe: bool,
}

// Each arm occupies each position twice. Each ordered transition
// occurs equally often within a round.
fn triples([a, b, c]: [Arm; 3], repeats: usize, probe: bool) -> Vec<Block> {
    let orders = [
        [a, b, c],
        [c, b, a],
        [b, c, a],
        [a, c, b],
        [c, a, b],
        [b, a, c],
    ];
    orders
        .into_iter()
        .cycle()
        .take(repeats * 6)
        .enumerate()
        .flat_map(|(i, arms)| {
            arms.map(|arm| Block {
                arm,
                round: i + 1,
                probe,
            })
        })
        .collect()
}

// Keep B interleaved with the diagnostic arms. Reverse each round and
// change its starting point between the two mirrored pairs.
fn schedule(scene: usize, direct: bool) -> Vec<Block> {
    use Arm::*;
    let mut blocks = Vec::new();
    if scene == WAREHOUSE_HW {
        // Interleave each uninstrumented pair with its own diagnostic
        // quartet. A change at the end of a capture (e.g. rain) can no
        // longer affect all of the GPU measurements at once.
        let arms = [Reference, Full, ConvertOnly, NoResident];
        for i in 0..12 {
            let pair = if matches!(i % 4, 0 | 3) {
                [Reference, Full]
            } else {
                [Full, Reference]
            };
            blocks.extend(pair.map(|arm| Block {
                arm,
                round: i + 1,
                probe: false,
            }));
            // Williams square balances positions and directed transitions.
            blocks.extend([0, 1, 3, 2].map(|j| Block {
                arm: arms[(i + j) % 4],
                round: i + 1,
                probe: true,
            }));
        }
        return blocks;
    }
    if matches!(scene, SOLID_CHECK | WAREHOUSE_CHECK) {
        let control = if scene == WAREHOUSE_CHECK && direct {
            FullStatic
        } else {
            Reference
        };
        blocks = triples([control, Previous, Full], 2, false);
        if scene == WAREHOUSE_CHECK && !direct {
            // Keep timestamp and CPU probes out of all primary comparisons.
            blocks.extend(triples([Reference, Full, NoResident], 1, true));
        }
        return blocks;
    }
    if scene == MALL_CHECK {
        for round in 1..=10 {
            let arms = if matches!(round % 4, 1 | 0) {
                [Previous, Full]
            } else {
                [Full, Previous]
            };
            blocks.extend(arms.map(|arm| Block {
                arm,
                round,
                probe: false,
            }));
        }
        return blocks;
    }
    if matches!(scene, WALK_A | WALK_B | WALK_P) {
        let arm = match scene {
            WALK_A => Reference,
            WALK_P => Previous,
            _ => Full,
        };
        return vec![Block {
            arm,
            round: 1,
            probe: false,
        }];
    }
    for (i, reverse) in [false, true, true, false, false, true]
        .into_iter()
        .enumerate()
    {
        let arms = if reverse {
            [Full, Reference]
        } else {
            [Reference, Full]
        };
        for arm in arms {
            blocks.push(Block {
                arm,
                round: i + 1,
                probe: false,
            });
        }
    }
    debug_assert_eq!(blocks.len(), MAIN);
    if scene == SOLID {
        return blocks;
    }
    let mut tests = vec![
        LiveItems,
        NoReplay,
        NoFlat,
        NoCartSharing,
        NoShelfWalls,
        NoDecorWalls,
        NoMobWalls,
        EagerItems,
        NoResident,
        NoBatchReuse,
        NoUvPlans,
        NoCompactFoil,
    ];
    if scene == MALL {
        tests.push(NoMotion);
    }
    if direct {
        tests.extend([
            StagedDynamic,
            FullStatic,
            ResidentItems,
            NoItemFilter,
            NoItemJoin,
            NoItemLayout,
        ]);
    }
    for round in 1..=4 {
        if round == 3 {
            let shift = tests.len() / 3;
            tests.rotate_left(shift);
        }
        let mut order = tests.clone();
        order.insert(order.len() * 3 / 4, Full);
        order.insert(order.len() / 4, Full);
        if round % 2 == 0 {
            order.reverse();
        }
        blocks.extend(order.into_iter().map(|arm| Block {
            arm,
            round,
            probe: true,
        }));
    }
    blocks
}

fn exercised(arm: Arm, w: &Work) -> bool {
    use Arm::*;
    match arm {
        Reference | ConvertOnly | Previous | Full | NoMobWalls | NoMotion => true,
        NoCartSharing => w.carts + w.moving_carts + w.cart_shared_poses > 0,
        NoShelfWalls => w.shelf_wall_queries + w.shelf_items + w.shelf_view_hidden > 0,
        NoDecorWalls => w.moving_wall_queries > 0,
        LiveItems => {
            w.loaded_frames + w.shelf_items + w.shelf_wall_queries + w.shelf_view_hidden > 0
        }
        NoFlat | NoReplay | NoBatchReuse => w.dynamic_input > 0,
        NoUvPlans => w.uv_calls > 0,
        NoCompactFoil => w.compact_foil > 0,
        EagerItems => {
            w.shelf_deferred
                + w.item_deferred
                + w.body_deferred
                + w.moving_items
                + w.moving_bodies
                + w.shelf_wall_hidden
                > 0
        }
        NoResident => {
            w.shelf_eligible
                + w.item_eligible
                + w.body_eligible
                + w.shelf_resident
                + w.item_resident
                + w.body_resident
                > 0
        }
        FullStatic => w.static_tested > 0,
        StagedDynamic => w.up_vertices + w.up_fallbacks > 0,
        NoItemFilter | NoItemJoin | NoItemLayout | ResidentItems => {
            w.shelf_resident + w.item_resident > 0
        }
    }
}

struct Sample<'a> {
    spans: &'a [Span],
    work: Work,
    cpu_ms: f32,
    wall_ms: f32,
    drawn: bool,
    chunks: usize,
    entities: u32,
    upload_bytes: u64,
}

// Distributions are local to one time window. Sort after the last frame.
// Include the count so missing samples cannot masquerade as short frames.
#[derive(Default)]
struct Cadence {
    frames: Vec<f32>,
    present: Vec<f32>,
    gaps: Vec<f32>,
    upload: Vec<f32>,
    delta: f64,
    over: [u64; 3],
    worst: (f32, f32, f32),
}
impl Cadence {
    fn record(&mut self, elapsed: f64, gap_us: u64, present: Option<f32>, upload: f32) {
        let frame = (elapsed * 1000.) as f32;
        if let Some(last) = self.frames.last() {
            self.delta += f64::from((frame - last).abs());
        }
        if frame > self.worst.0 {
            self.worst = (frame, present.unwrap_or_default(), upload);
        }
        for (n, budget) in self.over.iter_mut().zip([1000. / 60., 1000. / 30., 50.]) {
            *n += u64::from(frame > budget);
        }
        self.frames.push(frame);
        self.upload.push(upload);
        self.present.extend(present);
        if gap_us != 0 {
            self.gaps.push(gap_us as f32 / 1000.);
        }
    }

    fn report(&mut self) -> String {
        use std::fmt::Write;
        let jitter = self.delta / self.frames.len().saturating_sub(1).max(1) as f64;
        let mut out = format!(
            " abs_delta_ms={jitter:.3} gt_60hz={} gt_30hz={} gt_50ms={} worst_present_ms={:.3} worst_upload_ms={:.3}",
            self.over[0], self.over[1], self.over[2], self.worst.1, self.worst.2
        );
        for (key, values) in [
            ("frame", &mut self.frames),
            ("present", &mut self.present),
            ("gap", &mut self.gaps),
            ("upload", &mut self.upload),
        ] {
            values.sort_unstable_by(f32::total_cmp);
            let n = values.len();
            let _ = write!(out, " {key}_n={n}");
            if n == 0 {
                continue;
            }
            for (name, q) in [
                ("p50", 500),
                ("p95", 950),
                ("p99", 990),
                ("p999", 999),
                ("max", 1000),
            ] {
                let _ = write!(
                    out,
                    " {key}_{name}_ms={:.3}",
                    values[(n * q).div_ceil(1000) - 1]
                );
            }
            let slow = &values[n - n.div_ceil(100)..];
            let _ = write!(
                out,
                " {key}_slow1_ms={:.3}",
                slow.iter().copied().sum::<f32>() / slow.len() as f32
            );
            values.clear();
        }
        out
    }
}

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

// Retain paired measurements for the same long frames. Marginal p99s of
// different passes need not refer to the same frames.
#[derive(Default)]
struct Slow {
    finish_n: u64,
    finish_ns: u64,
    under_budget: u64,
    entity_ns: u64,
    frame_ns: u64,
    cpu_ns: u64,
    end_ns: u64,
    call_n: u64,
    call_ns: u64,
    thread_n: u64,
    thread_ns: u64,
}

impl Slow {
    fn record(&mut self, dt: f64, sample: &Sample<'_>, finish: Option<f32>, entity_ms: f64) {
        if (dt * 1000.) as f32 <= 1000. / 30. {
            return;
        }
        if let Some(ms) = finish {
            self.finish_n += 1;
            self.finish_ns += (ms * 1e6) as u64;
            self.under_budget += u64::from(dt - f64::from(ms) / 1000. <= 1. / 30.);
        }
        self.entity_ns += (entity_ms * 1e6) as u64;
        self.frame_ns += (dt * 1e9) as u64;
        self.cpu_ns += (sample.cpu_ms * 1e6) as u64;
        let w = &sample.work;
        self.end_ns += w.end_scene_ns;
        self.call_n += u64::from(w.present_call_ns != 0 || w.present_cpu_n != 0);
        self.call_ns += w.present_call_ns;
        self.thread_n += w.present_cpu_n;
        self.thread_ns += w.present_cpu_ns;
    }

    fn report(&self) -> String {
        format!(
            " slow_frame_ns={} slow_cpu_ns={} slow_entity_ns={} slow_finish_n={} slow_finish_ns={} slow_without_finish_under_33={} slow_end_ns={} slow_call_n={} slow_call_ns={} slow_thread_n={} slow_thread_ns={}",
            self.frame_ns,
            self.cpu_ns,
            self.entity_ns,
            self.finish_n,
            self.finish_ns,
            self.under_budget,
            self.end_ns,
            self.call_n,
            self.call_ns,
            self.thread_n,
            self.thread_ns
        )
    }
}

#[derive(Default)]
struct Counts {
    slow: Slow,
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
    mobs: f64,
    block_entities: f64,
    convert: f64,
    buffers: f64,
    submit: f64,
    static_submit: f64,
    solid: f64,
    hud: f64,
    work: Work,
    cadence: Cadence,
    cpu_ms: f64,
    wall_ms: f64,
    loaded: u64,
    chunks: u64,
    upload_bytes: u64,
    upload_ms: f64,
    present_ms: f64,
    entity_ms: f64,
    drawn: u64,
}
impl Counts {
    fn record(&mut self, seconds: f64, sample: &Sample<'_>, moving: bool, translated: bool) {
        let work = sample.work;
        let spans = sample.spans;
        let mut present = None;
        let mut upload = 0.;
        self.wall_ms += f64::from(sample.wall_ms);
        self.cpu_ms += f64::from(sample.cpu_ms);
        self.chunks += sample.chunks as u64;
        self.loaded += u64::from(sample.entities);
        self.upload_bytes += sample.upload_bytes;
        self.drawn += u64::from(sample.drawn);
        self.frames += 1;
        self.seconds += seconds;
        self.moving += u64::from(moving);
        if translated {
            self.translated += 1;
            self.translated_clipped += work.static_skipped;
            self.translated_hidden += work.shelf_wall_vertices;
        }
        self.work.add(work);
        let before = self.geometry + self.entity_ms;
        for span in spans {
            let ms = f64::from(span.ms);
            match span.name {
                "upload_queue" => upload += span.ms,
                "entities" => self.entity_ms += ms,
                "d3d9_present" => present = Some(span.ms),
                "entity_geometry" => self.geometry += ms,
                "eg_shelves" => self.prep += ms,
                "eg_frame_scan" => self.scan += ms,
                "eg_armor_stands" => self.stands += ms,
                "eg_paintings" => self.paintings += ms,
                "eg_minecarts" => self.carts += ms,
                "eg_mobs" => self.mobs += ms,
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
        self.slow.record(
            seconds,
            sample,
            present,
            self.geometry + self.entity_ms - before,
        );
        self.present_ms += f64::from(present.unwrap_or_default());
        self.upload_ms += f64::from(upload);
        self.cadence
            .record(seconds, work.present_gap_us, present, upload);
    }
    fn report(&mut self) -> String {
        let n = self.frames.max(1) as f64;
        format!(
            "frames={} measured_s={:.3} fps={:.3} geometry_ms={:.4} shelves_ms={:.4} frame_scan_ms={:.4} frame_items_ms={:.4} stands_ms={:.4} paintings_ms={:.4} carts_ms={:.4} mobs_ms={:.4} block_entities_ms={:.4} convert_ms={:.4} buffers_ms={:.4} submit_ms={:.4} static_submit_ms={:.4} hud_ms={:.4} solid_ms={:.4} moving_frames={} translated_frames={} translated_clipped={} translated_hidden={}{}",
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
            self.mobs / n,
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
                + &format!(
                    " drawn={} drawn_fps={:.3} cpu_ms={:.4} wall_ms={:.4} entities_ms={:.4} upload_ms={:.4} present_ms={:.4} upload_bytes={} chunks_sum={} loaded_sum={}{}",
                    self.drawn,
                    self.drawn as f64 / self.seconds.max(1e-6),
                    self.cpu_ms / n,
                    self.wall_ms / n,
                    self.entity_ms / n,
                    self.upload_ms / n,
                    self.present_ms / n,
                    self.upload_bytes,
                    self.chunks,
                    self.loaded,
                    self.cadence.report() + &self.slow.report()
                )
        )
    }
}
// Commit a whole A/B pair only after its final frame. Reports always
// retain all raw windows, including rainy ones and incomplete pairs.
#[derive(Default)]
struct Warehouse {
    wet: bool,
    pending: [(u64, f64); 2],
    dry_pairs: u32,
    dry_quartets: u32,
}

pub(super) struct Run {
    warehouse: Warehouse,
    scene: usize,
    blocks: Vec<Block>,
    index: usize,
    segment: usize,
    phase: Phase,
    started: f64,
    previous: f64,
    anchor: Option<Pose>,
    first: Option<View>,
    last: Option<View>,
    interrupted: bool,
    finished: bool,
    slot: Counts,
    activity: Work,
    totals: [u64; 3],
    seconds: [f64; 3],
}

impl Run {
    fn new(scene: usize, direct: bool, now: f64) -> Self {
        Self {
            scene,
            blocks: schedule(scene, direct),
            warehouse: Warehouse::default(),
            index: 0,
            segment: 0,
            phase: Phase::Warmup,
            started: now,
            previous: now,
            anchor: None,
            first: None,
            last: None,
            interrupted: false,
            finished: false,
            slot: Counts::default(),
            activity: Work::default(),
            totals: [0; 3],
            seconds: [0.; 3],
        }
    }
    fn walking(&self) -> bool {
        matches!(self.scene, WALK_A | WALK_B | WALK_P)
    }
    fn arm(&self) -> Arm {
        self.blocks[self.index].arm
    }
    fn probe_enabled(&self) -> bool {
        matches!(self.scene, WAREHOUSE_CHECK | WAREHOUSE_HW) && self.blocks[self.index].probe
    }
    fn variant(&self) -> Option<usize> {
        match self.arm() {
            Arm::Reference => Some(0),
            Arm::FullStatic if self.scene == WAREHOUSE_CHECK => Some(0),
            Arm::Full => Some(1),
            Arm::Previous => Some(2),
            _ => None,
        }
    }
    fn primary_times(&self) -> (f64, f64) {
        match self.scene {
            WAREHOUSE_CHECK if self.blocks[0].arm == Arm::Reference => (WARMUP, PRESENT_TIME),
            SOLID_CHECK | WAREHOUSE_CHECK | WAREHOUSE_HW => (CHECK_WARMUP, CHECK_TIME),
            MALL_CHECK => (CHECK_WARMUP, MALL_TIME),
            _ => (WARMUP, MEASURE),
        }
    }
    fn duration(&self) -> f64 {
        let (warmup, seconds) = if self.blocks[self.index].probe {
            (PROBE_WARMUP, PROBE)
        } else {
            self.primary_times()
        };
        match self.phase {
            Phase::Warmup => warmup,
            Phase::Walk => WALK_SEGMENT,
            Phase::Yaw | Phase::Move => seconds / 2.,
            Phase::Fixed => seconds,
        }
    }
    fn camera(&mut self, live: Pose, now: f64) -> Pose {
        if self.walking() || self.interrupted {
            return live;
        }
        let (xyz, yaw, pitch) = *self.anchor.get_or_insert(live);
        if xyz
            .into_iter()
            .zip(live.0)
            .any(|(a, b)| (a - b).abs() > 0.05)
        {
            self.interrupted = true;
            return live;
        }
        if !matches!(self.phase, Phase::Yaw | Phase::Move) {
            return (xyz, yaw, pitch);
        }
        // Repeat every five seconds, independent of driver speed and arm length.
        let t = (now - self.started).clamp(0., self.duration());
        let angle = std::f64::consts::TAU * t / 5.;
        let shift = if self.phase == Phase::Move {
            AMPLITUDE * (2. * angle).sin()
        } else {
            0.
        };
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        (
            [xyz[0] + cos * shift, xyz[1], xyz[2] + sin * shift],
            yaw + TURN * angle.sin() as f32,
            pitch,
        )
    }
    fn label(&self) -> String {
        let b = self.blocks[self.index];
        let stage = if b.probe {
            "probe"
        } else if self.walking() {
            "route"
        } else {
            "main"
        };
        let variant = match self.variant() {
            _ if self.scene == WAREHOUSE_HW && b.arm == Arm::ConvertOnly => "C",
            _ if self.scene == WAREHOUSE_HW && b.arm == Arm::NoResident => "D",
            Some(0) => "A",
            Some(1) => "B",
            Some(2) => "P",
            _ => "test",
        };
        format!(
            "DX9 regression scene={} stage={stage} block={} round={} variant={variant} arm={:?} phase={:?} segment={}",
            SCENES[self.scene],
            self.index + 1,
            b.round,
            b.arm,
            self.phase,
            self.segment + 1
        )
    }
    fn close_slot(&mut self, partial: bool) -> String {
        let label = self.label();
        let first = self.first.take();
        let last = self.last;
        // Report the cold costs too. Never fold them into the A/B totals.
        let summary = self.slot.report();
        let cadence = std::mem::take(&mut self.slot.cadence);
        self.slot = Counts {
            cadence: Cadence {
                frames: cadence.frames,
                present: cadence.present,
                upload: cadence.upload,
                gaps: cadence.gaps,
                ..Default::default()
            },
            ..Default::default()
        };
        format!("{label} end partial={partial} first={first:?} last={last:?} {summary}")
    }
    fn frame(
        &mut self,
        now: f64,
        view: View,
        sample: Sample<'_>,
        mut mark: impl FnMut(String),
    ) -> bool {
        let dt = now - std::mem::replace(&mut self.previous, now);
        self.first.get_or_insert(view);
        let translated = self.last.is_some_and(|last| last.0 != view.0);
        let moving = self.last.replace(view).is_some_and(|last| last != view);
        self.slot.record(dt, &sample, moving, translated);
        if self.scene == WAREHOUSE_HW {
            self.warehouse.wet |= sample.work.wet_frames != 0;
        }
        let block = self.blocks[self.index];
        if self.phase != Phase::Warmup && !block.probe {
            let i = self.variant().expect("main arm has a result column");
            if self.scene == WAREHOUSE_HW {
                self.warehouse.pending[i].0 += 1;
                self.warehouse.pending[i].1 += dt;
            } else {
                self.totals[i] += 1;
                self.seconds[i] += dt;
            }
        }
        if now - self.started < self.duration() {
            return false;
        }
        if self.arm() == Arm::Full && !self.blocks[self.index].probe && self.phase != Phase::Warmup
        {
            self.activity.add(self.slot.work);
        }
        mark(self.close_slot(false));
        if self.scene == WAREHOUSE_HW
            && self.phase == Phase::Fixed
            && self
                .blocks
                .get(self.index + 1)
                .is_none_or(|b| b.probe != block.probe)
        {
            let dry = !std::mem::take(&mut self.warehouse.wet);
            let pair = std::mem::take(&mut self.warehouse.pending);
            let stage = if block.probe { "probe" } else { "main" };
            mark(format!(
                "DX9 warehouse round={} stage={stage} dry={dry}",
                block.round
            ));
            if dry && block.probe {
                self.warehouse.dry_quartets += 1;
            } else if dry {
                self.warehouse.dry_pairs += 1;
                for (i, (frames, dt)) in pair.into_iter().enumerate() {
                    self.totals[i] += frames;
                    self.seconds[i] += dt;
                }
            }
        }
        if self.scene < SOLID_CHECK
            && self.index + 1 == MAIN
            && self.blocks.len() > MAIN
            && matches!(self.phase, Phase::Fixed | Phase::Move)
        {
            let mut skipped = Vec::new();
            self.blocks.retain(|b| {
                if !b.probe || exercised(b.arm, &self.activity) {
                    return true;
                }
                if b.round == 1 {
                    skipped.push(b.arm);
                }
                false
            });
            mark(format!(
                "DX9 regression diagnostics scene={} blocks={} no_work={skipped:?}",
                SCENES[self.scene],
                self.blocks.len() - MAIN
            ));
        }
        match self.phase {
            Phase::Warmup if self.walking() => self.phase = Phase::Walk,
            Phase::Warmup if matches!(self.scene, MALL | MALL_CHECK) => self.phase = Phase::Yaw,
            Phase::Warmup => self.phase = Phase::Fixed,
            Phase::Yaw => self.phase = Phase::Move,
            Phase::Walk => self.segment += 1,
            _ if self.index + 1 == self.blocks.len() => {
                self.finished = true;
                return true;
            }
            _ => {
                self.index += 1;
                self.phase = Phase::Warmup;
            }
        }
        self.started = now;
        mark(format!("{} begin", self.label()));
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
        let Some((software, direct)) = self.renderer.as_ref().and_then(|r| r.dx9_trial_device())
        else {
            return self.profiler_status();
        };
        let vp = if software { "swvp" } else { "hwvp" };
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
        self.profile.perf.use_manual_stop();
        let run = Run::new(scene, direct, now);
        let sha = option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown");
        let vanilla = self.model_packs_are_vanilla();
        let renderer = self.renderer.as_ref().unwrap();
        let config = renderer.config();
        let settings = &self.settings.horizon;
        let (warmup, measure) = run.primary_times();
        let reference = match scene {
            WAREHOUSE_CHECK if direct => "FullStatic",
            MALL_CHECK | WALK_P => "previous",
            _ => "e976bb861b",
        };
        let header = format!(
            "DX9 regression scene={} candidate={sha} reference={reference} previous=f002782c3c vp={vp} direct={direct} blocks={} warmup_s={warmup} measure_s={measure} probe_warmup_s={PROBE_WARMUP} probe_s={PROBE} culling={} motion_enabled={} mobs_enabled={} precheck={} vanilla={vanilla} cave={} size={}x{} vsync={} distance={} adapter={}",
            SCENES[scene],
            run.blocks.len(),
            settings.entity_culling.name(),
            settings.d3d9_async_motion_culling,
            settings.d3d9_async_mob_culling,
            settings.entity_culling_precheck,
            settings.cave_culling,
            config.width,
            config.height,
            self.settings.vsync,
            self.settings.render_distance,
            renderer.export_adapter_name()
        );
        mark(&mut self.profile.perf, now, header);
        mark(
            &mut self.profile.perf,
            now,
            format!("{} begin", run.label()),
        );
        self.profile.coverage_trial = Some(run);
        self.notify(lines::started(Some(ProfileSide::Client)));
        self.notify(lines::marked(SCENES[scene]));
    }
    pub(super) fn advance_coverage_trial(
        &mut self,
        now: f64,
        wall_ms: f32,
        cpu_ms: f32,
        entities: u32,
        spans: &[Span],
    ) {
        let Some(run) = &mut self.profile.coverage_trial else {
            return;
        };
        if !self.profile.perf.capturing() {
            return self.finish_coverage_trial(now);
        }
        if let Some(view) = self.locator_camera
            && !run.interrupted
            && self.player.is_some()
            && let Some(renderer) = self.renderer.as_ref().filter(|r| r.is_d3d9())
        {
            let sample = Sample {
                work: self.dx9_scene.get_mut().current,
                cpu_ms,
                wall_ms,
                entities,
                spans,
                chunks: self.world.chunks.len(),
                drawn: self.frame_drawn,
                upload_bytes: renderer.uploaded_bytes(),
            };
            if !run.frame(now, view, sample, |s| mark(&mut self.profile.perf, now, s)) {
                return;
            }
        } else {
            run.interrupted = true;
        }
        if let Err(err) = self.stop_profile(StopReason::Normal) {
            self.notify(lines::error(&err.to_string()));
        }
    }
    pub(super) fn finish_coverage_trial(&mut self, now: f64) {
        let Some(mut run) = self.profile.coverage_trial.take() else {
            return;
        };
        if let Some(r) = self.renderer.as_mut() {
            r.set_dx9_trial(Arm::Full, None);
        }
        let complete = !run.interrupted
            && (run.finished || (run.walking() && run.totals.iter().sum::<u64>() > 0));
        if run.slot.frames != 0 {
            mark(&mut self.profile.perf, now, run.close_slot(true));
        }
        if run.scene == WAREHOUSE_HW {
            mark(
                &mut self.profile.perf,
                now,
                format!(
                    "DX9 warehouse dry_pairs={} dry_quartets={}",
                    run.warehouse.dry_pairs, run.warehouse.dry_quartets
                ),
            );
        }
        let fps = |i: usize| run.totals[i] as f64 / run.seconds[i].max(1e-6);
        mark(
            &mut self.profile.perf,
            now,
            format!(
                "DX9 regression result scene={} complete={complete} interrupted={} blocks={} a_frames={} a_s={:.3} a_fps={:.3} b_frames={} b_s={:.3} b_fps={:.3} p_frames={} p_s={:.3} p_fps={:.3} anchor={:?}",
                SCENES[run.scene],
                run.interrupted,
                run.index + 1,
                run.totals[0],
                run.seconds[0],
                fps(0),
                run.totals[1],
                run.seconds[1],
                fps(1),
                run.totals[2],
                run.seconds[2],
                fps(2),
                run.anchor
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample<'static> {
        Sample {
            spans: &[],
            work: Work::default(),
            cpu_ms: 8.,
            wall_ms: 10.,
            drawn: true,
            chunks: 9,
            entities: 42,
            upload_bytes: 0,
        }
    }

    #[test]
    fn warehouse_keeps_queries_out_of_pairs_and_balances_converter_controls() {
        use Arm::*;
        let mut run = Run::new(WAREHOUSE_HW, false, 0.);
        assert_eq!(run.blocks.len(), 72);
        for group in run.blocks.chunks_exact(6) {
            assert_eq!(group[0].round, group[5].round);
            assert!(group[..2].iter().all(|b| !b.probe));
            assert!(group[2..].iter().all(|b| b.probe));
            for arm in [Reference, Full] {
                assert!(group[..2].iter().any(|b| b.arm == arm));
            }
            for arm in [Reference, Full, ConvertOnly, NoResident] {
                assert!(group[2..].iter().any(|b| b.arm == arm));
            }
        }
        for arm in [Reference, Full, ConvertOnly, NoResident] {
            for pos in 0..6 {
                let visits = run
                    .blocks
                    .chunks_exact(6)
                    .filter(|b| b[pos].arm == arm)
                    .count();
                let expected = if pos >= 2 {
                    3
                } else if matches!(arm, Reference | Full) {
                    6
                } else {
                    0
                };
                assert_eq!(visits, expected);
            }
            for next in [Reference, Full, ConvertOnly, NoResident] {
                let n = run
                    .blocks
                    .chunks_exact(6)
                    .flat_map(|b| b[2..].windows(2))
                    .filter(|w| w[0].arm == arm && w[1].arm == next)
                    .count();
                assert_eq!(n, if arm == next { 0 } else { 3 });
            }
        }
        let mut t = 0.;
        loop {
            assert_eq!(run.probe_enabled(), run.index % 6 >= 2);
            t += run.duration();
            if run.frame(t, ([0.; 3], 0., 0., 0.), sample(), |_| {}) {
                break;
            }
            assert!(t < 1056.);
        }
        assert_eq!(t, 1056.);
        assert_eq!(run.seconds, [216., 216., 0.]);
        assert_eq!(run.warehouse.dry_pairs, 12);
        assert_eq!(run.warehouse.dry_quartets, 12);
    }

    #[test]
    fn warehouse_excludes_the_whole_wet_set_and_keeps_the_other_set() {
        let mut run = Run::new(WAREHOUSE_HW, false, 0.);
        let mut marks = Vec::new();
        let mut t = 0.;
        loop {
            // Rain in B, then in the next quartet's final warmup.
            let wet = (run.index == 1 && run.phase == Phase::Fixed)
                || (run.index == 11 && run.phase == Phase::Warmup);
            let mut s = sample();
            s.work.wet_frames = u64::from(wet);
            t += run.duration();
            if run.frame(t, ([0.; 3], 0., 0., 0.), s, |m| marks.push(m)) {
                break;
            }
        }
        assert_eq!(run.totals, [11, 11, 0]);
        assert_eq!(run.seconds, [198., 198., 0.]);
        assert_eq!(run.warehouse.dry_pairs, 11);
        assert_eq!(run.warehouse.dry_quartets, 11);
        let wet: Vec<_> = marks
            .iter()
            .filter(|s| s.ends_with("dry=false"))
            .map(String::as_str)
            .collect();
        assert_eq!(
            wet,
            [
                "DX9 warehouse round=1 stage=main dry=false",
                "DX9 warehouse round=2 stage=probe dry=false"
            ]
        );
        assert_eq!(
            marks
                .iter()
                .filter(|s| s.contains(" wet_frames=1 "))
                .count(),
            2
        );
        assert!(
            marks
                .iter()
                .any(|s| s.contains("variant=C arm=ConvertOnly"))
        );
        assert!(marks.iter().any(|s| s.contains("variant=D arm=NoResident")));
    }

    #[test]
    fn targeted_repeats_balance_order_exclude_queries_and_stop() {
        use Arm::*;
        for (scene, direct) in [
            (SOLID_CHECK, true),
            (SOLID_CHECK, false),
            (WAREHOUSE_CHECK, true),
            (WAREHOUSE_CHECK, false),
        ] {
            let mut run = Run::new(scene, direct, 0.);
            let present = scene == WAREHOUSE_CHECK && !direct;
            let n = 3;
            let main = 12 * n;
            let a = if scene == WAREHOUSE_CHECK && direct {
                FullStatic
            } else {
                Reference
            };
            for row in run.blocks[..main].chunks_exact(n) {
                assert_eq!(row.iter().filter(|b| b.arm == a).count(), 1);
                assert_eq!(row.iter().filter(|b| b.arm == Full).count(), 1);
                assert_eq!(row.iter().filter(|b| b.arm == Previous).count(), n - 2);
            }
            for column in 0..n {
                for arm in [a, Full] {
                    assert_eq!(
                        run.blocks[column..main]
                            .iter()
                            .step_by(n)
                            .filter(|b| b.arm == arm)
                            .count(),
                        12 / n
                    );
                }
            }
            let mut t = 0.;
            loop {
                assert_eq!(run.probe_enabled(), present && run.index >= main);
                t += run.duration();
                if run.frame(t, ([0.; 3], 0., 0., 0.), sample(), |_| {}) {
                    break;
                }
                assert!(t < 1300.);
            }
            assert!(run.finished);
            if present {
                assert_eq!(t, 1224.);
                assert_eq!(run.seconds, [300.; 3]);
                for arm in [Reference, Full, NoResident] {
                    assert_eq!(
                        run.blocks[main..].iter().filter(|b| b.arm == arm).count(),
                        6
                    );
                }
            } else {
                assert_eq!(t, 720.);
                assert_eq!(run.seconds, [216.; 3]);
            }
        }
    }

    #[test]
    fn controller_closes_after_six_equal_pairs_and_four_mirrored_diagnostics() {
        use Arm::*;
        for scene in [0, SOLID, MALL] {
            for direct in [false, true] {
                let mut run = Run::new(scene, direct, 0.);
                for pair in run.blocks[..MAIN].chunks_exact(2) {
                    assert_eq!(pair[0].round, pair[1].round);
                    assert_ne!(pair[0].arm, pair[1].arm);
                }
                assert_eq!(
                    run.blocks[..MAIN]
                        .iter()
                        .step_by(2)
                        .filter(|b| b.arm == Reference)
                        .count(),
                    3
                );
                let probes = &run.blocks[MAIN..];
                if scene == SOLID {
                    assert!(probes.is_empty());
                } else {
                    let count = |arm| probes.iter().filter(|b| b.arm == arm).count();
                    assert_eq!(count(Full), 8);
                    assert_eq!(count(NoMotion), if scene == MALL { 4 } else { 0 });
                    assert_eq!(count(NoMobWalls), 4);
                    for a in [
                        StagedDynamic,
                        FullStatic,
                        ResidentItems,
                        NoItemLayout,
                        NoItemJoin,
                        NoItemFilter,
                    ] {
                        assert_eq!(count(a), if direct { 4 } else { 0 });
                    }
                    for pair in probes.chunks_exact(probes.len() / 2) {
                        assert!(
                            pair.iter()
                                .map(|b| b.arm)
                                .eq(pair.iter().rev().map(|b| b.arm))
                        );
                    }
                }
                let mut seconds = 0.;
                let mut measured = [0; 3];
                for _ in 0..300 {
                    let idx = usize::from(run.arm() != Reference);
                    let expected = run.label();
                    let main = run.index < MAIN && run.phase != Phase::Warmup;
                    if main {
                        measured[idx] += 1;
                    }
                    seconds += run.duration();
                    let mut labels = Vec::new();
                    let done =
                        run.frame(seconds, ([0.; 3], 0., 0., 1.), sample(), |s| labels.push(s));
                    assert!(labels[0].starts_with(&expected));
                    if done {
                        break;
                    }
                }
                assert!(run.finished);
                assert_eq!(run.seconds, [300., 300., 0.]);
                assert_eq!(run.totals, measured);
                assert_eq!(seconds, 636. + 12. * (run.blocks.len() - MAIN) as f64);
                if scene != SOLID {
                    assert!(
                        run.blocks[MAIN..]
                            .iter()
                            .all(|b| matches!(b.arm, Full | NoMotion | NoMobWalls))
                    );
                }
            }
        }
    }

    #[test]
    fn work_gates_diagnostics_without_ever_omitting_the_two_switches() {
        use Arm::*;
        let work = Work {
            dynamic_input: 12,
            carts: 1,
            shelf_resident: 8,
            ..Work::default()
        };
        for a in [
            NoMotion,
            NoMobWalls,
            NoResident,
            NoFlat,
            NoCartSharing,
            NoItemJoin,
        ] {
            assert!(exercised(a, &work));
        }
        for a in [FullStatic, NoCompactFoil, NoUvPlans, StagedDynamic] {
            assert!(!exercised(a, &work));
        }
    }
    #[test]
    fn active_mall_runs_the_whole_matrix_and_excludes_diagnostics_from_primary_fps() {
        let mut run = Run::new(MALL, true, 0.);
        let work = Work {
            carts: 1,
            shelf_items: 1,
            moving_wall_queries: 1,
            shelf_deferred: 4,
            shelf_resident: 8,
            dynamic_input: 4,
            static_tested: 8,
            uv_calls: 1,
            compact_foil: 1,
            up_vertices: 4,
            ..Work::default()
        };
        let blocks = run.blocks.clone();
        let mut measured = 0;
        let mut time = 0.;
        for _ in 0..300 {
            time += run.duration();
            let done = run.frame(
                time,
                ([0.; 3], 0., 0., 0.),
                Sample { work, ..sample() },
                |s| {
                    if s.contains("stage=probe") && s.contains("phase=Move") && s.contains(" end ")
                    {
                        measured += 1;
                    }
                },
            );
            if done {
                break;
            }
        }
        assert_eq!(run.blocks, blocks);
        assert!(run.finished);
        assert_eq!(measured, 84);
        assert_eq!(run.seconds, [300., 300., 0.]);
        assert_eq!(time, 1644.);
    }

    #[test]
    fn mall_recheck_repeats_both_camera_paths_for_the_previous_and_new_client() {
        let mut run = Run::new(MALL_CHECK, true, 0.);
        let mut t = 0.;
        let mut views = Vec::new();
        let eye = ([0.; 3], 0., 0.);
        loop {
            let p = run.camera(eye, t + 0.625);
            if run.phase != Phase::Warmup {
                assert!(!run.probe_enabled());
                views.push((run.arm(), run.phase, p));
            }
            t += run.duration();
            if run.frame(t, (p.0, p.1, p.2, 0.), sample(), |_| {}) {
                break;
            }
            assert!(t < 645.);
        }
        assert_eq!(t, 640.);
        assert_eq!(run.seconds, [0., 300., 300.]);
        assert_eq!(views.len(), 40);
        for pair in views.chunks_exact(4) {
            assert_ne!(pair[0].0, pair[2].0);
            assert_eq!(pair[0].1, Phase::Yaw);
            assert_eq!(pair[1].1, Phase::Move);
            assert_ne!(pair[0].2.0, pair[1].2.0);
            assert_eq!(pair[0].2, pair[2].2);
            assert_eq!(pair[1].2, pair[3].2);
        }
    }
    #[test]
    fn walk_records_past_the_default_limit_without_taking_over_the_camera() {
        for (scene, arm) in [
            (WALK_A, Arm::Reference),
            (WALK_B, Arm::Full),
            (WALK_P, Arm::Previous),
        ] {
            let mut run = Run::new(scene, true, 0.);
            for t in 1..=650 {
                let p = ([t as f64, 10., 0.], t as f32, 50.);
                assert_eq!(run.camera(p, t as f64), p);
                assert!(!run.frame(t as f64, (p.0, p.1, p.2, 0.), sample(), |_| {}));
                assert_eq!(run.arm(), arm);
            }
            assert!(!run.interrupted);
            assert_eq!(run.totals.iter().sum::<u64>(), 647);
            assert_eq!(run.slot.frames, 7);
        }
    }

    #[test]
    fn camera_repeats_identically_for_different_arms_and_releases_after_teleport() {
        let mut run = Run::new(MALL, false, 0.);
        let p = ([0.; 3], 0., 20.);
        assert_eq!(run.camera(p, 0.), p);
        run.phase = Phase::Yaw;
        assert_eq!(run.camera(p, 1.25), ([0.; 3], 6., 20.));
        run.phase = Phase::Move;
        let view = run.camera(p, 0.625);
        assert!((view.0[0] - 0.18).abs() < 1e-8);
        run.index = MAIN;
        run.started = 200.;
        assert_eq!(run.camera(p, 200.625), view);
        let next = ([1.; 3], 20., 10.);
        assert_eq!(run.camera(next, 201.), next);
        assert!(run.interrupted);
    }

    #[test]
    fn reference_bypasses_markers_and_the_two_switches_are_independent() {
        use Arm::*;
        assert_eq!(Plan::for_arm(Reference), Plan::default());
        assert!(ConvertOnly.live_items());
        assert_eq!(
            Plan::for_arm(ConvertOnly),
            Plan {
                flat: true,
                ..Plan::default()
            }
        );
        let all = Plan::for_arm(Full);
        assert!(
            all.motion
                && all.mobs
                && all.decor
                && all.shelves
                && all.carts
                && all.flat
                && all.defer
        );
        assert_eq!(Plan::for_arm(NoMobWalls), Plan { mobs: false, ..all });
        assert_eq!(
            Plan::for_arm(NoMotion),
            Plan {
                motion: false,
                ..all
            }
        );
        assert!(!Plan::for_arm(LiveItems).defer);
        assert!(!Plan::for_arm(EagerItems).defer);
    }

    #[test]
    fn slow_frame_and_its_present_cost_stay_paired() {
        let mut slot = Counts::default();
        let spans = [
            Span {
                name: "entity_geometry",
                ms: 2.,
                depth: 0,
                cpu_ms: 2.,
            },
            Span {
                name: "entities",
                ms: 3.,
                depth: 0,
                cpu_ms: 3.,
            },
            Span {
                name: "d3d9_present",
                ms: 40.,
                depth: 0,
                cpu_ms: 1.,
            },
        ];
        let mut s = sample();
        s.spans = &spans;
        s.work.present_call_ns = 39_000_000;
        s.work.end_scene_ns = 7_000;
        s.work.present_cpu_ns = 1_000_000;
        s.work.present_cpu_n = 1;
        slot.record(0.052, &s, false, false);
        slot.record(0.040, &sample(), false, false);
        s.spans = &spans[..2];
        slot.record(0.016, &s, false, false);
        assert_eq!(slot.cadence.over[1], 2);
        assert_eq!(slot.slow.finish_n, 1);
        assert_eq!(slot.slow.under_budget, 1);
        assert_eq!(slot.slow.entity_ns, 5_000_000);
        assert_eq!(slot.slow.call_ns, 39_000_000);
        assert_eq!(slot.slow.end_ns, 7_000);
        assert_eq!(slot.slow.thread_ns, 1_000_000);
        assert_eq!(slot.slow.thread_n, 1);
        assert!(slot.report().contains(" slow_finish_ns=40000000 "));
    }

    #[test]
    fn tails_distinguish_a_short_present_from_an_upload_stall_and_missing_data() {
        let mut slot = Counts::default();
        let spans = [
            Span {
                name: "upload_queue",
                ms: 17.,
                depth: 1,
                cpu_ms: 1.,
            },
            Span {
                name: "d3d9_present",
                ms: 2.,
                depth: 1,
                cpu_ms: 1.,
            },
        ];
        for _ in 0..99 {
            slot.record(0.010, &sample(), false, false);
        }
        let mut stall = sample();
        stall.work.present_gap_us = 41000;
        stall.spans = &spans;
        slot.record(0.040, &stall, false, false);
        let s = slot.report();
        for metric in [
            "gt_30hz=1 ",
            "frame_p99_ms=10.000 ",
            "frame_slow1_ms=40.000 ",
            "gap_n=1 ",
            "gap_p50_ms=41.000 ",
            "present_n=1 ",
            "worst_present_ms=2.000 ",
            "worst_upload_ms=17.000 ",
        ] {
            assert!(s.contains(metric), "{metric}");
        }
    }
}
