//! Consolidate small immutable VBs without decoding them on the render thread.
//! One bounded CPU job/result, no GPU objects or gameplay state cross the thread.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
mod materials;

type Snapshot = (SectionKey, u64, Arc<dx::MeshData>);
pub(super) struct Job {
    region: RegionKey,
    sections: Vec<Snapshot>,
    resident: bool,
    material_runs: Option<Vec<materials::Run>>,
    profile_decode: bool,
    trial: bool,
    block_decode: bool,
}
struct Prepared {
    region: RegionKey,
    sections: Vec<(SectionKey, u64, Range<u32>)>,
    resident: bool,
    encoded: dx::EncodedVertices,
    material_parts: Option<Vec<dx::UploadPart<usize>>>,
    material_decode: Option<Duration>,
    trial_decode: Option<WalkDecode>,
}
#[derive(Default)]
struct WalkDecode {
    wall: Duration,
    cycles: u64,
    retained: u64,
    compressed: u64,
}
#[derive(Default)]
struct DecodeStats {
    jobs: u64,
    bytes: u64,
    wall: Duration,
    max: Duration,
}
pub(super) enum Work {
    Compact(Job),
    Upload(upload::Job),
    Shadow(shadows::Batch),
    ReleaseShadow(shadows::Released),
    #[cfg(feature = "legacy-d3d9-dev")]
    PackVisible(visible_pack::Job),
}
pub(in super::super) struct Compactor {
    pub(super) jobs: SyncSender<Work>,
    done: Receiver<std::result::Result<Prepared, String>>,
    pub(super) upload_done: Receiver<Vec<upload::Ready>>,
    pub(super) streamed: Receiver<upload::Ready>,
    pub(super) upload_ready: VecDeque<upload::Ready>,
    pub(super) upload_batches: [u64; 2],
    pub(super) upload_quota: Arc<AtomicUsize>,
    pub(super) upload_count: Arc<AtomicUsize>,
    pub(super) upload_epoch: Arc<AtomicUsize>,
    pub(super) shadow_done: Receiver<shadows::Finished>,
    pub(super) shadow_queue: dx::ShadowQueue<SectionKey>,
    pub(super) shadow_busy: bool,
    pub(super) shadow_stats: [u64; 3],
    pub(super) busy: bool,
    material_decode: DecodeStats,
    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) visible_packs: Receiver<visible_pack::Finished>,
    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) visible_pack_busy: bool,
}
impl Compactor {
    pub(in super::super) fn new(
        layout: Arc<dx::AtlasSet>,
        hardware: bool,
        cull_solid: bool,
    ) -> Option<Self> {
        // One slot each for compaction, deferred shadow compression and its release.
        let (jobs, input) = mpsc::sync_channel::<Work>(upload::MAX_JOBS + 3);
        let (output, done) = mpsc::sync_channel(1);
        let (uploads, upload_done) = mpsc::sync_channel(2);
        // Every result still owns a job permit until consumed or cancelled.
        // These slots drain the same MAX_JOBS permits under either byte limit.
        let (stream, streamed) = mpsc::sync_channel(upload::MAX_JOBS);
        let (shadows, shadow_done) = mpsc::sync_channel(1);
        #[cfg(feature = "legacy-d3d9-dev")]
        let (visible_output, visible_packs) = mpsc::sync_channel(1);
        let upload_quota = Arc::new(AtomicUsize::new(0));
        let upload_count = Arc::new(AtomicUsize::new(0));
        let upload_epoch = Arc::new(AtomicUsize::new(0));
        let epoch = upload_epoch.clone();
        std::thread::Builder::new()
            .name("d3d9 section staging".into())
            .spawn(move || {
                let mut scratch = convert::Scratch::new(cull_solid);
                let mut next = None;
                while let Some(work) = next.take().or_else(|| input.recv().ok()) {
                    let job = match work {
                        Work::Shadow(job) => {
                            let finished = shadows::prepare(job, &mut scratch, || {
                                next = input.try_recv().ok();
                                next.is_some()
                            });
                            if shadows.send(finished).is_err() {
                                break;
                            }
                            continue;
                        }
                        Work::ReleaseShadow(source) => {
                            drop(source);
                            continue;
                        }
                        #[cfg(feature = "legacy-d3d9-dev")]
                        Work::PackVisible(job) => {
                            let ready = job.prepare();
                            let _ = crate::spans::take_raw();
                            if visible_output.send(ready).is_err() {
                                break;
                            }
                            continue;
                        }
                        Work::Upload(job) => {
                            if let Some(run) = job.trial().filter(|r| r.optimized).cloned() {
                                // Publish immediately. The render thread already groups
                                // adjacent results by region in one arrival batch per frame.
                                let ready =
                                    upload::prepare(job, &layout, &mut scratch, &epoch, hardware);
                                let started = Instant::now();
                                if stream.send(ready).is_err() {
                                    break;
                                }
                                run.send_us
                                    .fetch_add(chunks::us(started.elapsed()), Ordering::Relaxed);
                                continue;
                            }
                            let (ready, pending) = upload::prepare_batch(
                                job,
                                &input,
                                &layout,
                                &mut scratch,
                                &epoch,
                                hardware,
                            );
                            next = pending;
                            if uploads.send(ready).is_err() {
                                break;
                            }
                            continue;
                        }
                        Work::Compact(job) => job,
                    };
                    let prepare = || -> std::result::Result<Prepared, String> {
                        let _span = crate::spans::guard("d3d9_mesh_compact");
                        let mut sections = Vec::new();
                        let encoding = job
                            .sections
                            .first()
                            .map_or(dx::VertexEncoding::Full, |s| s.2.encoding());
                        let mut combined = dx::EncodedVertices::empty(encoding);
                        let material_compaction = job.material_runs.is_some();
                        let decode_start =
                            (material_compaction && job.profile_decode).then(Instant::now);
                        let cycles = job.trial.then(dx::thread_cycles).flatten();
                        let start = job.trial.then(Instant::now);
                        let mut stats = WalkDecode::default();
                        for (key, revision, data) in job.sections {
                            if job.trial {
                                if data.retained() {
                                    stats.retained += data.bytes();
                                } else if data.is_compressed() {
                                    stats.compressed +=
                                        (data.len() * data.encoding().stride()) as u64;
                                }
                            }
                            let first = combined.len() as u32;
                            if job.block_decode {
                                combined.append_mesh_blocks(&data)?;
                            } else if material_compaction {
                                combined.append_mesh_for_material_compaction(&data)?;
                            } else {
                                combined.append_mesh(&data)?;
                            }
                            sections.push((key, revision, first..combined.len() as u32));
                        }
                        let material_decode = decode_start.map(|start| start.elapsed());
                        let trial_decode = start.map(|t| {
                            stats.wall = t.elapsed();
                            stats.cycles = cycles
                                .and_then(|before| dx::thread_cycles()?.checked_sub(before))
                                .unwrap_or_default();
                            stats
                        });
                        let (encoded, material_parts) = match job
                            .material_runs
                            .and_then(|runs| materials::pack(&combined, runs))
                        {
                            Some((encoded, parts)) => (encoded, Some(parts)),
                            None => (combined, None),
                        };
                        Ok(Prepared {
                            region: job.region,
                            sections,
                            resident: job.resident,
                            encoded,
                            material_parts,
                            material_decode,
                            trial_decode,
                        })
                    };
                    let prepared = prepare();
                    let _ = crate::spans::take_raw();
                    if output.send(prepared).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs,
            done,
            upload_done,
            streamed,
            upload_ready: VecDeque::new(),
            upload_batches: [0; 2],
            upload_quota,
            upload_count,
            upload_epoch,
            shadow_done,
            shadow_queue: dx::ShadowQueue::new(8 << 20),
            shadow_busy: false,
            shadow_stats: [0; 3],
            busy: false,
            material_decode: DecodeStats::default(),
            #[cfg(feature = "legacy-d3d9-dev")]
            visible_packs,
            #[cfg(feature = "legacy-d3d9-dev")]
            visible_pack_busy: false,
        })
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) fn can_pack_visible(&self) -> bool {
        !self.busy
            && !self.shadow_busy
            && !self.visible_pack_busy
            && self.upload_count.load(Ordering::Relaxed) == 0
    }

    pub(in super::super) fn log_material_decode(&mut self) {
        let stats = std::mem::take(&mut self.material_decode);
        if stats.jobs != 0 {
            log::info!(
                "D3D9 material_compaction_decode jobs={} bytes={} wall_ms={:.3} max_ms={:.3}",
                stats.jobs,
                stats.bytes,
                stats.wall.as_secs_f64() * 1e3,
                stats.max.as_secs_f64() * 1e3,
            );
        }
    }
}
impl Renderer {
    pub(in super::super) fn collect_compaction(&mut self) -> Result<()> {
        let Some(worker) = &mut self.compactor else {
            return Ok(());
        };
        let Ok(result) = worker.done.try_recv() else {
            return Ok(());
        };
        worker.busy = false;
        let prepared = match result {
            Ok(value) => value,
            Err(error) => {
                log::warn!("D3D9 compaction decode: {error}");
                return Ok(());
            }
        };
        if let (Some(s), Some(stats)) = (&mut self.chunks.frame, prepared.trial_decode) {
            s.decode_us += chunks::us(stats.wall);
            s.decode_raw_bytes += stats.retained;
            s.worker_compressed_bytes += stats.compressed;
            s.worker_decode_cycles += stats.cycles;
        }
        if let Some(wall) = prepared.material_decode {
            let stats = &mut worker.material_decode;
            stats.jobs += 1;
            stats.bytes += prepared.encoded.bytes().len() as u64;
            stats.wall += wall;
            stats.max = stats.max.max(wall);
        }
        if prepared.sections.iter().any(|(key, revision, _)| {
            self.sections
                .get(key)
                .is_none_or(|s| s.revision != *revision || s.gpu.is_empty() == prepared.resident)
        }) {
            return Ok(());
        }
        if !prepared.resident
            && (self.gpu_mesh_bytes + prepared.encoded.bytes().len() as u64 > self.mesh_budget
                || prepared
                    .sections
                    .iter()
                    .any(|(key, _, _)| !self.occlusion.contains(*key)))
        {
            return Ok(());
        }
        // Allocate first: a failed optimization must keep the old scene drawable.
        let source = if prepared.resident {
            chunks::UploadKind::Compact
        } else {
            chunks::UploadKind::Prefetch
        };
        let uploaded = self.upload_terrain_page(&prepared.encoded, source);
        let mesh = match uploaded {
            Ok(mesh) => mesh,
            Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
            Err(error) => {
                self.compact_scan = self.frames + 120;
                self.prefetch_scan = self.frames + 120;
                log::warn!("D3D9 background upload: {error}; keeping old buffers/shadows");
                return Ok(());
            }
        };
        self.next_arena += 1;
        let id = self.next_arena;
        let mut keys = Vec::new();
        let mut parts = prepared
            .material_parts
            .map(|parts| parts.into_iter().peekable());
        let material_packed = parts.is_some();
        for (slot, (key, _, source)) in prepared.sections.into_iter().enumerate() {
            self.release_gpu_section(key);
            let section = self.sections.get_mut(&key).unwrap();
            if !prepared.resident {
                if let Some(s) = &mut self.chunks.frame
                    && matches!(section.history, chunks::GpuHistory::Pruned)
                {
                    let bytes = source.len() as u64 * prepared.encoded.encoding().stride() as u64;
                    s.prefetch_pruned_bytes += bytes;
                }
                if let Some(s) = &mut self.chunks.frame
                    && let chunks::GpuHistory::Deferred(since) = section.history
                {
                    s.vb_return_prefetch_n += 1;
                    s.vb_return_prefetch_bytes +=
                        source.len() as u64 * prepared.encoded.encoding().stride() as u64;
                    s.vb_return_prefetch_peak_us = s
                        .vb_return_prefetch_peak_us
                        .max(chunks::us(since.elapsed()));
                }
                section.history = chunks::GpuHistory::Fresh;
            }
            let gpu = &mut section.gpu;
            if let Some(parts) = &mut parts {
                while let Some(part) = parts.next_if(|p| p.key == slot) {
                    gpu.push(GpuSlice {
                        arena: id,
                        first: part.first,
                        source: part.source,
                    });
                }
            } else {
                gpu.push(GpuSlice {
                    arena: id,
                    first: source.start,
                    source: 0..source.len() as u32,
                });
            }
            keys.push(key);
        }
        self.gpu_mesh_bytes += mesh.bytes();
        self.arenas.insert(
            id,
            Arena {
                mesh,
                region: prepared.region,
                live: prepared.encoded.len() as u32,
                last_used: self.frames + 1,
                sections: keys,
                material_packed,
                direct: false,
            },
        );
        if prepared.resident {
            self.compactions += 1;
        } else {
            self.eager_sections += self.arenas[&id].sections.len() as u64;
        }
        Ok(())
    }
    pub(in super::super) fn schedule_compaction(&mut self) {
        if self.compactor.as_ref().is_none_or(|w| w.busy) {
            return;
        }
        // Interleave one bounded resident merge with bulk conversion. Waiting
        // for an entirely empty upload queue left thousands of small VBs live
        // during loading, followed by minutes of draw-call warmup. Demand-only
        // prefetch can wait; it must not displace incoming visible sections.
        if self
            .compactor
            .as_ref()
            .is_some_and(|w| w.upload_quota.load(Ordering::Relaxed) == 0)
            && self.schedule_prefetch()
        {
            return;
        }
        if self.frames < self.compact_scan + 8 {
            return;
        }
        self.compact_scan = self.frames;
        let limit = self.device.max_vertices(); // at most 2 MiB of prepared vertices
        let mut regions = HashMap::<(RegionKey, dx::VertexEncoding), (usize, usize)>::default();
        for arena in self.arenas.values() {
            let entry = regions
                .entry((arena.region, arena.mesh.encoding()))
                .or_default();
            entry.0 += 1;
            entry.1 += arena.live as usize;
        }
        let Some(((region, encoding), _)) = regions
            .into_iter()
            .filter(|(_, (pages, live))| *pages > live.div_ceil(limit) * 2 + 1)
            .max_by_key(|(_, (pages, live))| pages - live.div_ceil(limit))
        else {
            return;
        };
        let mut pages: Vec<_> = self
            .arenas
            .iter()
            .filter(|(_, a)| a.region == region && a.mesh.encoding() == encoding)
            .collect();
        pages.sort_unstable_by_key(|(_, a)| a.live);
        let mut chosen = FxHashSet::default();
        let mut vertices = 0;
        let mut covered = 0;
        for (&id, arena) in pages {
            let extra: Vec<_> = arena
                .sections
                .iter()
                .copied()
                .filter(|key| {
                    !chosen.contains(key)
                        && self
                            .sections
                            .get(key)
                            .is_some_and(|s| s.gpu.iter().any(|g| g.arena == id))
                })
                .collect();
            let count: usize = extra.iter().map(|k| self.sections[k].vertices.len()).sum();
            if vertices + count <= limit {
                vertices += count;
                chosen.extend(extra);
                covered += 1;
            }
        }
        if covered < 3 || vertices == 0 {
            return;
        }
        let sections: Vec<_> = chosen
            .into_iter()
            .map(|key| {
                let section = &self.sections[&key];
                (key, section.revision, section.vertices.clone())
            })
            .collect();
        let material_runs = if self.device.caps.software_vertices {
            materials::plan(
                sections
                    .iter()
                    .map(|(key, _, data)| (data.len(), self.sections[key].solid.as_slice())),
            )
        } else {
            None
        };
        let worker = self.compactor.as_mut().unwrap();
        worker.busy = worker
            .jobs
            .try_send(Work::Compact(Job {
                region,
                sections,
                resident: true,
                material_runs,
                profile_decode: self.diagnostics,
                trial: self.chunks.run.is_some(),
                block_decode: self.chunks.run.as_ref().is_some_and(|run| run.block_decode),
            }))
            .is_ok();
    }
    fn schedule_prefetch(&mut self) -> bool {
        if self.frames < self.prefetch_scan || self.occlusion.reach().is_none() {
            return false;
        }
        self.prefetch_scan = self.frames + 32;
        let limit = self.device.max_vertices().min(
            (self.mesh_budget.saturating_sub(self.gpu_mesh_bytes) / size_of::<dx::Vertex>() as u64)
                as usize,
        );
        let now = self.chunks.upload_view.as_ref().map(|_| Instant::now());
        let ready = |key: SectionKey, s: &Section| {
            s.gpu.is_empty()
                && !s.vertices.is_empty()
                && s.vertices.len() <= limit
                && self.frames >= s.retry_after
                && self.occlusion.contains(key)
                && self.prefetch_ready(key, s.history, now)
        };
        let Some((key, _)) = self.sections.iter().find(|(k, s)| ready(*k, s)) else {
            return false;
        };
        let region = region_key(key);
        let encoding = self.sections[&key].vertices.encoding();
        let mut count = 0;
        let sections = self
            .sections
            .iter()
            .filter_map(|(key, section)| {
                if region_key(key) == region
                    && (!self.device.compact_vertices() || section.vertices.encoding() == encoding)
                    && ready(key, section)
                    && count + section.vertices.len() <= limit
                {
                    count += section.vertices.len();
                    Some((key, section.revision, section.vertices.clone()))
                } else {
                    None
                }
            })
            .collect();
        let worker = self.compactor.as_mut().unwrap();
        worker.busy = worker
            .jobs
            .try_send(Work::Compact(Job {
                region,
                sections,
                resident: false,
                material_runs: None,
                profile_decode: false,
                trial: self.chunks.run.is_some(),
                block_decode: self.chunks.run.as_ref().is_some_and(|run| run.block_decode),
            }))
            .is_ok();
        self.prefetch_scan = self.frames + 1;
        worker.busy
    }
}
