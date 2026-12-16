//! Report matched DX9 terrain experiments, excluding blocks crossing an arm switch.
use horizon_perf::read_capture;
use horizon_perf_format::v1::Side;
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    path::Path,
};

fn field_value<'a>(message: &'a str, key: &str) -> Option<&'a str> {
    message
        .split_whitespace()
        .filter_map(|s| s.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}

#[derive(Default)]
struct SolidTriplet {
    costs: [Option<(f64, f64)>; 3],
}

impl SolidTriplet {
    fn print(&self, phase: &str, group: usize) {
        for (label, left, right) in [("B-A", 1, 0), ("C-B", 2, 1), ("C-A", 2, 0)] {
            if phase == "sweep" && label == "C-B" {
                // C disables reuse on A. It does not run B's gap search.
                continue;
            }
            if let (Some((x, px)), Some((y, py))) = (self.costs[left], self.costs[right]) {
                println!(
                    "{phase} triplet {group} {label}  Solid + plan {:+.3} ms/frame  plan {:+.3} ms/frame",
                    x - y,
                    px - py
                );
            } else {
                println!("{phase} triplet {group} {label}  missing measured arm");
            }
        }
    }
}

const TIMING_FIELDS: [&str; 9] = [
    "frames",
    "pass_ns",
    "prepare_ns",
    "order_ns",
    "clip_ns",
    "orders",
    "clips",
    "draws",
    "vertices",
];
#[derive(Default)]
struct Timing([u64; 9]);
impl Timing {
    fn include(&mut self, line: &str) {
        let mut values = [0; 9];
        for (value, key) in values.iter_mut().zip(TIMING_FIELDS) {
            let Some(v) = field_value(line, key).and_then(|v| v.parse::<u64>().ok()) else {
                return;
            };
            *value = v;
        }
        for (sum, v) in self.0.iter_mut().zip(values) {
            *sum += v;
        }
    }
    fn print(&self) {
        let [
            frames,
            pass,
            prepare,
            order,
            clip,
            orders,
            clips,
            draws,
            vertices,
        ] = self.0;
        if frames == 0 || pass == 0 {
            return;
        }
        let ms = |ns| ns as f64 / (1e6 * frames as f64);
        let pct = |ns| ns as f64 * 100. / pass as f64;
        println!(
            "  {} timed frames: TS {:.4} ms/frame, range preparation {:.5} ms ({:.2}%), order rebuild {:.5} ms ({:.2}%), view trim rebuild {:.5} ms ({:.2}%)",
            frames,
            ms(pass),
            ms(prepare),
            pct(prepare),
            ms(order),
            pct(order),
            ms(clip),
            pct(clip)
        );
        println!(
            "  section order/trim rebuilds {orders}/{clips}, {:.1} draws and {:.0} vertices per timed frame",
            draws as f64 / frames as f64,
            vertices as f64 / frames as f64
        );
    }
}

// Snapshot intervals can straddle the first/last measured block. Require
// movement on both axes across the large majority of rendered frames.
fn motion_covered([steps, shifted, turned]: [u64; 3], frames: u64) -> bool {
    steps > 0 && shifted.min(turned) as f64 >= 0.9 * steps.max(frames) as f64
}

#[test]
fn moving_slots_require_both_rotation_and_translation() {
    assert!(motion_covered([999, 996, 996], 1000));
    assert!(!motion_covered([999, 0, 999], 1000));
    assert!(!motion_covered([999, 999, 0], 1000));
    assert!(!motion_covered([12, 12, 12], 1000));
    assert!(!motion_covered([0; 3], 0));
}

#[derive(Default)]
struct DetailWork {
    frames: u64,
    tests: u64,
    removed: u64,
}

