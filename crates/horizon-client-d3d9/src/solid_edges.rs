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

// Keep XYZ together through both the reduction and outward rounding.
// Vec3A floor/ceil use packed operations on the Win7 SSE2 baseline.
fn quantize_fast(vertices: &[Vertex]) -> Bounds {
    use glam::{BVec3A, Vec3A};
    let mut lo = Vec3A::INFINITY;
    let mut hi = Vec3A::NEG_INFINITY;
    let mut valid = BVec3A::TRUE;
    for vertex in vertices {
        let p = Vec3A::from_array(vertex.pos);
        // A later min or max can otherwise hide an earlier NaN.
        valid &= p.is_finite_mask();
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let lo = lo * 8.;
    let hi = hi * 8.;
    if !(valid & lo.cmpge(Vec3A::splat(-64.)) & hi.cmple(Vec3A::splat(191.))).all() {
        return UNKNOWN;
    }
    // Round before biasing. At 2^23, f32 has unit spacing, so adding
    // an integer in 0..=255 stores it exactly in the low byte. This
    // avoids six scalar saturating float conversions per child.
    [lo.floor(), hi.ceil()].map(|p| {
        (p + Vec3A::splat(8_388_608. + 64.))
            .to_array()
            .map(|v| v.to_bits() as u8)
    })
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

    fn detail_bytes(&self) -> usize {
        self.children.capacity() * size_of::<[Bounds; 4]>()
    }

    pub fn append(&mut self, vertices: &[Vertex]) -> EdgeGroups {
        self.append_with(vertices, quantize)
    }

    /// Walk 22 SWVP candidate. Keep the exact same partitions and budgets.
    pub fn append_fast(&mut self, vertices: &[Vertex]) -> EdgeGroups {
        self.append_with(vertices, quantize_fast)
    }

    fn append_with(
        &mut self,
        vertices: &[Vertex],
        measure: impl Fn(&[Vertex]) -> Bounds,
    ) -> EdgeGroups {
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
            let mut children = [UNKNOWN; 4];
            // Take the union of the rounded children so conversion reads
            // the source vertices only once. Unknown poisons the parent.
            let mut parent = [[255; 3], [0; 3]];
            let mut valid = true;
            for (child, part) in children.iter_mut().zip(group.chunks(width / 4)) {
                *child = measure(part);
                valid &= *child != UNKNOWN;
                for axis in 0..3 {
                    parent[0][axis] = parent[0][axis].min(child[0][axis]);
                    parent[1][axis] = parent[1][axis].max(child[1][axis]);
                }
            }
            self.children.push(children);
            self.boxes.push(if valid { parent } else { UNKNOWN });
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
    ) -> Range<u32> {
        if range.is_empty() || groups.is_empty() {
            return range;
        }
        let start = usize::from(groups.first);
        let boxes = &self.boxes[start..start + usize::from(groups.count)];
        Self::refine_boxes(boxes, groups.shift, range, outside)
    }

    /// The parent and leaf tables share packet boundaries, including the
    /// short last group. Partial cells retain bounds for every valid vertex.
    pub fn refine_detail(
        &self,
        groups: EdgeGroups,
        range: Range<u32>,
        outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> Range<u32> {
        if range.is_empty() || groups.is_empty() {
            return range;
        }
        let start = usize::from(groups.first);
        let Some(rows) = self.children.get(start..start + usize::from(groups.count)) else {
            return range;
        };
        Self::refine_boxes(rows.as_flattened(), groups.shift - 2, range, outside)
    }

    /// One interior split at most. Use the child bounds and leave the
    /// first and last surviving cells (possibly partial) untouched.
    pub fn screen_gap(
        &self,
        groups: EdgeGroups,
        kept: &Range<u32>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> Range<u32> {
        if kept.len() < TIGHT_GAP as usize + 8 || groups.is_empty() {
            return 0..0;
        }
        let start = usize::from(groups.first);
        let Some(rows) = self.children.get(start..start + usize::from(groups.count)) else {
            return 0..0;
        };
        let boxes = rows.as_flattened();
        let shift = groups.shift - 2;
        let first = (kept.start >> shift) + 1;
        let end = (kept.end - 1) >> shift;
        let gap = longest_run(first, end, TIGHT_GAP.div_ceil(1 << shift), |i| {
            rejected(boxes[i as usize], &mut outside)
        });
        gap.start << shift..gap.end << shift
    }

    fn refine_boxes(
        boxes: &[Bounds],
        shift: u8,
        range: Range<u32>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> Range<u32> {
        let mut left = range.start >> shift;
        let last = (range.end - 1) >> shift;
        let mut right = last;
        debug_assert!((right as usize) < boxes.len());
        let mut rejected = |index: u32| rejected(boxes[index as usize], &mut outside);
        while rejected(left) {
            if left == right {
                return 0..0;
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
        range.start.max(left << shift)..end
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
    fn packed_edges_match_scalar_around_every_grid_plane() {
        let mut vertices = [vertex(0.); 8];
        for grid in -65..=192 {
            let x = grid as f32 / 8.;
            for value in [x.next_down(), x, x.next_up()] {
                for axis in 0..3 {
                    vertices.fill(vertex(0.));
                    vertices[3].pos[axis] = value;
                    assert_eq!(quantize_fast(&vertices), quantize(&vertices));
                    let repeated = vertices[3];
                    vertices.fill(repeated);
                    assert_eq!(quantize_fast(&vertices), quantize(&vertices));
                }
            }
        }
    }

    #[test]
    fn packed_edges_match_scalar_for_partial_invalid_and_full_sections() {
        let mut reference = SolidEdges::default();
        let mut packed = SolidEdges::default();
        let mut seed = 1_u32;
        for size in [60, 64, 68, 127, 196, 4092, 4100]
            .into_iter()
            .chain([8192; 10])
        {
            let mut vertices = vec![vertex(0.); size];
            for v in &mut vertices {
                for p in &mut v.pos {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *p = (seed as f32 / u32::MAX as f32) * 31. - 8.;
                }
            }
            for (i, x) in [
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::MAX,
                -f32::MAX,
            ]
            .into_iter()
            .enumerate()
            {
                vertices[8 * i].pos[i % 3] = x;
            }
            let a = reference.append(&vertices);
            let b = packed.append_fast(&vertices);
            assert_eq!((a.first, a.count, a.shift), (b.first, b.count, b.shift));
            assert_eq!(packed.children, reference.children);
            assert_eq!(packed.boxes, reference.boxes);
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
            let groups = edges.append(&vertices);
            assert_eq!(edges.screen_gap(groups, &(4..196), outside), expected);
            if x == 3. {
                assert_eq!(edges.screen_gap(groups, &(4..140), outside), 8..136);
            }
            assert_eq!(edges.screen_gap(groups, &(4..136), outside), 0..0);
        }
    }

    #[test]
    fn detail_preserves_parent_boxes_and_every_intersecting_quad() {
        let mut detailed = SolidEdges::default();
        for n in [16, 17, 31, 96, 1025, 3011] {
            let mut vertices: Vec<_> = (0..n)
                .flat_map(|i| [vertex(i as f32 * 16. / n as f32); 4])
                .collect();
            vertices[15].pos[1] = f32::NAN;
            let new = detailed.append(&vertices);
            let width = 1 << new.shift;
            let expected: Vec<_> = vertices.chunks(width).map(quantize).collect();
            assert_eq!(&detailed.boxes[usize::from(new.first)..], &expected);
            let end = vertices.len() as u32;
            for plane in 0..=16 {
                let x = plane as f32;
                let outside = |[lo, hi]: [Vec3; 2]| hi.x < x || lo.x > x + 0.5;
                let full = 4..end - 4;
                let kept = detailed.refine(new, full.clone(), outside);
                let fine = detailed.refine_detail(new, kept.clone(), outside);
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
        let groups = edges.append(&vertices);
        let outside = |[lo, hi]: [Vec3; 2]| hi.x < 5. || lo.x > 16.;
        let coarse = edges.refine(groups, 4..76, outside);
        assert_eq!(coarse, 4..76);
        assert_eq!(edges.refine_detail(groups, coarse, outside), 16..72);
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
                let kept = edges.refine(groups, window.clone(), |[a, b]| b.x < lo || a.x > hi);
                for i in window.step_by(4) {
                    if (lo..=hi).contains(&vertices[i as usize].pos[0]) {
                        assert!(kept.contains(&i) && kept.contains(&(i + 3)));
                    }
                }
            }
        }
        assert_eq!(
            edges.refine(groups, 4..204, |[a, b]| b.x < 2. || a.x > 4.),
            64..160
        );
        assert_eq!(edges.refine(groups, 4..20, |_| false), 4..20);
        assert_eq!(edges.refine(groups, 4..20, |_| true), 0..0);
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
        let kept = edges.refine(groups, 0..96, |[lo, hi]| {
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
        assert_eq!(edges.refine(groups, 4..188, |_| true), 32..160);
        let large = vec![vertex(0.); 12288];
        let mut groups = edges.append(&large);
        assert_eq!(edges.refine(groups, 0..12288, |_| true), 0..0);
        while !groups.is_empty() {
            groups = edges.append(&large);
        }
        assert!(edges.bytes() <= SECTION_LIMIT * 30);
        assert_eq!(edges.refine(groups, 4..500, |_| true), 4..500);
    }
}
