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
pub(super) struct Eye([f32; 6], Vec3);

impl Eye {
    pub(super) fn local(p: Vec3) -> Option<Self> {
        let radius = p.abs().max_element();
        if !p.is_finite() || radius > 512. {
            return None;
        }
        let [x, y, z] = p.to_array();
        let margin = 1. / 16. + radius * 0.02;
        Some(Self([x, -x, y, -y, z, -z].map(|v| v + margin), p))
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

    #[cfg(test)]
    fn hidden(&self, eye: Eye) -> bool {
        eye.0[self.side as usize] < self.limit
    }
}

// Six page axes, up to 32 local sets of axes, then 58 other directions.
// Store an index in the existing byte per quad. A full table keeps the
// original conservative result for any new direction or cell.
const FIRST_CELL: usize = 6;
const FIRST_TILT: usize = FIRST_CELL + 32 * 6;
const DIRECTIONS: usize = 256;

#[derive(Default)]
struct PlaneTable {
    cells: Vec<Vec3>,
    directions: Vec<Vec3>,
}

fn slot(table: &mut Vec<Vec3>, key: Vec3, limit: usize) -> Option<usize> {
    if let Some(i) = table.iter().position(|p| *p == key) {
        return Some(i);
    }
    let i = table.len();
    if i == limit || table.try_reserve(1).is_err() {
        return None;
    }
    table.push(key);
    Some(i)
}

impl PlaneTable {
    fn plane(&mut self, points: [Vec3; 4], [cells, tilted]: [bool; 2]) -> Plane {
        let base = Plane::new(points);
        if base.limit.is_finite() {
            if cells && let Some(p) = self.cell(points, base.side) {
                return p;
            }
        } else if tilted && let Some(p) = self.tilted(points) {
            return p;
        }
        base
    }

    fn cell(&mut self, points: [Vec3; 4], side: u8) -> Option<Plane> {
        let a = points[0];
        let center = (a * 0.25).round() * 4.;
        let radius = points
            .iter()
            .fold(0f32, |r, p| r.max((*p - center).abs().max_element()));
        let page = points
            .iter()
            .fold(0f32, |r, p| r.max(p.abs().max_element()));
        if radius >= page || page > 128. {
            return None;
        }
        let i = slot(&mut self.cells, center, 32)?;
        let axis = a[usize::from(side) / 2];
        // For any centre c, |p-eye|∞ <= |p-c|∞ + |eye-c|∞. The margin
        // still covers 1/16 block and 2% of the largest vertex distance.
        // Keep extra padding for subtraction in the original page frame.
        Some(Plane {
            side: (FIRST_CELL + 6 * i) as u8 + side,
            limit: (if side & 1 == 0 { axis } else { -axis }) - radius * 0.02 - page * 0.00025,
        })
    }

    fn tilted(&mut self, points: [Vec3; 4]) -> Option<Plane> {
        let mut radius = 0f32;
        for p in points {
            if !p.is_finite() || p.abs().max_element() > 512. {
                return None;
            }
            radius = radius.max(p.abs().max_element());
        }
        // Test each triangle after clipping. Reject degenerate, twisted or
        // poorly conditioned faces, including the clipper's triangle fans.
        let [a, b, c, d] = points.map(|p| p.as_dvec3());
        let normal = |u: DVec3, v: DVec3| {
            let n = u.cross(v);
            let area = n.length_squared();
            if area < 1e-12 || area < u.length_squared() * v.length_squared() * 1e-6 {
                return None;
            }
            Some(n / area.sqrt())
        };
        let n = normal(b - a, c - a)?;
        let m = normal(c - a, d - a)?;
        if (n - m).abs().max_element() > 0.00001 {
            return None;
        }
        let key = (n * 1024.).round() / 1024.;
        // Bound the projection error against *each* triangle. For either
        // unit normal u, |(u-key)·(a-eye)| <= .0015*(|a|∞ + |eye|∞).
        // Both halves of the threshold use .022 to cover this error and
        // retain the .02 margin, with slack for floating point rounding.
        for error in [n - key, m - key] {
            if error.abs().element_sum() > 0.0015 {
                return None;
            }
        }
        let i = slot(&mut self.directions, key.as_vec3(), DIRECTIONS - FIRST_TILT)?;
        Some(Plane {
            side: (FIRST_TILT + i) as u8,
            limit: key.dot(a) as f32 - radius * 0.022 - 0.0005,
        })
    }

