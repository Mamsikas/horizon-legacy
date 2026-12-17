//! Same executable, settings, Entity path and instrumentation for both VP modes.
//! The walk never supplies a camera transform or changes arms in flight.
use super::*;
use horizon_client::renderer::{SolidMode, TsMode};
use ts_trial::Pose;

// Four adjacent A/B pairs plus two mirrored passes through the individual steps.
// B next to H and I is a local control, not extra weight in the main comparison.
const ORDER: &[u8] = b"ABBACDEFGHBIJJIBHGFEDCABBA";
const SLOT: u32 = 50;
const WARM: u32 = 20;
const BLOCK: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Test {
    Auto,
    WalkA,
    WalkB,
}

impl Test {
    pub(super) fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "terrain_auto" => Self::Auto,
            "terrain_walk_a" => Self::WalkA,
            "terrain_walk_b" => Self::WalkB,
            _ => return None,
        })
    }

    fn arm(self, slot: usize) -> Option<char> {
        match self {
            Self::Auto => ORDER.get(slot).copied().map(char::from),
            Self::WalkA => Some('A'),
            Self::WalkB => Some('B'),
        }
    }
}

fn modes(arm: char) -> (TsMode, SolidMode) {
    use SolidMode::*;
    match arm {
        'A' => (TsMode::Pages, Fine),
        'B' => (TsMode::ViewTrim, DetailEdges),
        'C' => (TsMode::Spatial, Fine),
        'D' => (TsMode::ViewTrim, Fine),
        'E' => (TsMode::ViewTrim, Clusters),
        'F' => (TsMode::ViewTrim, Faces),
        'G' => (TsMode::ViewTrim, Tight),
        'H' => (TsMode::ViewTrim, Edges),
        'I' => (TsMode::ViewTrim, DirectPlan),
        'J' => (TsMode::ViewTrim, ScreenGap),
        _ => unreachable!(),
    }
}

#[derive(Default)]
struct Block {
    wall: Vec<f32>,
    cpu: f64,
    entities: u64,
    chunks: u64,
    backlog: u64,
    steps: u32,
    shifted: u32,
    turned: u32,
    crossings: u32,
    distance: f64,
}

pub(super) struct Trial {
    test: Test,
    started: f64,
    slot: usize,
    arm: char,
    prepared: bool,
    measuring: bool,
    next: u32,
    previous: Option<Pose>,
    block: Block,
}

impl Trial {
    pub(super) fn view(&mut self, now: f64, base: Pose) -> Pose {
        let pose = if self.test == Test::Auto {
            ts_trial::sweep(now - self.started, base)
        } else {
            base
        };
        if self.measuring && let Some(prev) = self.previous.replace(pose) {
            let b = &mut self.block;
            b.steps += 1;
            b.shifted += u32::from(prev.0 != pose.0);
            b.turned += u32::from(prev.1 != pose.1 || prev.2 != pose.2);
            b.distance += prev.0.distance(pose.0);
            b.crossings += u32::from((prev.0 / 16.0).floor() != (pose.0 / 16.0).floor());
        }
        pose
    }

    pub(super) fn frame(
        &mut self,
        wall: f32,
        cpu: f32,
        entities: u32,
        chunks: usize,
        pending: usize,
    ) {
        if self.measuring {
            let b = &mut self.block;
            b.wall.push(wall);
            b.cpu += f64::from(cpu);
            b.entities += u64::from(entities);
            b.chunks += chunks as u64;
            b.backlog += pending as u64;
        }
    }

    fn tag(&self) -> String {
        let kind = if self.test == Test::Auto { "auto" } else { "walk" };
        format!("slot={} arm={} kind={kind}", self.slot + 1, self.arm)
    }

    fn sample(&mut self, elapsed: f64, window: String) -> String {
        let tag = self.tag();
        let b = &mut self.block;
        b.wall.sort_unstable_by(f32::total_cmp);
        let n = b.wall.len();
        let pct = |p: usize| {
            let i = (p * n).div_ceil(100).saturating_sub(1);
            b.wall.get(i).copied().unwrap_or_default()
        };
        let wall = b.wall.iter().map(|&v| f64::from(v)).sum::<f64>();
        let line = format!(
            "DX9 terrain block {tag} end={} late={:.3} n={n} wall_ms={wall:.3} frame_cpu_ms={:.3} p95={:.3} p99={:.3} worst={:.3} over50={} over100={} entities={} chunks={} backlog={} steps={} shifted={} turned={} distance={:.3} crossings={} {window}",
            self.next, elapsed - f64::from(self.next), b.cpu, pct(95), pct(99), pct(100),
            b.wall.iter().filter(|&&v| v > 50.0).count(),
            b.wall.iter().filter(|&&v| v > 100.0).count(),
            b.entities, b.chunks, b.backlog, b.steps, b.shifted, b.turned,
            b.distance, b.crossings,
        );
        b.wall.clear();
        let wall = std::mem::take(&mut b.wall);
        *b = Block { wall, ..Default::default() };
        self.next += BLOCK;
        line
    }
}

