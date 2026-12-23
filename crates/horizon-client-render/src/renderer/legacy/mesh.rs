use super::*;
mod arrival;
mod compact;
pub(super) mod convert;
mod shadows;
mod upload;
#[cfg(feature = "legacy-d3d9-dev")]
pub(super) mod visible_pack;
pub(super) use compact::Compactor;
pub(super) struct Packet {
    pub page: usize,
    pub opaque: bool,
    pub first: u32,
    pub count: u32,
    pub source: Range<u32>,
    pub bucket: u8,
    pub clusters: Range<u16>,
    pub fine_clusters: Range<u16>,
    pub edge_groups: dx::EdgeGroups,
    pub face_bands: dx::SolidFaceBands,
}
pub(super) type Bounds = [Vec3; 2];
pub(super) type SolidBounds = [Bounds; 7];
pub(super) const MAX_SOLID_CLUSTERS: usize = 128;

pub(super) fn cluster_vertices(count: u32) -> u32 {
    // At most eight clusters in one packet, each ending on a quad boundary.
    (count / 4).div_ceil(8).max(64) * 4
}

pub(super) fn fine_cluster_vertices(count: u32) -> u32 {
    // Half the coarse width, rounded down to a full quad.
    cluster_vertices(count) / 8 * 4
}

#[derive(Default)]
pub(super) enum Alpha {
    #[default]
    Empty,
    Pages(Box<(Vec<dx::TextureRange>, std::cell::RefCell<dx::PageOrder>)>),
    Spatial(Box<dx::AlphaPlan>),
}
impl Alpha {
    pub fn bytes(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Pages(p) => {
                size_of_val(p.as_ref())
                    + p.0.capacity() * size_of::<dx::TextureRange>()
                    + p.1.borrow().bytes()
            }
            Self::Spatial(plan) => size_of_val(plan.as_ref()) + plan.bytes(),
        }
    }
}
pub(super) struct Section {
    pub modes: [u8; 2],
    pub solid: Vec<Packet>,
    pub solid_bounds: Option<Box<SolidBounds>>,
    pub edge_boxes: dx::SolidEdges,
    pub solid_clusters: Box<[Bounds]>,
    pub translucent: Alpha,
    pub vertices: Arc<dx::MeshData>,
    pub gpu: Vec<GpuSlice>,
    pub retry_after: u64,
    pub sides: crate::mesher::Sides,
    pub blocks: Vec<([i32; 3], u32)>,
    pub revision: u64,
    block_entity_revision: u64,
    pub bytes: u64,
}
impl Renderer {
    pub fn ts_uploads_ready(&self) -> bool {
        self.pending_sections.is_empty()
    }
    /// Snapshot after warmup. Include worker-built plans only after installation.
    pub fn ts_plan_inventory(&self) -> (usize, usize, Duration, Duration) {
        let (mut bytes, mut timed, mut order, mut clip) = (0, 0, Duration::ZERO, Duration::ZERO);
        for (_, section) in self.sections.iter() {
            if let Alpha::Spatial(plan) = &section.translucent {
                bytes += plan.clip_bytes();
                if let Some([a, b]) = plan.build_times {
                    timed += 1;
                    order += a;
                    clip += b;
                }
            }
        }
        (bytes, timed, order, clip)
    }

    pub fn take_ts_timing(&mut self, enable: bool) -> dx::TsTiming {
        std::mem::replace(&mut self.ts_timing, enable.then(dx::TsTiming::default))
            .unwrap_or_default()
    }

    pub fn ts_workload(&self) -> [u64; 4] {
        self.translucent_stats
    }

    pub fn set_solid_mode(&mut self, mode: dx::SolidMode) -> bool {
        let previous = self
            .convert_scratch
            .solid_mode
            .swap(mode as u8, std::sync::atomic::Ordering::Relaxed);
        if previous == mode as u8 {
            return false;
        }
        self.solid_cache.invalidate();
        if previous == dx::SolidMode::DrawFog as u8 {
            for batch in self.solid_batches.values_mut() {
                batch.fog_bounds = None;
            }
        }
        true
    }

    pub fn solid_face_bytes(&self) -> usize {
        self.sections
            .values()
            .flat_map(|s| &s.solid)
            .map(|p| p.face_bands.bytes())
            .sum()
    }
    pub fn supports_solid_faces(&self) -> bool {
        self.device.caps.software_vertices && self.sides
    }

    pub fn solid_edge_bytes(&self) -> usize {
        self.sections.values().map(|s| s.edge_boxes.bytes()).sum()
    }

    pub fn solid_detail_bytes(&self) -> usize {
        self.sections
            .values()
            .map(|s| s.edge_boxes.detail_bytes())
            .sum()
    }

    /// Counters from the just rendered frame, without walking any mesh data.
    pub fn solid_motion_workload(&self) -> [u64; 4] {
        [
            u64::from(self.solid_reused),
            u64::from(self.uncached_mesh_bytes != 0),
            self.device.mesh_uploads,
            self.solid_fog_changed[0],
        ]
    }

    pub fn solid_detail_workload(&self) -> [u64; 5] {
        [
            self.solid_cache.detail_tests,
            self.solid_cache.detail_trimmed,
            self.solid_cache.gap_tests,
            self.solid_cache.interior_trimmed,
            u64::from(self.solid_cache.direct),
        ]
    }

    /// Capture terrain inputs before later passes can replace the device's fog state.
    pub fn dx9_profile_graphics(&self) -> String {
        use std::fmt::Write;
        let mut msg = format!(
            "size={}x{} world_scale={} color_bits={} software_vp={} sides={} fog_variants={}",
            self.config.width,
            self.config.height,
            self.world_scale,
            self.device.caps.color_bits,
            self.device.caps.software_vertices,
            self.sides,
            self.device.fog_variant_mask()
        );
        write!(
            msg,
            " gpu_vendor={:#06x} gpu_device={:#06x} {}",
            self.device.caps.vendor,
            self.device.caps.device,
            self.device.presentation_info()
        )
        .unwrap();
        if let Some(fog) = self.last_terrain_fog {
            write!(msg, " fog_distance_start={} fog_distance_end={} fog_env_start={} fog_env_end={} fog_alpha={}",
                fog.distance[0], fog.distance[1], fog.environment[0], fog.environment[1], fog.color[3]).unwrap();
        }
        msg
    }

