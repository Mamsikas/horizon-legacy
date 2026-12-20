//! Same executable, settings, Entity path and instrumentation for both VP modes.
//! The walk never supplies a camera transform or changes arms in flight.
use super::*;
use horizon_client::graphics::Pacing;
use horizon_client::renderer::{SolidMode, TsMode};
use horizon_client::streaming::job_stats;
use ts_trial::Pose;
#[path = "display_trial.rs"]
mod display_trial;

// Four adjacent A/B pairs plus two mirrored passes through the individual steps.
// K I B J sweep all four combinations of direct planning and screen gaps.
// Only the outer ABBA groups contribute to the primary comparison.
const ORDER: &[u8] = b"ABBACDEFGHKIBJJBIKHGFEDCABBA";
// On HWVP compare the plan cache on identical buffers (B F B) and compare
// exact face bands against a conservative cell with the same layout (D E).
// The last four slots repeat B/F at a short terrain radius. They do not
// participate in the mirrored full-distance comparisons.
const HW_ORDER: &[u8] = b"ABBACBFBDEEDBFBCABBABFFB";
const SHORT_START: usize = HW_ORDER.len() - 4;
const SHORT_CHUNKS: i32 = 2;
// One copy of every permutation. Pair each triple locally, with each
// variant first, second and third twice. The first reload gets 10 s extra.
const PLANES: &[u8] = b"BDEEDBDEBBEDEBDDBE";
const PLANE_LEAD: u32 = 10;
const PLANE_SLOT: u32 = 15;
const PLANE_WARM: u32 = 5;
const PACE_PHASE: u32 = 20;
// Run the same two complete pans per setting on both VP paths. "Original"
// is the unmodified sleeping clock, without the adaptive WinMM request.
// Repeat the candidate at the end to expose drift in a live server scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LimitMode {
    Original,
    Efficient,
    Precise,
}

impl LimitMode {
    fn policy(self) -> Pacing {
        match self {
            Self::Original | Self::Efficient => Pacing::Efficient,
            Self::Precise => Pacing::Precise,
        }
    }
}

const LIMIT: [(i32, LimitMode); 10] = {
    use LimitMode::*;
    [
        (260, Original),
        (100, Original),
        (100, Efficient),
        (100, Precise),
        (60, Original),
        (60, Efficient),
        (60, Precise),
        (200, Original),
        (200, Efficient),
        (100, Efficient),
    ]
};
const LIMIT_WARM: u32 = 2;
const LIMIT_SLOT: u32 = LIMIT_WARM + 2 * BLOCK;

const SLOT: u32 = 50;
const WARM: u32 = 20;
const BLOCK: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Test {
    Auto,
    Planes,
    Pacing,
    Limit,
    Display,
    WalkA,
    WalkB,
}

impl Test {
    pub(super) fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "terrain_auto" => Self::Auto,
            "terrain_planes" => Self::Planes,
            "dx9_pacing" => Self::Pacing,
            "dx9_limit" => Self::Limit,
            "dx9_display" => Self::Display,
            "terrain_walk_a" => Self::WalkA,
            "terrain_walk_b" => Self::WalkB,
            _ => return None,
        })
    }

    fn automatic(self) -> bool {
        matches!(self, Self::Auto | Self::Planes) || self.cadence()
    }

    fn cadence(self) -> bool {
        matches!(self, Self::Pacing | Self::Limit | Self::Display)
    }

    fn schedule(self) -> (u32, u32, u32) {
        if self == Self::Planes {
            (PLANE_LEAD, PLANE_SLOT, PLANE_WARM)
        } else {
            (0, SLOT, WARM)
        }
    }

    fn order(self, hw: bool) -> &'static [u8] {
        match self {
            Self::Planes => PLANES,
            Self::Auto if hw => HW_ORDER,
            Self::Auto => ORDER,
            _ => &[],
        }
    }

    fn arm(self, slot: usize, hw: bool) -> Option<char> {
        match self {
            Self::Pacing | Self::Limit | Self::Display => None,
            Self::Auto | Self::Planes => self.order(hw).get(slot).copied().map(char::from),
            Self::WalkA => Some('A'),
            Self::WalkB => Some('B'),
        }
    }
}

