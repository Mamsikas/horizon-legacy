//! Atlas conversion and shadow encoding shared by synchronous edits and the bounded worker.
use super::*;
const EMPTY_BOUNDS: Bounds = [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)];

fn position_bounds(vertices: &[dx::Vertex], offset: Vec3) -> Bounds {
    let [mut lo, mut hi] = EMPTY_BOUNDS;
    for vertex in vertices {
        let pos = Vec3::from_array(vertex.pos) + offset;
        if !pos.is_finite() {
            return [Vec3::splat(f32::NAN); 2];
        }
        lo = lo.min(pos);
        hi = hi.max(pos);
    }
    [lo, hi]
}

// Work on already translated vertices. Keep all three axes in one vector
// and reject non-finite inputs even when a later min/max would hide a NaN.
fn translated_bounds(vertices: &[dx::Vertex]) -> Bounds {
    use glam::Vec3A;
    let mut lo = Vec3A::splat(f32::INFINITY);
    let mut hi = Vec3A::splat(f32::NEG_INFINITY);
    let mut valid = glam::BVec3A::TRUE;
    for v in vertices {
        let pos = Vec3A::from_array(v.pos);
        valid &= pos.is_finite_mask();
        lo = lo.min(pos);
        hi = hi.max(pos);
    }
    if valid.all() {
        [lo.into(), hi.into()]
    } else {
        [Vec3::splat(f32::NAN); 2]
    }
}

fn include_bounds(bounds: &mut Bounds, [lo, hi]: Bounds) {
    if lo.is_finite() && !bounds[0].x.is_nan() {
        bounds[0] = bounds[0].min(lo);
        bounds[1] = bounds[1].max(hi);
    } else {
        *bounds = [Vec3::splat(f32::NAN); 2];
    }
}

/// Measure the exact translated values written to the VB. Coarse widths can
/// contain an odd number of quads, so a fine box may cross a coarse boundary.
/// Split the scan at the next boundary of either level, never the geometry.
fn copy_with_bounds(
    part: &[dx::Vertex],
    offset: Vec3,
    vertices: &mut Vec<dx::Vertex>,
    bucket: &mut Bounds,
    coarse: &mut [Bounds],
    fine: &mut [Bounds],
) {
    use glam::Vec3A;
    let offset = Vec3A::from(offset);
    let n = part.len();
    let coarse_width = cluster_vertices(n as u32) as usize;
    let fine_width = fine_cluster_vertices(n as u32) as usize;
    let mut next_coarse = if coarse.is_empty() { n } else { coarse_width };
    let mut next_fine = if fine.is_empty() { n } else { fine_width };
    let mut ci = 0;
    let mut fi = 0;
    let mut start = 0;
    while start < n {
        let end = n.min(next_coarse).min(next_fine);
        let mut lo = Vec3A::splat(f32::INFINITY);
        let mut hi = Vec3A::splat(f32::NEG_INFINITY);
        let mut valid = glam::BVec3A::TRUE;
        vertices.extend(part[start..end].iter().copied().map(|mut v| {
            let pos = Vec3A::from_array(v.pos) + offset;
            valid &= pos.is_finite_mask();
            lo = lo.min(pos);
            hi = hi.max(pos);
            v.pos = pos.to_array();
            v
        }));
        let bounds = if valid.all() {
            [lo.into(), hi.into()]
        } else {
            [Vec3::splat(f32::NAN); 2]
        };
        if let Some(slot) = coarse.get_mut(ci) {
            include_bounds(slot, bounds);
            if end == next_coarse || end == n {
                include_bounds(bucket, *slot);
                ci += 1;
                next_coarse += coarse_width;
            }
        } else {
            include_bounds(bucket, bounds);
        }
        if let Some(slot) = fine.get_mut(fi) {
            include_bounds(slot, bounds);
            if end == next_fine || end == n {
                fi += 1;
                next_fine += fine_width;
            }
        }
        start = end;
    }
    debug_assert!(coarse.len() == ci && fine.len() == fi);
}

#[derive(Default)]
pub(in super::super) struct Scratch {
    groups: Vec<Vec<dx::Vertex>>,
    vertices: Vec<dx::Vertex>,
    shadow: Vec<u8>,
    transforms: Vec<dx::AtlasUv>,
    alpha_builder: Option<dx::AlphaBuilder>,
    software_vertices: bool,
}