impl DetailWork {
    fn include(&mut self, value: impl Fn(&str) -> Option<u64>, cold: bool) {
        if let [Some(n), Some(tests), Some(removed)] =
            ["detail_frames", "detail_tests_sum", "detail_removed_sum"].map(&value)
        {
            // The sums cover the full interval even if its last frame was cold.
            self.frames += n;
            self.tests += tests;
            self.removed += removed;
        } else if !cold
            && let [Some(tests), Some(removed)] = ["detail_tests", "detail_removed"].map(value)
        {
            // Earlier Solid6 A/B builds recorded a single resident frame.
            self.frames += 1;
            self.tests += tests;
            self.removed += removed;
        }
    }
}

#[test]
fn detail_counts_use_frame_totals_even_on_a_cold_boundary() {
    let mut work = DetailWork::default();
    for (name, cold) in [
        (
            "detail_frames=4 detail_tests_sum=20 detail_removed_sum=48",
            true,
        ),
        (
            "detail_frames=2 detail_tests_sum=4 detail_removed_sum=8",
            false,
        ),
        ("detail_tests=3 detail_removed=12", false),
        ("detail_tests=3 detail_removed=12", true),
    ] {
        work.include(|key| field_value(name, key)?.parse().ok(), cold);
    }
    assert_eq!((work.frames, work.tests, work.removed), (7, 27, 68));
}

#[derive(Default)]
struct SweepWork {
    frames: u64,
    checks: u64,
    removed: u64,
    direct: u64,
}

impl SweepWork {
    fn include(&mut self, value: impl Fn(&str) -> Option<u64>) {
        if let [Some(n), Some(checks), Some(removed), Some(direct)] = [
            "detail_frames",
            "gap_tests_sum",
            "gap_removed_sum",
            "direct_frames",
        ]
        .map(value)
        {
            self.frames += n;
            self.checks += checks;
            self.removed += removed;
            self.direct += direct;
        }
    }

    fn covers(&self, arm: &str, detail: &DetailWork, reused: u64, cold: u64) -> bool {
        if detail.tests == 0 || self.frames != detail.frames || self.frames == 0 {
            return false;
        }
        // Zero savings after real tests is meaningful. Zero cache hits is
        // also a valid A measurement on a constantly changing view.
        let no_gap = self.checks == 0 && self.removed == 0;
        match arm {
            "A" => self.direct == 0 && no_gap,
            "B" => self.direct == 0 && self.checks > 0,
            "C" => {
                no_gap
                    && reused == 0
                    && self.direct > 0
                    && self.direct <= self.frames
                    && self.direct + cold >= self.frames
            }
            _ => false,
        }
    }
}

#[test]
fn separate_gap_and_reuse_experiments_require_their_own_work() {
    let detail = DetailWork {
        frames: 20,
        tests: 500,
        removed: 0,
    };
    let mut work = SweepWork {
        frames: 20,
        ..Default::default()
    };
    assert!(work.covers("A", &detail, 0, 0));
    assert!(!work.covers("B", &detail, 0, 0));
    work.checks = 44;
    assert!(work.covers("B", &detail, 1, 0));
    assert!(!work.covers("A", &detail, 0, 0));
    work.direct = 20;
    assert!(!work.covers("C", &detail, 0, 0));
    work.checks = 0;
    assert!(work.covers("C", &detail, 0, 0));
    assert!(!work.covers("C", &detail, 1, 0));
    work.direct = 19;
    assert!(!work.covers("C", &detail, 0, 0));
    assert!(work.covers("C", &detail, 0, 1));
}

