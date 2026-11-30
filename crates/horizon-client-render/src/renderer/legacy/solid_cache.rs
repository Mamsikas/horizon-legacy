//! Reuse solid draw plans when actual visible sections and facing ranges agree.
//! Camera position/rotation alone are not a change to immutable geometry.
use super::*;

const ALL_BUCKETS: u8 = (1 << 7) - 1;

#[derive(Clone, Copy)]
pub(super) struct Clip<'a> {
    pub frustum: &'a Frustum,
    pub camera: DVec3,
    pub layout: ColumnLayout,
    pub clusters: bool,
    pub inner_gap: Option<u32>,
}

#[derive(PartialEq, Eq)]
pub(super) struct Trim {
    slot: u32,
    pub packet: usize,
    vertices: Range<u32>,
    holes: u8,
}

impl Trim {
    pub fn append_to(
        &self,
        batch: &mut mesh::DrawBatch,
        packet: &mesh::Packet,
        source: Range<u32>,
        gpu_first: u32,
    ) {
        let mut append = |full: Range<u32>, kept: Range<u32>| {
            let first = full.start.max(source.start);
            let end = full.end.min(source.end);
            if first >= end {
                return;
            }
            let gpu_start = gpu_first + (first - source.start);
            let full = gpu_start..gpu_start + (end - first);
            let start = kept.start.max(first);
            let end = kept.end.min(end);
            let keep = if start < end {
                gpu_first + (start - source.start)..gpu_first + (end - source.start)
            } else {
                0..0
            };
            batch.append_clipped(full, keep);
        };
        if self.holes == 0 {
            append(source.clone(), self.vertices.clone());
            return;
        }

        // Partition the original interval, including the holes. The arena
        // planner can trim empty ends and split only a sufficiently large gap
        // between kept ranges. Each slice maps into its own immutable VB.
        let width = mesh::cluster_vertices(packet.count);
        let mut part_start = packet.first;
        let mut keep_start = self.vertices.start;
        for hole in mask_runs(self.holes) {
            let start = packet.first + hole.start * width;
            let end = packet.first + hole.end * width;
            append(part_start..end, keep_start..start);
            part_start = end;
            keep_start = end;
        }
        append(
            part_start..packet.first + packet.count,
            keep_start..self.vertices.end,
        );
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    slot: u32,
    revision: u64,
    ranges: [[u32; 2]; 14],
    count: usize,
    fog: dx::FogProgram,
    buckets: u8,
}
#[derive(Default)]
pub(super) struct SolidCache {
    saved: Vec<Stamp>,
    probe: Vec<Stamp>,
    visible_buckets: Vec<u8>,
    saved_trims: Vec<Trim>,
    probe_trims: Vec<Trim>,
    trimmed_vertices: u64,
    #[cfg(feature = "legacy-d3d9-dev")]
    inner_gap_vertices: u64,
    generation: Option<(u64, u64)>,
}
impl SolidCache {
    #[cfg(feature = "legacy-d3d9-dev")]
    pub fn invalidate(&mut self) {
        self.generation = None;
    }

    pub fn bytes(&self) -> usize {
        (self.saved.capacity() + self.probe.capacity()) * size_of::<Stamp>()
            + (self.saved_trims.capacity() + self.probe_trims.capacity()) * size_of::<Trim>()
            + self.visible_buckets.capacity()
    }
    pub fn buckets(&self, visible_index: usize) -> u8 {
        self.visible_buckets
            .get(visible_index)
            .copied()
            .unwrap_or(ALL_BUCKETS)
    }
    pub fn culled_buckets(&self) -> u32 {
        self.visible_buckets
            .iter()
            .map(|mask| (ALL_BUCKETS ^ mask).count_ones())
            .sum()
    }
    pub fn trimmed_vertices(&self) -> u64 {
        self.trimmed_vertices
    }
    #[cfg(feature = "legacy-d3d9-dev")]
    pub fn inner_gap_vertices(&self) -> u64 {
        self.inner_gap_vertices
    }
    pub fn has_trims(&self) -> bool {
        self.generation.is_some() && !self.saved_trims.is_empty()
    }
    pub fn packet_trims(&self, slot: u32) -> &[Trim] {
        if self.generation.is_none() {
            return &[];
        }
        let start = self.saved_trims.partition_point(|trim| trim.slot < slot);
        let end = self.saved_trims[start..].partition_point(|trim| trim.slot == slot);
        &self.saved_trims[start..start + end]
    }