    fn project(&self, eye: Eye, out: &mut [f32; DIRECTIONS]) {
        out[..FIRST_CELL].copy_from_slice(&eye.0);
        let [x, y, z] = eye.1.to_array();
        let radius = eye.1.abs().max_element();
        for (axes, &center) in out[FIRST_CELL..FIRST_TILT]
            .chunks_exact_mut(6)
            .zip(&self.cells)
        {
            let margin = 1. / 16. + (eye.1 - center).abs().max_element() * 0.02 + radius * 0.00025;
            axes.copy_from_slice(&[x, -x, y, -y, z, -z].map(|v| v + margin));
        }
        let margin = 1. / 16. + radius * 0.022;
        for (limit, dir) in out[FIRST_TILT..].iter_mut().zip(&self.directions) {
            *limit = dir.dot(eye.1) + margin;
        }
    }
}

// At most one copy per resident page. A failed allocation leaves the
// original vertex buffer in use. The source page never depends on the eye.
pub(super) struct Shadow {
    vertices: Box<[dx::Vertex]>,
    planes: Vec<Plane>,
    tests: PlaneTable,
    rules: [bool; 2],
    // Optional trial counters for arbitrary contiguous slices. Each page
    // contains at most 4096 quads. No per-face profiling in the hot loop.
    prefix: Vec<[u16; 2]>,
}

impl Shadow {
    pub(super) fn new(source: &[dx::Vertex], rules: [bool; 2]) -> Option<Self> {
        let (quads, tail) = source.as_chunks::<4>();
        if !tail.is_empty() || quads.len() > u16::MAX as usize {
            return None;
        }
        let mut vertices = Vec::new();
        let mut planes = Vec::new();
        vertices.try_reserve_exact(source.len()).ok()?;
        planes.try_reserve_exact(quads.len()).ok()?;
        vertices.extend_from_slice(source);
        let mut result = Self {
            vertices: vertices.into_boxed_slice(),
            planes,
            rules,
            tests: PlaneTable::default(),
            prefix: Vec::new(),
        };
        result.classify(rules);
        Some(result)
    }

    pub(super) fn rules(&self) -> [bool; 2] {
        self.rules
    }
    pub(super) fn quads(&self) -> usize {
        self.planes.len()
    }

    pub(super) fn classify(&mut self, rules: [bool; 2]) {
        self.rules = rules;
        self.tests.cells.clear();
        self.tests.directions.clear();
        self.planes.clear();
        self.prefix.clear();
        let quads = self.vertices.as_chunks::<4>().0;
        let count = self.prefix.try_reserve_exact(quads.len() + 1).is_ok();
        let mut prefix = [0u16; 2];
        if count {
            self.prefix.push(prefix);
        }
        for q in quads {
            let plane = self
                .tests
                .plane(q.each_ref().map(|v| Vec3::from(v.pos)), rules);
            if count {
                if usize::from(plane.side) >= FIRST_TILT {
                    prefix[1] += 1;
                } else if usize::from(plane.side) >= FIRST_CELL {
                    prefix[0] += 1;
                }
                self.prefix.push(prefix);
            }
            self.planes.push(plane);
        }
    }

    pub(super) fn candidates(&self, run: Run) -> Option<[u64; 2]> {
        let start = self.prefix.get(run.first as usize / 4)?;
        let end = self.prefix.get((run.first + run.count) as usize / 4)?;
        Some([u64::from(end[0] - start[0]), u64::from(end[1] - start[1])])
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
        if self.tests.cells.is_empty() && self.tests.directions.is_empty() {
            return Self::pack(source, faces, &eye.0, scratch);
        }
        let mut projection = [0.; DIRECTIONS];
        self.tests.project(eye, &mut projection);
        Self::pack(source, faces, &projection, scratch)
    }

