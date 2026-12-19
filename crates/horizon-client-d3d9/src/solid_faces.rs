//! Conservative eye-dependent windows into an existing solid packet.
//! Vertex order, quad indices and material boundaries never change.
use crate::Vertex;
use std::{
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
};

pub(super) const TIGHT_GAP: u32 = 128;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum SolidMode {
    Faces,
    Fine,
    Tight,
    Interior,
    Edges,
    Contained,
    DrawFog,
    EdgeControl,
    DetailEdges,
    ScreenGap,
    DirectPlan,
    // Compare the existing SWVP cluster clipper on HWVP, before face bands.
    Clusters,
    #[default]
    DirectScreenGap,
    // HWVP controls. No frustum-dependent splitting inside resident sections.
    HwFaces,
    HwCells,
    HwDirect,
    // Use the HwFaces layout without applying its plane limits.
    HwBaseline,
}

impl SolidMode {
    pub fn load(cell: &AtomicU8) -> Self {
        match cell.load(Ordering::Relaxed) {
            x if x == Self::Fine as u8 => Self::Fine,
            x if x == Self::Clusters as u8 => Self::Clusters,
            x if x == Self::Tight as u8 => Self::Tight,
            x if x == Self::Interior as u8 => Self::Interior,
            x if x == Self::Faces as u8 => Self::Faces,
            x if x == Self::Edges as u8 => Self::Edges,
            x if x == Self::Contained as u8 => Self::Contained,
            x if x == Self::DrawFog as u8 => Self::DrawFog,
            x if x == Self::EdgeControl as u8 => Self::EdgeControl,
            x if x == Self::DetailEdges as u8 => Self::DetailEdges,
            x if x == Self::ScreenGap as u8 => Self::ScreenGap,
            x if x == Self::DirectPlan as u8 => Self::DirectPlan,
            x if x == Self::DirectScreenGap as u8 => Self::DirectScreenGap,
            x if x == Self::HwFaces as u8 => Self::HwFaces,
            x if x == Self::HwCells as u8 => Self::HwCells,
            x if x == Self::HwDirect as u8 => Self::HwDirect,
            x if x == Self::HwBaseline as u8 => Self::HwBaseline,
            _ => Self::default(),
        }
    }

    /// Fine is the pre-branch reference. Main clipped clusters only on SWVP.
    /// Mesh construction and frame planning must agree on this decision.
    pub fn clips_clusters(self, software: bool) -> bool {
        software
            || !matches!(
                self,
                Self::Fine | Self::HwDirect | Self::HwCells | Self::HwFaces | Self::HwBaseline
            )
    }

    pub fn hw_planes(self) -> bool {
        matches!(self, Self::HwCells | Self::HwFaces)
    }

    pub fn uses_face_bands(self) -> bool {
        !matches!(
            self,
            Self::Fine | Self::Clusters | Self::HwDirect | Self::HwBaseline
        )
    }

    pub fn uses_edge_index(self) -> bool {
        matches!(self, Self::Edges | Self::Contained | Self::DrawFog) || self.builds_detail()
    }

    /// All Solid6 and Solid7 arms share the same resident layout.
    pub fn builds_detail(self) -> bool {
        self == Self::EdgeControl || self.clips_detail()
    }

    pub fn clips_detail(self) -> bool {
        matches!(self, Self::DetailEdges | Self::DirectPlan) || self.screen_gaps()
    }

    pub fn direct_plan(self) -> bool {
        matches!(
            self,
            Self::DirectPlan | Self::DirectScreenGap | Self::HwDirect
        )
    }

    pub fn screen_gaps(self) -> bool {
        matches!(self, Self::ScreenGap | Self::DirectScreenGap)
    }

    /// The four planning policies use exactly the same resident geometry.
    /// A trial can change those two decisions without rebuilding the world.
    pub fn mesh_layout(self) -> Self {
        match self {
            Self::HwCells | Self::HwBaseline => Self::HwFaces,
            Self::HwDirect => Self::Fine,
            m if m.clips_detail() => Self::DetailEdges,
            _ => self,
        }
    }