    pub fn update(
        &mut self,
        sections: &resident::Sections,
        visible: &[gfx::resident::Visible],
        generation: (u64, u64),
        sides: bool,
        fog: Option<dx::Fog>,
        clip: Option<Clip<'_>>,
    ) -> bool {
        self.probe.clear();
        self.probe_trims.clear();
        self.trimmed_vertices = 0;
        #[cfg(feature = "legacy-d3d9-dev")]
        {
            self.inner_gap_vertices = 0;
        }
        self.visible_buckets.clear();
        let inner_gap = clip.and_then(|c| c.inner_gap);
        for v in visible {
            let section = sections.at(v.slot);
            if section.solid.is_empty() {
                if clip.is_some() {
                    self.visible_buckets.push(ALL_BUCKETS);
                }
                continue;
            }
            if section.gpu.is_empty() {
                // Cold frames keep their original draws. The plan next frame
                // must include all sections before any saved mask can be used.
                self.visible_buckets.clear();
                self.trimmed_vertices = 0;
                #[cfg(feature = "legacy-d3d9-dev")]
                {
                    self.inner_gap_vertices = 0;
                }
                self.generation = None;
                return false;
            }
            let clipper = clip.and_then(|clip| {
                let bounds = section.solid_bounds.as_deref()?;
                let origin = Vec3::from_array(v.origin);
                if clip.frustum.contains(origin, origin + Vec3::splat(16.0)) {
                    return None;
                }
                let region = mesh::region_origin(mesh::region_key(v.key), clip.layout, clip.camera);
                Some((Clipper::new(clip.frustum, region), bounds, clip.clusters))
            });
            let buckets = clipper
                .as_ref()
                .map_or(ALL_BUCKETS, |(clipper, bounds, _)| {
                    visible_buckets(bounds, clipper)
                });
            if clip.is_some() {
                self.visible_buckets.push(buckets);
            }
            let mut stamp = Stamp {
                slot: v.slot,
                revision: section.revision,
                ranges: [[0; 2]; 14],
                count: 0,
                fog: section_fog(sections, v, fog),
                buckets,
            };
            if sides {
                section
                    .sides
                    .visible((-Vec3::from_array(v.origin)).to_array(), |first, count| {
                        stamp.ranges[stamp.count] = [first, count];
                        stamp.count += 1;
                    });
            } else {
                stamp.ranges[0] = [0, u32::MAX];
                stamp.count = 1;
            }
            if let Some((clipper, _, true)) = clipper
                && !section.solid_clusters.is_empty()
            {
                for (i, packet) in section.solid.iter().enumerate() {
                    if packet.clusters.is_empty()
                        || buckets & (1 << packet.bucket) == 0
                        || !stamp.ranges[..stamp.count].iter().any(|&[first, count]| {
                            first < packet.source.end && packet.source.start < first + count
                        })
                    {
                        continue;
                    }
                    let clusters = &section.solid_clusters
                        [usize::from(packet.clusters.start)..usize::from(packet.clusters.end)];
                    let range = cluster_window(clusters, packet.count, &clipper);
                    let holes = inner_gap.map_or(0, |min| {
                        let width = mesh::cluster_vertices(packet.count);
                        let holes = cluster_holes(clusters, &range, width, min, &clipper);
                        #[cfg(feature = "legacy-d3d9-dev")]
                        {
                            self.inner_gap_vertices += u64::from(holes.count_ones() * width);
                        }
                        holes
                    });
                    if range.len() != packet.count as usize || holes != 0 {
                        self.trimmed_vertices += (packet.count as usize - range.len()) as u64;
                        self.probe_trims.push(Trim {
                            slot: v.slot,
                            packet: i,
                            vertices: packet.first + range.start..packet.first + range.end,
                            holes,
                        });
                    }
                }
            }
            self.probe.push(stamp);
        }
        // Resident slots identify data, not distance. No lossy fingerprint is
        // allowed to hide a changed section, camera-facing range or reset.
        self.probe.sort_unstable_by_key(|s| s.slot);
        self.probe_trims
            .sort_unstable_by_key(|trim| (trim.slot, trim.packet));
        if self.generation == Some(generation)
            && self.saved == self.probe
            && self.saved_trims == self.probe_trims
        {
            true
        } else {
            std::mem::swap(&mut self.saved, &mut self.probe);
            std::mem::swap(&mut self.saved_trims, &mut self.probe_trims);
            self.generation = Some(generation);
            false
        }
    }
}

struct Clipper<'a> {
    frustum: &'a Frustum,
    min_offset: Vec3,
    max_offset: Vec3,
}