fn report(path: &Path) -> Result<(), Box<dyn Error>> {
    let capture = read_capture(&std::fs::read(path)?)?;
    println!("{}", path.display());
    let mut fog_probe = None;
    let mut detail_probe = None;
    for m in capture.marks.iter().filter(|m| m.side() == Side::Client) {
        if m.name.starts_with("DX9 fog probe ") {
            fog_probe = field_value(&m.name, "status");
            println!("{}", m.name);
        } else if m.name.starts_with("DX9 detail probe ") {
            detail_probe = field_value(&m.name, "status");
            println!("{}", m.name);
        } else if m.name.starts_with("DX9 graphics ") {
            println!("{}", m.name);
        }
    }
    if fog_probe.or(detail_probe).is_some_and(|s| s != "ok") {
        println!("Warmup failed. Diagnostic capture only, no A/B comparison.");
        return Ok(());
    }
    let ids: HashMap<_, _> = capture
        .strings
        .iter()
        .filter(|s| s.side() == Side::Client)
        .map(|s| (s.text.as_str(), s.id))
        .collect();
    let thread = *ids
        .get("Render thread")
        .ok_or("missing client Render thread")?;
    let ts = *ids
        .get("terrain translucent")
        .ok_or("missing DX9 terrain translucent span")?;
    let solid = *ids
        .get("terrain solid")
        .ok_or("missing DX9 terrain solid span")?;
    let stop = capture
        .stop
        .iter()
        .find(|s| s.side() == Side::Client)
        .ok_or("missing client stop")?
        .t;
    let marks: Vec<_> = capture
        .marks
        .iter()
        .filter(|m| {
            m.side() == Side::Client
                && (m.name.starts_with("DX9 TS slot=") || m.name.starts_with("DX9 Solid slot="))
        })
        .collect();
    if marks.is_empty() {
        let summary = capture
            .spans
            .iter()
            .find(|s| s.side() == Side::Client && s.thread == thread && s.count > 0)
            .ok_or("missing frame summary")?;
        let cost = |id| {
            summary
                .spans
                .iter()
                .filter(|s| s.name == id)
                .map(|s| s.wall_ms)
                .sum::<f64>()
                / summary.count as f64
        };
        println!(
            "baseline  {:.2} s  {} frames  {:.2} FPS  TS {:.3} ms/frame  Solid {:.3} ms/frame",
            stop,
            summary.count,
            summary.count as f64 / stop,
            cost(ts),
            cost(solid)
        );
        return Ok(());
    }
    let mut by_arm: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    let mut timings: BTreeMap<&str, Timing> = BTreeMap::new();
    let mut totals: BTreeMap<&str, (u64, f64)> = BTreeMap::new();
    let experiment = marks[0]
        .name
        .split_whitespace()
        .find_map(|s| s.strip_prefix("trial="))
        .unwrap_or("ts_ab");
    println!("experiment {experiment}");
    let sweep = experiment == "solid7_abc";
    let moving = sweep || matches!(experiment, "solid5_fog_ab" | "solid6_ab");
    let fog = matches!(experiment, "solid5_ab" | "solid5_fog_ab");
    let matched = moving || fog || matches!(experiment, "solid3_ab" | "solid4_ab");
    let solid_trial = matched || matches!(experiment, "solid1_ab" | "solid2_abc" | "solid6_abc");
    let mut triplets = BTreeMap::<(&str, usize), SolidTriplet>::new();
    let mut solid_pairs: BTreeMap<usize, [Option<(f64, f64)>; 2]> = BTreeMap::new();
    let plan = ids.get("terrain indices/cold draws").copied();
    let validate = ids.get("d3d9_solid_validate").copied();
    let batch = ids.get("d3d9_solid_batch").copied();
    let entities = ids.get("entities").copied();
    let prepare_entities = ids.get("pr_entities").copied();
    if solid_trial && plan.is_none() {
        return Err("missing Solid planning span".into());
    }
    for (i, mark) in marks.iter().enumerate() {
        let fields: HashMap<_, _> = mark
            .name
            .split_whitespace()
            .filter_map(|s| s.split_once('='))
            .collect();
        let arm = *fields.get("arm").ok_or("missing arm")?;
        let slot = *fields.get("slot").ok_or("missing slot")?;
        let turn = experiment == "solid6_abc" && fields.get("phase") == Some(&"turn");
        if fields.get("phase") != Some(&"measure") && !turn {
            if fields.get("phase") == Some(&"warmup")
                && !marks[i + 1..]
                    .iter()
                    .take_while(|m| field_value(&m.name, "phase") != Some("warmup"))
                    .any(|m| {
                        field_value(&m.name, "phase") == Some("measure")
                            && field_value(&m.name, "slot") == Some(slot)
                    })
            {
                println!("slot {slot} {arm}: no measurement");
            }
            continue;
        }
        let end = marks.get(i + 1).map_or(stop, |m| m.t);
        // Keep only full sweeps. A delayed upload can otherwise bias one arm
        // towards just the left or right half of a ten-second cycle.
        let (begin, end) = if moving {
            ((mark.t / 10.).ceil() * 10., (end / 10.).floor() * 10.)
        } else {
            (mark.t, end)
        };
        let mut frames = 0u64;
        let mut seconds = 0.;
        let mut sums = [0.; 7];
        for block in capture.span_blocks.iter().filter(|b| {
            b.side() == Side::Client
                && b.thread == thread
                && b.t0 >= begin
                && b.t0 + f64::from(b.block_s) <= end
        }) {
            for (&id, &wall) in block.span.iter().zip(&block.wall_ms) {
                if id == ts {
                    sums[0] += f64::from(wall);
                }
                if Some(id) == entities {
                    sums[3] += f64::from(wall);
                }
                if Some(id) == prepare_entities {
                    sums[4] += f64::from(wall);
                }
                if Some(id) == plan {
                    sums[2] += f64::from(wall);
                }
                if Some(id) == validate {
                    sums[5] += f64::from(wall);
                }
                if Some(id) == batch {
                    sums[6] += f64::from(wall);
                }
                if id == solid {
                    sums[1] += f64::from(wall);
                }
            }
            seconds += f64::from(block.block_s);
            frames += u64::from(block.units);
        }
        if frames == 0 {
            println!("slot {slot} {arm}: no complete measured blocks");
            continue;
        }
        let [
            alpha,
            solid,
            planning,
            entity_ms,
            prepare_ms,
            validation_ms,
            batch_ms,
        ] = sums.map(|s| s / frames as f64);
        if experiment == "solid6_abc" {
            let phase = if turn { "turn" } else { "standing" };
            let group = slot
                .parse::<usize>()?
                .checked_sub(1)
                .ok_or("invalid Solid slot")?
                / 3
                + 1;
            let index = match arm {
                "A" => 0,
                "B" => 1,
                "C" => 2,
                _ => return Err("unexpected Solid6 arm".into()),
            };
            let mut counts = [0u64; 5];
            for m in capture.marks.iter().filter(|m| {
                m.side() == Side::Client
                    && m.name.starts_with("DX9 Solid view ")
                    && field_value(&m.name, "slot") == Some(slot)
                    && field_value(&m.name, "arm") == Some(arm)
                    && field_value(&m.name, "phase") == Some(phase)
            }) {
                for (sum, key) in counts.iter_mut().zip([
                    "frames",
                    "hits",
                    "detail_tests",
                    "detail_removed",
                    "cold_frames",
                ]) {
                    *sum += field_value(&m.name, key)
                        .ok_or("incomplete Solid6 view counters")?
                        .parse::<u64>()?;
                }
            }
            let [sampled, hits, tests, removed, cold] = counts;
            let divisor = sampled.max(1) as f64;
            println!(
                "  {phase} slot {slot} {arm}  {hits}/{sampled} view hits, {:.1} detail tests/frame, {:.0} detail vertices trimmed before coalescing, {cold} cold frames",
                tests as f64 / divisor,
                removed as f64 / divisor
            );
            // Only compare the same full ten-second arc across all arms.
            if !turn
                || (seconds == 10.
                    && cold == 0
                    && sampled != 0
                    && marks
                        .get(i + 1)
                        .is_some_and(|m| field_value(&m.name, "phase") == Some("settle")))
            {
                triplets.entry((phase, group)).or_default().costs[index] =
                    Some((solid + planning, planning));
            } else {
                println!("  incomplete or cold turn excluded");
            }
        }
        let label = if turn { "turn slot" } else { "slot" };
        println!(
            "{label} {slot} {arm}  {seconds:.0} s  {frames} frames  {:.2} FPS  TS {alpha:.3} ms/frame  Solid {solid:.3} ms/frame",
            frames as f64 / seconds
        );
        if solid_trial {
            if entities.is_some() {
                println!("  entities {entity_ms:.3} ms/frame");
                if prepare_entities.is_some() {
                    println!(
                        "  entity preparation {prepare_ms:.3} ms/frame, preparation + opaque pass {:.3} ms/frame",
                        prepare_ms + entity_ms
                    );
                }
            }
            println!(
                "  Solid plan/cold {planning:.3} ms/frame; combined {:.3} ms/frame",
                solid + planning
            );
            if sweep && validate.is_some() && batch.is_some() {
                println!(
                    "  included in planning: final cache sort/compare {validation_ms:.4} ms/frame, batch rebuild {batch_ms:.4} ms/frame"
                );
            }
            if let Some(index) = capture.marks.iter().find(|m| {
                m.side() == Side::Client
                    && m.name.starts_with("DX9 Solid index ")
                    && field_value(&m.name, "slot") == Some(slot)
                    && field_value(&m.name, "arm") == Some(arm)
            }) {
                if let Some(bytes) = field_value(&index.name, "bytes") {
                    println!("  resident face index: {bytes} bytes");
                }
                if let Some(bytes) = field_value(&index.name, "edge_bytes") {
                    println!("  resident edge index: {bytes} bytes");
                }
                if let Some(bytes) = field_value(&index.name, "detail_bytes") {
                    println!("  detail bytes included in edge index: {bytes}");
                }
            }
            let mut motion = [0u64; 3];
            let mut activity = [0u64; 4];
            let mut detail = DetailWork::default();
            let mut work = SweepWork::default();
            let mut fog_samples = 0u32;
            let mut fog_counts = [0u64; 5];
            let mut totals = [0u64; 3];
            let mut gaps = [0u64; 2];
            let mut edge_totals = [0u64; 2];
            let mut edge_samples = 0u32;
            let mut parent_checks = 0u64;
            let mut contained_packets = 0u64;
            let mut parent_samples = 0u32;
            let mut gap_samples = 0u32;
            let mut resident = 0u32;
            let mut cold = 0u32;
            for m in capture.marks.iter().filter(|m| {
                m.side() == Side::Client
                    && m.t >= begin
                    && m.t < end
                    && m.name.starts_with("DX9 Solid work ")
            }) {
                let value =
                    |key: &str| field_value(&m.name, key).and_then(|v| v.parse::<u64>().ok());
                if let [Some(draws), Some(vertices), Some(removed), Some(cold_bytes)] =
                    ["draws", "vertices", "plane_removed", "cold_bytes"].map(value)
                {
                    for (key, sum) in ["view_steps", "shifted", "turned"]
                        .into_iter()
                        .zip(&mut motion)
                    {
                        *sum += value(key).unwrap_or(0);
                    }
                    for (key, sum) in [
                        "reused_frames",
                        "cold_frames",
                        "mesh_upload_bytes",
                        "changed_draws",
                    ]
                    .into_iter()
                    .zip(&mut activity)
                    {
                        *sum += value(key).unwrap_or(0);
                    }
                    if sweep {
                        if field_value(&m.name, "arm") != Some(arm)
                            || field_value(&m.name, "slot") != Some(slot)
                        {
                            return Err("Solid7 work marker outside its slot".into());
                        }
                        work.include(value);
                    }
                    if sweep || experiment == "solid6_ab" {
                        detail.include(value, cold_bytes != 0);
                    }
                    if cold_bytes != 0 {
                        cold += 1;
                        continue;
                    }
                    resident += 1;
                    if let [Some(interior), Some(bridged)] =
                        ["interior_removed", "bridged"].map(value)
                    {
                        gap_samples += 1;
                        gaps[0] += interior;
                        gaps[1] += bridged;
                    }
                    if let [Some(removed), Some(tests)] = ["edge_removed", "edge_tests"].map(value)
                    {
                        edge_samples += 1;
                        edge_totals[0] += removed;
                        edge_totals[1] += tests;
                    }
                    if let [Some(checks), Some(packets)] =
                        ["parent_tests", "contained_packets"].map(value)
                    {
                        parent_checks += checks;
                        contained_packets += packets;
                        parent_samples += 1;
                    }
                    if let [Some(d), Some(v), Some(s), Some(w), Some(bytes)] = [
                        "fog_eligible",
                        "fog_eligible_vertices",
                        "fog_changed",
                        "fog_changed_vertices",
                        "fog_plan_bytes",
                    ]
                    .map(value)
                    {
                        fog_samples += 1;
                        for (sum, count) in fog_counts.iter_mut().zip([d, v, s, w, bytes]) {
                            *sum += count;
                        }
                    }
                    for (sum, v) in totals.iter_mut().zip([draws, vertices, removed]) {
                        *sum += v;
                    }
                }
            }
            if resident > 0 {
                let [d, v, r] = totals.map(|v| v as f64 / f64::from(resident));
                println!(
                    "  {resident} resident snapshots: {d:.1} solid draws, {v:.0} submitted vertices, {r:.0} plane-trimmed before coalescing"
                );
            }
            if gap_samples > 0 {
                let [i, b] = gaps.map(|v| v as f64 / f64::from(gap_samples));
                let reason = if sweep { "off-screen" } else { "back-facing" };
                println!(
                    "  {gap_samples} resident snapshots: {i:.0} internal {reason} vertices removed before coalescing, {b:.0} clipped vertices bridged"
                );
            }
            if edge_samples > 0 {
                let [removed, tests] = edge_totals.map(|v| v as f64 / f64::from(edge_samples));
                println!(
                    "  {edge_samples} resident snapshots: {tests:.1} edge groups checked, {removed:.0} extra vertices clipped before coalescing"
                );
            }
            if parent_samples > 0 {
                let samples = f64::from(parent_samples);
                println!(
                    "  {parent_samples} resident snapshots: {:.1} parent boxes tested, {:.1} packets skipped child frustum checks",
                    parent_checks as f64 / samples,
                    contained_packets as f64 / samples
                );
            }
            if fog_samples > 0 {
                let [d, v, s, w, bytes] = fog_counts.map(|x| x as f64 / f64::from(fog_samples));
                println!(
                    "  {fog_samples} resident fog snapshots: {s:.1}/{d:.1} eligible draws specialized, {w:.0}/{v:.0} eligible vertices, {bytes:.0} plan bytes"
                );
            }
            if cold > 0 {
                println!("  {cold} cold snapshots excluded from work counts");
            }
            if moving {
                let [steps, shifted, turned] = motion;
                let [reused, cold_frames, uploads, changed] = activity;
                println!(
                    "  {reused} reused plans, {cold_frames} frames with uncached mesh data, {uploads} mesh bytes uploaded"
                );
                if fog {
                    println!("  {changed} specialized draws over sampled intervals");
                }
                println!("  camera: {steps} frame steps, {shifted} translated, {turned} rotated");
                if detail.frames != 0 {
                    let tests = detail.tests as f64 / detail.frames as f64;
                    let removed = detail.removed as f64 / detail.frames as f64;
                    println!(
                        "  {} frames: {tests:.1} detail groups tested, {removed:.0} extra vertices clipped before coalescing per frame",
                        detail.frames
                    );
                }
                if !motion_covered(motion, frames) || seconds < 10. || seconds % 10. != 0. {
                    println!("  incomplete camera motion, excluded from comparison");
                    continue;
                }
                if experiment == "solid5_fog_ab"
                    && (fog_probe != Some("ok")
                        || !capture.marks.iter().any(|m| {
                            m.side() == Side::Client
                                && m.name.starts_with("DX9 graphics phase=measure ")
                                && field_value(&m.name, "slot") == Some(slot)
                                && field_value(&m.name, "arm") == Some(arm)
                                && field_value(&m.name, "fog_effective") == Some("true")
                        }))
                {
                    println!("  missing fog confirmation, excluded from comparison");
                    continue;
                }
                if sweep {
                    let n = work.frames.max(1) as f64;
                    println!(
                        "  {:.1} interior probes/frame, {:.0} interior vertices clipped/frame before coalescing, {} direct frames",
                        work.checks as f64 / n,
                        work.removed as f64 / n,
                        work.direct
                    );
                    if detail_probe != Some("ok")
                        || seconds != 40.
                        || !work.covers(arm, &detail, reused, cold_frames)
                    {
                        println!(
                            "  incomplete or unexpected Solid7 work, excluded from comparison"
                        );
                        continue;
                    }
                }
                if experiment == "solid6_ab"
                    && (detail.frames == 0 || (arm == "B") != (detail.tests != 0))
                {
                    println!("  missing or unexpected detail checks, excluded from comparison");
                    continue;
                }
            }
            // For moving captures use the frame counters. An occasional switch
            // between one-second workload snapshots must still count.
            let inactive = if moving {
                arm == "B" && activity[3] == 0
            } else {
                fog_counts[0] == 0 || arm == "B" && fog_counts[2] == 0
            };
            if fog && inactive {
                println!("  fog specialization unexercised, excluded from comparison");
                continue;
            }
            if matched {
                let slot = slot
                    .parse::<usize>()?
                    .checked_sub(1)
                    .ok_or("invalid Solid slot")?;
                let index = match arm {
                    "A" => 0,
                    "B" => 1,
                    "C" if sweep => 2,
                    _ => return Err("unexpected matched Solid arm".into()),
                };
                let cost = Some((solid + planning, planning));
                if sweep {
                    let group = triplets.entry(("sweep", slot / 3 + 1)).or_default();
                    if slot >= 12 || group.costs[index].is_some() {
                        return Err("duplicate arm or extra Solid7 slot".into());
                    }
                    group.costs[index] = cost;
                } else {
                    solid_pairs.entry(slot / 2 + 1).or_default()[index] = cost;
                }
            }
        }
        // Captures store per-second percentiles, not all individual frame times.
        let mut p95: Vec<_> = capture
            .health
            .iter()
            .filter(|h| h.side() == Side::Client && h.t - 1.0 >= begin && h.t <= end)
            .filter_map(|h| h.frame_ms_p95)
            .collect();
        p95.sort_unstable_by(f32::total_cmp);
        if !p95.is_empty() {
            println!(
                "  median of one-second frame p95: {:.2} ms",
                (p95[(p95.len() - 1) / 2] + p95[p95.len() / 2]) * 0.5
            );
        }
        if turn {
            continue;
        }
        let mut work = [0u64; 4];
        let mut samples = 0u64;
        for sample in capture.marks.iter().filter(|m| {
            m.side() == Side::Client
                && m.t >= mark.t
                && m.t < end
                && m.name.starts_with("DX9 TS work ")
        }) {
            let field = |key: &str| {
                sample
                    .name
                    .split_whitespace()
                    .find_map(|word| word.strip_prefix(key))?
                    .parse::<u64>()
                    .ok()
            };
            if let [Some(d), Some(b), Some(r), Some(v)] =
                ["draws=", "binds=", "ranges=", "vertices="].map(field)
            {
                for (sum, value) in work.iter_mut().zip([d, b, r, v]) {
                    *sum += value;
                }
                samples += 1;
            }
        }
        let mut slot_timing = Timing::default();
        for item in capture.marks.iter().filter(|m| {
            m.side() == Side::Client
                && field_value(&m.name, "slot") == Some(slot)
                && field_value(&m.name, "arm") == Some(arm)
        }) {
            if item.name.starts_with("DX9 TS timing ") {
                slot_timing.include(&item.name);
                timings.entry(arm).or_default().include(&item.name);
            }
            if item.name.starts_with("DX9 TS plans ") {
                let count = field_value(&item.name, "timed_sections")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let cost = |key| {
                    field_value(&item.name, key)
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.)
                        / 1e6
                };
                println!(
                    "  resident clip bytes {}, {count} timed section builds: plan+pack {:.3} ms, view index {:.3} ms total",
                    field_value(&item.name, "clip_bytes").unwrap_or("?"),
                    cost("plan_ns"),
                    cost("index_ns")
                );
            }
        }
        slot_timing.print();
        if samples > 0 {
            let [d, b, r, v] = work.map(|x| x as f64 / samples as f64);
            println!(
                "  {samples} sampled frames: {d:.1} draws, {b:.1} binds, {r:.1} ranges, {v:.0} vertices"
            );
        }
        by_arm
            .entry(arm)
            .or_default()
            .push(if solid_trial { solid + planning } else { alpha });
        let total = totals.entry(arm).or_default();
        total.0 += frames;
        total.1 += seconds;
    }
    if sweep {
        // Preserve the independent C/A result even when the scene had no
        // eligible interior groups in B, and vice versa.
        let covered =
            |idx: usize| triplets.len() == 4 && triplets.values().all(|t| t.costs[idx].is_some());
        if !covered(0) || !(covered(1) || covered(2)) {
            by_arm.clear();
            println!("Incomplete Solid7 coverage. No overall comparison.");
        }
        for (i, arm) in [(1, "B"), (2, "C")] {
            if !covered(i) {
                by_arm.remove(arm);
                println!("Incomplete {arm}/A coverage. No overall {arm}/A comparison.");
            }
        }
    }
    for ((phase, group), costs) in triplets {
        costs.print(phase, group);
    }
    let complete =
        solid_pairs.len() == 4 && solid_pairs.values().all(|p| p.iter().all(Option::is_some));
    for (pair, costs) in solid_pairs {
        if let [Some((a, plan_a)), Some((b, plan_b))] = costs {
            println!(
                "pair {pair}  Solid + plan B minus A  {:+.3} ms/frame",
                b - a
            );
            if experiment == "solid4_ab" || fog || moving {
                println!("  plan/cold B minus A  {:+.3} ms/frame", plan_b - plan_a);
            }
        } else {
            println!("pair {pair}  missing measured arm");
        }
    }
    if !sweep && (moving || fog) && !complete {
        println!("Incomplete A/B coverage. No overall comparison.");
        return Ok(());
    }
    for (arm, mut values) in by_arm {
        values.sort_by(f64::total_cmp);
        let median = (values[values.len() / 2] + values[(values.len() - 1) / 2]) * 0.5;
        let metric = if solid_trial { "Solid + plan" } else { "TS" };
        println!(
            "{arm}  measured slots {}  median {metric} {median:.3} ms/frame  {:.2} FPS",
            values.len(),
            totals[arm].0 as f64 / totals[arm].1
        );
        if let Some(timing) = timings.get(arm) {
            timing.print();
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let paths: Vec<_> = std::env::args_os().skip(1).collect();
    if paths.is_empty() {
        return Err("usage: dx9_ts FILE.hzperf ...".into());
    }
    for path in paths {
        report(Path::new(&path))?;
    }
    Ok(())
}