fn modes(arm: char, hw: bool) -> (TsMode, SolidMode) {
    use SolidMode::*;
    if hw {
        return match arm {
            'A' => (TsMode::Pages, Fine),
            'B' => (TsMode::Spatial, Fine),
            'C' => (TsMode::ViewTrim, Fine),
            'D' => (TsMode::Spatial, HwFaces),
            'E' => (TsMode::Spatial, HwCells),
            'F' => (TsMode::Spatial, HwDirect),
            _ => unreachable!(),
        };
    }
    match arm {
        'A' => (TsMode::Pages, Fine),
        'B' => (TsMode::ViewTrim, DirectScreenGap),
        'C' => (TsMode::Spatial, Fine),
        'D' => (TsMode::ViewTrim, Fine),
        'E' => (TsMode::ViewTrim, Clusters),
        'F' => (TsMode::ViewTrim, Faces),
        'G' => (TsMode::ViewTrim, Tight),
        'H' => (TsMode::ViewTrim, Edges),
        'I' => (TsMode::ViewTrim, DirectPlan),
        'J' => (TsMode::ViewTrim, ScreenGap),
        'K' => (TsMode::ViewTrim, DetailEdges),
        _ => unreachable!(),
    }
}

fn keep_mesh(previous: char, next: char, hw: bool) -> bool {
    // Rebuild between passes, and in every primary A/B slot.
    if previous == '-' || previous == next {
        return false;
    }
    let (old_ts, old) = modes(previous, hw);
    let (ts, mode) = modes(next, hw);
    old_ts == ts && old != mode && old.mesh_layout() == mode.mesh_layout()
}

// Streaming's CPU clock is available on Win7 x64. Never turn an absent
// worker clock into a measured zero. Counts remain valid on both targets.
fn mesh_jobs() -> String {
    let (_, ns, count) = job_stats::take()
        .into_iter()
        .find(|(kind, _, _)| *kind == "mesh")
        .expect("streaming mesh counter");
    let cpu = if cfg!(target_arch = "x86_64") && (count == 0 || ns > 0) {
        ns.to_string()
    } else {
        "na".to_owned()
    };
    format!("mesh_jobs={count} worker_ns={cpu}")
}

struct Rebuild {
    started: f64,
    requested: usize,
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
    samples: u32,
    vertices: u64,
    bridged: u64,
}

struct LimitTrace {
    saved: horizon_client::window::FramerateLimiter,
    last_end: Option<Instant>,
    last_cpu: Option<std::time::Duration>,
    // End-to-end interval, work before limiting, signed time to deadline,
    // time inside the real limiter, observed overshoot estimate and actual FPS cap.
    frames: Vec<(u128, u128, i64, u128, i64, i32)>,
}

impl LimitTrace {
    fn take(&mut self, slot: usize, second: u32) -> String {
        // Aggregate over complete seconds, not per-frame GetThreadTimes
        // differences. This includes any busy wait on the render thread.
        let cpu = horizon_client::renderer::thread_cpu_time();
        let delta = self.last_cpu.and_then(|start| cpu?.checked_sub(start));
        self.last_cpu = cpu;
        let Some(&(cap, mode)) = LIMIT.get(slot) else {
            return "limit sample phase=prime".into();
        };
        let warm = second % LIMIT_SLOT < LIMIT_WARM;
        format!(
            "limit sample slot={} cap={cap} policy={:?} mode={mode:?} warm={warm} thread_cpu_ns={} {}",
            slot + 1,
            mode.policy(),
            delta.map_or(-1, |t| t.as_nanos() as i128),
            self.drain()
        )
    }

    fn drain(&mut self) -> String {
        use std::fmt::Write;
        let mut out = format!("count={} limits=", self.frames.len());
        for (gap, work, left, wait, overshoot, actual) in self.frames.drain(..) {
            let _ = write!(out, "{gap},{work},{left},{wait},{overshoot},{actual};");
        }
        out
    }
}

