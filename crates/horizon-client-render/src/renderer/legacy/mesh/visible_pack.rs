//! Copy the exact solid SWVP ranges of a stable plan into one immutable VB.
use super::*;

const STABLE_FRAMES: u32 = 16;
const VB_BYTES: usize = 1 << 20;
const DECODE_BYTES: usize = 8 << 20;
const MAX_BATCHES: usize = 16;
const MAX_SOURCES: usize = 256;
const MAX_PIECES: usize = 1024;
const MIN_RANGES: usize = 4;
const STRIDE: usize = size_of::<dx::Vertex>();

type BatchKey = (usize, bool, u64, dx::FogProgram);

struct Draw {
    key: BatchKey,
    start: u32,
    count: u32,
    saved_draws: u32,
}

struct Piece {
    source: usize,
    range: Range<usize>,
}

pub(super) struct Job {
    generation: u64,
    sources: Vec<Arc<dx::MeshData>>,
    decoded_vertices: usize,
    pieces: Vec<Piece>,
    vertices: usize,
    draws: Vec<Draw>,
}

struct Slice<'a> {
    arena: Range<u32>,
    source_start: u32,
    key: SectionKey,
    shadow: &'a Arc<dx::MeshData>,
}

fn arena_slices(renderer: &Renderer, id: u64) -> Option<Vec<Slice<'_>>> {
    let arena = renderer.arenas.get(&id)?;
    if arena.sections.len() > MAX_SOURCES || !arena.mesh.resident() {
        return None;
    }
    let mut slices = Vec::new();
    slices.try_reserve_exact(MAX_PIECES).ok()?;
    for key in &arena.sections {
        let Some(section) = renderer.sections.get(key) else {
            continue;
        };
        for part in section.gpu.iter().filter(|part| part.arena == id) {
            let count = part.source.end.checked_sub(part.source.start)?;
            if count == 0
                || (part.first | part.source.start | count) % 4 != 0
                || part.source.end as usize > section.vertices.len()
                || section.vertices.encoding() != dx::VertexEncoding::Full
                || slices.len() == MAX_PIECES
            {
                return None;
            }
            slices.push(Slice {
                arena: part.first..part.first.checked_add(count)?,
                source_start: part.source.start,
                key: *key,
                shadow: &section.vertices,
            });
        }
    }
    slices.sort_unstable_by_key(|s| s.arena.start);
    if slices.windows(2).any(|s| s[0].arena.end > s[1].arena.start) {
        return None;
    }
    Some(slices)
}

