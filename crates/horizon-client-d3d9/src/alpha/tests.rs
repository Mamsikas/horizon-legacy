use super::*;
use crate::{PageOrder, append_texture_pages};
use glam::Vec3;

type Pages = Vec<Vec<Vertex>>;

fn quad(pages: &mut Pages, page: usize, points: [[f32; 3]; 4], material: u32) {
    for (i, pos) in points.into_iter().enumerate() {
        pages[page].push(Vertex {
            pos,
            color: material,
            uv: [(i & 1) as f32, (i >> 1) as f32],
            light: [0.125, 0.875],
        });
    }
}
fn cube(pages: &mut Pages, page: usize, lo: [f32; 3], hi: [f32; 3], material: u32) {
    let corners: [[f32; 3]; 8] = std::array::from_fn(|i| {
        std::array::from_fn(|axis| {
            if i & (1 << axis) == 0 {
                lo[axis]
            } else {
                hi[axis]
            }
        })
    });
    for face in [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ] {
        quad(pages, page, face.map(|i| corners[i]), material);
    }
}

// Independent front-facing triangle/ray intersection. Only fragments along the
// same ray matter. An inversion between two identical texels is invisible.
fn hit(q: &[Vertex], eye: Vec3, direction: Vec3) -> Option<f32> {
    for [i, j, k] in [[0, 1, 2], [0, 2, 3]] {
        let a = Vec3::from_array(q[i].pos);
        let b = Vec3::from_array(q[j].pos) - a;
        let c = Vec3::from_array(q[k].pos) - a;
        let p = direction.cross(c);
        let det = b.dot(p);
        if det <= 0.000001 {
            continue;
        }
        let t = eye - a;
        let u = t.dot(p) / det;
        let v = direction.dot(t.cross(b)) / det;
        let d = c.dot(t.cross(b)) / det;
        if (0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && d > 0.0 {
            return Some(d);
        }
    }
    None
}
fn fragments(
    vertices: &[Vertex],
    draws: &[(usize, u32, u32)],
    eye: Vec3,
    ray: Vec3,
) -> Vec<(f32, u32)> {
    draws
        .iter()
        .flat_map(|&(page, first, count)| {
            vertices[first as usize..(first + count) as usize]
                .chunks_exact(4)
                .filter_map(move |q| {
                    hit(q, eye, ray).map(|d| (d, (page as u32) << 24 | q[0].color))
                })
        })
        .collect()
}
fn inverted(list: &[(f32, u32)]) -> bool {
    list.iter().enumerate().any(|(i, &(dist, mat))| {
        list[i + 1..]
            .iter()
            .any(|&(next, other)| next > dist + 0.0001 && other != mat)
    })
}

#[test]
fn layers_from_both_sides_match_front_facing_ray_intersections() {
    for scene in [
        "water under ice",
        "honey row",
        "flow under ice",
        "slime honey ice",
    ] {
        let mut pages = vec![vec![], vec![]];
        match scene {
            "honey row" => {
                for x in 0..4 {
                    let x = x as f32;
                    // The reference converter already emits each honey inset before its shell.
                    cube(
                        &mut pages,
                        0,
                        [x + 0.0625, 0.0625, 0.0625],
                        [x + 0.9375, 0.9375, 0.9375],
                        2,
                    );
                    cube(&mut pages, 0, [x, 0., 0.], [x + 1., 1., 1.], 1);
                }
            }
            "slime honey ice" => {
                for x in 0..3 {
                    let x = x as f32;
                    cube(&mut pages, 0, [x, 0., 0.], [x + 1., 1., 1.], 1 + x as u32);
                    if x != 2.0 {
                        cube(
                            &mut pages,
                            1,
                            [x + 0.0625, 0.0625, 0.0625],
                            [x + 0.9375, 0.9375, 0.9375],
                            4 + x as u32,
                        );
                    }
                }
            }
            _ => {
                cube(&mut pages, 0, [0., 0.5, 0.], [3., 1., 1.], 1);
                let y = if scene == "flow under ice" {
                    0.45
                } else {
                    0.25
                };
                let start = if scene == "flow under ice" { -2.0 } else { 0.0 };
                quad(
                    &mut pages,
                    usize::from(scene == "flow under ice"),
                    [
                        [start, 0.25, 0.],
                        [start, 0.25, 1.],
                        [3., y, 1.],
                        [3., y, 0.],
                    ],
                    2,
                );
            }
        }
        let mut source = vec![];
        let old = append_texture_pages(&pages, &mut source).unwrap();
        let mut order = PageOrder::default();
        let mut packed = vec![];
        let plan = AlphaPlan::build(&pages, &mut packed).unwrap();
        let mut counts = [0usize; 3];
        let mut calls = [0usize; 2];
        for i in 0..32 {
            let theta = i as f32 * std::f32::consts::TAU / 32. + 0.033;
            for elevation in [0.14, 0.72] {
                let eye = Vec3::new(
                    1.5 + theta.cos() * 5.,
                    0.5 + 5. * elevation,
                    0.5 + theta.sin() * 5.,
                );
                let old_draws: Vec<_> = order
                    .update(&old, eye.as_dvec3().to_array(), [0; 3])
                    .iter()
                    .map(|&i| (old[i].page, old[i].first, old[i].count))
                    .collect();
                let new_draws: Vec<_> = plan
                    .draws(eye.to_array())
                    .iter()
                    .map(|r| (r.page, r.first, r.count))
                    .collect();
                calls[0] += old_draws.len();
                calls[1] += new_draws.len();
                for x in 0..11 {
                    for y in 0..5 {
                        let target =
                            Vec3::new((x as f32 + 0.31) * 3. / 11., (y as f32 + 0.43) / 5., 0.53);
                        let ray = (target - eye).normalize();
                        let a = fragments(&source, &old_draws, eye, ray);
                        let b = fragments(&packed, &new_draws, eye, ray);
                        let mut expected = a.clone();
                        let mut actual = b.clone();
                        expected.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                        actual.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                        assert_eq!(expected, actual, "lost visible surface in {scene}");
                        counts[0] += 1;
                        counts[1] += usize::from(inverted(&a));
                        counts[2] += usize::from(inverted(&b));
                    }
                }
            }
        }
        println!(
            "{scene}: rays={}, inverted page={}, spatial={}",
            counts[0], counts[1], counts[2]
        );
        println!(
            "mean draws: pages {:.2}, spatial {:.2}",
            calls[0] as f64 / 64.,
            calls[1] as f64 / 64.
        );
        assert!(counts[2] * 2 < counts[1], "{scene}: {counts:?}");
    }
}

#[test]
fn flat_two_sided_water_stays_one_tight_draw_above_and_below() {
    let mut pages = vec![vec![]];
    for x in 0..16 {
        for z in 0..16 {
            let x = x as f32;
            let z = z as f32;
            let points = [
                [x, 0.875, z],
                [x, 0.875, z + 1.],
                [x + 1., 0.875, z + 1.],
                [x + 1., 0.875, z],
            ];
            quad(&mut pages, 0, points, 1);
            quad(
                &mut pages,
                0,
                [points[3], points[2], points[1], points[0]],
                2,
            );
        }
    }
    let mut out = pages[0][..4].to_vec();
    let plan = AlphaPlan::build(&pages, &mut out).unwrap();
    for (y, material) in [(0.9, 1), (0.8, 2), (0.99, 1), (-200., 2)] {
        let draws = plan.draws([80., y, -30.]);
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].count, 1024);
        let first = draws[0].first as usize;
        assert!(first >= 4 && out[first..first + 1024].iter().all(|v| v.color == material));
    }
    assert_eq!(out.len(), 2052);
}

