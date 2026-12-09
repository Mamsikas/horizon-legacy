//! Outward-rounded section-local bounds for trimming the ends of solid packets.
use crate::Vertex;
use glam::Vec3;
use std::ops::Range;

const SECTION_LIMIT: usize = 1024;
const PACKET_LIMIT: usize = 128;
const MIN_WIDTH: usize = 32;

#[derive(Clone, Copy, Default)]
pub struct EdgeGroups {
    first: u16,
    count: u8,
    shift: u8,
}

impl EdgeGroups {
    pub fn is_empty(self) -> bool {
        self.count == 0
    }
}

#[derive(Default)]
pub struct SolidEdges {
    boxes: Vec<[[u8; 3]; 2]>,
}

fn quantize(vertices: &[Vertex]) -> [[u8; 3]; 2] {
    let unknown = [[255; 3], [0; 3]];
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for vertex in vertices {
        let p = Vec3::from_array(vertex.pos);
        if !p.is_finite() {
            return unknown;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    // Scale before rounding; adding the bias to a float could round a tiny
    // negative coordinate up to zero and move a lower bound inward.
    let lo = (lo * 8.).floor();
    let hi = (hi * 8.).ceil();
    if lo.min_element() < -64. || hi.max_element() > 191. {
        return unknown;
    }
    [lo, hi].map(|p| p.to_array().map(|v| (v as i16 + 64) as u8))
}

impl SolidEdges {
    pub fn bytes(&self) -> usize {
        self.boxes.capacity() * size_of::<[[u8; 3]; 2]>()
    }

    pub fn append(&mut self, vertices: &[Vertex]) -> EdgeGroups {
        if vertices.len() < 2 * MIN_WIDTH || !vertices.len().is_multiple_of(4) {
            return EdgeGroups::default();
        }
        let width = vertices
            .len()
            .div_ceil(PACKET_LIMIT)
            .next_power_of_two()
            .max(MIN_WIDTH);
        let count = vertices.len().div_ceil(width);
        let first = self.boxes.len();
        if first + count > SECTION_LIMIT {
            return EdgeGroups::default();
        }
        for group in vertices.chunks(width) {
            self.boxes.push(quantize(group));
        }
        EdgeGroups {
            first: first as u16,
            count: count as u8,
            shift: width.trailing_zeros() as u8,
        }
    }

    /// Only remove contiguous rejected ends. A partial end group may be
    /// discarded only if its full box, including the other quads, is outside.
    pub fn refine(
        &self,
        groups: EdgeGroups,
        range: Range<u32>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> (Range<u32>, u32) {
        if range.is_empty() || groups.is_empty() {
            return (range, 0);
        }
        let shift = groups.shift;
        let mut left = range.start >> shift;
        let last = (range.end - 1) >> shift;
        let mut right = last;
        debug_assert!(right < u32::from(groups.count));
        let mut tests = 0;
        let mut rejected = |index: u32| {
            tests += 1;
            let bounds = self.boxes[usize::from(groups.first) + index as usize];
            bounds[0][0] <= bounds[1][0]
                && outside(bounds.map(|p| Vec3::from_array(p.map(|v| f32::from(v) * 0.125 - 8.))))
        };
        while rejected(left) {
            if left == right {
                return (0..0, tests);
            }
            left += 1;
        }
        while right > left && rejected(right) {
            right -= 1;
        }
        let end = if right == last {
            range.end
        } else {
            (right + 1) << shift
        };
        (range.start.max(left << shift)..end, tests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vertex(x: f32) -> Vertex {
        Vertex {
            pos: [x, 0., 0.],
            color: 0,
            light: [0.; 2],
            uv: [0.; 2],
        }
    }

    #[test]
    fn both_ends_follow_camera_and_preserve_grazing_and_partial_quads() {
        let vertices: Vec<_> = (0..18)
            .flat_map(|i| [vertex(i as f32 - 0.01); 32])
            .collect();
        let mut edges = SolidEdges::default();
        let groups = edges.append(&vertices);
        for left in -2..20 {
            for start in [0, 4, 36, 80] {
                let window = start..(vertices.len() as u32 - 12);
                let lo = left as f32 - 0.01;
                let hi = left as f32 + 1.99;
                let (kept, _) = edges.refine(groups, window.clone(), |[a, b]| b.x < lo || a.x > hi);
                for i in window.step_by(4) {
                    if (lo..=hi).contains(&vertices[i as usize].pos[0]) {
                        assert!(kept.contains(&i) && kept.contains(&(i + 3)));
                    }
                }
            }
        }
        assert_eq!(
            edges
                .refine(groups, 4..204, |[a, b]| b.x < 2. || a.x > 4.)
                .0,
            64..160
        );
        assert_eq!(edges.refine(groups, 4..20, |_| false), (4..20, 1));
        assert_eq!(edges.refine(groups, 4..20, |_| true), (0..0, 1));
    }

    #[test]
    fn fractional_extents_include_every_vertex_of_a_crossing_quad() {
        let mut vertices = [vertex(3.); 96];
        for (v, pos) in vertices[32..36].iter_mut().zip([
            [-0.000001, -7.001, 2.90001],
            [1.00001, -0.2, 5.01],
            [1.125, 2.001, 15.99],
            [-1.99, 1.75, 23.8749],
        ]) {
            v.pos = pos;
        }
        let mut edges = SolidEdges::default();
        let groups = edges.append(&vertices);
        let mut boxes = Vec::new();
        let (kept, _) = edges.refine(groups, 0..96, |[lo, hi]| {
            boxes.push([lo, hi]);
            // A narrow slab intersects the quad, even though none of its vertices is inside.
            lo.x > 0.1 || hi.x < 0.05
        });
        assert_eq!(kept, 32..64);
        for v in &vertices[32..64] {
            let p = Vec3::from_array(v.pos);
            assert!(boxes[1][0].cmple(p).all() && boxes[1][1].cmpge(p).all());
        }
    }

    #[test]
    fn unknown_positions_and_exhausted_budgets_keep_geometry() {
        let mut edges = SolidEdges::default();
        let mut v = vec![vertex(3.); 192];
        v[35] = vertex(f32::NAN);
        v[135] = vertex(25.);
        let groups = edges.append(&v);
        assert_eq!(edges.refine(groups, 4..188, |_| true).0, 32..160);
        let large = vec![vertex(0.); 12288];
        let mut groups = edges.append(&large);
        assert_eq!(edges.refine(groups, 0..12288, |_| true), (0..0, 96));
        while !groups.is_empty() {
            groups = edges.append(&large);
        }
        assert!(edges.bytes() <= SECTION_LIMIT * 6);
        assert_eq!(edges.refine(groups, 4..500, |_| true), (4..500, 0));
    }
}