// Share the packed payload for deferred HWVP compression or retention.
// All other paths can move the original allocation into the upload.
pub(super) enum Upload {
    Owned(dx::EncodedVertices),
    Shared(Arc<dx::EncodedVertices>),
}
impl std::ops::Deref for Upload {
    type Target = dx::EncodedVertices;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(vertices) => vertices,
            Self::Shared(vertices) => vertices,
        }
    }
}

pub(in super::super) struct Converted {
    pub solid: Vec<Packet>,
    pub solid_bounds: Option<Box<SolidBounds>>,
    pub edge_boxes: dx::SolidEdges,
    pub solid_clusters: Box<[Bounds]>,
    pub translucent: Option<Box<dx::AlphaPlan>>,
    pub shadow: Arc<dx::MeshData>,
    pub sides: crate::mesher::Sides,
    pub blocks: Vec<([i32; 3], u32)>,
    pub bounds: Option<[Vec3; 2]>,
    pub visibility: u64,
    pub(super) gpu: Upload,
    pub(super) shadow_time: Duration,
    pub(super) solid_build_time: Duration,
    pub(super) attempted_retention: bool,
}
impl Converted {
    /// After recycling the input, keep charging the complete result. Only
    /// retained shadows share the encoded allocation with the GPU upload.
    /// A compressed or deferred shadow keeps its full original charge.
    pub(super) fn ready_charge(&self) -> Option<usize> {
        let Upload::Shared(shared) = &self.gpu else {
            return None;
        };
        let encoded = shared.retained_charge()?;
        // Retain the original fixed allowance too. Include container capacity,
        // not just initialized elements, and both Arc header counters.
        let mut bytes = 1024usize
            + size_of::<super::upload::Ready>()
            + size_of::<dx::MeshData>()
            + 2 * size_of::<usize>()
            + encoded
            + self.blocks.capacity() * size_of::<([i32; 3], u32)>()
            + self.solid.capacity() * size_of::<Packet>()
            + size_of_val(self.solid_clusters.as_ref())
            + self.edge_boxes.bytes();
        if self.solid_bounds.is_some() {
            bytes += size_of::<SolidBounds>();
        }
        for packet in &self.solid {
            bytes += packet.face_bands.bytes();
        }
        if let Some(alpha) = &self.translucent {
            bytes += size_of::<dx::AlphaPlan>() + alpha.bytes();
        }
        Some(bytes)
    }
}

