//! Atlas conversion and shadow encoding shared by synchronous edits and the bounded worker.
use super::*;
mod honey;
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

fn include_bounds(bounds: &mut Bounds, [lo, hi]: Bounds) {
    if lo.is_finite() && !bounds[0].x.is_nan() {
        bounds[0] = bounds[0].min(lo);
        bounds[1] = bounds[1].max(hi);
    } else {
        *bounds = [Vec3::splat(f32::NAN); 2];
    }
}
#[derive(Default)]
pub(in super::super) struct Scratch {
    groups: Vec<Vec<dx::Vertex>>,
    vertices: Vec<dx::Vertex>,
    shadow: Vec<u8>,
    transforms: Vec<dx::AtlasUv>,
    alpha_builder: Option<dx::AlphaBuilder>,
    pub(in super::super) solid_mode: Arc<std::sync::atomic::AtomicU8>,
    pub(in super::super) ts_mode: Arc<std::sync::atomic::AtomicU8>,
    honey: Option<honey::Layers>,
    software_vertices: bool,
}
pub(in super::super) struct AlphaCost {
    pub elapsed: Duration,
    pub checked: bool,
    pub reused: bool,
    pub quads: u64,
}

// Sharing is only used for deferred shadow compression in the transfer
// path. The other paths keep their original ownership.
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
    pub pack_time: Option<Duration>,
    pub fast_pack: bool,
    pub alpha_cost: Option<AlphaCost>,
    pub modes: [u8; 2],
    pub solid: Vec<Packet>,
    pub solid_bounds: Option<Box<SolidBounds>>,
    pub edge_boxes: dx::SolidEdges,
    pub solid_clusters: Box<[Bounds]>,
    pub translucent: Alpha,
    pub shadow: Arc<dx::MeshData>,
    pub sides: crate::mesher::Sides,
    pub blocks: Vec<([i32; 3], u32)>,
    pub bounds: Option<[Vec3; 2]>,
    pub visibility: u64,
    pub(super) gpu: Upload,
}
impl Scratch {
    pub(in super::super) fn new(
        honey: Option<[u16; 3]>,
        software_vertices: bool,
        ts_mode: Arc<std::sync::atomic::AtomicU8>,
        solid_mode: Arc<std::sync::atomic::AtomicU8>,
    ) -> Self {
        Self {
            ts_mode,
            solid_mode,
            honey: honey.map(honey::Layers),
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
    pub fn prepare(
        &mut self,
        layout: &dx::AtlasSet,
        key: SectionKey,
        mesh: &SectionMesh,
        hardware: bool,
        defer_shadow: bool,
        previous: Option<&mut dx::AlphaPlan>,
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
        let vertices = &mut self.vertices;
        vertices.clear();
        vertices.reserve(mesh.solid.len() + mesh.translucent.len());
        let offset = section_offset(key);
        let solid_mode = dx::SolidMode::load(&self.solid_mode).mesh_layout();
        let clip_clusters = solid_mode.clips_clusters(self.software_vertices);
        let mut solid_bounds =
            (clip_clusters && !mesh.solid.is_empty()).then(|| Box::new([EMPTY_BOUNDS; 7]));
        let mut solid_clusters = Vec::new();
        let mut solid = Vec::new();
        let build_faces = thresholds.is_some() && solid_mode.uses_face_bands();
        for (i, part) in self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.is_empty())
        {
            let page = i / 2 % pages;
            let bucket = i / (2 * pages);
            let start = solid_clusters.len() as u16;
            if let Some(bounds) = &mut solid_bounds {
                let width = cluster_vertices(part.len() as u32) as usize;
                if solid_clusters.len() + part.len().div_ceil(width) <= MAX_SOLID_CLUSTERS {
                    for cluster in part.chunks(width) {
                        let cluster = position_bounds(cluster, offset);
                        include_bounds(&mut bounds[bucket], cluster);
                        solid_clusters.push(cluster);
                    }
                } else {
                    include_bounds(&mut bounds[bucket], position_bounds(part, offset));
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
                first: vertices.len() as u32,
                count: part.len() as u32,
                source,
                bucket: bucket as u8,
                clusters: start..solid_clusters.len() as u16,
                fine_clusters: 0..0,
                edge_groups: Default::default(),
                face_bands: Default::default(),
            });
            vertices.extend_from_slice(part);
        }
        if build_faces && !solid.is_empty() {
            let _span = crate::spans::guard("d3d9_solid_face_index");
            for packet in &mut solid {
                let first = packet.first as usize;
                packet.face_bands = dx::SolidFaceBands::build_with_gaps(
                    packet.bucket,
                    &vertices[first..first + packet.count as usize],
                    solid_mode == dx::SolidMode::Interior,
                );
            }
        }
        let mut edge_boxes = dx::SolidEdges::default();
        if solid_mode.uses_edge_index() && !solid.is_empty() {
            let _span = crate::spans::guard("d3d9_solid_edge_index");
            for packet in &mut solid {
                let first = packet.first as usize;
                packet.edge_groups = edge_boxes.append_groups(
                    &vertices[first..first + packet.count as usize],
                    solid_mode.builds_detail(),
                );
            }
        }
        if clip_clusters {
            // Fine boxes use the remaining section budget and follow vertex order.
            for packet in &mut solid {
                let width = fine_cluster_vertices(packet.count) as usize;
                let count = packet.count as usize;
                let start = solid_clusters.len();
                if packet.clusters.is_empty()
                    || count <= width
                    || start + count.div_ceil(width) > MAX_SOLID_CLUSTERS
                {
                    continue;
                }
                let first = packet.first as usize;
                solid_clusters.extend(
                    vertices[first..first + count]
                        .chunks(width)
                        .map(|part| position_bounds(part, offset)),
                );
                packet.fine_clusters = start as u16..solid_clusters.len() as u16;
            }
        }
        for group in &mut self.groups {
            group.clear();
        }
        let mut append_translucent = |input: &[TerrainVertex; 4]| {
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
            Ok::<_, String>(())
        };
        let quads = mesh.translucent.as_chunks::<4>().0;
        let ts_mode = self.ts_mode.load(std::sync::atomic::Ordering::Relaxed);
        let pages_only = ts_mode == dx::TsMode::Pages as u8;
        if pages_only && let Some(honey) = self.honey {
            honey.in_draw_order(quads, append_translucent)?;
        } else {
            for input in quads {
                append_translucent(input)?;
            }
        }
        // Same outer timer in A/B/C/D. Include validation and copying the new
        // vertex payload on hits, exclude the common texture mapping above.
        // SWVP keeps its clip index. Include construction in the outer
        // duration and retain the order/clip split for inventory snapshots.
        let timed = !quads.is_empty() && crate::spans::recording_here();
        let checked = previous
            .as_ref()
            .is_some_and(|plan| plan.replay_bytes() != 0);
        let mut reused = false;
        let packed_from = vertices.len();
        let start = timed.then(Instant::now);
        let mut translucent = if quads.is_empty() {
            Alpha::Empty
        } else if pages_only {
            Alpha::Pages(Box::new((
                dx::append_texture_pages(&self.groups[..pages], vertices)?,
                Default::default(),
            )))
        } else if !self.software_vertices && dx::TsMode::replays(ts_mode) {
            let (plan, hit) = self
                .alpha_builder
                .get_or_insert_with(Default::default)
                .prepare(&self.groups[..pages], vertices, previous)?;
            reused = hit;
            Alpha::Spatial(Box::new(plan))
        } else if timed && ts_mode == dx::TsMode::Spatial as u8 {
            // One clock pair in every HWVP arm. The inventory below can
            // use the same measurement instead of nesting another timer.
            Alpha::Spatial(Box::new(dx::AlphaPlan::build(
                &self.groups[..pages],
                vertices,
            )?))
        } else {
            let plan = dx::AlphaPlan::build_measured(
                &self.groups[..pages],
                vertices,
                ts_mode == dx::TsMode::ViewTrim as u8,
                crate::spans::recording_here(),
            )?;
            Alpha::Spatial(Box::new(plan))
        };
        let alpha_cost = start.map(|start| AlphaCost {
            elapsed: start.elapsed(),
            checked,
            reused,
            quads: ((vertices.len() - packed_from) / 4) as u64,
        });
        if let (Some(cost), Alpha::Spatial(plan)) = (&alpha_cost, &mut translucent) {
            plan.build_times
                .get_or_insert([cost.elapsed, Duration::ZERO]);
        }
        for v in vertices.iter_mut() {
            for axis in 0..3 {
                v.pos[axis] += offset[axis];
            }
        }
        phases.lap("d3d9_mesh_atlas");
        let hw = hardware && !self.software_vertices;
        let fast_pack = hw && dx::TsMode::repacks(ts_mode);
        let pack_start = crate::spans::recording_here().then(Instant::now);
        let gpu = if fast_pack {
            dx::EncodedVertices::pack_terrain(vertices)
        } else {
            dx::EncodedVertices::new(vertices, hardware)
        };
        let pack_time = pack_start.map(|t| t.elapsed());
        phases.lap("d3d9_mesh_pack");
        let (gpu, shadow) = if defer_shadow && hw && ts_mode == dx::TsMode::Transfer as u8 {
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
        };
        let shadow = Arc::new(shadow);
        phases.lap("d3d9_mesh_shadow");
        Ok(Converted {
            pack_time,
            fast_pack,
            alpha_cost,
            modes: [ts_mode, solid_mode as u8],
            solid,
            solid_bounds,
            solid_clusters: solid_clusters.into_boxed_slice(),
            edge_boxes,
            translucent,
            shadow,
            sides,
            blocks: mesh.block_entities.clone(),
            bounds: mesh.bounds,
            visibility: mesh.visibility,
            gpu,
        })
    }
    pub(super) fn compress(&mut self, source: &dx::MeshData) -> Option<dx::MeshData> {
        source.compress_pending(&mut self.shadow)
    }
}
