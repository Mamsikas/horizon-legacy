use super::*;
mod arrival;
mod coalesce;
mod feed;
pub(super) use feed::FEED_DIVISOR;
mod compact;
pub(super) mod convert;
pub(super) use coalesce::{GUARD_BLOCKS, QUIET, UploadView};
mod repeat;
pub(super) use repeat::{INPUT_LIMIT, INPUT_SLOTS, RecentInputs};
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

pub(super) struct Section {
    pub solid: Vec<Packet>,
    pub solid_bounds: Option<Box<SolidBounds>>,
    pub edge_boxes: dx::SolidEdges,
    pub solid_clusters: Box<[Bounds]>,
    pub translucent: Option<Box<dx::AlphaPlan>>,
    pub vertices: Arc<dx::MeshData>,
    pub gpu: Vec<GpuSlice>,
    pub retry_after: u64,
    pub history: chunks::GpuHistory,
    pub sides: crate::mesher::Sides,
    pub blocks: Vec<([i32; 3], u32)>,
    pub revision: u64,
    block_entity_revision: u64,
    pub bytes: u64,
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
// Travels only from one revision to its immediate replacement in the
// same call. No idle pool and no second copy of the section.
pub(super) struct RetiredEdit {
    pub bytes: u64,
    pub page: Option<dx::Mesh>,
}
pub(super) struct Arena {
    pub mesh: dx::Mesh,
    pub region: RegionKey,
    pub live: u32,
    pub last_used: u64,
    pub sections: Vec<SectionKey>,
    pub material_packed: bool,
    // Only whole pages from synchronous direct writes may be promoted.
    direct: bool,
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
    clipped: Vec<ClippedRange>,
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
        self.clipped.clear();
        #[cfg(feature = "legacy-d3d9-dev")]
        {
            self.gap_draws_added = 0;
            self.gap_vertices_removed = 0;
        }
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
    pub fn retire_indices(&mut self, sample: Option<&mut chunks::Sample>) {
        if self.indices.is_some()
            && let Some(s) = sample
        {
            let start = Instant::now();
            self.release_indices();
            s.ib_release_ns += start.elapsed().as_nanos() as u64;
        } else {
            self.release_indices();
        }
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
        index_limit: usize,
        sample: Option<&mut chunks::Sample>,
    ) -> Result<()> {
        if self.next.is_empty() {
            return Ok(());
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
        if let [(first, count)] = self.next.as_slice() {
            let (first, count) = (*first, *count);
            if !unchanged {
                self.retire_indices(sample);
            }
            return device.draw(mesh, first, count);
        }
        // A plan hit can survive a device reset or the end of a capture.
        // Verify the backing buffer even when the ranges are unchanged.
        let same = unchanged || self.ranges == self.next;
        if same
            && let Some(indices) = &self.indices
            && indices.resident()
        {
            if let Some(s) = sample {
                if indices.streamed() {
                    s.ib_reuse_n += 1;
                    s.ib_stream_visible_bytes += indices.payload_bytes();
                } else {
                    s.ib_managed_visible_bytes += indices.payload_bytes();
                }
            }
            return device.draw_cached(mesh, indices);
        }
        // A failed append or upload must never leave an old IB eligible for
        // an unchanged-plan fast path. Keep it alive only until replacement.
        let old = self.indices.take();
        let build = sample.as_ref().map(|_| Instant::now());
        scratch.clear();
        for &(first, count) in &self.next {
            scratch.append(first, count)?;
        }
        let (Some(s), Some(build)) = (sample, build) else {
            self.indices = Some(device.cache_indices(scratch)?);
            drop(old);
            self.ranges.clone_from(&self.next);
            return device.draw_cached(mesh, self.indices.as_ref().unwrap());
        };
        s.ib_build_ns += build.elapsed().as_nanos() as u64;
        // An old streamed handle can be the last live range of its page.
        // Release it before searching for space. Static IBs keep A's lifetime.
        let mut old = old;
        if old.as_ref().is_some_and(dx::Indices::streamed) {
            let start = Instant::now();
            drop(old.take());
            s.ib_release_ns += start.elapsed().as_nanos() as u64;
        }
        let mut times = dx::IndexUploadTimes::default();
        let indices = device.cache_walk_indices(scratch, index_limit, &mut times)?;
        let bytes = std::mem::size_of_val(scratch.indices()) as u64;
        s.ib_pool_ns += times.pool_ns;
        s.ib_alloc_n += u64::from(times.allocated);
        s.ib_create_ns += times.create_ns;
        s.ib_lock_ns += times.lock_ns;
        s.ib_copy_ns += times.copy_ns;
        s.ib_unlock_ns += times.unlock_ns;
        s.ib_discard_n += u64::from(times.discarded);
        s.ib_fallback_n += u64::from(times.fallback);
        if indices.streamed() {
            s.ib_stream_n += 1;
            s.ib_stream_bytes += bytes;
            s.ib_stream_visible_bytes += bytes;
        } else {
            s.ib_managed_n += 1;
            s.ib_managed_visible_bytes += bytes;
            if times.overflow {
                s.ib_overflow_n += 1;
                s.ib_overflow_bytes += bytes;
                s.ib_overflow_create_ns += times.create_ns;
                s.ib_overflow_lock_ns += times.lock_ns;
                s.ib_overflow_reusable_bytes += times.overflow_reusable_bytes;
                s.ib_overflow_largest_bytes += times.overflow_largest_bytes;
                s.ib_overflow_free_pages += times.overflow_free_pages;
                if times.overflow_fragmented {
                    s.ib_overflow_fragmented_n += 1;
                    s.ib_overflow_fragmented_bytes += bytes;
                }
            }
        }
        self.indices = Some(indices);
        if old.is_some() {
            let start = Instant::now();
            drop(old);
            s.ib_release_ns += start.elapsed().as_nanos() as u64;
        }
        self.ranges.clone_from(&self.next);
        let start = Instant::now();
        let result = device.draw_cached(mesh, self.indices.as_ref().unwrap());
        let draw_ns = start.elapsed().as_nanos() as u64;
        s.ib_first_draw_ns += draw_ns;
        if times.overflow {
            s.ib_overflow_first_draw_ns += draw_ns;
        }
        result
    }
}
impl Renderer {
    /// Keep edits responsive while bulk arrivals wait in the game's existing
    /// bounded upload backlog instead of overflowing onto the render thread.
    pub fn urgent_upload(&self, key: SectionKey) -> bool {
        self.sections.contains_key(&key) || self.pending_sections.contains_key(&key)
    }
    pub fn upload_room(&self, key: SectionKey, mesh: &SectionMesh) -> bool {
        self.urgent_upload(key)
            || self
                .compactor
                .as_ref()
                .is_none_or(|w| w.upload_room(mesh, self.chunks.run.as_deref(), true))
    }
    pub fn upload(&mut self, key: SectionKey, mesh: &SectionMesh) {
        let _span = crate::spans::guard("d3d9_section_upload");
        let started = Instant::now();
        self.upload_ticket = self.upload_ticket.wrapping_add(1);
        let replace =
            self.sections.contains_key(&key) || self.pending_sections.remove(&key).is_some();
        // A direct update can invalidate a previously queued owned mesh.
        if self.chunks.frame.is_some() {
            self.chunks.latency.cancel_submission(key);
        }
        if !replace
            && self.compactor.as_ref().is_some_and(|w| {
                w.try_upload(key, self.upload_ticket, mesh, self.chunks.run.as_ref())
            })
        {
            self.pending_sections.insert(key, self.upload_ticket);
        } else if let Err(error) = self.upload_section(key, mesh, replace) {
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
        if let Some(sample) = &mut self.chunks.frame {
            self.chunks.latency.submit(key, started, sample);
        }
        let mesh = if !replace && let Some(worker) = &self.compactor {
            match worker.try_upload_owned(
                key,
                self.upload_ticket,
                mesh,
                Some(recycler),
                self.chunks.run.as_ref(),
            ) {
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
        if let Err(error) = self.upload_section(key, &mesh, replace) {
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
            if let (Some(run), Some(sample)) = (&self.chunks.run, &mut self.chunks.frame) {
                ready.record_charge(run, sample);
            }
            if self.pending_sections.get(&ready.key) != Some(&ready.ticket) {
                if let Some(s) = &mut self.chunks.frame {
                    s.stale += 1;
                }
                continue;
            }
            self.pending_sections.remove(&ready.key);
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
            if let Some(s) = &mut self.chunks.frame {
                s.staged += 1;
                s.queue_us += chunks::us(ready.queue);
                s.staged_queue_max_us = s.staged_queue_max_us.max(chunks::us(ready.queue));
                s.convert_us += chunks::us(ready.conversion);
                s.shadow_us += chunks::us(converted.shadow_time);
            }
            let (gpu, _) = self.apply_converted(ready.key, converted, true);
            if let Some(s) = &mut self.chunks.frame {
                let elapsed = chunks::us(ready.submitted.elapsed());
                s.install_us += elapsed;
                s.install_max_us = s.install_max_us.max(elapsed);
            }
            self.queue_arrival(&mut batch, ready.key, &gpu)?;
            self.staged_sections += 1;
            self.upload_cpu += started.elapsed();
        }
        let started = Instant::now();
        self.commit_arrivals(batch);
        self.upload_cpu += started.elapsed();
        Ok(())
    }
    fn upload_section(&mut self, key: SectionKey, mesh: &SectionMesh, replace: bool) -> Result<()> {
        if mesh.solid.is_empty() && mesh.translucent.is_empty() && mesh.block_entities.is_empty() {
            self.release_gpu_section(key);
            if let Some(old) = self.sections.remove(&key) {
                self.record_superseded(&old);
                if old.vertices.retained() {
                    self.chunks.retained.remove(&old.revision);
                }
                self.mesh_bytes -= old.bytes;
                self.chunks.live_encoded_bytes -=
                    old.vertices.len() as u64 * old.vertices.encoding().stride() as u64;
                self.decoded_mesh_bytes -=
                    old.vertices.len() as u64 * size_of::<dx::Vertex>() as u64;
            }
            self.sections.insert_empty(key);
            self.occlusion.set(key, mesh.visibility);
            self.revision = self.revision.wrapping_add(1);
            return Ok(());
        }
        let check = replace
            && self.chunks.frame.is_some()
            && (!mesh.solid.is_empty() || !mesh.translucent.is_empty());
        if check && self.unchanged_input(key, mesh) {
            return Ok(());
        }
        // Only synchronous HWVP replacements can reuse the previous spatial
        // partition. Worker jobs own their inputs and always build independently.
        let hardware_vp = !self.device.caps.software_vertices;
        let previous = if hardware_vp && !mesh.translucent.is_empty() {
            self.sections
                .get_mut(&key)
                .and_then(|s| s.translucent.as_deref_mut())
        } else {
            None
        };
        let started = self.chunks.run.as_ref().map(|_| Instant::now());
        let ready = self.convert_scratch.prepare(
            &self.sprites.layout,
            key,
            mesh,
            self.device.compact_vertices(),
            self.compactor.is_some(),
            previous,
            self.chunks.run.as_deref(),
        )?;
        if let (Some(s), Some(start)) = (&mut self.chunks.frame, started) {
            s.sync += 1;
            s.sync_bytes += ready.gpu.bytes().len() as u64;
            self.chunks.latency.sync_update(key, s);
            if replace {
                if self.sections.contains_key(&key) {
                    s.sync_existing_n += 1;
                } else {
                    s.sync_pending_n += 1;
                }
            }
            s.sync_us += chunks::us(start.elapsed());
            s.sync_shadow_us += chunks::us(ready.shadow_time);
        }
        // Include the old revision's release separately from first filling
        // its replacement. A driver can move the wait between these stages.
        let apply = self.chunks.run.as_ref().map(|_| Instant::now());
        let candidate = replace
            && self.chunks.upload_view.is_some()
            && self
                .sections
                .get(&key)
                .is_some_and(|old| !old.vertices.is_empty());
        let bounds = ready.bounds;
        let (gpu, previous) = self.apply_converted(key, ready, false);
        if let (Some(s), Some(t)) = (&mut self.chunks.frame, apply) {
            s.sync_apply_us += chunks::us(t.elapsed());
        }
        if check && self.chunks.check_inputs {
            self.remember_input(key, mesh);
        }
        if candidate && self.defer_offscreen(key, &gpu, bounds) {
            return Ok(());
        }
        if hardware_vp && self.device.compact_vertices() && self.upload_single(key, &gpu, previous)
        {
            return Ok(());
        }
        let mut batch = dx::UploadBatch::new(self.device.max_vertices())?;
        self.queue_arrival(&mut batch, key, &gpu)?;
        self.commit_sync(batch);
        Ok(())
    }
    fn apply_converted(
        &mut self,
        key: SectionKey,
        mut ready: convert::Converted,
        staged: bool,
    ) -> (convert::Upload, Option<RetiredEdit>) {
        let defer = self.compactor.as_mut().is_some_and(|worker| {
            worker.shadow_queue.cancel(key);
            ready.shadow.compression_pending()
                && worker
                    .shadow_queue
                    .admit(key, ready.shadow.bytes() as usize)
        });
        if ready.shadow.compression_pending() && !defer {
            let t = self.chunks.run.as_ref().map(|_| Instant::now());
            ready.shadow = Arc::new(self.convert_scratch.compress(&ready.shadow).unwrap());
            if let (Some(s), Some(start)) = (&mut self.chunks.frame, t) {
                s.sync_shadow_us += chunks::us(start.elapsed());
            }
        }
        let convert::Converted {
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
            shadow_time: _,
            solid_build_time,
            attempted_retention,
        } = ready;
        if let Some(s) = &mut self.chunks.frame {
            let bytes = gpu.bytes().len() as u64;
            let solid_n = solid.last().map_or(0, |p| u64::from(p.first + p.count));
            let translucent_n = gpu.len() as u64 - solid_n;
            if staged {
                s.staged_solid_n += solid_n;
                s.staged_solid_build_ns += solid_build_time.as_nanos() as u64;
                s.staged_translucent_n += translucent_n;
            } else {
                s.sync_solid_n += solid_n;
                s.sync_solid_build_ns += solid_build_time.as_nanos() as u64;
                s.sync_translucent_n += translucent_n;
            }
            s.converted_bytes += bytes;
            if shadow.retained() {
                s.retained_bytes += bytes;
                s.retained_sections += 1;
            } else if attempted_retention && bytes > 0 {
                s.fallback_bytes += bytes;
                s.fallback_sections += 1;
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
        let previous = self.retire_gpu_section(key, !staged);
        if let Some(old) = self.sections.remove(&key) {
            self.record_superseded(&old);
            if old.vertices.retained() {
                self.chunks.retained.remove(&old.revision);
            }
            self.mesh_bytes -= old.bytes;
            self.chunks.live_encoded_bytes -=
                old.vertices.len() as u64 * old.vertices.encoding().stride() as u64;
            self.decoded_mesh_bytes -= old.vertices.len() as u64 * size_of::<dx::Vertex>() as u64;
        }
        self.revision = self.revision.wrapping_add(1);
        if shadow.retained() {
            self.chunks.retained.insert(self.revision, key);
        }
        self.sections.insert(
            key,
            Section {
                solid,
                solid_bounds,
                solid_clusters,
                edge_boxes,
                translucent,
                vertices: shadow,
                gpu: Vec::new(),
                retry_after: 0,
                history: Default::default(),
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
        self.chunks.live_encoded_bytes += gpu.bytes().len() as u64;
        self.occlusion.set(key, visibility);
        if let Some(sample) = &mut self.chunks.frame {
            self.chunks.latency.installed(key, sample, staged);
        }
        (gpu, previous)
    }
    pub(super) fn release_gpu_section(&mut self, key: SectionKey) {
        let _ = self.retire_gpu_section(key, false);
    }
    fn retire_gpu_section(&mut self, key: SectionKey, replacement: bool) -> Option<RetiredEdit> {
        let section = self.sections.get_mut(&key)?;
        let slices = std::mem::take(&mut section.gpu);
        let single = replacement && slices.len() == 1;
        let mut previous = None;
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
                // The old revision no longer owns any GPU slices. A shared,
                // compacted or multi-page arena can never be passed on.
                if single && arena.direct && arena.sections == [key] {
                    previous = Some(RetiredEdit {
                        bytes: arena.mesh.bytes(),
                        page: arena.mesh.edit_dynamic().then_some(arena.mesh),
                    });
                }
            }
        }
        previous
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
        let start = self.chunks.run.as_ref().map(|_| Instant::now());
        let room = self.chunks.run.as_ref().map_or(0, |run| {
            chunks::hold_room(run.hold_limit, self.gpu_mesh_bytes, self.mesh_budget)
        });
        let mut hidden = Vec::new();
        for (key, section, _) in self.sections.iter_mut() {
            if section.gpu.is_empty() {
                continue;
            }
            let Some(visible) = self.occlusion.visible_for_camera(key, from) else {
                continue;
            };
            if let (Some(now), Some(s)) = (start, &mut self.chunks.frame) {
                let bytes =
                    section.vertices.len() as u64 * section.vertices.encoding().stride() as u64;
                if visible {
                    section.history.returned(now, bytes, s);
                } else {
                    // An oversized item cannot fit even on its own. Keep it
                    // out of the queue so it never evicts smaller sections.
                    if bytes <= room && room != 0 {
                        self.chunks
                            .hidden
                            .observe(key, &mut section.history, now, bytes);
                        continue;
                    }
                    s.prune_bytes += bytes;
                    s.held_denied_bytes += bytes;
                }
            }
            if !visible {
                hidden.push(key);
            }
        }
        if let Some(s) = &mut self.chunks.frame {
            self.chunks.hidden.trim(room, s, &mut hidden);
        }
        let count = hidden.len();
        for key in hidden {
            if start.is_some() {
                self.sections.get_mut(&key).unwrap().history = chunks::GpuHistory::Pruned;
            }
            self.release_gpu_section(key);
        }
        if let (Some(t), Some(s)) = (start, &mut self.chunks.frame) {
            s.prune_scans += 1;
            s.pruned += count as u64;
            s.prune_us += chunks::us(t.elapsed());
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
                    if self.chunks.frame.is_some() {
                        self.sections.get_mut(&key).unwrap().history = chunks::GpuHistory::Evicted;
                    }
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
                if shadow.is_compressed()
                    && let Some(s) = &mut self.chunks.frame
                {
                    s.demand_compressed_bytes += bytes;
                }
                if self.chunks.run.as_ref().is_some_and(|run| run.block_decode) {
                    arena.vertices.append_mesh_blocks(&shadow)?;
                } else {
                    arena.vertices.append_mesh(&shadow)?;
                }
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
                if !section.gpu.is_empty() {
                    section.history = chunks::GpuHistory::Reset;
                }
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
        let demand_cycles = self.chunks.frame.as_ref().and_then(|_| dx::thread_cycles());
        let demand = self.chunks.run.as_ref().map(|_| Instant::now());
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
        // One pair of clock reads per demand burst, including page planning
        // and shadow restoration. Stop before the first native VB upload.
        if let (Some(s), Some(t)) = (&mut self.chunks.frame, demand) {
            s.demand_prepare_us += chunks::us(t.elapsed());
            s.demand_prepare_cycles += demand_cycles
                .and_then(|start| dx::thread_cycles()?.checked_sub(start))
                .unwrap_or_default();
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
            match self.upload_terrain_page(&page.vertices, chunks::UploadKind::Demand) {
                Ok(mesh) => {
                    if let Some(s) = &mut self.chunks.frame {
                        for key in &page.sections {
                            let section = self.sections.get_mut(key).unwrap();
                            let count: u64 = section
                                .gpu
                                .iter()
                                .filter(|slice| slice.arena == id)
                                .map(|slice| slice.source.len() as u64)
                                .sum();
                            let bytes = count * page.encoding.stride() as u64;
                            section.history.demand(bytes, s);
                            if let chunks::GpuHistory::Deferred(since) = section.history {
                                s.vb_return_demand_n += 1;
                                s.vb_return_demand_bytes += bytes;
                                s.vb_return_demand_peak_us =
                                    s.vb_return_demand_peak_us.max(chunks::us(since.elapsed()));
                                section.history = chunks::GpuHistory::Fresh;
                            }
                        }
                    }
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
                            direct: false,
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
        if let (Some(s), Some(t)) = (&mut self.chunks.frame, demand) {
            s.demand_us += chunks::us(t.elapsed());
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
        self.chunks.latency = Default::default();
        self.chunks.inputs = Default::default();
        self.chunks.upload_view = None;
        self.chunks.retained.clear();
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
        self.chunks.live_encoded_bytes = 0;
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
        if self.chunks.frame.is_some() {
            self.chunks.latency.forget(&columns);
            self.chunks.inputs.forget(&columns);
        }
        let keys: Vec<_> = self
            .sections
            .keys()
            .filter(|k| columns.contains(&(k.0, k.2)))
            .collect();
        let mut removed_block_entities = false;
        for key in keys {
            self.release_gpu_section(key);
            if let Some(s) = self.sections.remove(&key) {
                if matches!(s.history, chunks::GpuHistory::Deferred(_))
                    && let Some(sample) = &mut self.chunks.frame
                {
                    sample.vb_unloaded_bytes +=
                        s.vertices.len() as u64 * s.vertices.encoding().stride() as u64;
                }
                if s.vertices.retained() {
                    self.chunks.retained.remove(&s.revision);
                }
                removed_block_entities |= !s.blocks.is_empty();
                self.mesh_bytes -= s.bytes;
                self.chunks.live_encoded_bytes -=
                    s.vertices.len() as u64 * s.vertices.encoding().stride() as u64;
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
            solid: Vec::new(),
            solid_bounds: None,
            solid_clusters: Box::default(),
            edge_boxes: Default::default(),
            translucent: None,
            vertices: Arc::new(dx::MeshData::new(&[])),
            gpu: Vec::new(),
            retry_after: 0,
            history: Default::default(),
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