impl Scratch {
    pub(in super::super) fn new(software_vertices: bool) -> Self {
        Self {
            software_vertices,
            ..Self::default()
        }
    }
    pub fn bytes(&self) -> usize {
        self.groups
            .iter()
            .map(|v| v.capacity() * size_of::<dx::Vertex>())
            .sum::<usize>()
            + self.vertices.capacity() * size_of::<dx::Vertex>()
            + self.shadow.capacity()
            + self
                .alpha_builder
                .as_ref()
                .map_or(0, dx::AlphaBuilder::scratch_bytes)
            + self.transforms.capacity() * size_of::<dx::AtlasUv>()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        layout: &dx::AtlasSet,
        key: SectionKey,
        mesh: &SectionMesh,
        hardware: bool,
        defer_shadow: bool,
        previous: Option<&mut dx::AlphaPlan>,
        trial: Option<&chunks::Run>,
    ) -> std::result::Result<Converted, String> {
        let mut phases = crate::spans::laps();
        if self.transforms.is_empty() {
            self.transforms = (0..layout.locations.len())
                .map(|layer| layout.transform(layer as u32))
                .collect::<std::result::Result<_, _>>()?;
        }
        // Bucket/page/alpha indices are dense and fixed by this resource set.
        // Reuse their vectors instead of allocating tree nodes and buffers per section.
        let pages = layout
            .layouts
            .iter()
            .map(|p| p.pages as usize)
            .sum::<usize>();
        self.groups.resize_with(7 * pages * 2, Vec::new);
        for group in &mut self.groups {
            group.clear();
        }
        let sides = if mesh.sides.quads() == mesh.solid.len() as u32 / 4 {
            mesh.sides
        } else {
            crate::mesher::Sides::unsorted(mesh.solid.len() as u32 / 4)
        };
        let thresholds = sides.thresholds().map(|v| v.0);
        let mut bucket = 0;
        for (quad, input) in mesh.solid.as_chunks::<4>().0.iter().enumerate() {
            if let Some(ends) = thresholds {
                while bucket < 6 && quad as u32 >= ends[bucket] {
                    bucket += 1;
                }
            }
            let layer = u32::from(input[0].layer & !crate::mesher::OPAQUE_LAYER);
            let opaque = usize::from(input[0].layer & crate::mesher::OPAQUE_LAYER != 0);
            let mut vertices = terrain_quad(input);
            if input
                .iter()
                .all(|v| v.uv.iter().all(|&u| u <= crate::mesher::UV_STEPS as u16))
                // A quad collapsed at UV=1 wraps in the general path; keep that behavior.
                && input.iter().any(|v| v.uv.iter().all(|&u| u < crate::mesher::UV_STEPS as u16))
            {
                let map = *self
                    .transforms
                    .get(layer as usize)
                    .ok_or("D3D9 sprite layer outside atlas")?;
                for v in &mut vertices {
                    v.uv = map.map(v.uv);
                }
                self.groups[(bucket * pages + map.page) * 2 + opaque].extend_from_slice(&vertices);
            } else {
                atlas::sprite_quad(layout, layer, &vertices, |page, poly| {
                    atlas::quads(poly, &mut self.groups[(bucket * pages + page) * 2 + opaque]);
                })
                .map_err(|e| e.to_string())?;
            }
        }
        let solid_start = trial
            .filter(|_| !mesh.solid.is_empty())
            .map(|_| Instant::now());
        let copy_bounds = self.software_vertices && trial.is_some_and(|run| run.copy_bounds);
        let vertices = &mut self.vertices;
        vertices.clear();
        vertices.reserve(mesh.solid.len() + mesh.translucent.len());
        let offset = section_offset(key);
        let mut solid_bounds =
            (self.software_vertices && !mesh.solid.is_empty()).then(|| Box::new([EMPTY_BOUNDS; 7]));
        let mut solid_clusters = Vec::new();
        let mut solid = Vec::new();
        let fused = trial.is_some_and(|r| r.optimized);
        let mut edge_boxes = dx::SolidEdges::default();
        let mut solid_len = 0;
        for (i, part) in self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.is_empty())
        {
            let page = i / 2 % pages;
            let bucket = i / (2 * pages);
            let start = solid_clusters.len() as u16;
            let first = solid_len;
            solid_len += part.len();
            let mut face_bands = dx::SolidFaceBands::default();
            let mut edge_groups = dx::EdgeGroups::default();
            if fused {
                // Face/edge tests need section-local positions. Use the source
                // group while it is hot, then translate once on the copy out.
                if self.software_vertices {
                    if thresholds.is_some() {
                        face_bands = dx::SolidFaceBands::build(bucket as u8, part);
                    }
                    edge_groups = if copy_bounds {
                        edge_boxes.append_fast(part)
                    } else {
                        edge_boxes.append(part)
                    };
                }
                if !copy_bounds {
                    vertices.extend(part.iter().copied().map(|mut v| {
                        v.pos = (Vec3::from_array(v.pos) + offset).to_array();
                        v
                    }));
                }
            }
            if let Some(bounds) = &mut solid_bounds {
                let part = if fused && !copy_bounds {
                    &vertices[first..]
                } else {
                    &part[..]
                };
                let measure = |v: &[dx::Vertex]| {
                    if fused {
                        translated_bounds(v)
                    } else {
                        position_bounds(v, offset)
                    }
                };
                let width = cluster_vertices(part.len() as u32) as usize;
                let end = solid_clusters.len() + part.len().div_ceil(width);
                if end <= MAX_SOLID_CLUSTERS {
                    if copy_bounds {
                        // Reserve all coarse ranges before assigning any fine ones.
                        solid_clusters.resize(end, EMPTY_BOUNDS);
                    } else {
                        for cluster in part.chunks(width) {
                            let cluster = measure(cluster);
                            include_bounds(&mut bounds[bucket], cluster);
                            solid_clusters.push(cluster);
                        }
                    }
                } else if !copy_bounds {
                    include_bounds(&mut bounds[bucket], measure(part));
                }
            }
            let source = thresholds.map_or(0..mesh.solid.len() as u32 / 4, |ends| {
                if bucket == 0 {
                    0..ends[0]
                } else {
                    ends[bucket - 1]..ends[bucket]
                }
            });
            solid.push(Packet {
                page,
                opaque: i % 2 != 0,
                first: first as u32,
                count: part.len() as u32,
                source,
                bucket: bucket as u8,
                clusters: start..solid_clusters.len() as u16,
                fine_clusters: 0..0,
                edge_groups,
                face_bands,
            });
            if !fused {
                vertices.extend_from_slice(part);
            }
        }