impl<'a> Clipper<'a> {
    fn new(frustum: &'a Frustum, origin: Vec3) -> Self {
        // Round away from the clip planes to cover the f32 region transform
        // and driver matrix arithmetic.
        let pad =
            Vec3::splat(1.0 / 64.0 + 16.0 * f32::EPSILON * (origin.abs().max_element() + 128.0));
        Self {
            frustum,
            min_offset: origin - pad,
            max_offset: origin + pad,
        }
    }
    fn outside(&self, [lo, hi]: mesh::Bounds) -> bool {
        lo.is_finite()
            && hi.is_finite()
            && lo.cmple(hi).all()
            && !self
                .frustum
                .intersects(lo + self.min_offset, hi + self.max_offset)
    }
}

fn visible_buckets(bounds: &mesh::SolidBounds, clipper: &Clipper<'_>) -> u8 {
    let mut keep = ALL_BUCKETS;
    for (i, &bounds) in bounds.iter().enumerate() {
        if clipper.outside(bounds) {
            keep &= !(1 << i);
        }
    }
    keep
}

fn cluster_window(clusters: &[mesh::Bounds], count: u32, clipper: &Clipper<'_>) -> Range<u32> {
    let Some(first) = clusters.iter().position(|&bounds| !clipper.outside(bounds)) else {
        return 0..0;
    };
    // The baseline trims the ends. Only the route experiment also inspects
    // the inside, where skipping an interval can cost another submission.
    let last = first
        + clusters[first..]
            .iter()
            .rposition(|&bounds| !clipper.outside(bounds))
            .unwrap_or(0);
    let width = mesh::cluster_vertices(count);
    first as u32 * width..((last + 1) as u32 * width).min(count)
}

/// Consecutive excluded cluster indices, in the original packet order.
fn mask_runs(mut mask: u8) -> impl Iterator<Item = Range<u32>> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let start = mask.trailing_zeros();
        let end = start + (mask >> start).trailing_ones();
        mask &= u8::MAX.checked_shl(end).unwrap_or(0);
        Some(start..end)
    })
}

fn cluster_holes(
    clusters: &[mesh::Bounds],
    window: &Range<u32>,
    width: u32,
    min_vertices: u32,
    clipper: &Clipper<'_>,
) -> u8 {
    if window.is_empty() || clusters.len() > u8::BITS as usize {
        return 0;
    }
    // The visible endpoints are known from cluster_window. Only interior
    // clusters can contribute a hole and each of those has the full width.
    let first = (window.start / width + 1) as usize;
    let last = ((window.end - 1) / width) as usize;
    let min_clusters = min_vertices.div_ceil(width) as usize;
    let Some(interior) = clusters
        .get(first..last)
        .filter(|s| s.len() >= min_clusters)
    else {
        return 0;
    };
    let mut outside = 0;
    for (i, &bounds) in interior.iter().enumerate() {
        outside |= u8::from(clipper.outside(bounds)) << (first + i);
    }
    let mut holes = 0;
    for gap in mask_runs(outside).filter(|gap| gap.len() >= min_clusters) {
        for cluster in gap {
            holes |= 1 << cluster;
        }
    }
    holes
}

