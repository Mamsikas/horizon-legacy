//! Print full-client baseline or measured TS windows, excluding blocks crossing a switch.
use horizon_perf::read_capture;
use horizon_perf_format::v1::Side;
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    path::Path,
};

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
        .filter(|m| m.side() == Side::Client && m.name.starts_with("DX9 TS slot="))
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
    let mut totals: BTreeMap<&str, (u64, f64)> = BTreeMap::new();
    let experiment = marks[0]
        .name
        .split_whitespace()
        .find_map(|s| s.strip_prefix("trial="))
        .unwrap_or("ts_ab");
    println!("experiment {experiment}");
    for (i, mark) in marks.iter().enumerate() {
        let fields: HashMap<_, _> = mark
            .name
            .split_whitespace()
            .filter_map(|s| s.split_once('='))
            .collect();
        let arm = *fields.get("arm").ok_or("missing arm")?;
        let slot = *fields.get("slot").ok_or("missing slot")?;
        if fields.get("phase") != Some(&"measure") {
            if fields.get("phase") == Some(&"warmup")
                && !marks.get(i + 1).is_some_and(|m| {
                    m.name.contains("phase=measure")
                        && m.name
                            .split_whitespace()
                            .any(|s| s.strip_prefix("slot=") == Some(slot))
                })
            {
                println!("slot {slot} {arm}: no measurement");
            }
            continue;
        }
        let end = marks.get(i + 1).map_or(stop, |m| m.t);
        let mut frames = 0u64;
        let mut seconds = 0.;
        let mut sums = [0.; 2];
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
        let [alpha, solid] = sums.map(|s| s / frames as f64);
        println!(
            "slot {slot} {arm}  {seconds:.0} s  {frames} frames  {:.2} FPS  TS {alpha:.3} ms/frame  Solid {solid:.3} ms/frame",
            frames as f64 / seconds
        );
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
        if samples > 0 {
            let [d, b, r, v] = work.map(|x| x as f64 / samples as f64);
            println!(
                "  {samples} sampled frames: {d:.1} draws, {b:.1} binds, {r:.1} ranges, {v:.0} vertices"
            );
        }
        by_arm.entry(arm).or_default().push(alpha);
        let total = totals.entry(arm).or_default();
        total.0 += frames;
        total.1 += seconds;
    }
    for (arm, mut values) in by_arm {
        values.sort_by(f64::total_cmp);
        let median = (values[values.len() / 2] + values[(values.len() - 1) / 2]) * 0.5;
        println!(
            "{arm}  measured slots {}  median TS {median:.3} ms/frame  {:.2} FPS",
            values.len(),
            totals[arm].0 as f64 / totals[arm].1
        );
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