        if self.software_vertices {
            if !fused {
                for packet in &mut solid {
                    let first = packet.first as usize;
                    let slice = &vertices[first..first + packet.count as usize];
                    if thresholds.is_some() {
                        packet.face_bands = dx::SolidFaceBands::build(packet.bucket, slice);
                    }
                    packet.edge_groups = edge_boxes.append(slice);
                }
            }
            // Fine boxes use the remaining section budget and follow vertex order.
            for packet in &mut solid {
                let width = fine_cluster_vertices(packet.count) as usize;
                let count = packet.count as usize;
                let start = solid_clusters.len();
                let end = start + count.div_ceil(width);
                let fine =
                    !packet.clusters.is_empty() && count > width && end <= MAX_SOLID_CLUSTERS;
                if copy_bounds {
                    if fine {
                        solid_clusters.resize(end, EMPTY_BOUNDS);
                        packet.fine_clusters = start as u16..end as u16;
                    }
                    let bucket = usize::from(packet.bucket);
                    let group = (bucket * pages + packet.page) * 2 + usize::from(packet.opaque);
                    let (prefix, detail) = solid_clusters.split_at_mut(start);
                    let coarse =
                        &mut prefix[packet.clusters.start as usize..packet.clusters.end as usize];
                    debug_assert_eq!(vertices.len(), packet.first as usize);
                    let bounds = &mut solid_bounds.as_mut().expect("nonempty SWVP solid")[bucket];
                    copy_with_bounds(
                        &self.groups[group],
                        offset,
                        vertices,
                        bounds,
                        coarse,
                        detail,
                    );
                    continue;
                }
                if !fine {
                    continue;
                }
                let first = packet.first as usize;
                solid_clusters.extend(vertices[first..first + count].chunks(width).map(|part| {
                    if fused {
                        translated_bounds(part)
                    } else {
                        position_bounds(part, offset)
                    }
                }));
                packet.fine_clusters = start as u16..solid_clusters.len() as u16;
            }
        }
        debug_assert_eq!(vertices.len(), solid_len);
        let translate_from = if fused { solid_len } else { 0 };
        let solid_build_time = solid_start.map_or(Duration::ZERO, |t| t.elapsed());
        for group in &mut self.groups {
            group.clear();
        }
        let quads = mesh.translucent.as_chunks::<4>().0;
        for input in quads {
            let layer = u32::from(input[0].layer & !crate::mesher::OPAQUE_LAYER);
            let mut quad = terrain_quad(input);
            if input
                .iter()
                .all(|v| v.uv.iter().all(|&u| u <= crate::mesher::UV_STEPS as u16))
                // A quad collapsed at UV=1 wraps in the general path; keep that behavior.
                && input.iter().any(|v| v.uv.iter().all(|&u| u < crate::mesher::UV_STEPS as u16))
            {
                let map = *self
                    .transforms
                    .get(layer as usize)
                    .ok_or("D3D9 sprite layer outside atlas")?;
                for v in &mut quad {
                    v.uv = map.map(v.uv);
                }
                self.groups[map.page].extend_from_slice(&quad);
            } else {
                atlas::sprite_quad(layout, layer, &quad, |page, poly| {
                    atlas::quads(poly, &mut self.groups[page]);
                })
                .map_err(|e| e.to_string())?;
            }
        }
        let translucent = if quads.is_empty() {
            None
        } else if self.software_vertices {
            Some(Box::new(dx::AlphaPlan::build_for_view(
                &self.groups[..pages],
                vertices,
            )?))
        } else {
            let builder = self.alpha_builder.get_or_insert_with(Default::default);
            Some(Box::new(builder.prepare(
                &self.groups[..pages],
                vertices,
                previous,
            )?))
        };
        for v in &mut vertices[translate_from..] {
            for axis in 0..3 {
                v.pos[axis] += offset[axis];
            }
        }
        phases.lap("d3d9_mesh_atlas");
        let hw = hardware && !self.software_vertices;
        let gpu = if hw {
            dx::EncodedVertices::pack_terrain(vertices)
        } else {
            dx::EncodedVertices::new(vertices, hardware)
        };
        phases.lap("d3d9_mesh_pack");
        let started = trial.map(|_| Instant::now());
        let (gpu, shadow) = self.make_shadow(gpu, defer_shadow, hw, trial);
        let shadow_time = started.map_or(Duration::ZERO, |t| t.elapsed());
        let shadow = Arc::new(shadow);
        phases.lap("d3d9_mesh_shadow");
        Ok(Converted {
            solid,
            solid_bounds,
            solid_clusters: solid_clusters.into_boxed_slice(),
            edge_boxes,
            translucent,
            shadow,
            shadow_time,
            solid_build_time,
            attempted_retention: fused,
            sides,
            blocks: mesh.block_entities.clone(),
            bounds: mesh.bounds,
            visibility: mesh.visibility,
            gpu,
        })
    }
    fn make_shadow(
        &mut self,
        gpu: dx::EncodedVertices,
        defer_shadow: bool,
        hw: bool,
        trial: Option<&chunks::Run>,
    ) -> (Upload, dx::MeshData) {
        let gpu = if let Some(budget) = trial
            .filter(|run| run.optimized)
            .map(|run| run.budget.as_ref())
        {
            match dx::MeshData::try_retain(gpu, budget) {
                Ok((shared, shadow)) => return (Upload::Shared(shared), shadow),
                Err(gpu) => gpu,
            }
        } else {
            gpu
        };
        if defer_shadow && hw {
            let gpu = Arc::new(gpu);
            let shadow = dx::MeshData::pending_shared(gpu.clone());
            (Upload::Shared(gpu), shadow)
        } else {
            let shadow = if defer_shadow {
                dx::MeshData::pending(&gpu)
            } else {
                dx::MeshData::from_encoded(&gpu, &mut self.shadow)
            };
            (Upload::Owned(gpu), shadow)
        }
    }
    pub(super) fn compress(&mut self, source: &dx::MeshData) -> Option<dx::MeshData> {
        if source.retained() {
            source.compress_retained(&mut self.shadow)
        } else {
            source.compress_pending(&mut self.shadow)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_cluster_bounds_match_local_bounds_and_reject_bad_positions() {
        let offset = section_offset((-1, 2, -3));
        for x in [0.125, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut vertices = [-1.0, x, 16.25].map(|x| dx::Vertex {
                pos: [x, x + 1.0, -x],
                uv: [0.0; 2],
                color: 0,
                light: [0.0; 2],
            });
            let expected = position_bounds(&vertices, offset);
            for v in &mut vertices {
                v.pos = (Vec3::from_array(v.pos) + offset).to_array();
            }
            let actual = translated_bounds(&vertices);
            if x.is_finite() {
                assert_eq!(actual, expected);
            } else {
                assert!(actual.iter().all(|v| v.is_nan_mask().all()));
            }
        }
    }

    #[test]
    fn copied_vertices_and_both_levels_match_independent_scans() {
        let offset = section_offset((-1, 2, -3));
        let check = |a: Bounds, b: Bounds| {
            for (x, y) in a.into_iter().zip(b) {
                assert!(x == y || (x.is_nan_mask().all() && y.is_nan_mask().all()));
            }
        };
        // At 2052 vertices coarse width is 260 and fine is 128.
        // A NaN in the crossing box must only poison matching ranges.
        for n in [4, 128, 132, 256, 260, 2048, 2052, 4164] {
            let mut part: Vec<_> = (0..n)
                .map(|i| dx::Vertex {
                    pos: [(i % 77) as f32 * 0.125, -(i as f32), (i % 13) as f32],
                    uv: [0.125, 0.5],
                    color: i as u32,
                    light: [0.5, 0.625],
                })
                .collect();
            let cw = cluster_vertices(n as u32) as usize;
            let fw = fine_cluster_vertices(n as u32) as usize;
            for invalid in [false, true] {
                if invalid {
                    part[(cw + 1).min(n - 1)].pos[2] = f32::NAN;
                }
                for levels in 0..=2 {
                    let mut out = Vec::new();
                    let mut bucket = EMPTY_BOUNDS;
                    let mut coarse =
                        vec![EMPTY_BOUNDS; if levels > 0 { n.div_ceil(cw) } else { 0 }];
                    let mut fine = vec![
                        EMPTY_BOUNDS;
                        if levels > 1 && n > fw {
                            n.div_ceil(fw)
                        } else {
                            0
                        }
                    ];
                    copy_with_bounds(&part, offset, &mut out, &mut bucket, &mut coarse, &mut fine);
                    assert_eq!(out.len(), n);
                    for (src, dst) in part.iter().zip(&out) {
                        let pos = (Vec3::from_array(src.pos) + offset).to_array();
                        assert_eq!(pos.map(f32::to_bits), dst.pos.map(f32::to_bits));
                        assert_eq!(
                            (src.color, src.uv, src.light),
                            (dst.color, dst.uv, dst.light)
                        );
                    }
                    check(bucket, translated_bounds(&out));
                    for (slots, width) in [(&coarse, cw), (&fine, fw)] {
                        for (&bounds, chunk) in slots.iter().zip(out.chunks(width)) {
                            check(bounds, translated_bounds(chunk));
                        }
                    }
                }
            }
        }
    }
}