#[test]
fn folded_and_mixed_winding_quads_remain_drawable_from_both_sides() {
    let mut pages = vec![vec![]];
    quad(
        &mut pages,
        0,
        [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [1., 0., -1.]],
        1,
    );
    quad(
        &mut pages,
        0,
        [[0., 0., 0.], [0., 0., 1.], [1., 0.25, 1.], [1., 0., 0.]],
        2,
    );
    let mut out = vec![];
    let plan = AlphaPlan::build(&pages, &mut out).unwrap();
    for y in [-4., 4.] {
        assert_eq!(
            plan.draws([0., y, 0.]).iter().map(|r| r.count).sum::<u32>(),
            8
        );
    }
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&out),
        bytemuck::cast_slice::<_, u8>(&pages[0])
    );
}

#[test]
fn view_trim_keeps_water_at_the_boundary_and_refreshes_shared_scratch() {
    let mut pages = vec![vec![]];
    for x in 0..16 {
        for z in 0..16 {
            let (x, z) = (x as f32, z as f32);
            let points = [
                [x, 0.875, z],
                [x, 0.875, z + 1.],
                [x + 1., 0.875, z + 1.],
                [x + 1., 0.875, z],
            ];
            quad(&mut pages, 0, points, 1);
            quad(
                &mut pages,
                0,
                [points[3], points[2], points[1], points[0]],
                2,
            );
        }
    }
    let mut packed = vec![pages[0][0]; 20];
    let plan = AlphaPlan::build_for_view(&pages, &mut packed).unwrap();
    // The padded interval intersects four of the sixteen water strips.
    let mut scratch = vec![];
    for (eye_y, x0, material) in [(2., 4., 1), (2., 9., 1), (-2., 9., 2)] {
        let eye = [8., eye_y, 8.];
        let reference = plan.draws(eye)[0];
        let result = plan.draws_for_view(eye, &mut scratch, |[lo, hi]| {
            hi.x < x0 - 0.01 || lo.x > x0 + 2.01
        });
        assert_eq!(result.len(), 1);
        let draw = result[0];
        assert_eq!(reference.count, 1024);
        assert_eq!(draw.count, 256);
        assert_eq!(draw.first, reference.first + (x0 as u32 - 1) * 64);
        assert!(
            packed[draw.first as usize..(draw.first + draw.count) as usize]
                .iter()
                .all(|v| v.color == material)
        );
    }
    assert!(
        plan.draws_for_view([8., -2., 8.], &mut scratch, |_| true)
            .is_empty()
    );
}