pub(super) fn section_fog(
    sections: &resident::Sections,
    visible: &gfx::resident::Visible,
    fog: Option<dx::Fog>,
) -> dx::FogProgram {
    match (fog, sections.bounds(visible.slot)) {
        (Some(fog), Some(bounds)) => {
            let origin = Vec3::from_array(visible.origin);
            fog.program(bounds.map(|b| (b + origin).to_array()))
        }
        _ => dx::FogProgram::Dual,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_group_culling_keeps_clip_edges_and_unknown_bounds() {
        let frustum = Frustum::boxed(Vec3::splat(-1.0), Vec3::ONE);
        let mut bounds = [[Vec3::splat(f32::NAN); 2]; 7];
        bounds[0] = [Vec3::new(2.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0)];
        bounds[1] = [Vec3::new(1.005, 0.0, 0.0), Vec3::new(2.0, 1.0, 1.0)];
        assert_eq!(
            visible_buckets(&bounds, &Clipper::new(&frustum, Vec3::ZERO)),
            ALL_BUCKETS & !1
        );
        assert_eq!(
            visible_buckets(&bounds, &Clipper::new(&frustum, Vec3::NEG_X)),
            ALL_BUCKETS
        );
    }

    #[test]
    fn cluster_clipping_trims_only_ends_and_keeps_unknown_bounds() {
        let frustum = Frustum::boxed(Vec3::splat(-1.0), Vec3::ONE);
        let clipper = Clipper::new(&frustum, Vec3::ZERO);
        let outside = [Vec3::splat(2.0), Vec3::splat(3.0)];
        let inside = [Vec3::ZERO, Vec3::ONE];
        let unknown = [Vec3::splat(f32::NAN); 2];
        assert_eq!(
            cluster_window(
                &[outside, inside, outside, unknown, outside],
                1028,
                &clipper
            ),
            256..1024
        );
        assert_eq!(cluster_window(&[outside], 4, &clipper), 0..0);
        assert_eq!(cluster_window(&[unknown], 4, &clipper), 0..4);
    }

    #[test]
    fn interior_gaps_keep_clip_edges_unknown_bounds_and_short_runs() {
        let frustum = Frustum::boxed(Vec3::splat(-1.0), Vec3::ONE);
        let clipper = Clipper::new(&frustum, Vec3::ZERO);
        let inside = [Vec3::ZERO, Vec3::ONE];
        let outside = [Vec3::splat(2.0), Vec3::splat(3.0)];
        let unknown = [Vec3::splat(f32::NAN); 2];
        let edge = [Vec3::new(1.005, 0.0, 0.0), Vec3::splat(2.0)];
        let clusters = [inside, outside, outside, unknown, outside, edge, inside];
        let width = mesh::cluster_vertices(1792);
        let window = cluster_window(&clusters, 1792, &clipper);
        assert_eq!(window, 0..1792);
        assert_eq!(
            cluster_holes(&clusters, &window, width, 512, &clipper),
            0b0000_0110
        );
        assert_eq!(cluster_holes(&clusters, &window, width, 768, &clipper), 0);
        assert_eq!(cluster_holes(&clusters, &(0..0), width, 512, &clipper), 0);
    }

    #[test]
    fn interior_gap_projects_to_each_immutable_arena_slice() {
        let packet = mesh::Packet {
            page: 0,
            opaque: true,
            first: 40,
            count: 1280,
            source: 0..1280,
            bucket: 0,
            clusters: 0..5,
        };
        let trim = Trim {
            slot: 0,
            packet: 0,
            vertices: 40..1320,
            holes: 0b0110,
        };
        let mut batch = mesh::DrawBatch::default();
        trim.append_to(&mut batch, &packet, 40..1320, 16);
        batch.finish_plan(Some(512));
        assert_eq!(batch.next, [(16, 256), (784, 512)]);

        batch.start_plan();
        trim.append_to(&mut batch, &packet, 40..500, 16);
        batch.finish_plan(Some(512));
        assert_eq!(batch.next, [(16, 256)]);

        batch.start_plan();
        trim.append_to(&mut batch, &packet, 500..1320, 4);
        batch.finish_plan(Some(512));
        assert_eq!(batch.next, [(312, 512)]);

        batch.start_plan();
        trim.append_to(&mut batch, &packet, 500..800, 4);
        batch.finish_plan(Some(512));
        assert!(batch.next.is_empty());
    }
}
