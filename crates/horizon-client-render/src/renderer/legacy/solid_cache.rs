//! Reuse solid draw plans when actual visible sections and facing ranges agree.
//! Camera position/rotation alone are not a change to immutable geometry.
use super::*;

const ALL_BUCKETS: u8 = (1 << 7) - 1;

#[derive(Clone, Copy)]
pub(super) struct Clip<'a> {
    pub frustum: &'a Frustum,
    pub view_projection: &'a Mat4,
    pub camera: DVec3,
    pub layout: ColumnLayout,
    pub fine_clusters: bool,
    pub mode: dx::SolidMode,
}

/// Together with the resident list and arena/reset generations, these are
/// the inputs to the visibility plan. Shader constants still update per draw.
#[derive(PartialEq)]
struct PlanView {
    camera: DVec3,
    view_projection: Mat4,
    layout: ColumnLayout,
    fine_clusters: bool,
    sides: bool,
    mode: dx::SolidMode,
    fog: Option<dx::Fog>,
}

impl Clip<'_> {
    fn plan_view(self, sides: bool, mut fog: Option<dx::Fog>) -> Option<PlanView> {
        if !matches!(
            self.mode,
            dx::SolidMode::CachedEdges | dx::SolidMode::DetailEdges
        ) {
            return None;
        }
        if let Some(fog) = &mut fog {
            if fog.color.iter().any(|c| !c.is_finite()) {
                return None;
            }
            // Daylight changes RGB. Only alpha and the curves affect Fog::program.
            fog.color[..3].fill(0.);
        }
        Some(PlanView {
            camera: self.camera,
            view_projection: *self.view_projection,
            layout: self.layout,
            fine_clusters: self.fine_clusters,
            sides,
            mode: self.mode,
            fog,
        })
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Trim {
    slot: u32,
    pub packet: usize,
    pub window: dx::SolidWindow,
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
    pub(super) face_trimmed: u64,
    pub(super) interior_trimmed: u64,
    pub(super) edge_trimmed: u64,
    pub(super) edge_tests: u64,
    pub(super) parent_tests: u64,
    pub(super) contained_packets: u64,
    last_view: Option<PlanView>,
    visible_ids: Vec<(u32, u64)>,
    pub(super) detail_trimmed: u64,
    pub(super) detail_tests: u64,
    pub(super) view_hit: bool,
    generation: Option<(u64, u64)>,
}
impl SolidCache {
    pub fn invalidate(&mut self) {
        self.generation = None;
        self.last_view = None;
    }

    pub fn bytes(&self) -> usize {
        (self.saved.capacity() + self.probe.capacity()) * size_of::<Stamp>()
            + (self.saved_trims.capacity() + self.probe_trims.capacity()) * size_of::<Trim>()
            + self.visible_buckets.capacity()
            + self.visible_ids.capacity() * size_of::<(u32, u64)>()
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
        let view = clip.and_then(|c| c.plan_view(sides, fog));
        self.view_hit = view.is_some()
            && self.last_view == view
            && self.generation == Some(generation)
            && self.visible_ids.len() == visible.len()
            && self
                .visible_ids
                .iter()
                .zip(visible)
                .all(|(&(slot, revision), v)| {
                    let section = sections.at(v.slot);
                    slot == v.slot
                        && section.revision == revision
                        && (section.solid.is_empty() || !section.gpu.is_empty())
                });
        self.edge_tests = 0;
        self.detail_tests = 0;
        if self.view_hit {
            // Trimmed vertices describe the submitted plan. Tests count only
            // this frame's work. Nothing gets reclassified on this path.
            return true;
        }
        self.last_view = view;
        self.visible_ids.clear();
        self.detail_trimmed = 0;
        let detail = clip.is_some_and(|c| c.mode == dx::SolidMode::DetailEdges);
        let face_bands = sides && clip.is_some_and(|c| c.mode != dx::SolidMode::Fine);
        let edges = face_bands && clip.is_some_and(|c| c.mode.uses_edge_index());
        let hierarchy = edges && clip.is_some_and(|c| c.mode == dx::SolidMode::Contained);
        let interior = face_bands && clip.is_some_and(|c| c.mode == dx::SolidMode::Interior);
        self.face_trimmed = 0;
        self.interior_trimmed = 0;
        self.edge_trimmed = 0;
        self.parent_tests = 0;
        self.contained_packets = 0;
        self.probe.clear();
        self.probe_trims.clear();
        self.trimmed_vertices = 0;
        self.visible_buckets.clear();
        let fine_clusters = clip.is_some_and(|clip| clip.fine_clusters);
        for v in visible {
            let section = sections.at(v.slot);
            if self.last_view.is_some() {
                self.visible_ids.push((v.slot, section.revision));
            }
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
                self.face_trimmed = 0;
                self.interior_trimmed = 0;
                self.edge_trimmed = 0;
                self.edge_tests = 0;
                self.detail_trimmed = 0;
                self.detail_tests = 0;
                self.parent_tests = 0;
                self.contained_packets = 0;
                self.invalidate();
                return false;
            }
            let clipper = clip.and_then(|clip| {
                let bounds = section.solid_bounds.as_deref()?;
                let origin = Vec3::from_array(v.origin);
                if clip.frustum.contains(origin, origin + Vec3::splat(16.0)) {
                    return None;
                }
                let region = mesh::region_origin(mesh::region_key(v.key), clip.layout, clip.camera);
                Some((Clipper::new(clip.frustum, region), bounds))
            });
            let buckets = clipper.as_ref().map_or(ALL_BUCKETS, |(clipper, bounds)| {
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
            let eye = v.origin.map(|p| -p);
            let partial = if face_bands {
                dx::SolidFaceBands::partial_buckets(eye)
            } else {
                0
            };
            // Use the same region transform, driver padding and frustum as the coarse pass.
            let edge_clip = clipper
                .as_ref()
                .filter(|_| edges && section.edge_boxes.bytes() != 0)
                .map(|(clipper, _)| (clipper, mesh::section_offset(v.key)));
            if partial != 0
                || edge_clip.is_some()
                || (clipper.is_some() && !section.solid_clusters.is_empty())
            {
                let parent_clip = clipper.as_ref().filter(|_| hierarchy);
                let mut parents = Containment::default();
                for (i, packet) in section.solid.iter().enumerate() {
                    let by_plane =
                        partial & (1 << packet.bucket) != 0 && !packet.face_bands.is_empty();
                    let edge = edge_clip.filter(|_| !packet.edge_groups.is_empty());
                    if (!by_plane
                        && edge.is_none()
                        && (clipper.is_none() || packet.clusters.is_empty()))
                        || buckets & (1 << packet.bucket) == 0
                        || !stamp.ranges[..stamp.count].iter().any(|&[first, count]| {
                            first < packet.source.end && packet.source.start < first + count
                        })
                    {
                        continue;
                    }
                    // A packet in a fully contained bucket can still have back-facing ends.
                    let contained = parent_clip.is_some_and(|(clipper, bounds)| {
                        (!packet.clusters.is_empty() || edge.is_some())
                            && parents.check(packet.bucket, bounds, clipper)
                    });
                    let mut range = if contained {
                        self.contained_packets += 1;
                        if !by_plane {
                            continue;
                        }
                        0..packet.count
                    } else {
                        clipped_packet(
                            section,
                            packet,
                            clipper.as_ref().map(|c| &c.0),
                            fine_clusters,
                        )
                    };
                    if by_plane {
                        let count = range.len();
                        range = packet.face_bands.trim(packet.bucket, eye, range);
                        self.face_trimmed += (count - range.len()) as u64;
                    }
                    if !contained && let Some((clipper, offset)) = edge {
                        let before = range.len();
                        let outside =
                            |bounds: mesh::Bounds| clipper.outside(bounds.map(|p| p + offset));
                        let (kept, tests) =
                            section
                                .edge_boxes
                                .refine(packet.edge_groups, range, outside);
                        self.edge_trimmed += (before - kept.len()) as u64;
                        self.edge_tests += u64::from(tests);
                        range = kept;
                        if detail {
                            let before = range.len();
                            let (kept, tests) = section.edge_boxes.refine_detail(
                                packet.edge_groups,
                                range,
                                outside,
                            );
                            self.detail_trimmed += (before - kept.len()) as u64;
                            self.detail_tests += u64::from(tests);
                            range = kept;
                        }
                    }
                    let gap = if by_plane && interior {
                        packet
                            .face_bands
                            .interior_gap(packet.bucket, eye, range.clone())
                    } else {
                        0..0
                    };
                    if range.len() != packet.count as usize || !gap.is_empty() {
                        self.interior_trimmed += gap.len() as u64;
                        self.trimmed_vertices +=
                            (packet.count as usize - range.len() + gap.len()) as u64;
                        self.probe_trims.push(Trim {
                            slot: v.slot,
                            packet: i,
                            window: dx::SolidWindow {
                                kept: packet.first + range.start..packet.first + range.end,
                                gap: packet.first + gap.start..packet.first + gap.end,
                            },
                        });
                    }
                }
                self.parent_tests += u64::from(parents.tested.count_ones());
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

// Per section and frame. Only test a parent when a surviving child has a clip index.
#[derive(Default)]
struct Containment {
    tested: u8,
    inside: u8,
}
impl Containment {
    fn check(&mut self, bucket: u8, bounds: &mesh::SolidBounds, clipper: &Clipper<'_>) -> bool {
        let bit = 1 << bucket;
        if self.tested & bit == 0 {
            self.tested |= bit;
            let [lo, hi] = bounds[usize::from(bucket)];
            if lo.is_finite()
                && hi.is_finite()
                && lo.cmple(hi).all()
                && clipper
                    .frustum
                    .contains(lo + clipper.min_offset, hi + clipper.max_offset)
            {
                self.inside |= bit;
            }
        }
        self.inside & bit != 0
    }
}

pub(super) struct Clipper<'a> {
    frustum: &'a Frustum,
    min_offset: Vec3,
    max_offset: Vec3,
}

impl<'a> Clipper<'a> {
    pub(super) fn new(frustum: &'a Frustum, origin: Vec3) -> Self {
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
    pub(super) fn outside(&self, [lo, hi]: mesh::Bounds) -> bool {
        lo.is_finite()
            && hi.is_finite()
            && lo.cmple(hi).all()
            && !self
                .frustum
                .intersects(lo + self.min_offset, hi + self.max_offset)
    }
}

fn clipped_packet(
    section: &mesh::Section,
    packet: &mesh::Packet,
    clipper: Option<&Clipper<'_>>,
    fine_clusters: bool,
) -> Range<u32> {
    let Some(clipper) = clipper.filter(|_| !packet.clusters.is_empty()) else {
        return 0..packet.count;
    };
    let clusters = &section.solid_clusters
        [usize::from(packet.clusters.start)..usize::from(packet.clusters.end)];
    let width = mesh::cluster_vertices(packet.count);
    let range = cluster_window(clusters, packet.count, width, clipper);
    if fine_clusters && !packet.fine_clusters.is_empty() {
        let fine = &section.solid_clusters
            [usize::from(packet.fine_clusters.start)..usize::from(packet.fine_clusters.end)];
        refine_cluster_window(
            fine,
            range,
            mesh::fine_cluster_vertices(packet.count),
            clipper,
        )
    } else {
        range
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

fn cluster_window(
    clusters: &[mesh::Bounds],
    count: u32,
    width: u32,
    clipper: &Clipper<'_>,
) -> Range<u32> {
    let Some(first) = clusters.iter().position(|&bounds| !clipper.outside(bounds)) else {
        return 0..0;
    };
    // Only trim the two ends. A hole inside the window would add a draw
    // and trade the saved SWVP vertices for a new driver submission.
    let last = first
        + clusters[first..]
            .iter()
            .rposition(|&bounds| !clipper.outside(bounds))
            .unwrap_or(0);
    first as u32 * width..((last + 1) as u32 * width).min(count)
}

fn refine_cluster_window(
    clusters: &[mesh::Bounds],
    coarse: Range<u32>,
    width: u32,
    clipper: &Clipper<'_>,
) -> Range<u32> {
    if coarse.is_empty() {
        return coarse;
    }
    // Look only at fine clusters overlapping the coarse range. Intersect the
    // two ranges, since a fine cluster can straddle a coarse boundary.
    let first = coarse.start / width;
    let end = coarse.end.div_ceil(width);
    let offset = first * width;
    let trimmed = cluster_window(
        &clusters[first as usize..end as usize],
        coarse.end - offset,
        width,
        clipper,
    );
    if trimmed.is_empty() {
        return 0..0;
    }
    coarse.start.max(offset + trimmed.start)..offset + trimmed.end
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
    fn view_reuse_tracks_projection_fog_and_resource_changes() {
        let sections = resident::Sections::default();
        let mut cache = SolidCache::default();
        let mut fog = dx::Fog {
            color: [1.; 4],
            environment: [2., 10.],
            distance: [4., 16.],
        };
        let mut hit = |projection: Mat4, fog, generation| {
            let frustum = Frustum::from_view_projection(projection);
            let clip = Clip {
                frustum: &frustum,
                view_projection: &projection,
                camera: DVec3::ZERO,
                layout: ColumnLayout::VANILLA,
                fine_clusters: true,
                mode: dx::SolidMode::CachedEdges,
            };
            cache.update(&sections, &[], generation, true, Some(fog), Some(clip));
            cache.view_hit
        };
        assert!(!hit(Mat4::IDENTITY, fog, (1, 0)));
        fog.color[1] = 0.25;
        assert!(hit(Mat4::IDENTITY, fog, (1, 0)));
        fog.color[3] = 0.5;
        assert!(!hit(Mat4::IDENTITY, fog, (1, 0)));
        fog.environment[0] += 1.;
        assert!(!hit(Mat4::IDENTITY, fog, (1, 0)));
        let turn = Mat4::from_rotation_y(0.001);
        assert!(!hit(turn, fog, (1, 0)));
        assert!(!hit(turn, fog, (2, 0)));
        assert!(!hit(turn, fog, (2, 1)));
        assert!(hit(turn, fog, (2, 1)));
        fog.color[0] = f32::NAN;
        assert!(!hit(turn, fog, (2, 1)));
    }

    #[test]
    fn only_fully_contained_finite_parent_boxes_skip_child_tests() {
        let frustum = Frustum::boxed(Vec3::splat(-1.0), Vec3::ONE);
        let clipper = Clipper::new(&frustum, Vec3::new(-4., 0., 0.));
        let mut bounds = [[Vec3::NAN; 2]; 7];
        bounds[0] = [Vec3::new(3.5, -0.5, -0.5), Vec3::new(4.5, 0.5, 0.5)];
        bounds[1] = [bounds[0][0], Vec3::new(4.999, 0.5, 0.5)];
        bounds[2] = [Vec3::ONE, Vec3::ZERO];
        bounds[3] = [Vec3::splat(10.), Vec3::splat(11.)];
        let mut parents = Containment::default();
        for bucket in [0, 0, 1, 2, 3, 4] {
            assert_eq!(parents.check(bucket, &bounds, &clipper), bucket == 0);
        }
        assert_eq!(parents.tested.count_ones(), 5);
        let moved = Clipper::new(&frustum, Vec3::ZERO);
        assert!(!Containment::default().check(0, &bounds, &moved));
    }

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
                256,
                &clipper
            ),
            256..1024
        );
        assert_eq!(cluster_window(&[outside], 4, 256, &clipper), 0..0);
        assert_eq!(cluster_window(&[unknown], 4, 256, &clipper), 0..4);
    }

    #[test]
    fn fine_clusters_trim_the_coarse_range_and_keep_grazing_or_unknown_quads() {
        let frustum = Frustum::boxed(Vec3::splat(-1.0), Vec3::ONE);
        let clipper = Clipper::new(&frustum, Vec3::ZERO);
        let outside = [Vec3::splat(2.0), Vec3::splat(3.0)];
        let grazing = [Vec3::splat(1.005), Vec3::splat(2.0)];
        let unknown = [Vec3::splat(f32::NAN); 2];
        let fine = [unknown, outside, grazing, outside, unknown];

        assert_eq!(
            refine_cluster_window(&fine, 160..500, 128, &clipper),
            256..384
        );
        assert_eq!(
            refine_cluster_window(&fine, 260..380, 128, &clipper),
            260..380
        );
        assert_eq!(refine_cluster_window(&fine, 128..256, 128, &clipper), 0..0);
        assert_eq!(
            refine_cluster_window(&fine, 512..544, 128, &clipper),
            512..544
        );
    }
}
