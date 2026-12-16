//! Outward-rounded section-local bounds for trimming solid packets.
use crate::{Vertex, solid_faces::TIGHT_GAP};
use glam::Vec3;
use std::ops::Range;

const SECTION_LIMIT: usize = 1024;
const PACKET_LIMIT: usize = 128;
const MIN_WIDTH: usize = 32;
type Bounds = [[u8; 3]; 2];
const UNKNOWN: Bounds = [[255; 3], [0; 3]];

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
    boxes: Vec<Bounds>,
    children: Vec<[Bounds; 4]>,
}

fn quantize(vertices: &[Vertex]) -> Bounds {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for vertex in vertices {
        let p = Vec3::from_array(vertex.pos);
        if !p.is_finite() {
            return UNKNOWN;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    // Scale before rounding; adding the bias to a float could round a tiny
    // negative coordinate up to zero and move a lower bound inward.
    let lo = (lo * 8.).floor();
    let hi = (hi * 8.).ceil();
    if lo.min_element() < -64. || hi.max_element() > 191. {
        return UNKNOWN;
    }
    [lo, hi].map(|p| p.to_array().map(|v| (v as i16 + 64) as u8))
}

#[inline]
fn rejected(bounds: Bounds, outside: &mut impl FnMut([Vec3; 2]) -> bool) -> bool {
    bounds[0][0] <= bounds[1][0]
        && outside(bounds.map(|p| Vec3::from_array(p.map(|v| f32::from(v) * 0.125 - 8.))))
}

// Probe the last possible cell of a minimum-length run. If it is visible,
// no earlier start in this interval can work. Otherwise expand in both
// directions, then skip the first visible cell. No cell is visited twice.
fn longest_run(
    mut start: u32,
    end: u32,
    mut need: u32,
    mut hidden: impl FnMut(u32) -> bool,
) -> Range<u32> {
    let mut best = 0..0;
    while start + need <= end {
        let probe = start + need - 1;
        if !hidden(probe) {
            start = probe + 1;
            continue;
        }
        let mut lo = probe;
        let mut hi = probe + 1;
        while lo > start && hidden(lo - 1) {
            lo -= 1;
        }
        while hi < end && hidden(hi) {
            hi += 1;
        }
        if hi - lo >= need {
            best = lo..hi;
            need = hi - lo + 1;
        }
        start = hi + 1;
    }
    best
}

impl SolidEdges {
    pub fn bytes(&self) -> usize {
        self.boxes.capacity() * size_of::<Bounds>() + self.detail_bytes()
    }

    pub fn detail_bytes(&self) -> usize {
        self.children.capacity() * size_of::<[Bounds; 4]>()
    }

    pub fn append(&mut self, vertices: &[Vertex]) -> EdgeGroups {
        self.append_groups(vertices, false)
    }

    pub fn append_groups(&mut self, vertices: &[Vertex], detail: bool) -> EdgeGroups {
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
            if detail {
                self.children.resize(self.boxes.len(), [UNKNOWN; 4]);
                let mut children = [UNKNOWN; 4];
                // Take the union of the rounded children so conversion reads
                // the source vertices only once. Unknown poisons the parent.
                let mut parent = [[255; 3], [0; 3]];
                let mut valid = true;
                for (child, part) in children.iter_mut().zip(group.chunks(width / 4)) {
                    *child = quantize(part);
                    valid &= *child != UNKNOWN;
                    for axis in 0..3 {
                        parent[0][axis] = parent[0][axis].min(child[0][axis]);
                        parent[1][axis] = parent[1][axis].max(child[1][axis]);
                    }
                }
                self.children.push(children);
                self.boxes.push(if valid { parent } else { UNKNOWN });
            } else {
                self.boxes.push(quantize(group));
            }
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
        outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> (Range<u32>, u32) {
        if range.is_empty() || groups.is_empty() {
            return (range, 0);
        }
        let start = usize::from(groups.first);
        let boxes = &self.boxes[start..start + usize::from(groups.count)];
        Self::refine_boxes(boxes, groups.shift, range, outside)
    }

    /// The parent and leaf tables share packet boundaries, including the
    /// short last group. Older resident meshes can lack this optional level.
    pub fn refine_detail(
        &self,
        groups: EdgeGroups,
        range: Range<u32>,
        outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> (Range<u32>, u32) {
        if range.is_empty() || groups.is_empty() {
            return (range, 0);
        }
        let start = usize::from(groups.first);
        let Some(rows) = self.children.get(start..start + usize::from(groups.count)) else {
            return (range, 0);
        };
        Self::refine_boxes(rows.as_flattened(), groups.shift - 2, range, outside)
    }

    /// One interior split at most. Reuse the Solid6 leaves and leave the
    /// first and last surviving cells (possibly partial) untouched.
    pub fn screen_gap(
        &self,
        groups: EdgeGroups,
        kept: &Range<u32>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> (Range<u32>, u32) {
        if kept.len() < TIGHT_GAP as usize + 8 || groups.is_empty() {
            return (0..0, 0);
        }
        let start = usize::from(groups.first);
        let Some(rows) = self.children.get(start..start + usize::from(groups.count)) else {
            return (0..0, 0);
        };
        let boxes = rows.as_flattened();
        let shift = groups.shift - 2;
        let first = (kept.start >> shift) + 1;
        let end = (kept.end - 1) >> shift;
        let mut tests = 0;
        let gap = longest_run(first, end, TIGHT_GAP.div_ceil(1 << shift), |i| {
            tests += 1;
            rejected(boxes[i as usize], &mut outside)
        });
        (gap.start << shift..gap.end << shift, tests)
    }

    fn refine_boxes(
        boxes: &[Bounds],
        shift: u8,
        range: Range<u32>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> (Range<u32>, u32) {
        let mut left = range.start >> shift;
        let last = (range.end - 1) >> shift;
        let mut right = last;
        debug_assert!((right as usize) < boxes.len());
        let mut tests = 0;
        let mut rejected = |index: u32| {
            tests += 1;
            rejected(boxes[index as usize], &mut outside)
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
    fn sparse_probes_find_the_longest_complete_run_once() {
        for mask in 0..4096u32 {
            for need in 1..=13 {
                let mut seen = 0;
                let gap = longest_run(2, 14, need, |i| {
                    let bit = 1 << (i - 2);
                    assert_eq!(seen & bit, 0);
                    seen |= bit;
                    mask & bit != 0
                });
                let mut best = 0..0;
                let mut lo = 2;
                for i in 2..14 {
                    if mask & (1 << (i - 2)) == 0 {
                        lo = i + 1;
                    } else if i + 1 - lo >= need && i + 1 - lo > best.end - best.start {
                        best = lo..i + 1;
                    }
                }
                assert_eq!(gap, best);
            }
        }
    }

    #[test]
    fn screen_gap_keeps_partial_edges_unknown_bounds_and_grazing_groups() {
        let mut vertices = vec![vertex(3.); 196];
        let outside = |[lo, _]: [Vec3; 2]| lo.x > 2.;
        for (x, expected) in [(3., 8..192), (2., 0..0), (f32::NAN, 0..0), (40., 0..0)] {
            vertices[90] = vertex(x);
            let mut edges = SolidEdges::default();
            let base = edges.append(&vertices);
            let groups = edges.append_groups(&vertices, true);
            assert_eq!(edges.screen_gap(groups, &(4..196), outside).0, expected);
            if x == 3. {
                assert_eq!(edges.screen_gap(groups, &(4..140), outside).0, 8..136);
            }
            assert_eq!(edges.screen_gap(groups, &(4..136), outside), (0..0, 0));
            assert_eq!(edges.screen_gap(base, &(4..196), outside).0, 0..0);
        }
    }

    #[test]
    fn detail_preserves_parent_boxes_and_every_intersecting_quad() {
        let mut baseline = SolidEdges::default();
        let mut detailed = SolidEdges::default();
        for n in [16, 17, 31, 96, 1025, 3011] {
            let mut vertices: Vec<_> = (0..n)
                .flat_map(|i| [vertex(i as f32 * 16. / n as f32); 4])
                .collect();
            vertices[15].pos[1] = f32::NAN;
            let old = baseline.append(&vertices);
            let new = detailed.append_groups(&vertices, true);
            assert_eq!(baseline.boxes, detailed.boxes);
            let end = vertices.len() as u32;
            for plane in 0..=16 {
                let x = plane as f32;
                let outside = |[lo, hi]: [Vec3; 2]| hi.x < x || lo.x > x + 0.5;
                let full = 4..end - 4;
                let (kept, _) = detailed.refine(new, full.clone(), outside);
                assert_eq!(baseline.refine(old, full.clone(), outside).0, kept);
                assert_eq!(
                    baseline.refine_detail(old, kept.clone(), outside),
                    (kept.clone(), 0)
                );
                let (fine, _) = detailed.refine_detail(new, kept.clone(), outside);
                assert!(fine.is_empty() || (kept.start <= fine.start && fine.end <= kept.end));
                for i in full.step_by(4) {
                    if i == 12 || (x..=x + 0.5).contains(&vertices[i as usize].pos[0]) {
                        assert!(fine.contains(&i) && fine.contains(&(i + 3)));
                    }
                }
            }
        }
        assert!(detailed.detail_bytes() <= SECTION_LIMIT * 24);
    }

    #[test]
    fn detail_refines_both_ends_in_a_partial_last_row() {
        let mut edges = SolidEdges::default();
        let vertices: Vec<_> = (0..19).flat_map(|i| [vertex(i as f32); 4]).collect();
        let groups = edges.append_groups(&vertices, true);
        let outside = |[lo, hi]: [Vec3; 2]| hi.x < 5. || lo.x > 16.;
        let (coarse, _) = edges.refine(groups, 4..76, outside);
        assert_eq!(coarse, 4..76);
        assert_eq!(edges.refine_detail(groups, coarse, outside).0, 16..72);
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