#[test]
fn view_trim_never_splits_or_reorders_and_keeps_partial_edge_groups() {
    let mut seq = vec![];
    // 64 groups, including bit 63 and a partial last group. The source draw
    // may also start/end inside a group or straddle an invisible interior hole.
    for i in 0..(4096 - 12) {
        seq.push(Vertex {
            pos: [(i / 64) as f32, 0., 0.],
            color: 0,
            uv: [0.; 2],
            light: [0.; 2],
        });
    }
    let base = 28;
    let clip = clip::ViewClip::new(base, &seq).unwrap();
    let source = vec![
        AlphaDraw {
            page: 2,
            first: base + 2480,
            count: 1604,
        },
        AlphaDraw {
            page: 0,
            first: base + 12,
            count: 28,
        },
        AlphaDraw {
            page: 1,
            first: base + 32,
            count: 1912,
        },
    ];
    let mut draws = vec![];
    for active in [1u64 << 63, (1u64 << 3) | (1 << 25), u64::MAX, 0] {
        clip.trim(&source, &mut draws, |[lo, _]| {
            active & (1u64 << lo.x as u32) == 0
        });
        let mut expected = vec![];
        for draw in &source {
            let mut seen = (draw.first..draw.first + draw.count)
                .filter(|&v| active & (1u64 << ((v - base) / 64)) != 0);
            if let Some(first) = seen.next() {
                expected.push((
                    draw.page,
                    first,
                    seen.next_back().unwrap_or(first) - first + 1,
                ));
            }
        }
        assert_eq!(
            draws
                .iter()
                .map(|r| (r.page, r.first, r.count))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn clipped_mixed_blocks_match_the_spatial_fragment_sequence_inside_the_view() {
    let mut pages = vec![vec![], vec![]];
    for x in 0..16 {
        let x = x as f32;
        cube(&mut pages, 0, [x, 0., 0.], [x + 1., 1., 1.], 1);
        cube(
            &mut pages,
            1,
            [x + 0.125, 0.125, 0.125],
            [x + 0.875, 0.875, 0.875],
            2,
        );
    }
    let mut old = vec![];
    let mut new = vec![];
    let a = AlphaPlan::build(&pages, &mut old).unwrap();
    let b = AlphaPlan::build_for_view(&pages, &mut new).unwrap();
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&old),
        bytemuck::cast_slice::<_, u8>(&new)
    );
    let as_ranges = |draws: &[AlphaDraw]| {
        draws
            .iter()
            .map(|r| (r.page, r.first, r.count))
            .collect::<Vec<_>>()
    };
    let mut removed = 0;
    let mut rays_with_hits = 0;
    let mut scratch = vec![];
    for i in 0..32 {
        let angle = i as f32 * std::f32::consts::TAU / 32.;
        let eye = Vec3::new(8. + angle.cos() * 2., 1.6, 0.5 + angle.sin() * 2.);
        let forward = Vec3::new(angle.cos(), -0.22, angle.sin()).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let planes = [
            forward * 0.65 + right,
            forward * 0.65 - right,
            forward * 0.45 + up,
            forward * 0.45 - up,
        ];
        let da = as_ranges(&a.draws(eye.to_array()));
        let db = as_ranges(&b.draws_for_view(eye.to_array(), &mut scratch, |[lo, hi]| {
            planes
                .iter()
                .any(|n| n.dot(Vec3::select(n.cmpge(Vec3::ZERO), hi, lo) - eye) < -0.02)
        }));
        assert!(db.len() <= da.len());
        removed += da.iter().map(|r| r.2).sum::<u32>() - db.iter().map(|r| r.2).sum::<u32>();
        for x in -5..=5 {
            for y in -4..=4 {
                let ray = (forward + right * x as f32 * 0.13 + up * y as f32 * 0.1125).normalize();
                let before = fragments(&old, &da, eye, ray);
                rays_with_hits += usize::from(!before.is_empty());
                assert_eq!(before, fragments(&new, &db, eye, ray));
            }
        }
    }
    assert!(rays_with_hits > 100 && removed > 0);
}

#[test]
fn timing_counts_order_misses_and_every_trim_and_keeps_the_draw_sequence() {
    let mut pages = vec![vec![]];
    for x in 0..16 {
        cube(
            &mut pages,
            0,
            [x as f32, 0., 0.],
            [x as f32 + 1., 1., 1.],
            1,
        );
    }
    for trim in [false, true] {
        let baseline = AlphaPlan::build_measured(&pages, &mut vec![], trim, false).unwrap();
        let instrumented = AlphaPlan::build_measured(&pages, &mut vec![], trim, true).unwrap();
        assert!(instrumented.build_times.is_some() && baseline.build_times.is_none());
        assert_eq!(instrumented.clip_bytes() > 0, trim);
        let mut t = TsTiming::default();
        let (mut a_buf, mut b_buf) = (vec![], vec![]);
        for (frame, (view, x)) in [(1, 30.), (1, 30.), (2, 29.9), (3, -10.)]
            .into_iter()
            .enumerate()
        {
            let eye = [x, 3., 3.];
            let outside = |[lo, hi]: [Vec3; 2]| {
                if view % 2 == 0 {
                    hi.x < 5.0
                } else {
                    lo.x > 10.0
                }
            };
            let a = baseline.draws_for_view(eye, &mut a_buf, outside);
            let b = instrumented.sampled_draws(eye, &mut b_buf, outside, &mut t);
            assert!(
                a.iter()
                    .map(|r| (r.page, r.first, r.count))
                    .eq(b.iter().map(|r| (r.page, r.first, r.count)))
            );
            assert_eq!(t.orders, if view == 3 { 2 } else { 1 });
            assert_eq!(t.clips, if trim { frame as u64 + 1 } else { 0 });
        }
    }
}

fn compare_rebuilds() -> impl FnMut(&Pages, usize, bool) {
    let mut builder = AlphaBuilder::default();
    let mut previous = AlphaPlan::default();
    move |pages, prefix, expect_hit| {
        let mut packed = vec![pages[0][0]; prefix];
        let mut reference = packed.clone();
        let baseline = AlphaPlan::build(pages, &mut reference).unwrap();
        let (plan, hit) = builder
            .prepare(pages, &mut packed, Some(&mut previous))
            .unwrap();
        assert_eq!(hit, expect_hit);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&packed),
            bytemuck::cast_slice::<_, u8>(&reference)
        );
        // End at the next update's first eye to catch stale absolute offsets on a hit.
        for eye in [
            [4., 3., -2.],
            [-4., -2., 2.],
            [0., 0., 0.],
            [1. - MARGIN, 0.5, 0.5],
            [1. - MARGIN * 2., 0.5, 0.5],
            [1., 1., 1.],
            [4., 3., -2.],
        ] {
            let ranges = |p: &AlphaPlan| {
                p.draws(eye)
                    .iter()
                    .map(|r| (r.page, r.first, r.count))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                ranges(&plan),
                ranges(&baseline),
                "eye={eye:?}, prefix={prefix}"
            );
        }
        previous = plan;
    }
}

