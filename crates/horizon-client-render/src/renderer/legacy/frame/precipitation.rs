//! Only the precipitation sprite repeats. Moving all four UVs by the same
//! integral period preserves interpolation across the whole original quad.
use super::dx;

pub(super) fn wrapped(mut quad: [dx::Vertex; 4], limit: u32) -> Option<[dx::Vertex; 4]> {
    for axis in 0..2 {
        let offset = quad
            .iter()
            .map(|v| v.uv[axis])
            .fold(f32::INFINITY, f32::min)
            .floor();
        for vertex in &mut quad {
            let p = vertex.uv[axis] - offset;
            if !(0.0..=limit as f32).contains(&p) {
                return None;
            }
            vertex.uv[axis] = p;
        }
    }
    Some(quad)
}

// The weather vertices already use camera-relative positions, and the
// world transform is identity. Pick one shader across the entire pass.
pub(super) fn program(fog: dx::Fog, positions: impl Iterator<Item = [f32; 3]>) -> dx::FogProgram {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for pos in positions {
        if pos[0].is_nan() && pos[2].is_nan() {
            // column_size divides by zero for the camera's own block.
            // Enclose the full centre block, including half a column width.
            for k in [0, 2] {
                lo[k] = lo[k].min(-1.);
                hi[k] = hi[k].max(1.);
            }
            if !pos[1].is_finite() {
                return dx::FogProgram::Dual;
            }
            lo[1] = lo[1].min(pos[1]);
            hi[1] = hi[1].max(pos[1]);
            continue;
        }
        for k in 0..3 {
            if !pos[k].is_finite() {
                return dx::FogProgram::Dual;
            }
            lo[k] = lo[k].min(pos[k]);
            hi[k] = hi[k].max(pos[k]);
        }
    }
    fog.program([lo, hi])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(u: f32, v: f32, height: f32) -> [dx::Vertex; 4] {
        std::array::from_fn(|i| {
            let x = f32::from(i == 1 || i == 2);
            let y = f32::from(i >= 2);
            dx::Vertex {
                pos: [x, y, -3.],
                uv: [u + x, v + height * y],
                color: 0x80ffffff,
                light: [0.8, 0.4],
            }
        })
    }

    #[test]
    fn repeating_uv_preserves_interior_texels_and_other_attributes() {
        for (u, v, h) in [
            (0., -32., 1.5),
            (-127.375, -44.875, 7.5),
            (1519.25, 200.25, 0.25),
        ] {
            let src = column(u, v, h);
            let dst = wrapped(src, 16).unwrap();
            for (a, b) in src.iter().zip(dst) {
                assert_eq!((a.pos, a.color, a.light), (b.pos, b.color, b.light));
            }
            for axis in 0..2 {
                for step in 0..=128 {
                    let texel = |q: &[dx::Vertex; 4]| {
                        let t = step as f32 / 128.;
                        let p = q[0].uv[axis] * (1. - t) + q[2].uv[axis] * t;
                        (p.rem_euclid(1.) * 64.).floor() as u32
                    };
                    assert_eq!(texel(&src), texel(&dst));
                }
            }
        }
    }

    #[test]
    fn oversize_or_invalid_repeats_keep_atlas_clipping() {
        assert!(wrapped(column(0.5, 0., 1.), 1).is_none());
        assert!(wrapped(column(0., -0.25, 2.), 2).is_none());
        assert!(wrapped(column(0., f32::NAN, 1.), 8).is_none());
        assert!(wrapped(column(0., 0., 1.), 1).is_some());
    }

    #[test]
    fn fog_uses_the_whole_pass_and_keeps_active_curves() {
        use dx::FogProgram::*;
        let fog = dx::Fog {
            color: [0.3, 0.5, 0.6, 1.],
            environment: [8., 16.],
            distance: [40., 60.],
        };
        let centre = [f32::NAN, 0., f32::NAN];
        let choose = |p| program(fog, [centre, p].into_iter());
        assert_eq!(choose([3., 3., 3.]), Unfogged);
        assert_eq!(choose([8., 0., 0.]), Environment);
        assert_eq!(choose([42., 0., 0.]), Dual);
        assert_eq!(choose([1., f32::INFINITY, 0.]), Dual);
        let water = dx::Fog {
            environment: [0., 3.],
            ..fog
        };
        assert_eq!(
            program(water, [centre, [2., 0., 1.]].into_iter()),
            Environment
        );
    }
}