    pub fn solid_fog_workload(&self) -> [u64; 5] {
        let mut eligible = [0, 0];
        let mut bytes = 0;
        for ((_, _, _, program), batch) in &self.solid_batches {
            bytes += batch.fog_bounds.as_ref().map_or(0, |f| f.bytes()) as u64;
            if program.position() {
                eligible[0] += batch.next.len() as u64;
                eligible[1] += batch.next.iter().map(|&(_, n)| u64::from(n)).sum::<u64>();
            }
        }
        let [draws, vertices] = self.solid_fog_changed;
        [eligible[0], eligible[1], draws, vertices, bytes]
    }

    pub fn solid_workload(&self) -> [u64; 10] {
        // Queried only on trial snapshots. Count final ranges after gap coalescing.
        let vertices = self
            .solid_batches
            .values()
            .flat_map(|b| &b.next)
            .map(|&(_, count)| u64::from(count))
            .sum();
        [
            self.solid_draws,
            vertices,
            self.solid_cache.face_trimmed,
            self.uncached_mesh_bytes,
            self.solid_cache.interior_trimmed,
            self.solid_batches
                .values()
                .map(|b| b.bridged_vertices)
                .sum(),
            self.solid_cache.edge_trimmed,
            self.solid_cache.edge_tests,
            self.solid_cache.parent_tests,
            self.solid_cache.contained_packets,
        ]
    }

    pub fn set_ts_mode(&mut self, mode: dx::TsMode) -> bool {
        self.convert_scratch
            .ts_mode
            .swap(mode as u8, std::sync::atomic::Ordering::Relaxed)
            != mode as u8
    }
}
impl Section {
    fn invalidate_block_entity(&mut self, pos: [i32; 3], revision: u64) {
        self.blocks.retain(|(at, _)| *at != pos);
        self.block_entity_revision = revision;
    }

    pub(super) fn candidate_slices(&self, vertices: Range<u32>) -> &[GpuSlice] {
        if self.gpu.len() <= 2 {
            return &self.gpu;
        }
        // Arrival, demand upload and compaction all keep the source slices sorted.
        let start = self.gpu.partition_point(|s| s.source.end <= vertices.start);
        let slices = &self.gpu[start..];
        let end = slices.partition_point(|s| s.source.start < vertices.end);
        &slices[..end]
    }
}
pub(super) type RegionKey = (i32, i32, i32);
pub(super) struct GpuSlice {
    pub arena: u64,
    pub first: u32,
    pub source: Range<u32>,
}
pub(super) struct Arena {
    pub mesh: dx::Mesh,
    pub region: RegionKey,
    pub live: u32,
    pub last_used: u64,
    pub sections: Vec<SectionKey>,
    pub material_packed: bool,
}
pub(super) fn region_key(key: SectionKey) -> RegionKey {
    (
        key.0.div_euclid(8),
        key.1.div_euclid(8),
        key.2.div_euclid(8),
    )
}
pub(super) fn section_offset(key: SectionKey) -> Vec3 {
    Vec3::new(
        (key.0.rem_euclid(8) * 16) as f32,
        (key.1.rem_euclid(8) * 16) as f32,
        (key.2.rem_euclid(8) * 16) as f32,
    )
}
pub(super) fn region_origin(region: RegionKey, layout: ColumnLayout, camera: DVec3) -> Vec3 {
    (DVec3::new(
        f64::from(region.0) * 128.0,
        f64::from(region.1) * 128.0 + f64::from(layout.min_y()),
        f64::from(region.2) * 128.0,
    ) - camera)
        .as_vec3()
}
struct PendingArena {
    region: RegionKey,
    encoding: dx::VertexEncoding,
    vertices: dx::EncodedVertices,
    sections: Vec<SectionKey>,
}
#[derive(Default)]
pub(super) struct DrawBatch {
    pub next: Vec<(u32, u32)>,
    pub fog_bounds: Option<Box<dx::SolidFogRanges>>,
    clipped: Vec<ClippedRange>,
    bridged_vertices: u64,
    ranges: Vec<(u32, u32)>,
    indices: Option<dx::Indices>,
    dense_attempted: bool,
    dense_savings: dx::IndexSavings,
    #[cfg(feature = "legacy-d3d9-dev")]
    gap_draws_added: u32,
    #[cfg(feature = "legacy-d3d9-dev")]
    gap_vertices_removed: u32,
}
struct ClippedRange {
    full: Range<u32>,
    kept: Range<u32>,
}

impl DrawBatch {
    pub fn start_plan(&mut self) {
        self.next.clear();
        if let Some(fog) = &mut self.fog_bounds {
            fog.clear();
        }
        self.bridged_vertices = 0;
        self.clipped.clear();
        #[cfg(feature = "legacy-d3d9-dev")]
        {
            self.gap_draws_added = 0;
            self.gap_vertices_removed = 0;
        }
    }

    pub fn add_fog_bounds(
        &mut self,
        section: &Section,
        packet: &Packet,
        source: Range<u32>,
        gpu_first: u32,
    ) {
        let fog = self.fog_bounds.get_or_insert_with(Box::default);
        let (clusters, width) = if packet.fine_clusters.is_empty() {
            (&packet.clusters, cluster_vertices(packet.count))
        } else {
            (&packet.fine_clusters, fine_cluster_vertices(packet.count))
        };
        if clusters.is_empty() {
            if let Some(buckets) = &section.solid_bounds {
                fog.add(
                    gpu_first..gpu_first + source.len() as u32,
                    buckets[packet.bucket as usize],
                );
            }
            return;
        }
        fog.add_clusters(
            source.start - packet.first..source.end - packet.first,
            gpu_first,
            width,
            &section.solid_clusters[usize::from(clusters.start)..usize::from(clusters.end)],
        );
    }