#[test]
fn reused_plan_matches_fresh_build_across_section_edits_and_rebases() {
    let mut pages = vec![vec![], vec![], vec![]];
    for x in 0..5 {
        let lo = x as f32;
        cube(&mut pages, 0, [lo, 0., 0.], [lo + 1., 1., 1.], 1);
        cube(
            &mut pages,
            2,
            [lo + 0.125, 0.125, 0.125],
            [lo + 0.875, 0.875, 0.875],
            2,
        );
    }
    let mut check = compare_rebuilds();
    check(&pages, 12, false);
    for (i, v) in pages.iter_mut().flatten().enumerate() {
        v.color = i as u32;
        v.light = [i as f32 / 256., 0.75];
        v.uv.swap(0, 1);
    }
    check(&pages, 12, true);
    check(&pages, 96, true);
    check(&pages, 0, true);

    // Change the winding without changing bounds, then make a sloped face.
    pages[0][..4].reverse();
    check(&pages, 0, false);
    pages[2].last_mut().unwrap().pos[2] += 0.0625;
    check(&pages, 0, false);
    check(&pages, 4, true);
    // Identical flattened input with a different page partition.
    pages.swap(1, 2);
    check(&pages, 4, false);
    check(&pages, 4, true);
    pages[1].truncate(4);
    check(&pages, 4, false);
    check(&pages, 4, true);
}

