//! DX9-only specialisation of ordinary mob draws. Selection takes place after
//! gameplay, visibility and outlines. The input mesh and the source ordinals
//! used by packets and frame history remain unchanged.
use super::{Mat4, Range, Vec3, Vertex, dx, shelf_buffers::Segments};
use glam::Vec4;
use smallvec::SmallVec;
use std::time::Instant;

mod layout;
pub(super) use layout::Source;
pub(in crate::renderer::legacy) use layout::{Atlas, Layouts};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum MobArm {
    Baseline,
    Empty,
    Fog,
    Both,
    Binary,
    Adaptive,
    Shared,
    Joined,
}

#[derive(Clone, Copy)]
pub struct MobRequest {
    pub arm: MobArm,
    pub project: bool,
    pub fence: bool,
}

#[derive(Clone, Copy, Default)]
pub struct MobSample {
    pub size: [u32; 2],
    pub input: usize,
    pub eligible: usize,
    pub checked: usize,
    pub layouts: usize,
    pub layout_hits: usize,
    pub reused: usize,
    pub joins: usize,
    pub rechecked: usize,
    pub unknown: usize,
    pub skipped: usize,
    pub projected: bool,
    pub input_px: u64,
    pub skipped_px: u64,
    pub probe_us: u64,
    pub filter_us: u64,
    pub dynamic_us: u64,
    pub dynamic_draws: u64,
    pub batch_vertices: usize,
    pub encode_us: u64,
    pub times: dx::FinishTimes,
    pub shown: bool,
    pub unfogged: usize,
    pub no_blend: usize,
    pub plain_px: u64,
    pub binary_px: u64,
    pub fog_available: bool,
    pub fog_start: Option<[f32; 2]>,
    pub fence_status: u8,
    pub prior_us: u64,
    pub empty_us: u64,
    pub tail_us: u64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Mode {
    skip: bool,
    pub(super) plain: bool,
    pub(super) binary: bool,
}

type Runs = SmallVec<[(Range<usize>, Mode); 4]>;

fn append(runs: &mut Runs, range: Range<usize>, mode: Mode) {
    if let Some((last, prev)) = runs.last_mut()
        && last.end == range.start
        && *prev == mode
    {
        last.end = range.end;
    } else {
        runs.push((range, mode));
    }
}

pub(in crate::renderer::legacy) struct Probe {
    pub(in crate::renderer::legacy) request: Option<MobRequest>,
    range: Range<usize>,
    runs: Runs,
    pub(in crate::renderer::legacy) sample: MobSample,
}

// Positions are camera-relative, just like the input of the Dual shader.
// The same conservative bounds serve both decisions. Only the fog proof
// determines shader equivalence. Projected size merely budgets CPU work.
fn bounds(quads: &[[Vertex; 4]]) -> Option<[Vec3; 2]> {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for v in quads.as_flattened() {
        let p = Vec3::from_array(v.pos);
        if !p.is_finite() {
            return None;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    Some([lo, hi])
}

// Estimate how much fill we might save once per model. A small box takes
// the ordinary alpha path, including all its original geometry. A large
// box still needs an exact proof for each UV footprint. Crossing the eye
// plane can make a model arbitrarily large, even if no corner is on screen.
fn worth_alpha_checks([lo, hi]: [Vec3; 2], vp: Mat4) -> bool {
    let mut left = 1.0f32;
    let mut right = -1.0f32;
    let mut bottom = 1.0f32;
    let mut top = -1.0f32;
    let mut behind = false;
    let mut ahead = false;
    for x in [lo.x, hi.x] {
        for y in [lo.y, hi.y] {
            for z in [lo.z, hi.z] {
                let v = vp * Vec4::new(x, y, z, 1.);
                if !v.is_finite() {
                    return false;
                }
                if v.w <= 0. {
                    behind = true;
                    continue;
                }
                ahead = true;
                let inv = v.w.recip();
                left = left.min(v.x * inv);
                right = right.max(v.x * inv);
                bottom = bottom.min(v.y * inv);
                top = top.max(v.y * inv);
            }
        }
    }
    // One eighth of the viewport (area 4 in NDC). This is a performance
    // heuristic, never a visibility test.
    let width = (right.min(1.) - left.max(-1.)).max(0.);
    let height = (top.min(1.) - bottom.max(-1.)).max(0.);
    ahead && (behind || width * height >= 0.5)
}

// Split at the existing per-entity vertex marks for F/G/H. Culled mobs may
// repeat a mark. Only yield nonempty relative quad ranges inside the input.
// A–E retain their original 64-quad grouping for comparison.
fn groups(
    vertices: Range<usize>,
    motion: Option<&[(u32, u64)]>,
) -> impl Iterator<Item = Range<usize>> + '_ {
    let offset = vertices.start / 4;
    let count = vertices.len() / 4;
    let mut cuts = motion.map(|marks| {
        let first = marks.partition_point(|&(at, _)| at as usize <= vertices.start);
        marks[first..]
            .iter()
            .map(|&(at, _)| at as usize)
            .take_while(move |&at| at < vertices.end)
    });
    let mut start = 0;
    std::iter::from_fn(move || {
        if start == count {
            return None;
        }
        let end = match &mut cuts {
            Some(cuts) => cuts
                .find(|&at| at.is_multiple_of(4) && at / 4 > offset + start)
                .map_or(count, |at| at / 4 - offset),
            None => (start + 64).min(count),
        };
        let span = start..end;
        start = end;
        Some(span)
    })
}

impl Probe {
    pub(in crate::renderer::legacy) fn new(
        range: Range<usize>,
        request: Option<MobRequest>,
    ) -> Self {
        Self {
            request,
            range,
            runs: SmallVec::new(),
            sample: MobSample {
                projected: request.is_some_and(|r| r.project),
                ..Default::default()
            },
        }
    }

    pub(in crate::renderer::legacy) fn measuring(&self) -> bool {
        self.request.is_some()
    }

    fn arm(&self) -> MobArm {
        self.request.map_or(MobArm::Joined, |r| r.arm)
    }

    pub(super) fn joining(&self) -> bool {
        self.arm() == MobArm::Joined && !self.runs.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        input: &[Vertex],
        motion: &[(u32, u64)],
        view_projection: Mat4,
        size: [u32; 2],
        supported: bool,
        linear: bool,
        fog: Option<dx::Fog>,
        fog_available: bool,
        mut coverage: impl Source,
    ) {
        use MobArm::*;
        let arm = self.arm();
        let shared = matches!(arm, Shared | Joined);
        let consider_fog = !matches!(arm, Baseline | Empty) && fog_available;
        let measuring = self.measuring();
        let s = &mut self.sample;
        s.size = size;
        s.fog_available = fog_available;
        s.fog_start = fog.map(|f| [f.environment[0], f.distance[0]]);
        let Some(vertices) = input
            .get(self.range.clone())
            .filter(|v| self.range.start.is_multiple_of(4) && v.len().is_multiple_of(4))
        else {
            s.projected = false;
            return;
        };
        let quads = vertices.as_chunks::<4>().0;
        s.input = quads.len();
        let offset = self.range.start / 4;
        let start = measuring.then(Instant::now);
        for span in groups(
            self.range.clone(),
            (arm == Adaptive || shared).then_some(motion),
        ) {
            let begin = span.start;
            let group = &quads[span];
            let region = if consider_fog || arm == Adaptive {
                bounds(group)
            } else {
                None
            };
            let plain = consider_fog
                && region.zip(fog).is_some_and(|([lo, hi], f)| {
                    f.program([lo.to_array(), hi.to_array()]) == dx::FogProgram::Unfogged
                });
            if shared
                && supported
                && let Some(mut atlas) = coverage.atlas()
            {
                atlas.apply(group, offset + begin, plain, linear, s, &mut self.runs);
                continue;
            }
            let consider_alpha = matches!(arm, Empty | Both | Binary)
                || (arm == Adaptive
                    && supported
                    && region.is_some_and(|b| worth_alpha_checks(b, view_projection)));
            if !plain && !consider_alpha && !measuring {
                continue;
            }
            for (i, q) in group.iter().enumerate() {
                if !q.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
                    continue;
                }
                s.eligible += 1;
                let mut mode = Mode {
                    plain,
                    ..Default::default()
                };
                if consider_alpha {
                    let flags = if supported {
                        s.checked += 1;
                        coverage.face(q.each_ref().map(|v| v.uv))
                    } else {
                        None
                    };
                    match flags {
                        Some((true, _, _)) => {
                            mode = Mode {
                                skip: true,
                                ..Default::default()
                            };
                            s.skipped += 1;
                        }
                        Some((false, binary, opaque)) => {
                            // Only a fully opaque surviving sample can replace
                            // SRCALPHA/INVSRCALPHA with an ordinary write. Keep
                            // alpha testing for the holes. Linear filtering
                            // between 0 and 255 may produce intermediate alpha.
                            mode.binary = matches!(arm, Binary | Adaptive)
                                && (opaque || (!linear && binary))
                                && q.iter().all(|v| v.color >> 24 == 255);
                        }
                        None => s.unknown += 1,
                    }
                }
                if mode == Mode::default() {
                    continue;
                }
                s.unfogged += usize::from(mode.plain);
                s.no_blend += usize::from(mode.binary);
                let at = offset + begin + i;
                append(&mut self.runs, at..at + 1, mode);
            }
        }
        if let Some(start) = start {
            s.filter_us = start.elapsed().as_micros() as u64;
        }
        // Sample the unmodified input in all arms. The cap only bounds diagnostics.
        s.projected &= quads.len() <= 2048;
        if s.projected {
            let start = Instant::now();
            let mut runs = self.runs.iter().peekable();
            let mut areas = [0f64; 4];
            for (i, q) in quads.iter().enumerate() {
                let area = screen_fraction(
                    q.each_ref()
                        .map(|v| view_projection * Vec3::from_array(v.pos).extend(1.)),
                );
                areas[0] += area;
                let at = i + offset;
                while runs.peek().is_some_and(|(r, _)| r.end <= at) {
                    runs.next();
                }
                if let Some((r, m)) = runs.peek()
                    && r.contains(&at)
                {
                    if m.skip {
                        areas[1] += area
                    }
                    if m.plain {
                        areas[2] += area
                    }
                    if m.binary {
                        areas[3] += area
                    }
                }
            }
            let pixels = f64::from(size[0]) * f64::from(size[1]);
            [s.input_px, s.skipped_px, s.plain_px, s.binary_px] =
                areas.map(|a| (a * pixels).round() as u64);
            s.probe_us = start.elapsed().as_micros() as u64;
        }
    }

    pub(super) fn mode(&self, at: usize) -> Mode {
        let index = self.runs.partition_point(|(r, _)| r.end <= at);
        self.runs
            .get(index)
            .filter(|(r, _)| r.contains(&at))
            .map_or(Mode::default(), |(_, m)| *m)
    }

    // Bound both flat-face and history replay at every change of state.
    // Keep absolute ordinals and the original packet order across gaps.
    pub(super) fn retained(&self, segments: Segments) -> Segments {
        if self.runs.is_empty() {
            return segments;
        }
        let mut result = Segments::new();
        let mut runs = self.runs.iter().peekable();
        for (part, range, packet) in segments {
            if packet.is_some() {
                result.push((part, range, packet));
                continue;
            }
            let mut start = range.start;
            while let Some((r, m)) = runs.peek() {
                if r.start >= range.end {
                    break;
                }
                if start < r.start {
                    result.push((part, start..r.start, None));
                }
                let first = start.max(r.start);
                let end = range.end.min(r.end);
                if first < end && !m.skip {
                    result.push((part, first..end, None));
                }
                start = start.max(r.end);
                if r.end > range.end {
                    break;
                }
                runs.next();
            }
            if start < range.end {
                result.push((part, start..range.end, None));
            }
        }
        result
    }
}

// Clip a convex model face against the actual camera frustum, including when
// it crosses the near plane. Areas include overlap, before depth/alpha tests.
// This is a workload estimate, not a count of hardware pixel shader invocations.
fn screen_fraction(q: [Vec4; 4]) -> f64 {
    let mut p = [Vec4::ZERO; 16];
    let mut tmp = p;
    p[..4].copy_from_slice(&q);
    let mut count = 4;
    for plane in [
        Vec4::Z,
        Vec4::W - Vec4::Z,
        Vec4::W + Vec4::X,
        Vec4::W - Vec4::X,
        Vec4::W + Vec4::Y,
        Vec4::W - Vec4::Y,
    ] {
        let mut prev = p[count - 1];
        let mut d = prev.dot(plane);
        let mut n = 0;
        for &v in &p[..count] {
            let next = v.dot(plane);
            if (next >= 0.) != (d >= 0.) {
                tmp[n] = prev.lerp(v, d / (d - next));
                n += 1;
            }
            if next >= 0. {
                tmp[n] = v;
                n += 1;
            }
            prev = v;
            d = next;
        }
        if n < 3 || n > 10 {
            return 0.;
        }
        std::mem::swap(&mut p, &mut tmp);
        count = n;
    }
    let mut prev = p[count - 1];
    let mut twice_area = 0.0;
    for &v in &p[..count] {
        if !(v.w > 0.) {
            return 0.;
        }
        twice_area += (prev.x * v.y - prev.y * v.x) / (prev.w * v.w);
        prev = v;
    }
    if twice_area.is_finite() {
        f64::from(twice_area.abs().min(8.0)) / 8.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampled_area_is_clipped_and_double_sided() {
        let mut q =
            [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, y]| Vec4::new(x, y, 0.5, 1.));
        assert_eq!(screen_fraction(q), 1.);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::X)), 0.5);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::Y * 3.)), 0.);
        q.reverse();
        assert_eq!(screen_fraction(q), 1.);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::Z * v.x.max(0.))), 0.5);
        assert_eq!(screen_fraction(q.map(|v| -v)), 0.);
    }

    fn vertex() -> Vertex {
        Vertex {
            pos: [0., 0., 1.],
            uv: [0.; 2],
            layer: 0,
            color: u32::MAX,
            light: 0,
            normal: [0, 0, 127, -127],
            glint_uv: [0.; 2],
        }
    }
    fn fog(start: f32) -> dx::Fog {
        dx::Fog {
            color: [0.1, 0.5, 0.7, 1.],
            environment: [start, start + 8.],
            distance: [24., 32.],
        }
    }
    fn trial(arm: MobArm, r: Range<usize>) -> Probe {
        Probe::new(
            r,
            Some(MobRequest {
                arm,
                project: false,
                fence: false,
            }),
        )
    }
    #[test]
    fn ordinary_play_uses_real_fog_bounds_and_keeps_fog_inside_water_or_blindness() {
        let mut vertices = [vertex(); 8];
        for (start, supported, expected) in [
            (1e9, true, 2),
            (4., true, 2),
            (1., true, 0),
            (1.0001, true, 0),
            (0., true, 0),
            (-8., true, 0),
            (24., false, 0),
        ] {
            let mut p = Probe::new(0..8, None);
            p.prepare(
                &vertices,
                &[],
                Mat4::IDENTITY,
                [100, 100],
                true,
                false,
                Some(fog(start)),
                supported,
                |_| unreachable!(),
            );
            assert_eq!(p.sample.unfogged, expected);
            assert!(!p.measuring());
        }
        for z in [2.5, 24., f32::NAN, f32::INFINITY] {
            vertices[7].pos[2] = z;
            let mut p = Probe::new(0..8, None);
            p.prepare(
                &vertices,
                &[],
                Mat4::IDENTITY,
                [100, 100],
                true,
                false,
                Some(fog(2.)),
                true,
                |_| unreachable!(),
            );
            assert_eq!(p.sample.unfogged, 0);
        }
        vertices[7].pos[2] = 25.;
        let [lo, hi] = bounds(vertices.as_chunks::<4>().0).unwrap();
        assert_ne!(
            fog(1e9).program([lo.to_array(), hi.to_array()]),
            dx::FogProgram::Unfogged
        );
    }

    fn square(x: f32, radius: f32) -> [Vertex; 4] {
        [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[dx, dy]| Vertex {
            pos: [x + dx * radius, dy * radius, 0.5],
            ..vertex()
        })
    }

    #[test]
    fn adaptive_checks_large_models_only() {
        // A tiny model on each side would make one large combined box.
        // An empty model shares the same start as its successor.
        let q = [
            square(0., 1.),
            square(-0.9, 0.09),
            square(0.9, 0.09),
            square(0., 0.8),
            square(0., 0.1),
            square(3., 1.),
            square(0., 1.),
        ];
        let marks = [(0, 0), (4, 1), (8, 2), (8, 3), (12, 4), (20, 5), (24, 0)];
        let mut p = trial(MobArm::Adaptive, 4..24);
        let mut calls = 0;
        p.prepare(
            q.as_flattened(),
            &marks,
            Mat4::IDENTITY,
            [1024, 600],
            true,
            false,
            Some(fog(12.)),
            true,
            |_| {
                calls += 1;
                Some((calls == 1, true, false))
            },
        );
        assert_eq!(calls, 2);
        assert_eq!(p.sample.checked, 2);
        assert_eq!(
            (p.sample.unfogged, p.sample.skipped, p.sample.no_blend),
            (4, 1, 1)
        );
        for i in [1, 2, 5] {
            assert_eq!(
                p.mode(i),
                Mode {
                    plain: true,
                    ..Default::default()
                }
            );
        }
        assert!(p.mode(3).skip);
        assert!(p.mode(4).binary);
        for i in [0, 6] {
            assert_eq!(p.mode(i), Mode::default());
        }
    }

    #[test]
    fn adaptive_preserves_real_fog_filtering_and_fractional_alpha() {
        let q = [square(0., 0.9), square(0., 0.8), square(0., 0.7)];
        for (linear, supported, binary) in [(false, true, 1), (true, true, 0), (false, false, 0)] {
            let mut p = trial(MobArm::Adaptive, 0..12);
            let mut calls = 0;
            p.prepare(
                q.as_flattened(),
                &[],
                Mat4::IDENTITY,
                [1024, 600],
                supported,
                linear,
                Some(fog(-8.)),
                true,
                |_| {
                    calls += 1;
                    Some((calls == 1, calls == 2, false))
                },
            );
            assert_eq!(calls, if supported { 3 } else { 0 });
            assert_eq!(p.sample.skipped, usize::from(supported));
            assert_eq!(p.sample.no_blend, binary);
            assert_eq!(p.sample.unfogged, 0);
            assert_eq!(p.mode(2), Mode::default());
        }
    }

    #[test]
    fn projected_box_handles_behind_clipped_and_unknown_bounds() {
        let vp = Mat4::perspective_rh(1., 1., 0.05, 64.);
        let b = |z: f32| [Vec3::new(-1., -1., z - 1.), Vec3::new(1., 1., z + 1.)];
        assert!(worth_alpha_checks(b(0.), vp));
        assert!(worth_alpha_checks(b(-2.), vp));
        assert!(!worth_alpha_checks(b(-40.), vp));
        assert!(!worth_alpha_checks(b(3.), vp));
        assert!(!worth_alpha_checks(b(-2.), Mat4::NAN));
        assert!(!worth_alpha_checks(
            [Vec3::splat(2.), Vec3::splat(4.)],
            Mat4::IDENTITY
        ));
    }

    #[test]
    fn arms_keep_ordinary_limits_partial_alpha_and_special_faces() {
        use MobArm::*;
        let mut v = [vertex(); 32];
        v[8].layer = 1;
        v[15].normal[3] = 0;
        v[23].color = 0x80ffffff;
        for (arm, linear, supported, skip, plain, binary) in [
            (Baseline, false, true, 0, 0, 0),
            (Empty, false, true, 1, 0, 0),
            (Fog, false, true, 0, 4, 0),
            (Both, false, true, 1, 3, 0),
            (Binary, false, true, 1, 3, 1),
            (Binary, true, true, 1, 3, 0),
            (Binary, false, false, 0, 4, 0),
        ] {
            let mut p = trial(arm, 4..28);
            let mut calls = 0;
            p.prepare(
                &v,
                &[],
                Mat4::IDENTITY,
                [100, 100],
                supported,
                linear,
                Some(fog(4.)),
                true,
                |_| {
                    calls += 1;
                    match calls {
                        1 => Some((true, true, false)),
                        2 | 3 => Some((false, true, false)),
                        _ => None,
                    }
                },
            );
            assert_eq!(p.sample.eligible, 4);
            assert_eq!(
                (p.sample.skipped, p.sample.unfogged, p.sample.no_blend),
                (skip, plain, binary)
            );
            assert_eq!(p.mode(0), Mode::default());
            assert_eq!(p.mode(7), Mode::default());
            assert_eq!(p.mode(2), Mode::default());
            assert!(!p.mode(5).binary);
            if arm == Binary && supported {
                assert_eq!(p.sample.unknown, 1);
            }
        }
    }

    // A point-filtered binary patch, a clear patch and a fractional patch.
    fn test_image() -> dx::TileImage {
        let mut pixels = vec![0; 64 * 16 * 4];
        for (i, rgba) in pixels.chunks_exact_mut(4).enumerate() {
            rgba[3] = match i % 64 {
                0..=15 => 0,
                16..=31 => 255,
                32..=47 => 127,
                _ => {
                    if i % 2 == 0 {
                        255
                    } else {
                        0
                    }
                }
            };
        }
        dx::TileImage::new(&pixels, 64, 16, 16, 1).unwrap()
    }

    fn mapped(tile: usize) -> [Vertex; 4] {
        let mut quad = square(0., 0.02);
        for (v, [u, w]) in quad
            .iter_mut()
            .zip([[3., 3.], [12., 3.], [12., 12.], [3., 12.]])
        {
            v.uv = [(tile as f32 * 16. + u) / 64., w / 16.];
        }
        quad
    }

    #[test]
    fn ordinary_play_shares_layouts_across_moving_models_and_invalidates_changed_texels() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let mut q = [mapped(0); 64];
        for (i, quad) in q.iter_mut().enumerate() {
            *quad = mapped(i % 4);
            if i >= 32 {
                for v in quad {
                    v.pos[0] += 0.8;
                    v.color = 0xff00cc77;
                    v.light = 42;
                    v.normal[0] = 64;
                }
            }
        }
        let mut render = |q: &[[Vertex; 4]], image: &mut dx::TileImage, linear| {
            let mut p = Probe::new(0..q.len() * 4, None);
            p.prepare(
                q.as_flattened(),
                &[(0, 8), (128, 17)],
                Mat4::IDENTITY,
                [1024, 600],
                true,
                linear,
                Some(fog(5.)),
                true,
                Atlas {
                    image,
                    layouts: &mut layouts,
                },
            );
            p
        };
        let p = render(&q, &mut image, false);
        assert!(p.joining() && !p.measuring());
        assert_eq!(
            (
                p.sample.layouts,
                p.sample.layout_hits,
                p.sample.checked,
                p.sample.reused
            ),
            (2, 1, 32, 32)
        );
        assert_eq!((p.sample.skipped, p.sample.no_blend), (16, 32));
        q[1][2].color = 0x7f00ff00;
        let p = render(&q, &mut image, true);
        assert_eq!(
            (p.sample.checked, p.sample.reused, p.sample.no_blend),
            (0, 64, 15)
        );
        assert!(p.mode(0).skip && !p.mode(1).binary && !p.mode(3).binary);
        image.patch(5, 6, 1, 1, &[0, 0, 0, 255]).unwrap();
        let p = render(&q, &mut image, false);
        assert_eq!(
            (p.sample.checked, p.sample.reused, p.sample.skipped),
            (32, 32, 0)
        );
        assert!(!p.mode(0).skip && p.mode(0).binary);
        // Same index and eligibility, one changed UV outside the hash input.
        q[4] = mapped(2);
        let p = render(&q, &mut image, false);
        assert_eq!(p.sample.layout_hits, 1);
        assert!(!p.mode(4).binary && p.mode(36).binary);
        assert!(layouts.bytes() > 0);
    }

    #[test]
    fn shared_masks_match_individual_proofs_at_word_edges_and_for_mixed_materials() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let mut q = [mapped(0); 161];
        q[32..64].fill(mapped(1));
        q[64..96].fill(mapped(2));
        for (i, quad) in q[96..].iter_mut().enumerate() {
            *quad = mapped(i % 4);
            match i % 11 {
                0 => quad[1].layer = 1,
                1 => quad[2].normal[3] = 0,
                2 => quad[0].color = 0x80000000,
                _ => {}
            }
        }
        for linear in [true, false] {
            for start in [0., 10.] {
                for count in [1, 31, 32, 33, 64, 65, 128, 159, 160, 161] {
                    let mut render = |arm| {
                        let mut p = trial(arm, 0..count * 4);
                        p.prepare(
                            q.as_flattened(),
                            &[],
                            Mat4::IDENTITY,
                            [640, 480],
                            true,
                            linear,
                            Some(fog(start)),
                            true,
                            Atlas {
                                image: &mut image,
                                layouts: &mut layouts,
                            },
                        );
                        p
                    };
                    let reference = render(MobArm::Binary);
                    for arm in [MobArm::Shared, MobArm::Joined] {
                        let shared = render(arm);
                        assert_eq!(reference.runs, shared.runs);
                        assert_eq!(
                            shared.sample.checked + shared.sample.reused,
                            reference.sample.eligible
                        );
                        assert_eq!(shared.sample.skipped, reference.sample.skipped);
                        assert_eq!(shared.sample.no_blend, reference.sample.no_blend);
                    }
                }
            }
        }
    }

    #[test]
    fn retained_order_survives_split_sources_style_changes_and_packets() {
        let mut p = trial(MobArm::Binary, 0..48);
        let skip = Mode {
            skip: true,
            ..Default::default()
        };
        let plain = Mode {
            plain: true,
            ..Default::default()
        };
        p.runs.extend([
            (1..3, skip),
            (5..8, skip),
            (8..9, plain),
            (
                9..10,
                Mode {
                    binary: true,
                    ..plain
                },
            ),
            (10..11, skip),
        ]);
        let segments: Segments = [
            (0, 0..2, None),
            (0, 2..4, None),
            (1, 4..5, Some(3)),
            (2, 5..6, None),
            (2, 6..12, None),
        ]
        .into_iter()
        .collect();
        let expected = [
            (0, 0..1, None),
            (0, 3..4, None),
            (1, 4..5, Some(3)),
            (2, 8..9, None),
            (2, 9..10, None),
            (2, 11..12, None),
        ];
        assert_eq!(&p.retained(segments)[..], &expected);
        assert_eq!(p.mode(8), plain);
        assert!(p.mode(9).binary);
        assert_eq!(p.mode(11), Mode::default());
    }
}