    fn pack<'a, const N: usize>(
        source: &'a [dx::Vertex],
        faces: &[Plane],
        projection: &[f32; N],
        scratch: &mut Vec<dx::Vertex>,
    ) -> Result<Option<&'a [dx::Vertex]>, std::collections::TryReserveError> {
        let hidden = |p: &Plane| projection[usize::from(p.side)] < p.limit;
        let Some(skip) = faces.iter().position(hidden) else {
            return Ok(Some(source));
        };
        let len = source.len();
        scratch.try_reserve_exact(len)?;
        scratch.extend_from_slice(&source[..skip * 4]);
        let next = skip + 1;
        for (plane, quad) in faces[next..]
            .iter()
            .zip(source[next * 4..].as_chunks::<4>().0)
        {
            if !hidden(plane) {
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

    fn decided(table: &PlaneTable, plane: &Plane, position: Vec3) -> bool {
        let mut projection = [0.; DIRECTIONS];
        table.project(Eye::local(position).unwrap(), &mut projection);
        projection[usize::from(plane.side)] < plane.limit
    }

    #[test]
    fn local_bounds_reduce_page_bias_without_losing_the_grazing_margin() {
        let mut table = PlaneTable::default();
        let center = Vec3::new(12., -16., 8.);
        let points = square(center, Vec3::X / 32., Vec3::Y / 64.);
        let old = table.plane(points, [false, false]);
        let local = table.plane(points, [true, false]);
        let back = center - Vec3::Z * 0.2;
        assert!(!decided(&table, &old, back));
        assert!(decided(&table, &local, back));
        for p in [
            center,
            center - Vec3::Z / 16.,
            center + Vec3::Z,
            back + Vec3::X * 10.,
        ] {
            assert!(!decided(&table, &local, p));
        }
    }

    #[test]
    fn both_projected_triangles_are_back_facing_under_motion_and_roll() {
        let mut table = PlaneTable::default();
        let mut counts = [0; 2];
        let projection = Mat4::perspective_rh(70f32.to_radians(), 1.71, 256., 0.05)
            * Mat4::from_translation(Vec3::new(-0.14, 0.09, 0.05))
            * Mat4::from_rotation_z(0.13);
        let center = Vec3::new(-8., 8., 12.);
        for i in 0..32 {
            let rotation = Mat4::from_rotation_y(i as f32 * std::f32::consts::TAU / 32.)
                * Mat4::from_rotation_x(if i % 2 == 0 { 0. } else { 0.39 });
            let u = rotation.transform_vector3(Vec3::X / 16.);
            let v = rotation.transform_vector3(Vec3::Y / 32.);
            for sign in [-1., 1.] {
                let points = square(center, u, v * sign);
                let plane = table.plane(points, [true, true]);
                for j in -16..=16 {
                    let step = j as f32 / 16.;
                    let origin = -center + Vec3::new(1.8 * step, -0.25, -5.);
                    let view = Mat4::from_rotation_y(step * 0.3) * Mat4::from_rotation_x(-0.07);
                    let local = eye(view, projection).unwrap() - origin;
                    if !decided(&table, &plane, local) {
                        continue;
                    }
                    counts[usize::from(usize::from(plane.side) >= FIRST_TILT)] += 1;
                    let matrix = projection * view * Mat4::from_translation(origin);
                    let [a, b, c, d] = points.map(|p| matrix.project_point3(p).truncate());
                    assert!((b - a).perp_dot(c - a) < 0.);
                    assert!((c - a).perp_dot(d - a) < 0.);
                    let [a, b, c, d] = points.map(|p| p.as_dvec3());
                    let distance = points
                        .iter()
                        .fold(0f32, |r, p| r.max((*p - local).abs().max_element()));
                    for n in [(b - a).cross(c - a), (c - a).cross(d - a)] {
                        assert!(
                            n.normalize().dot(a - local.as_dvec3())
                                > 1. / 16. + 0.02 * f64::from(distance)
                        );
                    }
                }
            }
        }
        assert!(counts[0] > 0 && counts[1] > 600, "{counts:?}");
    }

    #[test]
    fn uncertain_triangles_and_full_direction_tables_keep_the_original_path() {
        let mut table = PlaneTable::default();
        let [a, b, c, d] = square(Vec3::ZERO, Vec3::X + Vec3::Z, Vec3::Y);
        for points in [
            [a, b, c, c],
            [a, c, b, d],
            [a, b, c, d + Vec3::Z * 0.1],
            [a, b, c, Vec3::NAN],
            [a, b, c, d].map(|p| p * 0.00001),
            [a, b, c, d].map(|p| p + Vec3::X * 1000.),
        ] {
            let plane = table.plane(points, [true, true]);
            assert_eq!(plane.limit, f32::NEG_INFINITY);
        }
        for i in 1..=100 {
            let q = square(Vec3::ZERO, Vec3::X + Vec3::Z * (i as f32 / 64.), Vec3::Y);
            let plane = table.plane(q, [true, true]);
            if i > DIRECTIONS - FIRST_TILT {
                assert_eq!(plane.limit, f32::NEG_INFINITY);
            }
        }
        assert_eq!(table.directions.len(), DIRECTIONS - FIRST_TILT);
        for i in 0..40 {
            let center = Vec3::new((i % 10) as f32 * 4., 4., (i / 10) as f32 * 4.);
            let q = square(center, Vec3::X / 32., Vec3::Y / 32.);
            let plane = table.plane(q, [true, true]);
            if i >= 32 {
                let base = Plane::new(q);
                assert_eq!((plane.side, plane.limit), (base.side, base.limit));
            }
        }
        assert_eq!(table.cells.len(), 32);
    }

    #[test]
    fn reclassifying_retained_runs_preserves_all_live_attributes() {
        let mut source = Vec::new();
        let center = Vec3::splat(8.);
        for (u, v) in [
            (Vec3::X, Vec3::Y),
            (Vec3::X + Vec3::Z, Vec3::Y),
            (Vec3::X, -Vec3::Y),
            (Vec3::X + Vec3::Z, -Vec3::Y),
        ] {
            for p in square(center, u / 16., v / 32.) {
                source.push(dx::Vertex {
                    pos: p.to_array(),
                    uv: [p.x, p.z],
                    color: source.len() as u32,
                    light: [0.5, 1.],
                });
            }
        }
        let mut shadow = Shadow::new(&source, [false; 2]).unwrap();
        let run = Run {
            first: 4,
            count: 12,
            texture: 0,
        };
        let mut scratch = Vec::new();
        let original = shadow.vertices.as_ptr();
        for rules in [
            [false, false],
            [true, false],
            [false, true],
            [true, true],
            [false, false],
        ] {
            shadow.classify(rules);
            assert_eq!(shadow.vertices.as_ptr(), original);
            assert_eq!(
                shadow.candidates(run),
                Some([u64::from(rules[0]), 2 * u64::from(rules[1])])
            );
            let kept = shadow
                .select(run, Eye::local(center - Vec3::Z * 4.), &mut scratch)
                .unwrap();
            let from = if rules[1] { 8 } else { 4 };
            assert_eq!(kept.len(), 16 - from);
            for (v, w) in kept.iter().zip(&source[from..]) {
                assert_eq!(
                    (v.pos, v.color, v.uv, v.light),
                    (w.pos, w.color, w.uv, w.light)
                );
            }
        }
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
        assert!(Shadow::new(&source[1..], [false; 2]).is_none());
        let shadow = Shadow::new(&source, [false; 2]).unwrap();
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
