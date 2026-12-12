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

fn report(path: &Path) -> Result<(), Box<dyn Error>> {
    let capture = read_capture(&std::fs::read(path)?)?;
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
    println!("{}", path.display());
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
    let solid_trial = matches!(
        experiment,
        "solid1_ab" | "solid2_abc" | "solid3_ab" | "solid4_ab" | "solid5_ab" | "solid6_abc"
    );
    let mut triplets = BTreeMap::<(&str, usize), SolidTriplet>::new();
    let mut solid_pairs: BTreeMap<usize, [Option<(f64, f64)>; 2]> = BTreeMap::new();
    let plan = ids.get("terrain indices/cold draws").copied();
    let entities = ids.get("entities").copied();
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
        let mut frames = 0u64;
        let mut seconds = 0.;
        let mut sums = [0.; 4];
        for block in capture.span_blocks.iter().filter(|b| {
            b.side() == Side::Client
                && b.thread == thread
                && b.t0 >= mark.t
                && b.t0 + f64::from(b.block_s) <= end
        }) {
            for (&id, &wall) in block.span.iter().zip(&block.wall_ms) {
                if id == ts {
                    sums[0] += f64::from(wall);
                }
                if Some(id) == entities {
                    sums[3] += f64::from(wall);
                }
                if Some(id) == plan {
                    sums[2] += f64::from(wall);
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
        let [alpha, solid, planning, entity_ms] = sums.map(|s| s / frames as f64);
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
            }
            println!(
                "  Solid plan/cold {planning:.3} ms/frame; combined {:.3} ms/frame",
                solid + planning
            );
            if matches!(experiment, "solid3_ab" | "solid4_ab" | "solid5_ab") {
                let slot = slot
                    .parse::<usize>()?
                    .checked_sub(1)
                    .ok_or("invalid Solid slot")?;
                let index = match arm {
                    "A" => 0,
                    "B" => 1,
                    _ => return Err("unexpected matched Solid arm".into()),
                };
                solid_pairs.entry(slot / 2 + 1).or_default()[index] =
                    Some((solid + planning, planning));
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
                    && m.t >= mark.t
                    && m.t < end
                    && m.name.starts_with("DX9 Solid work ")
            }) {
                let value = |key| field_value(&m.name, key).and_then(|v| v.parse::<u64>().ok());
                if let [Some(draws), Some(vertices), Some(removed), Some(cold_bytes)] =
                    ["draws", "vertices", "plane_removed", "cold_bytes"].map(value)
                {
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
                println!(
                    "  {gap_samples} resident snapshots: {i:.0} internal back-facing vertices removed before coalescing, {b:.0} clipped vertices bridged"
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
        }
        // Captures store per-second percentiles, not all individual frame times.
        let mut p95: Vec<_> = capture
            .health
            .iter()
            .filter(|h| h.side() == Side::Client && h.t - 1.0 >= mark.t && h.t <= end)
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
    for ((phase, group), costs) in triplets {
        costs.print(phase, group);
    }
    for (pair, costs) in solid_pairs {
        if let [Some((a, plan_a)), Some((b, plan_b))] = costs {
            println!(
                "pair {pair}  Solid + plan B minus A  {:+.3} ms/frame",
                b - a
            );
            if matches!(experiment, "solid4_ab" | "solid5_ab") {
                println!("  plan/cold B minus A  {:+.3} ms/frame", plan_b - plan_a);
            }
        } else {
            println!("pair {pair}  missing measured arm");
        }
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