    pub fn append(&mut self, first: u32, count: u32) {
        if let Some(last) = self.next.last_mut()
            && last.0 + last.1 == first
        {
            last.1 += count;
        } else {
            self.next.push((first, count));
        }
    }
    pub fn append_clipped(&mut self, full: Range<u32>, keep: Range<u32>) {
        let kept = full.start.max(keep.start)..full.end.min(keep.end);
        self.clipped.push(ClippedRange { full, kept });
    }
    pub fn finish_plan(&mut self, min_gap: Option<u32>) {
        if !self.clipped.is_empty() {
            // Visible sections arrive in camera order. Find the contiguous
            // draws in arena order before trimming either end of each draw.
            self.clipped.sort_unstable_by_key(|part| part.full.start);
            let mut kept = 0..0;
            let mut end = 0;
            for part in self.clipped.drain(..) {
                let adjacent = part.full.start == end;
                // This interval is in an originally contiguous draw. Every
                // vertex in it came from the omitted ends or fully clipped
                // packets. Keep the surviving quads in their arena order.
                let split = adjacent
                    && !kept.is_empty()
                    && !part.kept.is_empty()
                    && min_gap.is_some_and(|min| part.kept.start.saturating_sub(kept.end) >= min);
                if !adjacent || split {
                    if !kept.is_empty() {
                        self.next.push((kept.start, kept.end - kept.start));
                    }
                    #[cfg(feature = "legacy-d3d9-dev")]
                    if split {
                        self.gap_draws_added += 1;
                        self.gap_vertices_removed += part.kept.start - kept.end;
                    }
                    kept = 0..0;
                }
                end = part.full.end;
                if !part.kept.is_empty() {
                    if kept.is_empty() {
                        kept.start = part.kept.start;
                    } else {
                        self.bridged_vertices +=
                            u64::from(part.kept.start.saturating_sub(kept.end));
                    }
                    kept.end = part.kept.end;
                }
            }
            if !kept.is_empty() {
                self.next.push((kept.start, kept.end - kept.start));
            }
            return;
        }
        // Canonical ranges keep camera motion from rewriting the IB.
        self.next.sort_unstable();
        let mut used = 0;
        for i in 0..self.next.len() {
            let (first, count) = self.next[i];
            if used > 0 && self.next[used - 1].0 + self.next[used - 1].1 == first {
                self.next[used - 1].1 += count;
            } else {
                self.next[used] = (first, count);
                used += 1;
            }
        }
        self.next.truncate(used);
    }
    pub fn bytes(&self) -> usize {
        (self.next.capacity() + self.ranges.capacity()) * size_of::<(u32, u32)>()
            + self.clipped.capacity() * size_of::<ClippedRange>()
            + self.fog_bounds.as_ref().map_or(0, |fog| fog.bytes())
            + self.indices.as_ref().map_or(0, dx::Indices::cpu_bytes)
    }
    pub fn gpu_bytes(&self) -> u64 {
        self.indices.as_ref().map_or(0, dx::Indices::bytes)
    }
    pub fn cached_bytes(&self) -> u64 {
        self.indices
            .as_ref()
            .map_or(0, |indices| indices.bytes() + indices.cpu_bytes() as u64)
    }
    #[cfg(feature = "legacy-d3d9-dev")]
    pub fn profile_gaps(&self, device: &mut dx::Device) {
        if self.gap_draws_added != 0 {
            device.profile_solid_gaps(self.gap_draws_added, self.gap_vertices_removed);
        }
    }
    pub fn release_indices(&mut self) {
        self.indices = None;
        self.ranges.clear();
        self.dense_attempted = false;
    }
    fn prepare_dense_indices(
        &mut self,
        device: &mut dx::Device,
        scratch: &mut dx::IndexBatch,
        byte_limit: u64,
    ) -> Result<()> {
        if self.ranges != self.next {
            self.release_indices();
            // Observe the same canonical ranges again before uploading an IB.
            if self.next.len() >= 4 {
                self.ranges.clone_from(&self.next);
            }
        } else if !self.dense_attempted {
            self.dense_attempted = true;
            if let Some(savings) =
                scratch.dense_solid(&self.ranges, device.caps.max_primitive_count, byte_limit)?
            {
                match device.cache_indices(scratch) {
                    Ok(indices) => {
                        self.indices = Some(indices);
                        self.dense_savings = savings;
                    }
                    Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
                    Err(error) => {
                        log::debug!("D3D9 dense solid indices: {error}; using shared quad indices")
                    }
                }
            }
        }
        Ok(())
    }
    pub fn draw(
        &mut self,
        device: &mut dx::Device,
        mesh: &dx::Mesh,
        scratch: &mut dx::IndexBatch,
        unchanged: bool,
        dense_byte_limit: Option<u64>,
    ) -> Result<()> {
        if self.next.is_empty() {
            return Ok(());
        }
        if unchanged && !device.caps.software_vertices {
            if let [(first, count)] = self.next.as_slice() {
                return device.draw(mesh, *first, *count);
            }
            if let Some(indices) = &self.indices {
                return device.draw_cached(mesh, indices);
            }
        }
        if device.caps.software_vertices {
            if let Some(limit) = dense_byte_limit {
                self.prepare_dense_indices(device, scratch, limit)?;
                if let Some(indices) = &self.indices {
                    return device.draw_dense_solid(mesh, indices, self.dense_savings);
                }
            }
            // Keep the transformed range tight when the gaps would cost more VP.
            for &(first, count) in &self.next {
                device.draw(mesh, first, count)?;
            }
            #[cfg(feature = "legacy-d3d9-dev")]
            self.profile_gaps(device);
            return Ok(());
        }
        if self.next.len() == 1 {
            self.indices = None;
            self.ranges.clear();
            let (first, count) = self.next[0];
            return device.draw(mesh, first, count);
        }
        if self.ranges != self.next || self.indices.is_none() {
            scratch.clear();
            for &(first, count) in &self.next {
                scratch.append(first, count)?;
            }
            self.indices = Some(device.cache_indices(scratch)?);
            self.ranges.clone_from(&self.next);
        }
        device.draw_cached(mesh, self.indices.as_ref().unwrap())
    }
}
impl Renderer {
    /// Keep edits responsive while bulk arrivals wait in the game's existing
    /// bounded upload backlog instead of overflowing onto the render thread.
    pub fn urgent_upload(&self, key: SectionKey) -> bool {
        self.sections.contains_key(&key) || self.pending_sections.contains_key(&key)
    }
    pub fn upload_room(&self, key: SectionKey, mesh: &SectionMesh) -> bool {
        self.urgent_upload(key) || self.compactor.as_ref().is_none_or(|w| w.upload_room(mesh))
    }
    pub fn upload(&mut self, key: SectionKey, mesh: &SectionMesh) {
        let _span = crate::spans::guard("d3d9_section_upload");
        let started = Instant::now();
        self.upload_ticket = self.upload_ticket.wrapping_add(1);
        let replace =
            self.sections.contains_key(&key) || self.pending_sections.remove(&key).is_some();
        if !replace
            && self
                .compactor
                .as_ref()
                .is_some_and(|w| w.try_upload(key, self.upload_ticket, mesh))
        {
            self.pending_sections.insert(key, self.upload_ticket);
        } else if let Err(error) = self.upload_section(key, mesh) {
            log::error!("D3D9 section {key:?}: {error}");
            self.pending_error = Some(format!("D3D9 section {key:?}: {error}"));
        }
        self.upload_cpu += started.elapsed();
    }
    /// Move bulk meshes into staging; return synchronous inputs for Streaming::free.
    pub fn upload_owned(
        &mut self,
        key: SectionKey,
        mesh: SectionMesh,
        recycler: crate::streaming::MeshRecycler,
    ) -> Option<SectionMesh> {
        let _span = crate::spans::guard("d3d9_section_upload");
        let started = Instant::now();
        self.upload_ticket = self.upload_ticket.wrapping_add(1);
        let replace =
            self.sections.contains_key(&key) || self.pending_sections.remove(&key).is_some();
        let mesh = if !replace && let Some(worker) = &self.compactor {
            match worker.try_upload_owned(key, self.upload_ticket, mesh, Some(recycler)) {
                None => {
                    self.pending_sections.insert(key, self.upload_ticket);
                    self.upload_cpu += started.elapsed();
                    return None;
                }
                Some(mesh) => mesh,
            }
        } else {
            mesh
        };
        if let Err(error) = self.upload_section(key, &mesh) {
            log::error!("D3D9 section {key:?}: {error}");
            self.pending_error = Some(format!("D3D9 section {key:?}: {error}"));
        }
        self.upload_cpu += started.elapsed();
        Some(mesh)
    }
    pub(super) fn drain_uploads(&mut self) -> Result<()> {
        let _span = crate::spans::guard("d3d9_arrival_uploads");
        let mut batch = dx::UploadBatch::new(self.device.max_vertices())?;
        loop {
            let Some(ready) = self.compactor.as_mut().and_then(Compactor::take_upload) else {
                break;
            };
            if self.pending_sections.get(&ready.key) != Some(&ready.ticket) {
                continue;
            }
            self.pending_sections.remove(&ready.key);
            if let Some(w) = &mut self.terrain_probe {
                w.staged += 1;
                w.queue += ready.queue;
                w.conversion += ready.conversion;
            }
            let queue_ms = ready.queue.as_secs_f64() * 1000.0;
            let conversion_ms = ready.conversion.as_secs_f64() * 1000.0;
            self.stage_profile[0] += 1.0;
            self.stage_profile[1] += queue_ms;
            self.stage_profile[2] = self.stage_profile[2].max(queue_ms);
            self.stage_profile[3] += conversion_ms;
            self.stage_profile[4] = self.stage_profile[4].max(conversion_ms);
            let started = Instant::now();
            let converted = ready
                .result
                .map_err(|e| format!("D3D9 staged section {:?}: {e}", ready.key))?;
            let gpu = self.apply_converted(ready.key, converted);
            self.queue_arrival(&mut batch, ready.key, &gpu)?;
            self.staged_sections += 1;
            self.upload_cpu += started.elapsed();
        }
        let started = Instant::now();
        self.commit_arrivals(batch);
        self.upload_cpu += started.elapsed();
        Ok(())
    }
    fn upload_section(&mut self, key: SectionKey, mesh: &SectionMesh) -> Result<()> {
        if mesh.solid.is_empty() && mesh.translucent.is_empty() && mesh.block_entities.is_empty() {
            self.release_gpu_section(key);
            if let Some(old) = self.sections.remove(&key) {
                self.mesh_bytes -= old.bytes;
                self.decoded_mesh_bytes -=
                    old.vertices.len() as u64 * size_of::<dx::Vertex>() as u64;
            }
            self.sections.insert_empty(key);
            self.occlusion.set(key, mesh.visibility);
            self.revision = self.revision.wrapping_add(1);
            return Ok(());
        }
        let conversion = self.terrain_probe.as_ref().map(|_| Instant::now());
        let mode = self
            .convert_scratch
            .ts_mode
            .load(std::sync::atomic::Ordering::Relaxed);
        // A replacement can take ownership of the old partition only in
        // the same trial arm. Worker jobs always build independently.
        let previous = if !mesh.translucent.is_empty()
            && dx::TsMode::replays(mode)
            && let Some(old) = self.sections.get_mut(&key)
            && old.modes[0] == mode
            && let Alpha::Spatial(plan) = &mut old.translucent
        {
            Some(plan.as_mut())
        } else {
            None
        };
        let ready = self.convert_scratch.prepare(
            &self.sprites.layout,
            key,
            mesh,
            self.device.compact_vertices(),
            self.compactor.is_some(),
            previous,
        )?;
        if let (Some(w), Some(start)) = (&mut self.terrain_probe, conversion) {
            w.synchronous += 1;
            w.sync_conversion += start.elapsed();
            if let Some(elapsed) = ready.pack_time {
                w.pack_sync_ns += elapsed.as_nanos();
                w.pack_sync_calls += 1;
                w.pack_sync_vertices += ready.gpu.len() as u64;
                w.pack_sync_bytes += ready.gpu.bytes().len() as u64;
                // Track only the extra raw copy for pending compression.
                // Compressed data or shared storage does not take that copy.
                if ready.shadow.compression_pending()
                    && matches!(&ready.gpu, convert::Upload::Owned(_))
                {
                    w.shadow_copied += ready.gpu.bytes().len() as u64;
                }
            }
            if let Some(cost) = &ready.alpha_cost {
                w.ts_sync_ns += cost.elapsed.as_nanos();
                w.ts_sync_plans += 1;
            }
        }
        let transfer = ready.modes[0] == dx::TsMode::Transfer as u8
            && self.device.compact_vertices()
            && self.hardware_vp();
        let gpu = self.apply_converted(key, ready);
        if transfer && self.upload_single(key, &gpu) {
            return Ok(());
        }
        let mut batch = dx::UploadBatch::new(self.device.max_vertices())?;
        self.queue_arrival(&mut batch, key, &gpu)?;
        // This batch holds a single synchronous update. Multi-page data
        // cannot use the borrowed single-page path, even if the VB is resident.
        if let Some(w) = &mut self.terrain_probe {
            w.page_copied += batch.bytes();
            if gpu.len() <= self.device.max_vertices() {
                w.page_eligible += batch.bytes();
            }
        }
        self.commit_arrivals(batch);
        Ok(())
    }
    fn apply_converted(
        &mut self,
        key: SectionKey,
        mut ready: convert::Converted,
    ) -> convert::Upload {
        let defer = self.compactor.as_mut().is_some_and(|worker| {
            worker.shadow_queue.cancel(key);
            ready.shadow.compression_pending()
                && worker
                    .shadow_queue
                    .admit(key, ready.shadow.bytes() as usize)
        });
        if ready.shadow.compression_pending() && !defer {
            ready.shadow = Arc::new(self.convert_scratch.compress(&ready.shadow).unwrap());
        }
        let convert::Converted {
            pack_time,
            fast_pack,
            alpha_cost,
            modes,
            solid,
            solid_bounds,
            solid_clusters,
            edge_boxes,
            translucent,
            shadow,
            sides,
            blocks,
            bounds,
            visibility,
            gpu,
        } = ready;
        if let (Some(w), Some(elapsed)) = (&mut self.terrain_probe, pack_time) {
            w.pack_ns += elapsed.as_nanos();
            w.pack_calls += 1;
            w.pack_fast += u64::from(fast_pack);
            w.pack_bytes += gpu.bytes().len() as u64;
            if matches!(&gpu, convert::Upload::Shared(_)) {
                w.shadow_saved += gpu.bytes().len() as u64;
            }
            match gpu.encoding() {
                dx::VertexEncoding::Compact => w.pack20 += gpu.len() as u64,
                dx::VertexEncoding::Wide => w.pack28 += gpu.len() as u64,
                dx::VertexEncoding::Full => w.pack32 += gpu.len() as u64,
            }
        }
        if let (Some(w), Some(cost)) = (&mut self.terrain_probe, alpha_cost) {
            w.ts_plans += 1;
            w.ts_plan_ns += cost.elapsed.as_nanos();
            w.ts_quads += cost.quads;
            w.ts_checked += u64::from(cost.checked);
            w.ts_reused += u64::from(cost.reused);
            if cost.reused {
                w.ts_reused_quads += cost.quads;
                w.ts_reused_ns += cost.elapsed.as_nanos();
            }
        }
        let bytes = shadow.bytes()
            + solid
                .iter()
                .map(|p| p.face_bands.bytes() as u64)
                .sum::<u64>()
            + u64::from(solid_bounds.is_some()) * size_of::<SolidBounds>() as u64
            + size_of_val(solid_clusters.as_ref()) as u64
            + edge_boxes.bytes() as u64;
        let decoded_bytes = gpu.len() as u64 * size_of::<dx::Vertex>() as u64;
        self.release_gpu_section(key);
        if let Some(old) = self.sections.remove(&key) {
            self.mesh_bytes -= old.bytes;
            self.decoded_mesh_bytes -= old.vertices.len() as u64 * size_of::<dx::Vertex>() as u64;
        }
        self.revision = self.revision.wrapping_add(1);
        self.sections.insert(
            key,
            Section {
                modes,
                solid,
                solid_bounds,
                solid_clusters,
                edge_boxes,
                translucent,
                vertices: shadow,
                gpu: Vec::new(),
                retry_after: 0,
                sides,
                blocks,
                revision: self.revision,
                block_entity_revision: self.revision,
                bytes,
            },
            bounds,
        );
        self.mesh_bytes += bytes;
        self.decoded_mesh_bytes += decoded_bytes;
        self.occlusion.set(key, visibility);
        gpu
    }
    pub(super) fn release_gpu_section(&mut self, key: SectionKey) {
        let Some(section) = self.sections.get_mut(&key) else {
            return;
        };
        let slices = std::mem::take(&mut section.gpu);
        let mut empty = Vec::new();
        for slice in slices {
            if let Some(arena) = self.arenas.get_mut(&slice.arena) {
                arena.live -= slice.source.end - slice.source.start;
                if arena.live == 0 {
                    empty.push(slice.arena);
                }
            }
        }
        for id in empty {
            if let Some(arena) = self.arenas.remove(&id) {
                self.gpu_mesh_bytes -= arena.mesh.bytes();
            }
        }
    }
    pub(super) fn prune_hidden(&mut self, camera: DVec3) {
        // A generous RTX cache must not retain caves merely uploaded while the
        // asynchronous portal graph was still conservative during world loading.
        // Throttle the census; unknown/new-camera graphs never discard anything.
        if !self.frames.is_multiple_of(32) {
            return;
        }
        let from = (
            (camera.x.floor() as i32) >> 4,
            (camera.y.floor() as i32 - self.layout.min_y()) >> 4,
            (camera.z.floor() as i32) >> 4,
        );
        let hidden: Vec<_> = self
            .sections
            .iter()
            .filter_map(|(key, section)| {
                (!section.gpu.is_empty()
                    && self.occlusion.visible_for_camera(key, from) == Some(false))
                .then_some(key)
            })
            .collect();
        for key in hidden {
            self.release_gpu_section(key);
        }
    }
    fn evict_arena(&mut self, id: u64) {
        if let Some(arena) = self.arenas.remove(&id) {
            self.gpu_mesh_bytes -= arena.mesh.bytes();
            for key in arena.sections {
                if self
                    .sections
                    .get(&key)
                    .is_some_and(|s| s.gpu.iter().any(|slice| slice.arena == id))
                {
                    self.release_gpu_section(key);
                }
            }
        }
    }
    fn cache_section(
        &mut self,
        key: SectionKey,
        pending: &mut HashMap<u64, PendingArena>,
        pending_bytes: &mut u64,
        stale: &mut impl Iterator<Item = (u64, u64)>,
    ) -> Result<bool> {
        let encoding = if self.device.compact_vertices() {
            self.sections[&key].vertices.encoding()
        } else {
            dx::VertexEncoding::Full
        };
        let bytes = self.sections[&key].vertices.len() as u64 * encoding.stride() as u64;
        while self.gpu_mesh_bytes + *pending_bytes + bytes > self.mesh_budget {
            let Some((_, id)) = stale.next() else {
                return Ok(false);
            };
            if self
                .arenas
                .get(&id)
                .is_some_and(|a| a.last_used != self.frames + 1)
            {
                self.evict_arena(id);
            }
        }
        let region = region_key(key);
        let shadow = self.sections[&key].vertices.clone();
        let limit = self.device.max_vertices();
        // Ordinary sections decode straight into their GPU page. Keep the old
        // expansion/splitting fallback for large models or a changed layout.
        let fallback = if shadow.len() > limit || encoding != shadow.encoding() {
            shadow.decode(&mut self.decode_scratch)?;
            Some(dx::EncodedVertices::new(
                &self.decode_scratch,
                self.device.compact_vertices(),
            ))
        } else {
            None
        };
        let required = if fallback.is_none() { shadow.len() } else { 4 };
        let mut first = 0;
        while first < shadow.len() {
            let id = if let Some((&id, _)) = pending.iter().find(|(_, a)| {
                a.region == region && a.encoding == encoding && a.vertices.len() + required <= limit
            }) {
                id
            } else {
                self.next_arena += 1;
                let id = self.next_arena;
                pending.insert(
                    id,
                    PendingArena {
                        region,
                        encoding,
                        vertices: dx::EncodedVertices::empty(encoding),
                        sections: Vec::new(),
                    },
                );
                id
            };
            let arena = pending.get_mut(&id).unwrap();
            let count = (limit - arena.vertices.len()).min(shadow.len() - first);
            let offset = arena.vertices.len() as u32;
            if let Some(encoded) = &fallback {
                arena.vertices.append_range(encoded, first..first + count)?;
            } else {
                arena.vertices.append_mesh(&shadow)?;
            }
            if arena.sections.last() != Some(&key) {
                arena.sections.push(key);
            }
            self.sections.get_mut(&key).unwrap().gpu.push(GpuSlice {
                arena: id,
                first: offset,
                source: first as u32..(first + count) as u32,
            });
            *pending_bytes += count as u64 * encoding.stride() as u64;
            first += count;
        }
        Ok(true)
    }
    /// Compressed CPU shadows survive Reset. Shared GPU arenas are immutable:
    /// no in-flight data is overwritten, and indices alone change with visibility.
    pub(super) fn prepare_sections(&mut self, visible: &[gfx::resident::Visible]) -> Result<()> {
        if self.seen_resets != self.device.resets
            || self.arenas.values().any(|a| !a.mesh.resident())
        {
            #[cfg(feature = "legacy-d3d9-dev")]
            self.visible_pack.invalidate();
            self.seen_resets = self.device.resets;
            self.arenas.clear();
            self.gpu_mesh_bytes = 0;
            for section in self.sections.values_mut() {
                section.gpu.clear();
                section.retry_after = 0;
            }
        }
        self.collect_compaction()?;
        let mut missing = false;
        for v in visible {
            let section = self.sections.at(v.slot);
            missing |= section.gpu.is_empty()
                && !section.vertices.is_empty()
                && self.frames >= section.retry_after;
            for group in section.gpu.chunk_by(|a, b| a.arena == b.arena) {
                self.arenas.get_mut(&group[0].arena).unwrap().last_used = self.frames + 1;
            }
        }
        if !missing {
            self.schedule_compaction();
            return Ok(());
        }
        let mut stale: Vec<_> = self
            .arenas
            .iter()
            .filter(|(_, a)| a.last_used != self.frames + 1)
            .map(|(&id, a)| (a.last_used, id))
            .collect();
        stale.sort_unstable();
        let mut stale = stale.into_iter();
        let mut pending = HashMap::<u64, PendingArena>::default();
        let mut pending_bytes = 0;
        for v in visible {
            let key = v.key;
            let section = self.sections.at(v.slot);
            if !section.gpu.is_empty()
                || section.vertices.is_empty()
                || self.frames < section.retry_after
            {
                continue;
            }
            match self.cache_section(key, &mut pending, &mut pending_bytes, &mut stale) {
                Ok(true) => {}
                Ok(false) => {
                    self.sections.get_mut(&key).unwrap().retry_after = self.frames + 30;
                }
                Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
                Err(error) => {
                    if !self.cache_warning {
                        log::warn!(
                            "D3D9 arena allocation failed ({error}); using bounded transient draws"
                        );
                        self.cache_warning = true;
                    }
                    self.sections.get_mut(&key).unwrap().retry_after = self.frames + 120;
                }
            }
        }
        // Upload each new region page once as immutable DEFAULT storage. Dynamic
        // terrain VBs can live in AGP/system RAM on discrete GPUs; static pages
        // avoid that extra residency and never lock data already used by a draw.
        let pending_keys: Vec<_> = pending
            .values()
            .flat_map(|p| p.sections.iter().copied())
            .collect();
        for (id, page) in pending {
            let live: u32 = page
                .sections
                .iter()
                .filter_map(|k| self.sections.get(k))
                .flat_map(|s| &s.gpu)
                .filter(|s| s.arena == id)
                .map(|s| s.source.end - s.source.start)
                .sum();
            if live == 0 {
                continue;
            }
            match self.device.mesh_encoded(&page.vertices) {
                Ok(mesh) => {
                    self.gpu_mesh_bytes += mesh.bytes();
                    self.arenas.insert(
                        id,
                        Arena {
                            mesh,
                            region: page.region,
                            live,
                            last_used: self.frames + 1,
                            sections: page.sections,
                            material_packed: false,
                        },
                    );
                }
                Err(error) => {
                    for key in page.sections {
                        self.release_gpu_section(key);
                        if let Some(s) = self.sections.get_mut(&key) {
                            s.retry_after = self.frames + 120;
                        }
                    }
                    if dx::is_device_lost(error.as_ref()) {
                        for key in pending_keys {
                            self.release_gpu_section(key);
                        }
                        return Err(error);
                    }
                    if !self.cache_warning {
                        log::warn!(
                            "D3D9 static arena allocation failed ({error}); using transient draws"
                        );
                        self.cache_warning = true;
                    }
                }
            }
        }
        self.schedule_compaction();
        Ok(())
    }
    pub fn clear_sections(&mut self, layout: ColumnLayout) {
        #[cfg(feature = "legacy-d3d9-dev")]
        self.visible_pack.invalidate();
        self.static_entities.clear();
        self.shelf_buffers.clear();
        self.pending_sections.clear();
        if let Some(worker) = &mut self.compactor {
            worker.cancel_uploads();
            worker.shadow_queue.clear();
        }
        self.sections.clear();
        self.sections.set_min_y(layout.min_y());
        if self.layout != layout {
            self.occlusion =
                gfx::occlusion::Occlusion::new(layout.min_y(), layout.sections() as i32);
        } else {
            self.occlusion.clear();
        }
        self.visible.clear();
        self.arenas.clear();
        self.solid_batches.clear();
        self.solid_cache = solid_cache::SolidCache::default();
        self.decode_scratch.clear();
        self.decoded_mesh_bytes = 0;
        self.layout = layout;
        self.mesh_bytes = 0;
        self.gpu_mesh_bytes = 0;
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn remove_columns(&mut self, columns: impl IntoIterator<Item = (i32, i32)>) {
        let columns: FxHashSet<_> = columns.into_iter().collect();
        self.pending_sections
            .retain(|k, _| !columns.contains(&(k.0, k.2)));
        self.occlusion.remove_columns(&columns);
        let keys: Vec<_> = self
            .sections
            .keys()
            .filter(|k| columns.contains(&(k.0, k.2)))
            .collect();
        let mut removed_block_entities = false;
        for key in keys {
            self.release_gpu_section(key);
            if let Some(s) = self.sections.remove(&key) {
                removed_block_entities |= !s.blocks.is_empty();
                self.mesh_bytes -= s.bytes;
                self.decoded_mesh_bytes -= s.vertices.len() as u64 * size_of::<dx::Vertex>() as u64;
            }
        }
        if removed_block_entities {
            // The shared snapshot catalog prunes unloaded sections on membership changes.
            self.revision = self.revision.wrapping_add(1);
        }
    }
    pub fn has_section(&self, key: SectionKey) -> bool {
        self.sections.contains_key(&key) && !self.pending_sections.contains_key(&key)
    }
    pub fn section_count(&self) -> usize {
        self.sections.len()
    }
    pub fn resident_sections(&self) -> usize {
        self.sections.values().filter(|s| !s.gpu.is_empty()).count()
    }
    pub fn block_entities(&self) -> impl Iterator<Item = &([i32; 3], u32)> {
        self.sections.values().flat_map(|s| &s.blocks)
    }
    /// Use the same near-column mask as the legacy terrain walk.
    pub fn block_model_columns(camera: DVec3, radius: i32) -> impl Fn(i32, i32) -> bool + Copy {
        let center = gfx::resident::camera_column(camera);
        move |x, z| crate::streaming::in_view_distance(center, radius, x, z)
    }
    pub fn visible_block_entities(
        &self,
        _fade_seconds: f32,
    ) -> impl Iterator<Item = &([i32; 3], u32)> {
        self.block_entities()
    }
    pub fn visible_block_entities_in_frustum<'a>(
        &'a self,
        _fade_seconds: f32,
        camera: DVec3,
        frustum: Option<gfx::JoinedFrusta>,
        marks: Option<&'a Arc<[u8]>>,
    ) -> impl Iterator<Item = (&'a ([i32; 3], u32), bool)> + 'a {
        let min_y = self.layout.min_y();
        self.sections
            .iter()
            .filter_map(move |(key, section)| {
                if section.blocks.is_empty() {
                    return None;
                }
                let min = (DVec3::new(
                    f64::from(key.0) * 16.0 - 1.0,
                    f64::from(min_y) + f64::from(key.1) * 16.0 - 1.0,
                    f64::from(key.2) * 16.0 - 1.0,
                ) - camera)
                    .as_vec3();
                let max = min + Vec3::splat(18.0);
                let distance = Vec3::ZERO.max(min).min(max).length_squared();
                if distance > 256.0 * 256.0
                    || (distance > 64.0 * 64.0
                        && !section.blocks.iter().any(|(_, id)| {
                            marks
                                .and_then(|m| m.get(*id as usize))
                                .is_some_and(|flag| flag & 2 != 0)
                        }))
                {
                    return None;
                }
                let inside = frustum.is_none_or(|f| f.contains(min, max));
                (inside
                    || frustum.is_none_or(|f| f.intersects(min, max))
                    || section.blocks.iter().any(|(_, id)| {
                        marks
                            .and_then(|m| m.get(*id as usize))
                            .is_some_and(|flag| flag & 1 != 0)
                    }))
                .then_some((&section.blocks, inside))
            })
            .flat_map(|(blocks, inside)| blocks.iter().map(move |b| (b, inside)))
    }
    pub fn block_entity_revision(&self) -> u64 {
        self.revision
    }
    /// A piston can move a block entity before an updated terrain mesh arrives.
    pub fn invalidate_block_entity_position(&mut self, pos: [i32; 3]) {
        let Some(y) = self.layout.section_index(pos[1]) else {
            return;
        };
        let key = (pos[0] >> 4, y as i32, pos[2] >> 4);
        if let Some(section) = self.sections.get_mut(&key) {
            self.revision = self.revision.wrapping_add(1);
            section.invalidate_block_entity(pos, self.revision);
        }
    }
    pub fn block_entity_section_revision(
        &self,
        section: [i32; 3],
    ) -> Option<StaticSectionRevision> {
        self.sections
            .get(&(section[0], section[1], section[2]))
            .map(|s| StaticSectionRevision {
                mesh: s.revision,
                block_entities: s.block_entity_revision,
            })
    }
}
fn terrain_quad(input: &[TerrainVertex]) -> [dx::Vertex; 4] {
    std::array::from_fn(|i| dx::Vertex {
        pos: input[i].pos,
        uv: input[i].uv(),
        // Terrain stores emission and fluid flags in this byte. The sprite
        // alone supplies coverage for both cutout and blended terrain.
        color: dx::rgba_to_argb(input[i].color | 0xff00_0000),
        light: light_uv(u32::from(input[i].light)),
    })
}

pub(super) fn draw_packet(
    device: &mut dx::Device,
    arenas: &HashMap<u64, Arena>,
    section: &Section,
    packet: &Packet,
    decoded: &[dx::Vertex],
) -> Result<()> {
    draw_range(device, arenas, section, packet.first, packet.count, decoded)
}

pub(super) fn draw_range(
    device: &mut dx::Device,
    arenas: &HashMap<u64, Arena>,
    section: &Section,
    first: u32,
    count: u32,
    decoded: &[dx::Vertex],
) -> Result<()> {
    if section.gpu.is_empty() {
        return device.draw_transient(&decoded[first as usize..(first + count) as usize]);
    }
    for slice in &section.gpu {
        let start = first.max(slice.source.start);
        let end = (first + count).min(slice.source.end);
        if start < end {
            device.draw(
                &arenas[&slice.arena].mesh,
                slice.first + start - slice.source.start,
                end - start,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_surface_metadata_does_not_become_vertex_alpha() {
        let rgb = 0xff56_3412;
        let fire = crate::mesher::giving_off(crate::mesher::emitting(rgb, 2), 15);
        let lava = crate::mesher::as_fluid(fire);
        for color in [rgb, fire, lava] {
            let vertex = TerrainVertex::new([1.0; 3], [0.5; 2], 1, color, 0x00f0);
            let dx = terrain_quad(&[vertex; 4]);
            assert_eq!(dx[0].color, 0xff12_3456);
            assert_eq!(dx[0].pos, vertex.pos);
            assert_eq!(dx[0].uv, vertex.uv());
            assert_eq!(dx[0].light, light_uv(0x00f0));
        }
    }

    #[test]
    fn clipped_solid_draws_keep_contiguous_runs_without_adding_calls() {
        let mut batch = DrawBatch::default();
        batch.append_clipped(16..24, 16..20);
        batch.append_clipped(40..48, 44..48);
        batch.append_clipped(0..8, 4..8);
        batch.append_clipped(24..32, 0..0);
        batch.append_clipped(8..16, 0..0);
        batch.finish_plan(None);
        assert_eq!(batch.next, [(4, 16), (44, 4)]);
        batch.start_plan();
        batch.append_clipped(48..56, 52..56);
        batch.finish_plan(None);
        assert_eq!(batch.next, [(52, 4)]);
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    #[test]
    fn split_only_large_gaps_within_contiguous_solid_draws() {
        let mut batch = DrawBatch::default();
        for (threshold, expected, splits, removed) in [
            (None, &[(0, 1032), (1040, 4)][..], 0, 0),
            (Some(1024), &[(0, 1032), (1040, 4)][..], 0, 0),
            (Some(512), &[(0, 264), (776, 256), (1040, 4)][..], 1, 512),
            (
                Some(256),
                &[(0, 4), (260, 4), (776, 256), (1040, 4)][..],
                2,
                768,
            ),
        ] {
            batch.start_plan();
            batch.append_clipped(512..1032, 776..1032);
            batch.append_clipped(1040..1048, 1040..1044);
            batch.append_clipped(4..260, 0..0);
            batch.append_clipped(260..512, 260..264);
            batch.append_clipped(0..4, 0..4);
            batch.finish_plan(threshold);
            assert_eq!(batch.next, expected);
            assert_eq!(batch.bridged_vertices, 768 - u64::from(removed));
            assert_eq!(
                (batch.gap_draws_added, batch.gap_vertices_removed),
                (splits, removed)
            );
        }
    }

    #[test]
    fn moving_a_block_entity_invalidates_its_snapshot_without_invalidating_the_mesh() {
        let moved = [-2, 5, 3];
        let neighbour = ([-1, 5, 3], 20);
        let mut section = Section {
            modes: [0; 2],
            solid: Vec::new(),
            solid_bounds: None,
            solid_clusters: Box::default(),
            edge_boxes: Default::default(),
            translucent: Alpha::Empty,
            vertices: Arc::new(dx::MeshData::new(&[])),
            gpu: Vec::new(),
            retry_after: 0,
            sides: Default::default(),
            blocks: vec![(moved, 20), neighbour],
            revision: 41,
            block_entity_revision: 41,
            bytes: 0,
        };

        section.invalidate_block_entity(moved, 42);

        assert_eq!(section.blocks, [neighbour]);
        assert_eq!(section.block_entity_revision, 42);
        assert_eq!(section.revision, 41);
    }
}
