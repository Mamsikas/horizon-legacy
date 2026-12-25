//! DX9-only specialisation of ordinary mob draws. Selection takes place after
//! gameplay, visibility and outlines. The input mesh and the source ordinals
//! used by packets and frame history remain unchanged.
use super::{Mat4, Range, Vec3, Vertex, dx, shelf_buffers::Segments};
use glam::Vec4;
use smallvec::SmallVec;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum MobArm {
    Baseline,
    Empty,
    Fog,
    Both,
    Binary,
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

pub(in crate::renderer::legacy) struct Probe {
    pub(in crate::renderer::legacy) request: Option<MobRequest>,
    range: Range<usize>,
    runs: SmallVec<[(Range<usize>, Mode); 4]>,
    pub(in crate::renderer::legacy) sample: MobSample,
}

// Positions are camera-relative, just like the input of the Dual shader.
// Bound small consecutive groups together so that far mobs can't force
// near ones into the full path. Interpolation and clipping stay within the
// convex bounds. Reuse the terrain proof, including its rounding margin.
fn clear_group(quads: &[[Vertex; 4]], fog: dx::Fog) -> bool {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for v in quads.as_flattened() {
        let p = Vec3::from_array(v.pos);
        if !p.is_finite() {
            return false;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    fog.program([lo.to_array(), hi.to_array()]) == dx::FogProgram::Unfogged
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        input: &[Vertex],
        view_projection: Mat4,
        size: [u32; 2],
        supported: bool,
        linear: bool,
        fog: Option<dx::Fog>,
        fog_available: bool,
        mut coverage: impl FnMut([[f32; 2]; 4]) -> Option<(bool, bool, bool)>,
    ) {
        use MobArm::*;
        let arm = self.request.map_or(Fog, |r| r.arm);
        let consider_fog = matches!(arm, Fog | Both | Binary) && fog_available;
        let consider_alpha = matches!(arm, Empty | Both | Binary);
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
        const GROUP: usize = 64;
        for (group_index, group) in quads.chunks(GROUP).enumerate() {
            let plain = consider_fog && fog.is_some_and(|f| clear_group(group, f));
            if !plain && !measuring {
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
                        coverage(q.each_ref().map(|v| v.uv))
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
                            mode.binary = arm == Binary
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
                let at = offset + group_index * GROUP + i;
                if let Some((last, prev)) = self.runs.last_mut()
                    && last.end == at
                    && *prev == mode
                {
                    last.end += 1;
                } else {
                    self.runs.push((at..at + 1, mode));
                }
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
        assert!(!clear_group(vertices.as_chunks::<4>().0, fog(1e9)));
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
