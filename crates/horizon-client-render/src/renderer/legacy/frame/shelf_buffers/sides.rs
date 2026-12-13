//! SWVP only. Retain the exact post-atlas vertices for direct draws.
//! The camera is evaluated anew for every frame, including bob and spin.
use super::{Mat4, Run, Vec3, dx};
use glam::{DMat3, DVec3};

// For a triangle A,B,C the sign of its projected area is the sign of
// det(rows X,Y,W) * ((B-A) x (C-A)).dot(A-eye) in the visible half-space.
// The DX9 viewport flips Y and D3DCULL_CW rejects negative NDC areas.
// A pair of Z flips in Device::transform preserves clip coordinates.
pub(super) fn eye(view: Mat4, projection: Mat4) -> Option<Vec3> {
    let m = projection.as_dmat4() * view.as_dmat4();
    let [x, y, w] = [m.row(0), m.row(1), m.row(3)];
    let a = DMat3::from_cols(x.truncate(), y.truncate(), w.truncate()).transpose();
    // Reject mirrored, orthographic and ill-conditioned transforms.
    if !m.is_finite() || a.determinant() >= -1e-8 {
        return None;
    }
    let inverse = a.inverse();
    let eye = (inverse * -DVec3::new(x.w, y.w, w.w)).as_vec3();
    (inverse.is_finite()
        && inverse.to_cols_array().iter().all(|v| v.abs() < 128.)
        && eye.is_finite()
        && eye.abs().max_element() < 32.)
        .then_some(eye)
}

// Signed page-local eye coordinates, padded toward visibility. Split the
// distance margin between the eye and face so the hot loop is one compare.
#[derive(Clone, Copy)]
pub(super) struct Eye([f32; 6]);

impl Eye {
    pub(super) fn local(p: Vec3) -> Option<Self> {
        let radius = p.abs().max_element();
        if !p.is_finite() || radius > 512. {
            return None;
        }
        let [x, y, z] = p.to_array();
        let margin = 1. / 16. + radius * 0.02;
        Some(Self([x, -x, y, -y, z, -z].map(|v| v + margin)))
    }
}

struct Plane {
    side: u8,
    limit: f32,
}

impl Plane {
    const KEEP: Self = Self {
        side: 0,
        limit: f32::NEG_INFINITY,
    };

    fn new([a, b, c, d]: [Vec3; 4]) -> Self {
        let mut radius = 0_f32;
        for p in [a, b, c, d] {
            if !p.is_finite() || p.abs().max_element() > 512. {
                return Self::KEEP;
            }
            radius = radius.max(p.abs().max_element());
        }
        // Use actual positions after atlas clipping. Require an exactly
        // axis-aligned plane and matching winding for both index triangles.
        // Clipped fans, twisted or degenerate quads can safely stay in.
        for i in 0..3 {
            if a[i] != b[i] || a[i] != c[i] || a[i] != d[i] {
                continue;
            }
            let [a64, b64, c64, d64] = [a, b, c, d].map(|v| v.as_dvec3());
            let first = (b64 - a64).cross(c64 - a64)[i];
            let second = (c64 - a64).cross(d64 - a64)[i];
            if first.abs() < 1e-6 || second.abs() < 1e-6 || first.signum() != second.signum() {
                return Self::KEEP;
            }
            return Self {
                side: (2 * i + usize::from(first < 0.)) as u8,
                limit: a[i] * first.signum() as f32 - radius * 0.02,
            };
        }
        Self::KEEP
    }

    fn hidden(&self, eye: Eye) -> bool {
        eye.0[self.side as usize] < self.limit
    }
}

// At most one copy per resident page. A failed allocation leaves the
// original vertex buffer in use. The source page never depends on the eye.
pub(super) struct Shadow {
    vertices: Box<[dx::Vertex]>,
    planes: Box<[Plane]>,
}

impl Shadow {
    pub(super) fn new(source: &[dx::Vertex]) -> Option<Self> {
        let (quads, tail) = source.as_chunks::<4>();
        if !tail.is_empty() {
            return None;
        }
        let mut vertices = Vec::new();
        let mut planes = Vec::new();
        vertices.try_reserve_exact(source.len()).ok()?;
        planes.try_reserve_exact(quads.len()).ok()?;
        vertices.extend_from_slice(source);
        planes.extend(
            quads
                .iter()
                .map(|q| Plane::new(q.each_ref().map(|v| Vec3::from(v.pos)))),
        );
        Some(Self {
            vertices: vertices.into_boxed_slice(),
            planes: planes.into_boxed_slice(),
        })
    }

