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
