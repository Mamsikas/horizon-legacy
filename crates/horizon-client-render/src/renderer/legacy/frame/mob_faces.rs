//! DX9-only specialisation of ordinary mob draws. Selection takes place after
//! gameplay, visibility and outlines. The input mesh and the source ordinals
//! used by packets and frame history remain unchanged.
use super::{Range, Vec3, Vertex, dx, shelf_buffers::Segments};
use glam::Vec3A;
use smallvec::SmallVec;

mod layout;
pub(in crate::renderer::legacy) use layout::{Atlas, Layouts};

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

pub(in crate::renderer::legacy) struct Plan {
    range: Range<usize>,
    runs: Runs,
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

impl Plan {
    pub(in crate::renderer::legacy) fn new(range: Range<usize>) -> Self {
        Self {
            range,
            runs: SmallVec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        input: &[Vertex],
        motion: &[(u32, u64)],
        supported: bool,
        linear: bool,
        fog: Option<dx::Fog>,
        fog_available: bool,
        mut coverage: Atlas<'_>,
    ) {
        self.runs.clear();
        let Some(vertices) = input
            .get(self.range.clone())
            .filter(|v| self.range.start.is_multiple_of(4) && v.len().is_multiple_of(4))
        else {
            return;
        };
        let quads = vertices.as_chunks::<4>().0;
        let offset = self.range.start / 4;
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
                coverage.apply(group, first, plain, linear, &mut self.runs);
            } else if plain {
                // Samplers without a bounded alpha footprint keep all faces
                // and their original blend state. Fog is independent.
                for (i, q) in group.iter().enumerate() {
                    if q.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn water_and_blindness_keep_fog_when_the_model_reaches_its_start() {
        // Sample an opaque texel so the fog test exercises retained faces.
        let mut vertices = [Vertex {
            uv: [24. / 64., 0.5],
            ..vertex()
        }; 8];
        for (start, fog_available, expected) in [
            (1e9, true, true),
            (4., true, true),
            (1., true, false),
            (1.0001, true, false),
            (0., true, false),
            (-8., true, false),
            (24., false, false),
        ] {
            let mut p = Plan::new(0..8);
            p.prepare(
                &vertices,
                &[],
                true,
                false,
                Some(fog(start)),
                fog_available,
                Atlas {
                    deferred: None,
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            for i in 0..2 {
                let mode = p.mode(i);
                assert!(mode.binary && !mode.skip);
                assert_eq!(mode.plain, expected);
            }
        }
        for z in [2.5, 24., f32::NAN, f32::INFINITY] {
            vertices[7].pos[2] = z;
            let mut p = Plan::new(0..8);
            p.prepare(
                &vertices,
                &[],
                true,
                false,
                Some(fog(2.)),
                true,
                Atlas {
                    deferred: None,
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            for i in 0..2 {
                let mode = p.mode(i);
                assert!(mode.binary && !mode.skip && !mode.plain);
            }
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
    fn preparing_again_discards_old_runs_even_if_the_input_is_short() {
        let mut plan = Plan::new(4..8);
        let mut image = test_image();
        let mut layouts = Layouts::default();
        for (tile, length) in [(0, 8), (1, 8), (0, 4)] {
            let faces = [mapped(1), mapped(tile)];
            plan.prepare(
                &faces.as_flattened()[..length],
                &[],
                true,
                false,
                None,
                false,
                Atlas {
                    deferred: None,
                    image: &mut image,
                    layouts: &mut layouts,
                },
            );
            assert_eq!(plan.mode(0), Mode::default());
            assert_eq!(plan.mode(1).skip, length == 8 && tile == 0);
            assert_eq!(plan.mode(1).binary, length == 8 && tile == 1);
        }
    }

    #[test]
    fn unknown_sampler_preserves_the_original_faces_and_blending() {
        let q = [mapped(0), mapped(1), mapped(2)];
        for start in [0., 10.] {
            let mut p = Plan::new(0..12);
            p.prepare(
                q.as_flattened(),
                &[],
                false,
                true,
                Some(fog(start)),
                true,
                Atlas {
                    deferred: None,
                    image: &mut test_image(),
                    layouts: &mut Layouts::default(),
                },
            );
            let expected = Mode {
                plain: start > 0.,
                ..Mode::default()
            };
            for i in 0..q.len() {
                assert_eq!(p.mode(i), expected);
            }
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
            let mut p = Plan::new(0..q.len() * 4);
            p.prepare(
                q.as_flattened(),
                &marks,
                true,
                false,
                Some(fog(10.)),
                true,
                Atlas {
                    deferred: None,
                    image: &mut image,
                    layouts: &mut layouts,
                },
            );
            let opaque = Mode {
                skip: false,
                plain: true,
                binary: true,
            };
            assert_eq!(&p.runs[..], &[(0..q.len(), opaque)]);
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
                let mut p = Plan::new(0..q.len() * 4);
                p.prepare(
                    q.as_flattened(),
                    &[(0, 1), (192, 2), (384, 3)],
                    true,
                    linear,
                    Some(fog(start)),
                    true,
                    Atlas {
                        deferred: None,
                        image: &mut image,
                        layouts: &mut layouts,
                    },
                );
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
    fn moving_models_respect_live_opacity_filtering_and_changed_texels() {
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
            let mut p = Plan::new(0..q.len() * 4);
            p.prepare(
                q.as_flattened(),
                &[(0, 8), (128, 17)],
                true,
                linear,
                Some(fog(5.)),
                true,
                Atlas {
                    deferred: None,
                    image,
                    layouts: &mut layouts,
                },
            );
            p
        };
        let p = render(&q, &mut image, false);
        for i in 0..q.len() {
            let mode = p.mode(i);
            assert_eq!(mode.skip, i % 4 == 0);
            assert_eq!(mode.binary, !mode.skip);
            assert_eq!(mode.plain, !mode.skip);
        }
        q[1][2].color = 0x7f00ff00;
        let p = render(&q, &mut image, true);
        assert!((0..q.len()).all(|i| !p.mode(i).binary));
        assert!(p.mode(0).skip && !p.mode(1).binary && !p.mode(3).binary);
        let p = render(&q, &mut image, false);
        assert!(!p.mode(3).binary && p.mode(35).binary);
        q[1][2].color = u32::MAX;
        image.patch(5, 6, 1, 1, &[0, 0, 0, 255]).unwrap();
        let p = render(&q, &mut image, false);
        assert!((0..q.len()).all(|i| !p.mode(i).skip && p.mode(i).binary));
        assert!(!p.mode(0).skip && p.mode(0).binary);
        // Same index and eligibility, one changed UV outside the hash input.
        q[4] = mapped(2);
        let p = render(&q, &mut image, false);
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
                    let mut shared = Plan::new(0..count * 4);
                    shared.prepare(
                        q.as_flattened(),
                        &[],
                        true,
                        linear,
                        Some(fog(start)),
                        true,
                        Atlas {
                            deferred: None,
                            image: &mut image,
                            layouts: &mut layouts,
                        },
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
        let mut p = Plan::new(0..48);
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