impl Game<'_> {
    fn terrain_mark(&mut self, now: f64, line: String) {
        log::info!("{line}");
        self.profile.perf.mark(now, &line);
    }

    pub(super) fn start_terrain_trial(&mut self, test: Test) {
        if self.profile_busy() {
            self.profiler_status();
            return;
        }
        if !self.renderer.as_ref().is_some_and(|r| r.is_d3d9()) {
            return;
        }
        let auto = test == Test::Auto;
        let options = StartOptions {
            // Flush the last full block before ClientPerf's automatic deadline.
            seconds: auto.then_some(ORDER.len() as u32 * SLOT + 1),
            samples: false,
            ..Default::default()
        };
        if let Err(e) = self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            self.notify(lines::error(&e.to_string()));
            return;
        }
        let now = self.profile.perf.now();
        self.profile.terrain = Some(Trial {
            test,
            started: now,
            slot: usize::MAX,
            arm: '-',
            prepared: false,
            measuring: false,
            next: 0,
            previous: None,
            block: Block::default(),
        });
        self.terrain_mark(now, format!(
            "DX9 terrain suite v=1 main=ae1211cb0b95ed4ac32db5074ef6f349a6430620 auto={auto} slot_s={SLOT} warm_s={WARM} block_s={BLOCK}"
        ));
        self.advance_terrain_trial(now);
        self.notify(lines::started(Some(ProfileSide::Client)));
        self.notify(if auto { lines::terrain_auto() } else { lines::terrain_wait() });
    }

    pub(super) fn advance_terrain_trial(&mut self, now: f64) {
        let Some(mut t) = self.profile.terrain.take() else {
            return;
        };
        let elapsed = now - t.started;
        let second = elapsed as u32;
        let auto = t.test == Test::Auto;
        let slot = if auto { (second / SLOT) as usize } else { 0 };
        let switched = t.slot != slot;
        if t.measuring && second >= t.next {
            if let Some(window) = self.renderer.as_mut().and_then(|r| r.take_terrain_window(!switched)) {
                let line = t.sample(elapsed, window);
                self.terrain_mark(now, line);
            }
        }
        let Some(arm) = t.test.arm(slot) else {
            self.profile.terrain = Some(t);
            let _ = self.stop_profile(StopReason::Normal);
            return;
        };
        let begin = slot as u32 * SLOT;
        if switched {
            t.slot = slot;
            t.arm = arm;
            t.measuring = false;
            t.prepared = false;
            t.previous = None;
            t.block = Block::default();
            let (ts, solid) = modes(arm);
            if let Some(r) = &mut self.renderer {
                r.take_terrain_window(false);
                r.take_ts_timing(true);
                r.set_solid_mode(solid);
                r.set_ts_mode(ts);
            }
            // Rebuild at every boundary, even for consecutive identical arms.
            self.all_sections_changed();
            self.terrain_mark(now, format!(
                "DX9 terrain warmup {} ts={} solid={solid:?}", t.tag(), ts as u8
            ));
        } else if !t.measuring {
            let ready_at = if auto { 15 } else { 10 };
            if !t.prepared && second >= begin + ready_at
                && self.pending_uploads.is_empty()
                && !self.streaming.busy()
                && let Some(r) = &mut self.renderer
                && r.ts_uploads_ready()
            {
                let timing = r.take_ts_timing(false);
                let inventory = r.terrain_inventory();
                let tag = t.tag();
                t.prepared = true;
                self.terrain_mark(now, format!(
                    "DX9 terrain inventory {tag} {inventory} sampled={} prepare_ns={} sort_ns={} view_ns={} orders={} clips={}",
                    timing.frames, timing.prepare.as_nanos(), timing.order.as_nanos(),
                    timing.clip.as_nanos(), timing.orders, timing.clips,
                ));
                self.record_dx9_graphics(now, &format!("terrain {tag}"));
            }
            if t.prepared && (!auto || second >= begin + WARM) {
                t.measuring = true;
                t.next = if auto { begin + WARM + BLOCK } else { second + BLOCK };
                if let Some(r) = &mut self.renderer {
                    r.take_terrain_window(true);
                }
                self.terrain_mark(now, format!(
                    "DX9 terrain measure {} from={second}", t.tag()
                ));
                if !auto {
                    self.notify(lines::terrain_go());
                }
            } else if !auto && second >= 90 {
                self.profile.terrain = Some(t);
                let _ = self.stop_profile(StopReason::Normal);
                self.notify(lines::terrain_unready());
                return;
            }
        }
        self.profile.terrain = Some(t);
    }

    pub(super) fn end_terrain_trial(&mut self) {
        if let Some(t) = self.profile.terrain.take() {
            self.profile.stopped_after.get_or_insert_with(|| self.profile.perf.now() - t.started);
            if let Some(r) = &mut self.renderer {
                r.take_ts_timing(false);
                r.take_terrain_window(false);
                let changed = r.set_solid_mode(SolidMode::default());
                if r.set_ts_mode(TsMode::ViewTrim) || changed {
                    self.all_sections_changed();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_and_mirrored_across_full_camera_cycles() {
        assert!(ORDER.iter().eq(ORDER.iter().rev()));
        assert_eq!(ORDER.len(), 26);
        assert_eq!((SLOT - WARM) % 10, 0);
        for &i in &[0, 2, 22, 24] {
            assert!(matches!(&ORDER[i..i + 2], b"AB" | b"BA"));
        }
        for &arm in ORDER {
            modes(char::from(arm));
        }
        assert_eq!(Test::WalkA.arm(100), Some('A'));
        assert_eq!(Test::WalkB.arm(100), Some('B'));
        assert_eq!(modes('B').1, SolidMode::default());
    }
}
