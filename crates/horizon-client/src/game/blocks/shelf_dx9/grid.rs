//! A pass-local voxel cache and conservative wall projection for DX9.
//! No visibility decision or block state survives the draw pass.
const EMPTY: u32 = 1 << 24;
const SOLID: u32 = 2 << 24;
const SLOTS: usize = 1024;
const PAD: f64 = 1.0e-5;

pub(super) struct Grid {
    origin: [i32; 3],
    eye: [f64; 3],
    cells: [u32; SLOTS],
    pub(super) left: usize,
    pub(super) lookups: usize,
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    pub(super) near_skips: u64,
}

impl Grid {
    pub(super) fn new(eye: [f64; 3], budget: usize) -> Option<Self> {
        if eye.iter().any(|v| !v.is_finite() || v.abs() > 32_000_000.) {
            return None;
        }
        // Keep coordinates positive in the projection loop. This also
        // makes the exact local cell fit into three bytes, including at
        // negative world coordinates and across chunk boundaries.
        let origin = eye.map(|v| v.floor() as i32 - 128);
        Some(Self {
            origin,
            eye: std::array::from_fn(|i| eye[i] - f64::from(origin[i])),
            cells: [0; SLOTS],
            left: budget,
            lookups: 0,
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            near_skips: 0,
        })
    }

    #[inline]
    fn ready(&mut self, p: [i32; 3], opaque: &mut impl FnMut([i32; 3]) -> bool) -> bool {
        if self.left == 0 || p.iter().any(|&v| !(0..256).contains(&v)) {
            return false;
        }
        self.left -= 1;
        let key = (p[0] | (p[1] << 8) | (p[2] << 16)) as u32;
        let slot = (key.wrapping_mul(0x9e37_79b9) >> (32 - SLOTS.trailing_zeros())) as usize;
        let cached = self.cells[slot];
        if cached == (key | SOLID) {
            return true;
        }
        if cached == (key | EMPTY) {
            return false;
        }
        self.lookups += 1;
        let ready = opaque(std::array::from_fn(|i| p[i] + self.origin[i]));
        self.cells[slot] = key | if ready { SOLID } else { EMPTY };
        ready
    }

    // An empty cell on a ray to the box centre rules out that plane.
    // A positive sample is only a hint. Reproject the full padded box
    // and check *every* touched cell, including both sides of seams.
    pub(super) fn hidden(
        &mut self,
        lo: [f64; 3],
        hi: [f64; 3],
        mut opaque: impl FnMut([i32; 3]) -> bool,
    ) -> bool {
        if self.left == 0 {
            return false;
        }
        let mut lower = [0.; 3];
        let mut upper = [0.; 3];
        let (mut axis, mut gap, mut step) = (0, 1., 1i32);
        for i in 0..3 {
            let a = lo[i] - f64::from(self.origin[i]) - self.eye[i];
            let b = hi[i] - f64::from(self.origin[i]) - self.eye[i];
            if !(a >= -96. && a <= b && b <= 96.) {
                return false;
            }
            lower[i] = a;
            upper[i] = b;
            if a > gap {
                (axis, gap, step) = (i, a, 1);
            }
            if -b > gap {
                (axis, gap, step) = (i, -b, -1);
            }
        }
        if gap <= 1. {
            return false;
        }
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let sign = f64::from(step);
        let inv = sign / (lower[axis] + upper[axis]);
        let du = (lower[u] + upper[u]) * inv;
        let dv = (lower[v] + upper[v]) * inv;
        let mut p = [0; 3];
        p[axis] = 128 + step;
        let mut depth = (f64::from(p[axis]) + 0.5 - self.eye[axis]) * sign;
        // Never use a cell touching the eye or the near clip plane.
        if depth < 1. {
            // A skipped plane may contain air. This is a reason for
            // missing coverage, never evidence that a model was hidden.
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            {
                self.near_skips += 1;
            }
            depth += 1.;
            p[axis] += step;
        }
        let mut x = self.eye[u] + depth * du;
        let mut y = self.eye[v] + depth * dv;
        while depth < gap - PAD && self.left != 0 {
            p[u] = x as i32;
            p[v] = y as i32;
            if self.ready(p, &mut opaque) {
                let a = depth * sign / lower[axis];
                let b = depth * sign / upper[axis];
                let range = |i: usize| {
                    let min = (lower[i] * a).min(lower[i] * b);
                    let max = (upper[i] * a).max(upper[i] * b);
                    ((self.eye[i] + min - PAD) as i32)..=((self.eye[i] + max + PAD) as i32)
                };
                let xs = range(u);
                let ys = range(v);
                let mut q = p;
                if xs.into_iter().all(|i| {
                    q[u] = i;
                    ys.clone().all(|j| {
                        q[v] = j;
                        q == p || self.ready(q, &mut opaque)
                    })
                }) {
                    return true;
                }
            }
            x += du;
            y += dv;
            p[axis] += step;
            depth += 1.;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_center_ray_cannot_justify_a_missing_corner_or_stale_cell() {
        for axis in 0..3 {
            for sign in [-1, 1] {
                let mut target = [0.; 3];
                target[axis] = sign as f64 * 8.;
                let wall = if sign > 0 { 3 } else { -4 };
                let lo = target.map(|v| v - 0.2);
                let hi = target.map(|v| v + 0.2);
                for hole in 0..=4 {
                    let mut grid = Grid::new([0.; 3], 64).unwrap();
                    let mut calls = 0;
                    let mut ready = |p: [i32; 3]| {
                        calls += 1;
                        let x = p[(axis + 1) % 3];
                        let y = p[(axis + 2) % 3];
                        p[axis] == wall && (x + 1) * 2 + y + 1 != hole
                    };
                    for _ in 0..2 {
                        assert_eq!(grid.hidden(lo, hi, &mut ready), hole == 4);
                    }
                    assert_eq!(calls, grid.lookups);
                    assert!(calls < 64 - grid.left);
                }
            }
        }
    }

    #[test]
    fn missing_budget_near_plane_nonfinite_and_out_of_range_keep_geometry() {
        let mut grid = Grid::new([0.5; 3], 128).unwrap();
        for point in [
            [0.5; 3],
            [0.5, 0.5, 1.4],
            [3., 0., f64::NAN],
            [f64::INFINITY; 3],
            [0., 100., 0.],
        ] {
            assert!(!grid.hidden(point, point, |_| true));
        }
        assert!(!grid.hidden([3.; 3], [2.; 3], |_| true));
        assert!(Grid::new([f64::NAN; 3], 128).is_none());
        let mut grid = Grid::new([0.; 3], 1).unwrap();
        assert!(!grid.hidden([-0.25, -0.25, 6.1], [0.25, 0.25, 6.5], |_| true));
        assert_eq!(grid.left, 0);
        assert!(!grid.hidden([6.; 3], [6.; 3], |_| true));
    }

    #[test]
    fn collisions_and_frame_changes_recheck_the_exact_cell() {
        let mut grid = Grid::new([-0.01, -36., 14.5], 8192).unwrap();
        let mut hits = 0;
        for i in 0..4096 {
            let p = [i & 255, i >> 8, 128];
            assert_eq!(
                grid.ready(p, &mut |world| {
                    hits += 1;
                    assert_eq!(world, [p[0] - 129, p[1] - 164, 14]);
                    i % 2 == 0
                }),
                i % 2 == 0
            );
        }
        assert_eq!(hits, 4096);
        let mut fresh = Grid::new([-0.01, -36., 14.5], 64).unwrap();
        assert!(!fresh.ready([254, 15, 128], &mut |_| false));
    }
}