    #[cfg(any(windows, test))]
    pub fn terrain_gap(self, software: bool, original: Option<u32>) -> Option<u32> {
        if !software && self.clips_clusters(false) {
            self.split_threshold(Some(crate::SOLID_GAP_VERTICES))
        } else {
            self.split_threshold(original)
        }
    }

    pub fn split_threshold(self, original: Option<u32>) -> Option<u32> {
        if self.uses_edge_index() || matches!(self, Self::Tight | Self::Interior) {
            original.map(|_| TIGHT_GAP)
        } else {
            original
        }
    }
}

#[derive(Default)]
pub struct SolidFaceBands {
    entries: Box<[Band]>,
    // Start of the optional gap change points in the same allocation.
    end_count: u8,
}

struct Band {
    plane: u8,
    first: u32,
    end: u32,
}

// Same directions as the section mesher's one-pass side buckets. Verify both
// triangles against this direction before trusting it for any rejection.
fn direction(bucket: u8) -> Option<(usize, bool)> {
    match bucket {
        0 => Some((0, true)),
        1 => Some((2, true)),
        3 => Some((1, true)),
        4 => Some((2, false)),
        5 => Some((0, false)),
        6 => Some((1, false)),
        _ => None,
    }
}

impl SolidFaceBands {
    /// No lookup for a direction that lies outside the camera slab.
    pub const UNRESTRICTED: u8 = u8::MAX;

    /// The exact thresholds tested by trim/trim_cell, once per section.
    /// Each band has an integer plane in 0..=16. Both signed thresholds
    /// below are nonnegative inside the padded slab, so truncation preserves
    /// every comparison, including those just either side of an integer.
    pub fn plane_limits(eye: [f32; 3], cells: bool) -> [u8; 7] {
        let mut limits = [Self::UNRESTRICTED; 7];
        for (p, (positive, negative)) in eye.into_iter().zip([(0, 5), (3, 6), (1, 4)]) {
            if !(-0.0625..=16.0625).contains(&p) {
                continue;
            }
            let (lo, hi) = if cells {
                let lo = (p * 0.25).floor() * 4.0;
                (lo, lo + 4.0)
            } else {
                (p, p)
            };
            limits[positive] = (hi + 1.0 / 16.0) as u8;
            limits[negative] = (16.0 - lo + 1.0 / 16.0) as u8;
        }
        limits
    }

    /// Resolve a packet only while emitting an uncached hardware batch.
    pub fn trim_limit(&self, limit: u8, count: u32) -> Range<u32> {
        if limit >= 16 || self.entries.is_empty() {
            return 0..count;
        }
        let ends = &self.entries[..usize::from(self.end_count)];
        let n = ends.partition_point(|b| b.plane <= limit);
        ends[..n].last().map_or(0..0, |b| b.first..b.end)
    }

    // Outside the section slab the ordinary side mask already handles that
    // axis. Leave overhanging model packets on their existing path there.
    pub fn partial_buckets(eye: [f32; 3]) -> u8 {
        let inside = |p: f32| (-0.0625..=16.0625).contains(&p);
        let mut mask = 0;
        if inside(eye[0]) {
            mask |= (1 << 0) | (1 << 5);
        }
        if inside(eye[1]) {
            mask |= (1 << 3) | (1 << 6);
        }
        if inside(eye[2]) {
            mask |= (1 << 1) | (1 << 4);
        }
        mask
    }

    pub fn build(bucket: u8, vertices: &[Vertex]) -> Self {
        Self::build_with_gaps(bucket, vertices, false)
    }