    pub(super) fn select<'a>(
        &'a self,
        run: Run,
        eye: Option<Eye>,
        scratch: &'a mut Vec<dx::Vertex>,
    ) -> Option<&'a [dx::Vertex]> {
        scratch.clear();
        match self.append(run, eye, scratch).ok()? {
            Some(source) => Some(source),
            None => Some(scratch),
        }
    }

    // Borrow an intact run. Otherwise append surviving quads once to the
    // caller's destination, keeping their order across noncontiguous runs.
    pub(super) fn append<'a>(
        &'a self,
        run: Run,
        eye: Option<Eye>,
        scratch: &mut Vec<dx::Vertex>,
    ) -> Result<Option<&'a [dx::Vertex]>, std::collections::TryReserveError> {
        let first = run.first as usize;
        let len = run.count as usize;
        let source = &self.vertices[first..first + len];
        let Some(eye) = eye else {
            return Ok(Some(source));
        };
        let faces = &self.planes[first / 4..(first + len) / 4];
        let Some(skip) = faces.iter().position(|p| p.hidden(eye)) else {
            return Ok(Some(source));
        };
        scratch.try_reserve_exact(len)?;
        scratch.extend_from_slice(&source[..skip * 4]);
        let next = skip + 1;
        for (plane, quad) in faces[next..]
            .iter()
            .zip(source[next * 4..].as_chunks::<4>().0)
        {
            if !plane.hidden(eye) {
                scratch.extend_from_slice(quad);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(center: Vec3, u: Vec3, v: Vec3) -> [Vec3; 4] {
        [-u - v, u - v, u + v, -u + v].map(|p| center + p)
    }

    #[test]
    fn rejected_faces_match_both_projected_triangles_with_camera_motion() {
        let projection = Mat4::perspective_rh(70f32.to_radians(), 1.7, 256., 0.05)
            * Mat4::from_translation(Vec3::new(-0.2, 0.1, 0.06))
            * Mat4::from_rotation_z(0.11);
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let origin = Vec3::new(-8.25, -6., -16.375);
        let center = Vec3::new(7., 7., 8.);
        let mut rejected = 0;
        for yaw in [-0.1, 0., 0.1] {
            let view = Mat4::from_rotation_y(yaw) * Mat4::from_rotation_x(-0.07);
            let combined = projection * view * Mat4::from_translation(origin);
            let local = Eye::local(eye(view, projection).unwrap() - origin).unwrap();
            for axis in 0..3 {
                let u = axes[(axis + 1) % 3] / 16.;
                let v = axes[(axis + 2) % 3] / 32.;
                for sign in [1., -1.] {
                    let points = square(center, u, v * sign);
                    let hidden = Plane::new(points).hidden(local);
                    rejected += usize::from(hidden);
                    let [a, b, c, d] = points.map(|p| combined.project_point3(p).truncate());
                    for area in [(b - a).perp_dot(c - a), (c - a).perp_dot(d - a)] {
                        assert_ne!(area, 0.);
                        assert_eq!(hidden, area < 0.);
                    }
                }
            }
        }
        assert_eq!(rejected, 9);
    }

    #[test]
    fn ambiguous_geometry_and_views_stay_visible() {
        let q = square(Vec3::ZERO, Vec3::X, Vec3::Y);
        let back = Eye::local(-Vec3::Z).unwrap();
        let front = Eye::local(Vec3::Z).unwrap();
        let plane = Plane::new(q);
        assert!(plane.hidden(back));
        assert!(!plane.hidden(front));
        assert!(!plane.hidden(Eye::local(Vec3::new(8., 0., -0.1)).unwrap()));
        let [a, b, c, d] = q;
        for unsure in [
            [a, b, c, c],
            [a, c, b, d],
            [a, b, c, d + Vec3::Z * 1e-6],
            [a, b, c, Vec3::NAN],
            q.map(|p| p * 0.00001),
            q.map(|p| p + Vec3::X * 1000.),
        ] {
            assert!(!Plane::new(unsure).hidden(back));
            assert!(!Plane::new(unsure).hidden(front));
        }
        assert!(Eye::local(Vec3::NAN).is_none());
        assert!(Eye::local(Vec3::splat(600.)).is_none());
        let p = Mat4::perspective_rh(1., 1., 256., 0.05);
        assert!(eye(Mat4::IDENTITY, Mat4::IDENTITY).is_none());
        assert!(eye(Mat4::NAN, p).is_none());
        assert!(eye(Mat4::from_scale(Vec3::new(-1., 1., 1.)), p).is_none());
        let moved = eye(Mat4::IDENTITY, p * Mat4::from_translation(Vec3::Z)).unwrap();
        assert!((moved + Vec3::Z).length() < 1e-5);
    }

    #[test]
    fn subranges_keep_vertex_data_and_respond_to_crossing_the_plane() {
        let mut source = Vec::new();
        for i in 0..6 {
            let sign = if i % 2 == 0 { 1. } else { -1. };
            for p in square(Vec3::ZERO, Vec3::X, Vec3::Y * sign) {
                source.push(dx::Vertex {
                    pos: p.to_array(),
                    color: source.len() as u32,
                    uv: [p.x, p.y],
                    light: [i as f32, 0.25],
                });
            }
        }
        assert!(Shadow::new(&source[1..]).is_none());
        let shadow = Shadow::new(&source).unwrap();
        let run = Run {
            first: 4,
            count: 16,
            texture: 0,
        };
        let mut scratch = vec![source[0]; 8];
        for (pos, indices) in [
            (None, vec![1, 2, 3, 4]),
            (Eye::local(Vec3::Z), vec![2, 4]),
            (Eye::local(-Vec3::Z), vec![1, 3]),
            (Eye::local(Vec3::ZERO), vec![1, 2, 3, 4]),
        ] {
            let out = shadow.select(run, pos, &mut scratch).unwrap();
            let expected = indices
                .into_iter()
                .flat_map(|i| &source[i * 4..i * 4 + 4])
                .collect::<Vec<_>>();
            assert_eq!(out.len(), expected.len());
            for (a, b) in out.iter().zip(expected) {
                assert_eq!(
                    (a.pos, a.uv, a.color, a.light),
                    (b.pos, b.uv, b.color, b.light)
                );
            }
        }
        assert!(
            shadow
                .select(Run { count: 4, ..run }, Eye::local(Vec3::Z), &mut scratch)
                .unwrap()
                .is_empty()
        );
    }
}