pub(super) struct Trial {
    test: Test,
    hw: bool,
    started: f64,
    slot: usize,
    arm: char,
    prepared: bool,
    rebuild: Option<Rebuild>,
    measuring: bool,
    next: u32,
    next_snapshot: f64,
    previous: Option<Pose>,
    block: Block,
    limit: Option<LimitTrace>,
    display: Option<display_trial::Display>,
}

impl Trial {
    pub(super) fn view(&mut self, now: f64, base: Pose) -> Pose {
        let elapsed = now - self.started;
        let pose = match self.test {
            Test::Pacing | Test::Limit | Test::Display
                if self.test != Test::Pacing || self.slot > 0 =>
            {
                // No translation or player input injection. Use exactly the
                // same smooth motion around the player's current aim in each slot.
                let (offset, period) = if self.test == Test::Limit {
                    let at = elapsed.rem_euclid(f64::from(LIMIT_SLOT));
                    let warm = f64::from(LIMIT_WARM);
                    if at < warm {
                        (at, warm)
                    } else {
                        (at - warm, 5.)
                    }
                } else {
                    (elapsed, 5.)
                };
                let phase = std::f64::consts::TAU * offset.rem_euclid(period) / period;
                (base.0, base.1 + 10. * phase.sin() as f32, base.2)
            }
            Test::Planes => {
                ts_trial::sweep(elapsed - (self.slot as f64) * f64::from(PLANE_SLOT), base)
            }
            Test::Auto => ts_trial::sweep(elapsed, base),
            _ => base,
        };
        if self.measuring
            && let Some(prev) = self.previous.replace(pose)
        {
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
        let kind = if self.test.automatic() {
            "auto"
        } else {
            "walk"
        };
        format!("slot={} arm={} kind={kind}", self.slot + 1, self.arm)
    }

    fn sample(&mut self, elapsed: f64, window: String) -> String {
        let tag = self.tag();
        let jobs = mesh_jobs();
        let b = &mut self.block;
        b.wall.sort_unstable_by(f32::total_cmp);
        let n = b.wall.len();
        let pct = |p: usize| {
            let i = (p * n).div_ceil(100).saturating_sub(1);
            b.wall.get(i).copied().unwrap_or_default()
        };
        let wall = b.wall.iter().map(|&v| f64::from(v)).sum::<f64>();
        let line = format!(
            "DX9 terrain block {tag} end={} late={:.3} n={n} wall_ms={wall:.3} frame_cpu_ms={:.3} p95={:.3} p99={:.3} worst={:.3} over50={} over100={} entities={} chunks={} backlog={} steps={} shifted={} turned={} distance={:.3} crossings={} samples={} vertex_sum={} bridged_sum={} {jobs} {window}",
            self.next,
            elapsed - f64::from(self.next),
            b.cpu,
            pct(95),
            pct(99),
            pct(100),
            b.wall.iter().filter(|&&v| v > 50.0).count(),
            b.wall.iter().filter(|&&v| v > 100.0).count(),
            b.entities,
            b.chunks,
            b.backlog,
            b.steps,
            b.shifted,
            b.turned,
            b.distance,
            b.crossings,
            b.samples,
            b.vertices,
            b.bridged,
        );
        b.wall.clear();
        let wall = std::mem::take(&mut b.wall);
        *b = Block {
            wall,
            ..Default::default()
        };
        self.next += BLOCK;
        line
    }
}

impl Game<'_> {
    // Constrain only the DX9 terrain view. Saving settings, reconnecting and
    // streaming all keep the original view distance. Dropping the trial
    // restores the view even if interrupted in the middle of a short slot.
    pub(in crate::game) fn dx9_trial_distance(&self, normal: i32) -> i32 {
        if let Some(t) = &self.profile.terrain
            && t.hw
            && ((t.test == Test::Auto && (SHORT_START..HW_ORDER.len()).contains(&t.slot))
                || (t.test == Test::Pacing && t.slot == 2)
                || (t.test == Test::Display && t.slot == display_trial::NEAR))
            && self.renderer.as_ref().is_some_and(|r| r.dx9_hardware_vp())
        {
            normal.min(SHORT_CHUNKS)
        } else {
            normal
        }
    }