#[test]
fn sheet_fallback_drops_the_previous_volume_order() {
    let mut pages = vec![vec![]];
    for x in 0..12 {
        let x = x as f32;
        quad(
            &mut pages,
            0,
            [[x, 0., 0.], [x, 0., 1.], [x + 1., 0., 1.], [x + 1., 0., 0.]],
            3,
        );
    }
    let mut check = compare_rebuilds();
    for (y, hit) in [
        (0.25, false),
        (0.25, true),
        (0., false),
        (0., false),
        (0.25, false),
    ] {
        pages[0][0].pos[1] = y;
        check(&pages, 8, hit);
    }
}

#[test]
fn replay_budget_only_limits_metadata_and_is_returned_on_drop() {
    let mut pages = vec![vec![], vec![]];
    for x in 0..16 {
        for z in 0..16 {
            let (x, z) = (x as f32, z as f32);
            cube(
                &mut pages,
                (x as usize) % 2,
                [x, 0., z],
                [x + 1., 1., z + 1.],
                1,
            );
        }
    }
    let mut builder = AlphaBuilder::default();
    let mut expected = vec![];
    AlphaPlan::build(&pages, &mut expected).unwrap();
    let mut held = Vec::new();
    let mut total = 0;
    loop {
        let mut v = vec![];
        let (plan, hit) = builder
            .prepare(&pages, &mut v, Some(&mut AlphaPlan::default()))
            .unwrap();
        assert!(!hit);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&v),
            bytemuck::cast_slice::<_, u8>(&expected)
        );
        if plan.replay_bytes() == 0 {
            break;
        }
        total += plan.replay_bytes();
        assert!(total <= 4 << 20);
        held.push(plan);
    }
    assert!(!held.is_empty());
    drop(held);
    let (mut plan, _) = builder
        .prepare(&pages, &mut vec![], Some(&mut AlphaPlan::default()))
        .unwrap();
    let mut v = vec![];
    let (_, hit) = builder.prepare(&pages, &mut v, Some(&mut plan)).unwrap();
    assert!(hit);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&v),
        bytemuck::cast_slice::<_, u8>(&expected)
    );
}