fn cover(
    slices: &[Slice<'_>],
    first: u32,
    count: u32,
    mut piece: impl FnMut(&Slice<'_>, Range<usize>) -> Option<()>,
) -> Option<()> {
    if count == 0 || (first | count) % 4 != 0 {
        return None;
    }
    let end = first.checked_add(count)?;
    let mut vertex = first;
    for slice in &slices[slices.partition_point(|s| s.arena.end <= first)..] {
        if slice.arena.start > vertex {
            break;
        }
        let start = (slice.source_start + (vertex - slice.arena.start)) as usize;
        let next = end.min(slice.arena.end);
        piece(slice, start..start + (next - vertex) as usize)?;
        vertex = next;
        if vertex == end {
            return Some(());
        }
    }
    // Old arenas can contain holes from unloaded sections. A missing source
    // anywhere in a submitted range makes this batch ineligible to pack.
    None
}

impl Job {
    fn plan(renderer: &Renderer, generation: u64, vertex_limit: usize) -> Option<Self> {
        let mut candidates =
            smallvec::SmallVec::<[(&BatchKey, &DrawBatch, usize); MAX_BATCHES]>::new();
        for (key, batch) in &renderer.solid_batches {
            if !(MIN_RANGES..=MAX_PIECES).contains(&batch.next.len()) {
                continue;
            }
            let vertices = batch.next.iter().map(|&(_, count)| count as usize).sum();
            if vertices > vertex_limit {
                continue;
            }
            let index =
                candidates.partition_point(|(_, other, _)| other.next.len() >= batch.next.len());
            if index < MAX_BATCHES {
                if candidates.len() == MAX_BATCHES {
                    candidates.pop();
                }
                candidates.insert(index, (key, batch, vertices));
            }
        }
        if candidates.is_empty() {
            return None;
        }
        let mut job = Self {
            generation,
            sources: Vec::new(),
            decoded_vertices: 0,
            pieces: Vec::new(),
            vertices: 0,
            draws: Vec::new(),
        };
        let mut seen = HashMap::default();
        seen.try_reserve(MAX_SOURCES).ok()?;
        job.sources.try_reserve_exact(MAX_SOURCES).ok()?;
        job.pieces.try_reserve_exact(MAX_PIECES).ok()?;
        job.draws.try_reserve_exact(candidates.len()).ok()?;
        for (&key, batch, vertices) in candidates {
            if job.vertices + vertices > vertex_limit {
                continue;
            }
            let Some(slices) = arena_slices(renderer, key.2) else {
                continue;
            };
            let before = (job.sources.len(), job.pieces.len(), job.decoded_vertices);
            let all_present = batch.next.iter().all(|&(first, count)| {
                cover(&slices, first, count, |slice, range| {
                    if job.pieces.len() == MAX_PIECES {
                        return None;
                    }
                    let source = if let Some(&source) = seen.get(&slice.key) {
                        source
                    } else {
                        let length = slice.shadow.len();
                        let source = job.sources.len();
                        if source == MAX_SOURCES
                            || length > DECODE_BYTES / STRIDE - job.decoded_vertices
                        {
                            return None;
                        }
                        job.sources.push(slice.shadow.clone());
                        job.decoded_vertices += length;
                        seen.insert(slice.key, source);
                        source
                    };
                    job.pieces.push(Piece { source, range });
                    Some(())
                })
                .is_some()
            });
            if all_present {
                job.draws.push(Draw {
                    key,
                    start: job.vertices as u32,
                    count: vertices as u32,
                    saved_draws: (batch.next.len() - 1) as u32,
                });
                job.vertices += vertices;
            } else {
                job.sources.truncate(before.0);
                job.pieces.truncate(before.1);
                job.decoded_vertices = before.2;
                seen.retain(|_, index| *index < before.0);
            }
        }
        job.draws.sort_unstable_by_key(|draw| draw.key);
        (!job.draws.is_empty()).then_some(job)
    }

    pub(super) fn prepare(self) -> Finished {
        let generation = self.generation;
        let decoded_bytes = self.decoded_vertices * STRIDE;
        let started = Instant::now();
        let _span = crate::spans::guard("d3d9_solid_pack_decode");
        let result = self.encode();
        Finished {
            generation,
            decoded_bytes,
            wall: started.elapsed(),
            result,
        }
    }

    fn encode(self) -> std::result::Result<Prepared, String> {
        let mut decoded = dx::EncodedVertices::empty(dx::VertexEncoding::Full);
        let mut encoded = dx::EncodedVertices::empty(dx::VertexEncoding::Full);
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(self.sources.len())
            .map_err(|e| e.to_string())?;
        decoded
            .try_reserve_vertices(self.decoded_vertices)
            .ok_or("solid pack decode allocation failed")?;
        encoded
            .try_reserve_vertices(self.vertices)
            .ok_or("solid pack output allocation failed")?;
        for source in self.sources {
            offsets.push(decoded.len());
            decoded.append_mesh_for_material_compaction(&source)?;
        }
        for Piece { source, range } in self.pieces {
            let offset = offsets[source];
            encoded.append_range(&decoded, offset + range.start..offset + range.end)?;
        }
        Ok(Prepared {
            encoded,
            draws: self.draws,
        })
    }
}

pub(super) struct Finished {
    generation: u64,
    decoded_bytes: usize,
    wall: Duration,
    result: std::result::Result<Prepared, String>,
}

struct Prepared {
    encoded: dx::EncodedVertices,
    draws: Vec<Draw>,
}

pub(in super::super) struct Packed {
    mesh: dx::Mesh,
    draws: Vec<Draw>,
}

impl Packed {
    pub(in super::super) fn draw(&self, device: &mut dx::Device, key: BatchKey) -> Result<bool> {
        let Ok(index) = self.draws.binary_search_by_key(&key, |draw| draw.key) else {
            return Ok(false);
        };
        let draw = &self.draws[index];
        device.draw(&self.mesh, draw.start, draw.count)?;
        device.profile_solid_pack(draw.saved_draws, draw.count);
        Ok(true)
    }
}

#[derive(Default)]
pub(in super::super) struct Cache {
    generation: u64,
    stable_frames: u32,
    attempted: bool,
    packed: Option<Packed>,
    attempts: u64,
    submitted: u64,
    uploads: u64,
    stale: u64,
    rejected: u64,
    decoded_bytes: u64,
    decode_wall: Duration,
    decode_max: Duration,
}

impl Cache {
    pub(in super::super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.stable_frames = 0;
        self.attempted = false;
        self.packed = None;
    }

    pub(in super::super) fn packed(&self) -> Option<&Packed> {
        self.packed.as_ref()
    }

    pub(in super::super) fn log(&self) {
        if self.attempts != 0 {
            let (bytes, batches) = self
                .packed
                .as_ref()
                .map_or((0, 0), |p| (p.mesh.bytes(), p.draws.len()));
            log::info!(
                "D3D9 solid_pack attempts={} submitted={} uploads={} stale={} rejected={} resident_bytes={} batches={} decoded_bytes={} decode_wall_ms={:.3} decode_max_ms={:.3}",
                self.attempts,
                self.submitted,
                self.uploads,
                self.stale,
                self.rejected,
                bytes,
                batches,
                self.decoded_bytes,
                self.decode_wall.as_secs_f64() * 1e3,
                self.decode_max.as_secs_f64() * 1e3,
            );
        }
    }
}

impl Renderer {
    pub(in super::super) fn update_visible_pack(&mut self) -> Result<()> {
        let enabled = self.device.pack_visible_solid();
        if !enabled
            && self
                .compactor
                .as_ref()
                .is_none_or(|worker| !worker.visible_pack_busy)
        {
            return Ok(());
        }
        let limit = self
            .mesh_budget
            .saturating_sub(self.gpu_mesh_bytes)
            .min(VB_BYTES as u64);
        let cache = &mut self.visible_pack;
        if enabled
            && (!self.solid_reused
                || cache
                    .packed
                    .as_ref()
                    .is_some_and(|p| !p.mesh.resident() || p.mesh.bytes() > limit))
        {
            cache.invalidate();
        }
        let Some(worker) = self.compactor.as_mut() else {
            return Ok(());
        };
        if worker.visible_pack_busy {
            use std::sync::mpsc::TryRecvError;
            match worker.visible_packs.try_recv() {
                Ok(ready) => {
                    worker.visible_pack_busy = false;
                    cache.decoded_bytes += ready.decoded_bytes as u64;
                    cache.decode_wall += ready.wall;
                    cache.decode_max = cache.decode_max.max(ready.wall);
                    if !enabled || ready.generation != cache.generation {
                        cache.stale += 1;
                    } else {
                        let _span = crate::spans::guard("d3d9_solid_pack_upload");
                        match ready.result {
                            Ok(prepared) if prepared.encoded.bytes().len() as u64 <= limit => {
                                match self.device.mesh_encoded(&prepared.encoded) {
                                    Ok(mesh) => {
                                        cache.packed = Some(Packed {
                                            mesh,
                                            draws: prepared.draws,
                                        });
                                        cache.uploads += 1;
                                    }
                                    Err(error) if dx::is_device_lost(error.as_ref()) => {
                                        return Err(error);
                                    }
                                    Err(error) => {
                                        log::debug!("D3D9 solid pack upload failed: {error}");
                                        cache.rejected += 1;
                                    }
                                }
                            }
                            _ => cache.rejected += 1,
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => worker.visible_pack_busy = false,
            }
        }
        if !enabled || !self.solid_reused || cache.attempted {
            return Ok(());
        }
        cache.stable_frames = (cache.stable_frames + 1).min(STABLE_FRAMES);
        if cache.stable_frames == STABLE_FRAMES && worker.can_pack_visible() {
            cache.attempted = true;
            cache.attempts += 1;
            let limit = self.device.max_vertices().min(limit as usize / STRIDE);
            let generation = cache.generation;
            let _span = crate::spans::guard("d3d9_solid_pack_plan");
            if let Some(job) = Job::plan(self, generation, limit) {
                let worker = self.compactor.as_mut().unwrap();
                if worker
                    .jobs
                    .try_send(compact::Work::PackVisible(job))
                    .is_ok()
                {
                    worker.visible_pack_busy = true;
                    self.visible_pack.submitted += 1;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertices(start: u32) -> Vec<dx::Vertex> {
        (start..start + 12)
            .map(|color| dx::Vertex {
                pos: [color as f32, -0.0, 1.0],
                color,
                uv: [0.25, 0.5],
                light: [0.75, 1.0],
            })
            .collect()
    }

    #[test]
    fn pack_preserves_submitted_quad_bytes_across_reordered_arena_slices() {
        let a = vertices(0);
        let b = vertices(12);
        let shadows = [
            Arc::new(dx::MeshData::new(&a)),
            Arc::new(dx::MeshData::new(&b)),
        ];
        let slices = [
            Slice {
                arena: 0..8,
                source_start: 4,
                key: (0, 0, 0),
                shadow: &shadows[0],
            },
            Slice {
                arena: 8..16,
                source_start: 0,
                key: (1, 0, 0),
                shadow: &shadows[1],
            },
            Slice {
                arena: 20..24,
                source_start: 0,
                key: (0, 0, 0),
                shadow: &shadows[0],
            },
        ];
        let mut pieces = Vec::new();
        for (first, count) in [(4, 12), (20, 4)] {
            cover(&slices, first, count, |slice, range| {
                pieces.push(Piece {
                    source: slice.key.0 as usize,
                    range,
                });
                Some(())
            })
            .unwrap();
        }
        let job = Job {
            generation: 7,
            sources: shadows.to_vec(),
            decoded_vertices: 24,
            pieces,
            vertices: 16,
            draws: Vec::new(),
        };
        let expected = [&a[8..12], &b[..8], &a[..4]].concat();
        let prepared = job.encode().unwrap();
        assert_eq!(
            prepared.encoded.bytes(),
            dx::EncodedVertices::new(&expected, false).bytes()
        );
        assert!(cover(&slices, 12, 12, |_, _| Some(())).is_none());
        assert!(cover(&slices, 5, 4, |_, _| Some(())).is_none());
    }
}