    pub(in crate::game) fn dx9_automatic_pan(&self) -> bool {
        self.profile
            .terrain
            .as_ref()
            .is_some_and(|t| matches!(t.test, Test::Display | Test::Limit))
    }

    pub(in crate::game) fn dx9_original_limiter(&self) -> bool {
        self.profile.terrain.as_ref().is_some_and(|t| {
            t.test == Test::Limit && matches!(LIMIT.get(t.slot), Some((_, LimitMode::Original)))
        })
    }

    // Never raise an existing limit imposed by a mod, battery saver or loss
    // of focus. Clock and deadline are the ones used by both real limiters.
    pub(in crate::game) fn dx9_limit_start(
        &mut self,
        normal: i32,
    ) -> Option<(i32, Pacing, i64, Instant)> {
        use horizon_client::window::LimiterClock;
        let trial = self.profile.terrain.as_ref()?;
        trial.limit.as_ref()?;
        let selected = self.settings.horizon.pacing;
        let (target, policy) = if trial.test == Test::Display {
            (display_trial::cap(trial.slot)?, selected)
        } else {
            let &(cap, mode) = LIMIT.get(trial.slot)?;
            (cap, mode.policy())
        };
        let cap = normal.min(target);
        let left = if (1..260).contains(&cap) {
            self.limiter.last_frame_time() + 1_000_000_000 / i64::from(cap)
                - self.frame_clock.nanos()
        } else {
            0
        };
        Some((cap, policy, left, Instant::now()))
    }

    pub(in crate::game) fn dx9_limit_end(&mut self, cap: i32, left: i64, start: Instant) {
        let end = Instant::now();
        if let Some(trace) = self.profile.terrain.as_mut().and_then(|t| t.limit.as_mut()) {
            let interval = trace
                .last_end
                .replace(end)
                .map_or(0, |t| (end - t).as_micros());
            trace.frames.push((
                interval,
                (start - self.previous).as_micros(),
                left,
                (end - start).as_nanos(),
                self.limiter.average_overshoot_ns(),
                cap,
            ));
        }
    }

    fn terrain_mark(&mut self, now: f64, line: String) {
        log::info!("{line}");
        self.profile.perf.mark(now, &line);
    }