    pub fn build_with_gaps(bucket: u8, vertices: &[Vertex], interior: bool) -> Self {
        let Some((axis, positive)) = direction(bucket) else {
            return Self::default();
        };
        let (quads, rest) = vertices.as_chunks::<4>();
        if quads.len() < 8 || !rest.is_empty() {
            return Self::default();
        }
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let mut bins = [(u32::MAX, 0, 0u32); 17];
        for (i, quad) in quads.iter().enumerate() {
            let p = quad[0].pos[axis];
            if !(0.0..=16.0).contains(&p) || quad.iter().any(|q| q.pos[axis] != p) {
                return Self::default();
            }
            let cross = |i: usize, j: usize| {
                let a = quad[i].pos;
                let b = quad[j].pos;
                let o = quad[0].pos;
                (a[u] - o[u]) * (b[v] - o[v]) - (a[v] - o[v]) * (b[u] - o[u])
            };
            if ![cross(1, 2), cross(2, 3)]
                .into_iter()
                .all(|area| area.is_finite() && if positive { area >= 0.0 } else { area <= 0.0 })
            {
                return Self::default();
            }
            // Rounding down can only keep extra faces. Bin in either direction
            // from 0 to 16 so the same lookup works for all six windings.
            let plane = if positive { p } else { 16.0 - p };
            let (first, end, count) = &mut bins[plane as usize];
            *count += 4;
            *first = (*first).min(i as u32 * 4);
            *end = (i as u32 + 1) * 4;
        }
        let mut extent = (u32::MAX, 0);
        let mut bands = Vec::new();
        for (plane, (first, end, _)) in bins.into_iter().enumerate() {
            let next = (extent.0.min(first), extent.1.max(end));
            if next != extent {
                bands.push(Band {
                    plane: plane as u8,
                    first: next.0,
                    end: next.1,
                });
                extent = next;
            }
        }
        let end_count = bands.len() as u8;
        if interior && vertices.len() >= TIGHT_GAP as usize + 8 {
            // A hole is bounded by kept faces at both ends. First check the
            // number of hidden vertices in that span; sorted packets need no scan.
            let (mut first, mut end, mut visible) = (u32::MAX, 0, 0);
            let mut previous = 0..0;
            for (plane, (lo, hi, count)) in bins.into_iter().enumerate() {
                if count == 0 {
                    continue;
                }
                first = first.min(lo);
                end = end.max(hi);
                visible += count;
                let mut best = 0..0;
                if end - first - visible >= TIGHT_GAP {
                    let mut run = first;
                    for pos in (first..end).step_by(4) {
                        let p = vertices[pos as usize].pos[axis];
                        let bin = (if positive { p } else { 16.0 - p }) as usize;
                        if bin <= plane {
                            if pos - run >= TIGHT_GAP && pos - run > best.end - best.start {
                                best = run..pos;
                            }
                            run = pos + 4;
                        }
                    }
                }
                // Include an empty change point when a previously hidden run
                // becomes visible, even if the outer window did not change.
                if best != previous {
                    bands.push(Band {
                        plane: plane as u8,
                        first: best.start,
                        end: best.end,
                    });
                    previous = best;
                }
            }
        }
        Self {
            entries: bands.into_boxed_slice(),
            end_count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        size_of_val(self.entries.as_ref())
    }

    pub fn trim(&self, bucket: u8, eye: [f32; 3], range: Range<u32>) -> Range<u32> {
        if self.entries.is_empty() || range.is_empty() {
            return range;
        }
        let ends = &self.entries[..usize::from(self.end_count)];
        match at_eye(ends, bucket, eye) {
            // A non-finite eye keeps the caller's full window.
            None => range,
            Some(extent) => intersection(range, extent),
        }
    }

    /// Use the most permissive eye in a four-block cell. A positive normal
    /// can see the most planes at the upper edge, a negative one at the lower
    /// edge. Thus every actual eye in the cell is covered, even on a boundary.
    /// Cells align across sections (16 is a multiple of 4).
    pub fn trim_cell(&self, bucket: u8, mut eye: [f32; 3], range: Range<u32>) -> Range<u32> {
        if let Some((axis, positive)) = direction(bucket) {
            let lo = (eye[axis] * 0.25).floor() * 4.0;
            eye[axis] = if positive { lo + 4.0 } else { lo };
        }
        self.trim(bucket, eye, range)
    }

    pub fn interior_gap(&self, bucket: u8, eye: [f32; 3], kept: Range<u32>) -> Range<u32> {
        let gaps = &self.entries[usize::from(self.end_count)..];
        if gaps.is_empty() || kept.is_empty() {
            return 0..0;
        }
        at_eye(gaps, bucket, eye).map_or(0..0, |gap| intersection(kept, gap))
    }
}

fn at_eye(entries: &[Band], bucket: u8, eye: [f32; 3]) -> Option<Range<u32>> {
    let (axis, positive) = direction(bucket)?;
    let p = eye[axis];
    if !p.is_finite() {
        return None;
    }
    let limit = (if positive { p } else { 16.0 - p }) + 1.0 / 16.0;
    let n = entries.partition_point(|b| f32::from(b.plane) <= limit);
    Some(entries[..n].last().map_or(0..0, |b| b.first..b.end))
}

fn intersection(a: Range<u32>, b: Range<u32>) -> Range<u32> {
    let first = a.start.max(b.start);
    let end = a.end.min(b.end);
    if first < end { first..end } else { 0..0 }
}

/// All ranges are in section vertex coordinates. Preserve even fully hidden
/// spans in the original draw's footprint for the existing gap coalescer.
#[derive(PartialEq, Eq)]
pub struct SolidWindow {
    pub kept: Range<u32>,
    pub gap: Range<u32>,
}

impl SolidWindow {
    pub fn emit_slice(
        &self,
        source: Range<u32>,
        gpu_first: u32,
        mut emit: impl FnMut(Range<u32>, Range<u32>),
    ) {
        let start = source.start;
        let gpu = |v| gpu_first + (v - start);
        let mut part = |full: Range<u32>, keep: Range<u32>| {
            let keep = intersection(full.clone(), keep);
            let keep = if keep.is_empty() {
                0..0
            } else {
                gpu(keep.start)..gpu(keep.end)
            };
            emit(gpu(full.start)..gpu(full.end), keep);
        };
        if self.gap.is_empty() || self.gap.end <= source.start || self.gap.start >= source.end {
            part(source, self.kept.clone());
            return;
        }
        let split = self.gap.end.min(source.end);
        part(source.start..split, self.kept.start..self.gap.start);
        if split < source.end {
            part(split..source.end, self.gap.end..self.kept.end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_controls_keep_cluster_visibility_on_both_vp_paths() {
        use SolidMode::*;
        assert!(!Fine.clips_clusters(false));
        assert!(Fine.clips_clusters(true));
        assert_eq!(Fine.terrain_gap(false, None), None);
        assert_eq!(Fine.terrain_gap(true, Some(512)), Some(512));
        assert!(!Clusters.uses_face_bands());
        for mode in [
            Clusters,
            Faces,
            Tight,
            Edges,
            DetailEdges,
            ScreenGap,
            DirectPlan,
            DirectScreenGap,
        ] {
            assert!(mode.clips_clusters(false) && mode.clips_clusters(true));
            assert_eq!(
                mode.terrain_gap(false, None),
                mode.terrain_gap(true, Some(512))
            );
            assert_eq!(mode.uses_face_bands(), mode != Clusters);
            assert_eq!(mode.terrain_gap(true, None), None);
        }
        assert_eq!(DetailEdges.terrain_gap(false, None), Some(128));
    }

    #[test]
    fn planning_and_gap_detection_vary_independently_on_one_layout() {
        use SolidMode::*;
        assert_eq!(SolidMode::default(), DirectScreenGap);
        for (mode, direct, gaps) in [
            (DetailEdges, false, false),
            (DirectPlan, true, false),
            (ScreenGap, false, true),
            (DirectScreenGap, true, true),
        ] {
            assert_eq!(SolidMode::load(&AtomicU8::new(mode as u8)), mode);
            assert_eq!(mode.direct_plan(), direct);
            assert_eq!(mode.screen_gaps(), gaps);
            assert!(mode.clips_detail() && mode.builds_detail() && mode.uses_edge_index());
            assert_eq!(mode.mesh_layout(), DetailEdges);
        }
        assert_ne!(Edges.mesh_layout(), DetailEdges);
        assert_ne!(Fine.mesh_layout(), DetailEdges);
    }

    fn face(axis: usize, positive: bool, p: f32) -> [Vertex; 4] {
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[a, b]| {
            let mut pos = [p; 3];
            pos[(axis + 1) % 3] = if positive { a } else { b };
            pos[(axis + 2) % 3] = if positive { b } else { a };
            Vertex {
                pos,
                color: 0,
                uv: [0.; 2],
                light: [0.; 2],
            }
        })
    }
    #[test]
    fn hardware_arms_share_only_the_layout_they_need() {
        use SolidMode::*;
        for m in [HwFaces, HwCells, HwDirect] {
            assert_eq!(SolidMode::load(&AtomicU8::new(m as u8)), m);
            let layout = m.mesh_layout();
            assert!(!layout.clips_clusters(false) && !m.clips_clusters(false));
            assert!(!layout.uses_edge_index() && !m.uses_edge_index());
            assert_eq!(layout.uses_face_bands(), m.hw_planes());
            assert_eq!(m.terrain_gap(false, None), None);
        }
        assert_eq!(HwCells.mesh_layout(), HwFaces);
        assert_eq!(
            SolidMode::load(&AtomicU8::new(HwBaseline as u8)),
            HwBaseline
        );
        assert_eq!(HwBaseline.mesh_layout(), HwFaces);
        assert!(!HwBaseline.clips_clusters(false));
        assert!(!HwBaseline.hw_planes() && !HwBaseline.uses_face_bands());
        assert!(!HwBaseline.direct_plan() && !HwBaseline.uses_edge_index());
        assert_eq!(HwBaseline.terrain_gap(false, None), None);
        assert_eq!(HwDirect.mesh_layout(), Fine);
        assert!(HwDirect.direct_plan());
    }

    #[test]
    fn plane_limits_match_both_signed_lookups_at_slab_and_rounding_boundaries() {
        for bucket in [0, 1, 3, 4, 5, 6] {
            let (axis, positive) = direction(bucket).unwrap();
            let vertices: Vec<_> = (0..=16)
                .flat_map(|i| face(axis, positive, i as f32))
                .collect();
            let bands = SolidFaceBands::build(bucket, &vertices);
            let count = vertices.len() as u32;
            let boundaries = (-1..=257).flat_map(|i| {
                let p = i as f32 / 16.0;
                [p.next_down(), p, p.next_up()]
            });
            for p in boundaries.chain([f32::NAN, f32::INFINITY, f32::NEG_INFINITY]) {
                let mut eye = [17.; 3];
                eye[axis] = p;
                for cells in [false, true] {
                    let limits = SolidFaceBands::plane_limits(eye, cells);
                    let limit = limits[usize::from(bucket)];
                    let expected = if SolidFaceBands::partial_buckets(eye) & (1 << bucket) == 0 {
                        0..count
                    } else if cells {
                        bands.trim_cell(bucket, eye, 0..count)
                    } else {
                        bands.trim(bucket, eye, 0..count)
                    };
                    assert_eq!(bands.trim_limit(limit, count), expected);
                    assert_eq!(limits[2], SolidFaceBands::UNRESTRICTED);
                    assert_eq!(SolidFaceBands::default().trim_limit(limit, count), 0..count);
                }
            }
        }
    }
    #[test]
    fn hardware_cells_cover_exact_ranges_and_ignore_motion_inside_each_cell() {
        for bucket in [0, 1, 3, 4, 5, 6] {
            let (axis, positive) = direction(bucket).unwrap();
            let vertices: Vec<_> = (0..=64)
                .flat_map(|i| face(axis, positive, i as f32 / 4.))
                .collect();
            let bands = SolidFaceBands::build(bucket, &vertices);
            let full = 0..vertices.len() as u32;
            let mut reduced = false;
            for i in -4..=1028 {
                let x = i as f32 / 64.0;
                let exact = bands.trim(bucket, [x; 3], full.clone());
                let cell = bands.trim_cell(bucket, [x; 3], full.clone());
                let base = (x * 0.25).floor() * 4.0;
                assert_eq!(cell, bands.trim_cell(bucket, [base; 3], full.clone()));
                assert!(exact.is_empty() || (cell.start <= exact.start && cell.end >= exact.end));
                reduced |= !cell.is_empty() && cell.len() < full.len();
            }
            assert!(reduced);
            assert_eq!(bands.trim_cell(bucket, [f32::NAN; 3], full.clone()), full);
        }
    }
    #[test]
    fn windows_keep_every_front_facing_quad_in_its_original_order() {
        for b in [0, 1, 3, 4, 5, 6] {
            let (axis, positive) = direction(b).unwrap();
            let mut isolated = [32.; 3];
            isolated[axis] = 0.;
            assert_ne!(SolidFaceBands::partial_buckets(isolated) & (1 << b), 0);
            let depth = [15., 9.75, 7., 4., 11., 2., 9., 13., 16.];
            let vertices: Vec<_> = depth
                .iter()
                .flat_map(|&p| face(axis, positive, p))
                .collect();
            let plan = SolidFaceBands::build(b, &vertices);
            assert!(plan.bytes() > 0);
            for e in -32..=288 {
                let eye = e as f32 / 16.;
                for clip in [0..36, 8..28, 28..36, 0..0] {
                    let kept = plan.trim(b, [eye; 3], clip.clone());
                    for (i, &p) in depth.iter().enumerate() {
                        let visible = if positive { eye >= p } else { eye <= p };
                        if visible && clip.contains(&(i as u32 * 4)) {
                            assert!(kept.contains(&(i as u32 * 4)));
                        }
                    }
                }
            }
        }
        let vertices: Vec<_> = (0..16)
            .rev()
            .flat_map(|p| face(0, true, p as f32))
            .collect();
        let plan = SolidFaceBands::build(0, &vertices);
        assert_eq!(plan.trim(0, [3.; 3], 0..64), 48..64);
        assert_eq!(plan.trim(0, [2.96; 3], 0..64), 48..64);
        assert_eq!(plan.trim(0, [f32::NAN; 3], 0..64), 0..64);
        let mut unknown = vertices;
        unknown[2].pos[0] = 9.5;
        assert_eq!(SolidFaceBands::build(0, &unknown).bytes(), 0);
        assert_eq!(SolidFaceBands::build(5, &unknown[4..]).bytes(), 0);
    }
    #[test]
    fn internal_holes_disappear_only_while_all_of_their_quads_face_away() {
        for bucket in [0, 1, 3, 4, 5, 6] {
            let (axis, positive) = direction(bucket).unwrap();
            let signed = |p: f32| if positive { p } else { 16.0 - p };
            // First longest hole disappears at 5, the second at 9.
            let planes: Vec<_> = (0..75)
                .map(|i| match i {
                    1..=40 => 5.25,
                    42..=73 => 9.,
                    _ => 0.,
                })
                .collect();
            let vertices: Vec<_> = planes
                .iter()
                .flat_map(|&p| face(axis, positive, signed(p)))
                .collect();
            let old = SolidFaceBands::build(bucket, &vertices);
            let new = SolidFaceBands::build_with_gaps(bucket, &vertices, true);
            assert_eq!(new.interior_gap(bucket, [signed(1.); 3], 0..300), 4..164);
            assert_eq!(new.interior_gap(bucket, [signed(5.); 3], 0..300), 168..296);
            assert_eq!(new.interior_gap(bucket, [signed(9.); 3], 0..300), 0..0);
            assert_eq!(new.interior_gap(bucket, [f32::NAN; 3], 0..300), 0..0);
            assert_eq!(new.interior_gap(bucket, [signed(1.); 3], 80..128), 80..128);
            for step in -16..=272 {
                let eye = [signed(step as f32 / 16.); 3];
                let kept = new.trim(bucket, eye, 0..300);
                assert_eq!(kept, old.trim(bucket, eye, 0..300));
                let gap = new.interior_gap(bucket, eye, kept);
                assert!(
                    planes[gap.start as usize / 4..gap.end as usize / 4]
                        .iter()
                        .all(|p| *p > step as f32 / 16.)
                );
            }
        }
    }

    #[test]
    fn clipped_parts_cover_each_arena_slice_and_keep_the_expected_indices() {
        let window = SolidWindow {
            kept: 36..256,
            gap: 72..208,
        };
        for start in (0..280).step_by(4) {
            for end in (start + 4..=280).step_by(4) {
                let mut cursor = 2000;
                let mut drawn = Vec::new();
                window.emit_slice(start..end, 2000, |full, kept| {
                    assert_eq!(full.start, cursor);
                    cursor = full.end;
                    if !kept.is_empty() {
                        assert!(kept.start >= full.start && kept.end <= full.end);
                    }
                    drawn.extend(kept);
                });
                assert_eq!(cursor, 2000 + end - start);
                let expected: Vec<_> = (start..end)
                    .filter(|i| window.kept.contains(i) && !window.gap.contains(i))
                    .map(|i| 2000 + i - start)
                    .collect();
                assert_eq!(drawn, expected);
            }
        }
    }
}
