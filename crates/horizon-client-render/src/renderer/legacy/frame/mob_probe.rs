//! DX9-only specialisation of ordinary mob draws. Selection takes place after
//! gameplay, visibility and outlines. The input mesh and the source ordinals
//! used by packets and frame history remain unchanged.
use super::{Mat4, Range, Vec3, Vertex, dx, shelf_buffers::Segments};
use glam::{Vec3A, Vec4};
use smallvec::SmallVec;
use std::time::Instant;

mod layout;
pub(in crate::renderer::legacy) use layout::{Atlas, Layouts};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum MobArm {
    Baseline = 0,
    // Keep the capture ID stable across schema versions.
    Shared = 6,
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
// A non-finite position makes the entire group keep the original fog path.
fn bounds(quads: &[[Vertex; 4]]) -> Option<[Vec3; 2]> {
    let mut lo = Vec3A::splat(f32::INFINITY);
    let mut hi = Vec3A::splat(f32::NEG_INFINITY);
    for v in quads.as_flattened() {
        let p = Vec3A::from_array(v.pos);
        if !p.is_finite() {
            return None;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    Some([lo.into(), hi.into()])
}

// Preserve the original ordinals even if previous mobs emitted no geometry.
// The frame's motion marks are vertex offsets. Yield relative quad ranges.
fn groups(
    vertices: Range<usize>,
    motion: &[(u32, u64)],
) -> impl Iterator<Item = Range<usize>> + '_ {
    let offset = vertices.start / 4;
    let count = vertices.len() / 4;
    let first = motion.partition_point(|&(at, _)| at as usize <= vertices.start);
    let mut start = 0;
    motion[first..]
        .iter()
        .map(|&(at, _)| at as usize)
        .take_while(move |&at| at < vertices.end)
        .chain(std::iter::once(vertices.end))
        .filter_map(move |at| {
            if !at.is_multiple_of(4) || at / 4 <= offset + start {
                return None;
            }
            let end = (at / 4 - offset).min(count);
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
        mut coverage: Atlas<'_>,
    ) {
        let baseline = self.request.is_some_and(|r| r.arm == MobArm::Baseline);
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
        // The stock path must do no per-vertex profiling work. In particular,
        // counting eligible faces alone cost 0.46 ms in a pen of 46 cows.
        if !baseline {
            let start = measuring.then(Instant::now);
            for span in groups(self.range.clone(), motion) {
                let first = offset + span.start;
                let group = &quads[span];
                let plain = fog_available
                    && fog.is_some_and(|f| {
                        bounds(group).is_some_and(|[lo, hi]| {
                            f.program([lo.to_array(), hi.to_array()]) == dx::FogProgram::Unfogged
                        })
                    });
                if supported {
                    coverage.apply(group, first, plain, linear, s, &mut self.runs);
                } else if plain {
                    // Samplers without a bounded alpha footprint keep all faces
                    // and their original blend state. Fog is independent.
                    for (i, q) in group.iter().enumerate() {
                        if q.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
                            s.eligible += 1;
                            s.unfogged += 1;
                            append(
                                &mut self.runs,
                                first + i..first + i + 1,
                                Mode {
                                    plain: true,
                                    ..Mode::default()
                                },
                            );
                        }
                    }
                }
            }
            if let Some(start) = start {
                s.filter_us = start.elapsed().as_micros() as u64;
            }
        }
        // Project only during the isolated queue diagnostics. The larger
        // diagnostic cap includes the 2,760-quad pen without taxing FPS runs.
        s.projected &= quads.len() <= 8192;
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
        // Sample an opaque texel so the fog test exercises retained faces.
        let mut vertices = [Vertex {
            uv: [24. / 64., 0.5],
            ..vertex()
        }; 8];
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
                Atlas {
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            assert_eq!((p.sample.skipped, p.sample.unfogged), (0, expected));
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
                Atlas {
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            assert_eq!((p.sample.skipped, p.sample.unfogged), (0, 0));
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
    fn packed_bounds_cover_each_position_and_reject_nonfinite_inputs() {
        let mut q = [square(0., 0.125); 60];
        for (i, v) in q.as_flattened_mut().iter_mut().enumerate() {
            v.pos = [
                i as f32 / 7. - 14.,
                ((i * 13) % 37) as f32,
                0.625 - (i % 17) as f32,
            ];
        }
        let [lo, hi] = bounds(&q).unwrap();
        for axis in 0..3 {
            let values = q.as_flattened().iter().map(|v| v.pos[axis]);
            assert_eq!(lo[axis], values.clone().fold(f32::INFINITY, f32::min));
            assert_eq!(hi[axis], values.fold(f32::NEG_INFINITY, f32::max));
            for invalid in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
                let old = std::mem::replace(&mut q[37][2].pos[axis], invalid);
                assert!(bounds(&q).is_none());
                q[37][2].pos[axis] = old;
            }
        }
    }

    #[test]
    fn groups_keep_empty_marks_out_of_the_mob_stream() {
        let marks = [
            (0, 0),
            (4, 1),
            (8, 2),
            (8, 3),
            (10, 4),
            (12, 5),
            (20, 6),
            (24, 0),
        ];
        assert_eq!(
            groups(4..24, &marks).collect::<Vec<_>>(),
            [0..1, 1..2, 2..4, 4..5]
        );
        assert_eq!(groups(0..0, &marks).count(), 0);
        assert_eq!(groups(4..24, &[]).collect::<Vec<_>>(), [0..5]);
    }

    #[test]
    fn timed_baseline_bypasses_all_geometry_checks_and_leaves_the_cache_cold() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let q = [mapped(0); 32];
        for arm in [MobArm::Baseline, MobArm::Shared] {
            let mut p = trial(arm, 0..128);
            p.prepare(
                q.as_flattened(),
                &[],
                Mat4::IDENTITY,
                [1024, 600],
                true,
                false,
                Some(fog(10.)),
                true,
                Atlas {
                    image: &mut image,
                    layouts: &mut layouts,
                },
            );
            assert_eq!(p.sample.input, 32);
            assert!(!p.sample.projected);
            if arm == MobArm::Baseline {
                assert_eq!(layouts.bytes(), 0);
                assert!(p.runs.is_empty());
                assert_eq!(
                    (p.sample.eligible, p.sample.filter_us, p.sample.probe_us),
                    (0, 0, 0)
                );
            } else {
                assert_eq!(
                    (p.sample.checked, p.sample.reused, p.sample.skipped),
                    (32, 0, 32)
                );
            }
        }
    }

    #[test]
    fn crowd_control_counts_all_faces_and_only_projects_in_diagnostics() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let mut q = vec![mapped(1); 46 * 60];
        let marks: Vec<_> = (0..46).map(|i| (i * 240, u64::from(i) + 1)).collect();
        let mut projected = None;
        for diagnostic in [false, true] {
            for arm in [MobArm::Baseline, MobArm::Shared] {
                let mut p = Probe::new(
                    0..q.len() * 4,
                    Some(MobRequest {
                        arm,
                        project: diagnostic,
                        fence: diagnostic,
                    }),
                );
                p.prepare(
                    q.as_flattened(),
                    &marks,
                    Mat4::IDENTITY,
                    [1024, 600],
                    true,
                    false,
                    Some(fog(10.)),
                    true,
                    Atlas {
                        image: &mut image,
                        layouts: &mut layouts,
                    },
                );
                let s = p.sample;
                assert_eq!((s.input, s.skipped, s.projected), (2760, 0, diagnostic));
                if diagnostic {
                    assert!(s.input_px > 0);
                    assert_eq!(s.input_px, *projected.get_or_insert(s.input_px));
                } else {
                    assert_eq!((s.input_px, s.probe_us), (0, 0));
                }
                if arm == MobArm::Shared {
                    assert_eq!(s.layouts, 92);
                    assert_eq!(
                        (s.checked, s.reused),
                        if diagnostic { (0, 2760) } else { (60, 2700) }
                    );
                    assert_eq!(p.runs.len(), 1);
                } else {
                    assert_eq!((s.layouts, s.checked, s.eligible, s.reused), (0, 0, 0, 0));
                }
            }
            // A pose change must keep the UV cache useful.
            for v in q.as_flattened_mut() {
                v.pos[0] += 0.25;
            }
        }
    }

    #[test]
    fn unknown_sampler_preserves_the_original_faces_and_blending() {
        let q = [mapped(0), mapped(1), mapped(2)];
        for start in [0., 10.] {
            let mut p = Probe::new(0..12, None);
            p.prepare(
                q.as_flattened(),
                &[],
                Mat4::IDENTITY,
                [1024, 600],
                false,
                true,
                Some(fog(start)),
                true,
                Atlas {
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            assert_eq!(
                (p.sample.checked, p.sample.skipped, p.sample.no_blend),
                (0, 0, 0)
            );
            assert_eq!(p.sample.unfogged, if start == 0. { 0 } else { 3 });
        }
    }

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
    fn thin_parts_share_one_opaque_run_with_the_herd_across_model_and_word_edges() {
        // Three boxes and five fins. The four narrow sides of each fin
        // have a constant U or V. Keep their geometry nonzero in this test.
        let body = [mapped(1); 6];
        let mut vertical = body;
        let mut horizontal = body;
        for i in [0, 1, 3, 5] {
            for v in &mut vertical[i] {
                v.uv[0] = 24. / 64.;
            }
        }
        for side in &mut horizontal[2..] {
            for v in side {
                v.uv[1] = 8. / 16.;
            }
        }
        let fish = [
            body, vertical, body, vertical, vertical, body, horizontal, horizontal,
        ];
        let mut image = test_image();
        let mut layouts = Layouts::default();
        for (cows, fish_count) in [(46, 1), (0, 46)] {
            let mut q = vec![mapped(1); cows * 60];
            let mut marks: Vec<_> = (0..cows).map(|i| ((i * 240) as u32, i as u64)).collect();
            for i in 0..fish_count {
                marks.push(((q.len() * 4) as u32, (cows + i) as u64));
                q.extend_from_slice(fish.as_flattened());
            }
            let mut p = trial(MobArm::Shared, 0..q.len() * 4);
            p.prepare(
                q.as_flattened(),
                &marks,
                Mat4::IDENTITY,
                [1024, 600],
                true,
                false,
                Some(fog(10.)),
                true,
                Atlas {
                    image: &mut image,
                    layouts: &mut layouts,
                },
            );
            let s = p.sample;
            assert_eq!((s.skipped, s.unknown, s.no_blend), (0, 0, q.len()));
            assert_eq!(s.unfogged, q.len());
            assert_eq!(p.runs.len(), 1);
            assert_eq!(p.runs[0].0, 0..q.len());
            if cows == 0 {
                assert_eq!((s.checked, s.reused), (0, 46 * 48));
            }
        }
    }

    #[test]
    fn mixed_alpha_falls_back_only_for_its_own_model_and_keeps_fog_and_skips() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let mut faded = mapped(1);
        faded[2].color = 0x80ffffff;
        let mut unknown = mapped(1);
        unknown[1].uv[0] = -1.;
        // The first and last models have the same valid layout. The middle
        // model needs alpha only in its second block, after 32 solid faces.
        for (material, linear) in [
            (mapped(2), false),
            (mapped(3), true),
            (faded, false),
            (unknown, false),
        ] {
            let mut q = [mapped(1); 3 * 48];
            q[48 + 7] = mapped(0);
            for i in (32..48).step_by(2) {
                q[48 + i] = material;
            }
            for start in [0., 10.] {
                let mut p = trial(MobArm::Shared, 0..q.len() * 4);
                p.prepare(
                    q.as_flattened(),
                    &[(0, 1), (192, 2), (384, 3)],
                    Mat4::IDENTITY,
                    [1024, 600],
                    true,
                    linear,
                    Some(fog(start)),
                    true,
                    Atlas {
                        image: &mut image,
                        layouts: &mut layouts,
                    },
                );
                assert_eq!((p.sample.no_blend, p.sample.skipped), (96, 1));
                for i in 0..q.len() {
                    let mode = p.mode(i);
                    assert_eq!(mode.skip, i == 55);
                    assert_eq!(mode.binary, !(48..96).contains(&i));
                    assert_eq!(mode.plain, i != 55 && start > 0.);
                }
            }
        }
    }

    #[test]
    fn ordinary_play_shares_layouts_across_moving_models_and_invalidates_changed_texels() {
        let mut image = test_image();
        let mut layouts = Layouts::default();
        let mut q = [mapped(0); 64];
        for (i, quad) in q.iter_mut().enumerate() {
            *quad = mapped([0, 1, 1, 3][i % 4]);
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
        assert!(!p.measuring());
        assert_eq!(
            (
                p.sample.layouts,
                p.sample.layout_hits,
                p.sample.checked,
                p.sample.reused
            ),
            (2, 1, 32, 32)
        );
        assert_eq!((p.sample.skipped, p.sample.no_blend), (16, 48));
        q[1][2].color = 0x7f00ff00;
        let p = render(&q, &mut image, true);
        assert_eq!(
            (p.sample.checked, p.sample.reused, p.sample.no_blend),
            (0, 64, 0)
        );
        assert!(p.mode(0).skip && !p.mode(1).binary && !p.mode(3).binary);
        let p = render(&q, &mut image, false);
        assert_eq!(p.sample.no_blend, 24);
        assert!(!p.mode(3).binary && p.mode(35).binary);
        q[1][2].color = u32::MAX;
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
                    let mut shared = trial(MobArm::Shared, 0..count * 4);
                    shared.prepare(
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
                    assert_eq!(
                        shared.sample.checked + shared.sample.reused,
                        shared.sample.eligible
                    );
                    let mut expected_modes = Vec::new();
                    let mut all_binary = true;
                    for quad in &q[..count] {
                        let mut expected = Mode::default();
                        if quad.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
                            let (empty, binary, opaque) = image
                                .mob_face_coverage(quad.each_ref().map(|v| v.uv))
                                .unwrap();
                            expected.skip = empty;
                            expected.plain = !empty && start > 0.;
                            expected.binary = !empty
                                && (opaque || (!linear && binary))
                                && quad.iter().all(|v| v.color >> 24 == 255);
                            all_binary &= empty || expected.binary;
                        }
                        expected_modes.push(expected);
                    }
                    for (i, mut expected) in expected_modes.into_iter().enumerate() {
                        expected.binary &= all_binary;
                        assert_eq!(shared.mode(i), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn retained_order_survives_split_sources_style_changes_and_packets() {
        let mut p = trial(MobArm::Shared, 0..48);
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