    pub(super) fn start_terrain_trial(&mut self, test: Test) {
        if self.profile_busy() {
            self.profiler_status();
            return;
        }
        let Some(renderer) = self.renderer.as_ref().filter(|r| r.is_d3d9()) else {
            return;
        };
        let hw = renderer.dx9_hardware_vp();
        if !hw && matches!(test, Test::Planes | Test::Pacing | Test::Display) {
            self.notify(lines::hardware_required());
            return;
        }
        if matches!(test, Test::Limit | Test::Display)
            && (self.settings.vsync
                || self.settings.max_fps != 260
                || self.options.frames.is_some()
                || self.options.paced_by_split)
        {
            self.notify(lines::dx9_limit_setup());
            return;
        }
        let display = if test == Test::Display {
            let Some(plan) = self.display_setup() else {
                self.notify(lines::dx9_limit_setup());
                return;
            };
            Some(plan)
        } else {
            None
        };
        let auto = test.automatic();
        let (lead, slot_s, warm_s) = test.schedule();
        let seconds = if test == Test::Display {
            display_trial::DURATION
        } else if test == Test::Limit {
            LIMIT.len() as u32 * LIMIT_SLOT
        } else if test == Test::Pacing {
            3 * PACE_PHASE
        } else {
            lead + test.order(hw).len() as u32 * slot_s
        };
        let options = StartOptions {
            // Flush the last full block before ClientPerf's automatic deadline.
            seconds: auto.then_some(seconds + 1),
            samples: false,
            ..Default::default()
        };
        if let Err(e) = self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            self.notify(lines::error(&e.to_string()));
            return;
        }
        if !test.cadence() {
            job_stats::enable(true);
        }
        let now = self.profile.perf.now();
        self.profile.terrain = Some(Trial {
            test,
            hw,
            started: now,
            slot: usize::MAX,
            arm: '-',
            prepared: false,
            rebuild: None,
            measuring: false,
            next: 0,
            next_snapshot: 0.0,
            previous: None,
            block: Block::default(),
            display,
            limit: matches!(test, Test::Limit | Test::Display).then(|| LimitTrace {
                saved: self.limiter.clone(),
                last_end: None,
                last_cpu: None,
                frames: Vec::with_capacity(256),
            }),
        });
        if test.cadence() {
            let (suite, notice) = if test == Test::Display {
                (
                    format!(
                        "DX9 display suite v=2 duration_s={seconds} slot_s=20 warm_s=5 policy={:?}",
                        self.settings.horizon.pacing
                    ),
                    lines::dx9_display(),
                )
            } else if test == Test::Limit {
                (
                    format!(
                        "DX9 limit suite v=2 duration_s={seconds} slot_s={LIMIT_SLOT} warm_s={LIMIT_WARM} fields=gap_us,work_us,left_ns,wait_ns,avg_overshoot_ns,actual_cap"
                    ),
                    lines::dx9_limit(),
                )
            } else {
                (
                    format!(
                        "DX9 pacing suite v=2 phase_s={PACE_PHASE} short_chunks={SHORT_CHUNKS}"
                    ),
                    lines::dx9_pacing(),
                )
            };
            self.terrain_mark(now, suite);
            self.advance_terrain_trial(now);
            self.notify(lines::started(Some(ProfileSide::Client)));
            self.notify(notice);
            return;
        }
        let version = if test == Test::Planes {
            4
        } else if hw {
            3
        } else {
            2
        };
        let control = if test == Test::Planes {
            format!(" lead_s={lead} order={}", String::from_utf8_lossy(PLANES))
        } else if auto && hw {
            format!(" short_chunks={SHORT_CHUNKS}")
        } else {
            String::new()
        };
        self.terrain_mark(now, format!(
            "DX9 terrain suite v={version} main=ae1211cb0b95ed4ac32db5074ef6f349a6430620 auto={auto} slot_s={slot_s} warm_s={warm_s} block_s={BLOCK}{control}"
        ));
        self.advance_terrain_trial(now);
        self.notify(lines::started(Some(ProfileSide::Client)));
        self.notify(if test == Test::Planes {
            lines::terrain_planes()
        } else if auto && hw {
            lines::terrain_hw_auto()
        } else if auto {
            lines::terrain_auto()
        } else {
            lines::terrain_wait()
        });
    }

    fn advance_pacing(&mut self, now: f64, mut t: Trial) {
        let elapsed = now - t.started;
        let second = elapsed as u32;
        if second < t.next {
            self.profile.terrain = Some(t);
            return;
        }
        let (phase, end) = if t.limit.is_some() {
            let index = (second / LIMIT_SLOT) as usize;
            (index, index >= LIMIT.len())
        } else {
            let index = (second / PACE_PHASE) as usize;
            (index, index >= 3)
        };
        let name = |i| match i {
            0 => "manual",
            1 => "pan",
            2 => "near",
            _ => "prime",
        };
        let sample = if let Some(limit) = &mut t.limit {
            format!(
                "{} timer_requested={}",
                limit.take(t.slot, t.next.saturating_sub(1)),
                self.dx9_timer.requested()
            )
        } else {
            format!("pacing sample phase={}", name(t.slot))
        };
        let previous = t.slot;
        t.slot = phase;
        t.next = second + 1;
        let capture = self.renderer.as_mut().and_then(|r| {
            let trace = if t.hw {
                r.take_pacing(!end)?
            } else {
                String::new()
            };
            let flush = if t.limit.is_some() {
                (second % LIMIT_SLOT)
                    .checked_sub(LIMIT_WARM)
                    .is_some_and(|s| s.is_multiple_of(BLOCK))
            } else {
                second.is_multiple_of(BLOCK)
            };
            let gpu = if end || flush || phase != previous {
                r.take_terrain_window(!end).unwrap_or_default()
            } else {
                String::new()
            };
            Some(format!("DX9 {sample} at={elapsed:.6} {trace} {gpu}"))
        });
        let limiter = t.limit.is_some();
        self.profile.terrain = Some(t);
        if let Some(line) = capture {
            // The ordered per-frame trace belongs in the profile, not latest.log.
            self.profile.perf.mark(now, &line);
        } else {
            let _ = self.stop_profile(StopReason::Normal);
            return;
        }
        if limiter && !end {
            let (cap, mode) = LIMIT[phase];
            self.notify(lines::dx9_stage(
                phase + 1,
                LIMIT.len(),
                second % LIMIT_SLOT,
                &format!("{mode:?}"),
                cap,
                false,
            ));
        }
        if end {
            let _ = self.stop_profile(StopReason::Normal);
        } else if phase != previous {
            let settings = if limiter {
                let (cap, mode) = LIMIT[phase];
                format!(
                    "limit slot={} cap={cap} policy={:?} mode={mode:?}",
                    phase + 1,
                    mode.policy()
                )
            } else {
                format!("pacing mode={}", name(phase))
            };
            self.record_dx9_graphics(now, &settings);
        }
    }

    pub(super) fn advance_terrain_trial(&mut self, now: f64) {
        let Some(mut t) = self.profile.terrain.take() else {
            return;
        };
        if t.test == Test::Display {
            return self.advance_display(now, t);
        }
        if t.test.cadence() {
            return self.advance_pacing(now, t);
        }
        let (lead, slot_s, warm_s) = t.test.schedule();
        let elapsed = now - t.started;
        let second = elapsed as u32;
        let auto = t.test.automatic();
        let slot = if auto {
            (second.saturating_sub(lead) / slot_s) as usize
        } else {
            0
        };
        let switched = t.slot != slot;
        let mut graphics = None;
        // Five-second boundaries always see the middle of the sweep. Sample
        // resident batches at different angles, outside DX9 encode timing.
        if t.measuring && elapsed >= t.next_snapshot && second < t.next {
            t.next_snapshot = f64::from(second) + if elapsed.fract() < 0.5 { 0.5 } else { 1.5 };
            if let Some(r) = &self.renderer {
                let [_, vertices, _, cold, _, bridged, ..] = r.solid_workload();
                if cold == 0 {
                    t.block.samples += 1;
                    t.block.vertices += vertices;
                    t.block.bridged += bridged;
                }
            }
        }
        if t.measuring && second >= t.next {
            if let Some(window) = self
                .renderer
                .as_mut()
                .and_then(|r| r.take_terrain_window(!switched))
            {
                let (rain, thunder) = self.world.weather.levels(1.0);
                let line = t.sample(
                    elapsed,
                    format!("{window} rain={rain:.3} thunder={thunder:.3}"),
                );
                self.terrain_mark(now, line);
            }
        }
        let Some(arm) = t.test.arm(slot, t.hw) else {
            self.profile.terrain = Some(t);
            let _ = self.stop_profile(StopReason::Normal);
            return;
        };
        let begin = lead + slot as u32 * slot_s;
        if switched {
            // B and F share Fine geometry. The short test also keeps the
            // middle F→F boundary free of artificial section reloads.
            let reuse = if t.test == Test::Planes {
                slot != 0
            } else {
                (t.hw && auto && slot > SHORT_START) || keep_mesh(t.arm, arm, t.hw)
            };
            t.slot = slot;
            t.arm = arm;
            t.measuring = false;
            t.prepared = false;
            t.previous = None;
            t.block = Block::default();
            let (ts, solid) = if t.test == Test::Planes && arm == 'B' {
                // Keep the face metadata but skip every plane check.
                (TsMode::Spatial, SolidMode::HwBaseline)
            } else {
                modes(arm, t.hw)
            };
            if let Some(r) = &mut self.renderer {
                r.take_terrain_window(!reuse);
                r.take_ts_timing(reuse);
                r.set_solid_mode(solid);
                r.set_ts_mode(ts);
            }
            t.rebuild = (!reuse).then(|| {
                let _ = job_stats::take();
                let started = self.profile.perf.now();
                self.all_sections_changed();
                Rebuild {
                    started,
                    requested: self.world.dirty_sections.len(),
                }
            });
            self.terrain_mark(
                now,
                format!(
                    "DX9 terrain warmup {} ts={} solid={solid:?} keep_mesh={reuse}",
                    t.tag(),
                    ts as u8
                ),
            );
        } else if !t.measuring {
            let ready_at = if t.test == Test::Planes {
                2
            } else if auto {
                15
            } else {
                10
            };
            let probe = second >= begin + ready_at;
            let drained = !t.prepared
                && (probe || t.rebuild.is_some())
                && self.pending_uploads.is_empty()
                && (probe || self.world.dirty_sections.is_empty())
                && !self.streaming.busy()
                && self.renderer.as_ref().is_some_and(|r| r.ts_uploads_ready());
            if drained
                && let Some(reload) = t.rebuild.take()
                && let Some(r) = &mut self.renderer
                && let Some(window) = r.take_terrain_window(false)
            {
                // This is the first drained frame, not the fixed warmup duration.
                // Flag any residual dirty sections instead of claiming completion.
                r.take_ts_timing(true);
                self.terrain_mark(
                    now,
                    format!(
                        "DX9 terrain rebuild {} requested={} dirty={} elapsed_ms={:.3} {} {window}",
                        t.tag(),
                        reload.requested,
                        self.world.dirty_sections.len(),
                        (now - reload.started) * 1000.0,
                        mesh_jobs(),
                    ),
                );
            }
            if drained
                && probe
                && let Some(r) = &mut self.renderer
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
                graphics = Some(format!("terrain {tag}"));
            }
            // Align the manual walk with the profiler's five-second span blocks
            // even if the initial uploads take longer than ten seconds.
            let start = if auto {
                second >= begin + warm_s
            } else {
                second.is_multiple_of(BLOCK)
            };
            if t.prepared && start {
                let _ = job_stats::take();
                t.measuring = true;
                t.next = if auto {
                    begin + warm_s + BLOCK
                } else {
                    second + BLOCK
                };
                t.next_snapshot = f64::from(second) + 0.5;
                if let Some(r) = &mut self.renderer {
                    r.take_terrain_window(true);
                }
                self.terrain_mark(
                    now,
                    format!("DX9 terrain measure {} from={second}", t.tag()),
                );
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
        // Read the applied radius with the trial back in place.
        if let Some(phase) = graphics {
            self.record_dx9_graphics(now, &phase);
        }
    }

    pub(super) fn end_terrain_trial(&mut self) {
        if let Some(t) = self.profile.terrain.take() {
            if t.test.cadence() {
                if let Some(display) = t.display {
                    self.restore_display(display);
                }
                if let Some(limit) = t.limit {
                    self.dx9_timer.release();
                    self.limiter = limit.saved;
                }
                if let Some(r) = &mut self.renderer {
                    if t.hw {
                        r.take_pacing(false);
                    }
                    r.take_terrain_window(false);
                }
                return;
            }
            job_stats::enable(false);
            let _ = job_stats::take();
            self.profile
                .stopped_after
                .get_or_insert_with(|| self.profile.perf.now() - t.started);
            if let Some(r) = &mut self.renderer {
                r.take_ts_timing(false);
                r.take_terrain_window(false);
                if r.restore_terrain_modes() {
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
    fn limiter_compares_sleep_and_spin_on_identical_pans() {
        use LimitMode::*;
        assert_eq!(LIMIT_SLOT - LIMIT_WARM, 10);
        assert_eq!(LIMIT_SLOT * LIMIT.len() as u32, 120);
        assert_eq!(LIMIT[0].0, 260);
        for cap in [100, 60, 200] {
            assert!(LIMIT.contains(&(cap, Original)));
            assert!(LIMIT.contains(&(cap, Efficient)));
        }
        assert_eq!(Original.policy(), Efficient.policy());
        assert_ne!(Precise.policy(), Efficient.policy());
        for cap in [60, 100] {
            assert!(LIMIT.contains(&(cap, Precise)));
        }
        assert_eq!(LIMIT.last(), Some(&(100, Efficient)));
    }

    #[test]
    fn paired_and_mirrored_across_full_camera_cycles() {
        assert!(ORDER.iter().eq(ORDER.iter().rev()));
        assert_eq!(ORDER.len(), 28);
        assert_eq!((SLOT - WARM) % 10, 0);
        for &i in &[0, 2, 24, 26] {
            assert!(matches!(&ORDER[i..i + 2], b"AB" | b"BA"));
        }
        for &arm in ORDER {
            modes(char::from(arm), false);
        }
        assert_eq!(Test::WalkA.arm(100, false), Some('A'));
        assert_eq!(Test::WalkB.arm(100, false), Some('B'));
        assert_eq!(modes('B', false).1, SolidMode::default());
        let kept: Vec<_> = ORDER
            .windows(2)
            .filter(|w| keep_mesh(w[0] as char, w[1] as char, false))
            .map(|w| [w[0], w[1]])
            .collect();
        assert_eq!(kept, [*b"KI", *b"IB", *b"BJ", *b"JB", *b"BI", *b"IK"]);
        assert!(!keep_mesh('-', 'A', false));
        assert!(!keep_mesh('-', 'B', false));
    }

    #[test]
    fn short_control_balances_positions_and_does_not_change_layout() {
        let (lead, slot, warm) = Test::Planes.schedule();
        assert_eq!(lead + slot * PLANES.len() as u32, 280);
        assert_eq!(slot - warm, 10);
        let mut order = PLANES.chunks_exact(3).collect::<Vec<_>>();
        order.sort_unstable();
        assert_eq!(order, [b"BDE", b"BED", b"DBE", b"DEB", b"EBD", b"EDB"]);
        for mode in [
            SolidMode::HwBaseline,
            SolidMode::HwFaces,
            SolidMode::HwCells,
        ] {
            assert_eq!(mode.mesh_layout(), SolidMode::HwFaces);
        }
    }
    #[test]
    fn hardware_pairs_share_only_compatible_meshes() {
        assert_eq!(Test::Auto.order(true).len() as u32 * SLOT, 1200);
        let full = &HW_ORDER[..SHORT_START];
        assert!(full.iter().eq(full.iter().rev()));
        assert_eq!(&HW_ORDER[..4], b"ABBA");
        let mut retained = Vec::new();
        for (i, &arm) in full.iter().enumerate() {
            let (ts, mode) = modes(char::from(arm), true);
            let layout = mode.mesh_layout();
            assert!(!layout.clips_clusters(false) && !layout.uses_edge_index());
            assert_eq!(layout.uses_face_bands(), matches!(arm, b'D' | b'E'));
            assert_eq!(ts == TsMode::ViewTrim, arm == b'C');
            assert_eq!(ts == TsMode::Pages, arm == b'A');
            assert_eq!(mode.direct_plan(), arm == b'F');
            if i > 0 && keep_mesh(char::from(HW_ORDER[i - 1]), char::from(arm), true) {
                retained.push(i + 1);
            }
        }
        assert_eq!(retained, [7, 8, 10, 12, 14, 15]);
        assert_eq!(Test::Auto.arm(24, true), None);
        assert_eq!(Test::WalkA.arm(100, true), Some('A'));
        assert_eq!(Test::WalkB.arm(100, true), Some('B'));
    }
    #[test]
    fn cache_test_only_changes_planning_on_one_layout() {
        let test = Test::Auto;
        assert_eq!(&test.order(true)[SHORT_START..], b"BFFB");
        for i in 0..4 {
            let (ts, mode) = modes(test.arm(SHORT_START + i, true).unwrap(), true);
            assert!(ts == TsMode::Spatial && mode.mesh_layout() == SolidMode::Fine);
            assert_eq!(mode.direct_plan(), matches!(i, 1 | 2));
        }
        assert_eq!(test.arm(SHORT_START + 4, true), None);
    }
}
