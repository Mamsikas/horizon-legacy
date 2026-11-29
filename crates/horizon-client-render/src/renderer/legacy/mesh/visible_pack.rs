//! Reuse immutable solid SWVP ranges independently of other visible batches.
use super::*;

const STABLE_FRAMES: u64 = 16;
const RETRY_FRAMES: u64 = 120;
const VB_BYTES: usize = 1 << 20;
const DECODE_BYTES: usize = 8 << 20;
const MAX_BATCHES: usize = 16;
const MAX_SOURCES: usize = 256;
const MAX_PIECES: usize = 1024;
const MIN_RANGES: usize = 4;
const STRIDE: usize = size_of::<dx::Vertex>();

type BatchKey = (usize, bool, u64, dx::FogProgram);
type Batches = BTreeMap<BatchKey, DrawBatch>;

struct Draw {
    key: BatchKey,
    ranges: Vec<(u32, u32)>,
    start: u32,
    count: u32,
    saved_draws: u32,
    active: bool,
}

fn validate_draws(draws: &mut [Draw], batches: &Batches) -> u32 {
    let mut saved = 0;
    for draw in draws {
        // Arena ids identify immutable vertex bytes. The rest of the key and
        // the exact ordered ranges identify which bytes this batch may use.
        draw.active = batches
            .get(&draw.key)
            .is_some_and(|b| b.next == draw.ranges);
        if draw.active {
            saved += draw.saved_draws;
        }
    }
    saved
}

struct Tracked {
    key: BatchKey,
    ranges: Vec<(u32, u32)>,
    vertices: usize,
    since: u64,
    considered: bool,
}

impl Tracked {
    fn stable(&self, frame: u64) -> bool {
        !self.ranges.is_empty() && frame.saturating_sub(self.since) >= STABLE_FRAMES
    }

    fn observe(&mut self, ranges: &[(u32, u32)], vertices: usize, frame: u64) {
        if self.ranges == ranges {
            return;
        }
        self.ranges.clear();
        if self.ranges.try_reserve(ranges.len()).is_ok() {
            self.ranges.extend_from_slice(ranges);
        }
        self.vertices = vertices;
        self.since = frame;
        self.considered = false;
    }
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
        let candidates = &renderer.visible_pack.tracked;
        job.draws.try_reserve_exact(candidates.len()).ok()?;
        for candidate in candidates.iter().filter(|c| c.stable(renderer.frames)) {
            let key = candidate.key;
            let vertices = candidate.vertices;
            if job.vertices + vertices > vertex_limit {
                continue;
            }
            let Some(slices) = arena_slices(renderer, key.2) else {
                continue;
            };
            let mut ranges = Vec::new();
            ranges.try_reserve_exact(candidate.ranges.len()).ok()?;
            ranges.extend_from_slice(&candidate.ranges);
            let before = (job.sources.len(), job.pieces.len(), job.decoded_vertices);
            let all_present = ranges.iter().all(|&(first, count)| {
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
                    saved_draws: (ranges.len() - 1) as u32,
                    ranges,
                    active: false,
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

    fn saved_draws(&self) -> u32 {
        self.draws.iter().map(|draw| draw.saved_draws).sum()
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
    saved_draws: u32,
}

impl Packed {
    pub(in super::super) fn draw(&self, device: &mut dx::Device, key: BatchKey) -> Result<bool> {
        let Ok(index) = self.draws.binary_search_by_key(&key, |draw| draw.key) else {
            return Ok(false);
        };
        let draw = &self.draws[index];
        if !draw.active {
            return Ok(false);
        }
        device.draw(&self.mesh, draw.start, draw.count)?;
        device.profile_solid_pack(draw.saved_draws, draw.count);
        Ok(true)
    }
}

#[derive(Default)]
pub(in super::super) struct Cache {
    generation: u64,
    tracked: smallvec::SmallVec<[Tracked; MAX_BATCHES]>,
    observed: bool,
    next_attempt: u64,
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
        self.tracked.clear();
        self.observed = false;
        self.next_attempt = 0;
        self.packed = None;
    }

    pub(in super::super) fn packed(&self) -> Option<&Packed> {
        self.packed.as_ref().filter(|p| p.saved_draws != 0)
    }

    fn observe(&mut self, batches: &Batches, vertex_limit: usize, frame: u64) {
        self.observed = true;
        let lost_coverage = self.packed.as_mut().is_some_and(|packed| {
            let saved_draws = validate_draws(&mut packed.draws, batches);
            std::mem::replace(&mut packed.saved_draws, saved_draws) > saved_draws
        });

        let mut candidates =
            smallvec::SmallVec::<[(&BatchKey, &DrawBatch, usize); MAX_BATCHES]>::new();
        for (key, batch) in batches {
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
        self.tracked
            .retain(|tracked| candidates.iter().any(|(key, _, _)| **key == tracked.key));
        for (&key, batch, vertices) in candidates {
            if let Some(tracked) = self.tracked.iter_mut().find(|tracked| tracked.key == key) {
                tracked.observe(&batch.next, vertices, frame);
                if lost_coverage {
                    tracked.considered = false;
                }
            } else {
                let mut tracked = Tracked {
                    key,
                    ranges: Vec::new(),
                    vertices,
                    since: frame,
                    considered: false,
                };
                tracked.observe(&batch.next, vertices, frame);
                self.tracked.push(tracked);
            }
        }
        self.tracked
            .sort_unstable_by_key(|t| (std::cmp::Reverse(t.ranges.len()), t.key));
    }

    pub(in super::super) fn log(&self) {
        if self.attempts != 0 {
            let (bytes, batches) = self.packed.as_ref().map_or((0, 0), |p| {
                (p.mesh.bytes(), p.draws.iter().filter(|d| d.active).count())
            });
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
        let headroom = self.mesh_budget.saturating_sub(self.gpu_mesh_bytes);
        let limit = headroom.min(VB_BYTES as u64);
        let max_vertices = self.device.max_vertices().min(limit as usize / STRIDE);
        let cache = &mut self.visible_pack;
        if cache
            .packed
            .as_ref()
            .is_some_and(|p| !p.mesh.resident() || p.mesh.bytes() > limit)
        {
            cache.invalidate();
        }
        if enabled && (!self.solid_reused || !cache.observed) {
            let _span = crate::spans::guard("d3d9_solid_pack_match");
            cache.observe(&self.solid_batches, max_vertices, self.frames);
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
                        match ready.result {
                            Ok(mut prepared) => {
                                let saved_draws =
                                    validate_draws(&mut prepared.draws, &self.solid_batches);
                                if saved_draws <= cache.packed().map_or(0, |p| p.saved_draws) {
                                    cache.stale += 1;
                                    return Ok(());
                                }
                                let bytes = prepared.encoded.bytes().len() as u64;
                                let old = cache.packed.as_ref().map_or(0, |p| p.mesh.bytes());
                                if bytes > limit || bytes + old > headroom {
                                    cache.rejected += 1;
                                    return Ok(());
                                }
                                let _span = crate::spans::guard("d3d9_solid_pack_upload");
                                match self.device.mesh_encoded(&prepared.encoded) {
                                    Ok(mesh) => {
                                        cache.packed = Some(Packed {
                                            mesh,
                                            draws: prepared.draws,
                                            saved_draws,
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
        if !enabled || self.frames < cache.next_attempt || !worker.can_pack_visible() {
            return Ok(());
        }
        if cache
            .tracked
            .iter()
            .any(|t| !t.considered && t.stable(self.frames))
        {
            cache.next_attempt = self.frames.saturating_add(RETRY_FRAMES);
            for tracked in &mut cache.tracked {
                tracked.considered |= tracked.stable(self.frames);
            }
            cache.attempts += 1;
            let generation = cache.generation;
            let saved_draws = cache.packed().map_or(0, |p| p.saved_draws);
            let _span = crate::spans::guard("d3d9_solid_pack_plan");
            if let Some(job) = Job::plan(self, generation, max_vertices)
                .filter(|job| job.saved_draws() > saved_draws)
            {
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

    #[test]
    fn an_unchanged_batch_stays_eligible_when_a_neighbor_changes() {
        let a = (0, false, 1, dx::FogProgram::Unfogged);
        let b = (0, false, 2, dx::FogProgram::Unfogged);
        let ranges = vec![(0, 4), (8, 4), (16, 4), (24, 4)];
        let mut batches = Batches::new();
        for key in [a, b] {
            batches.entry(key).or_default().next = ranges.clone();
        }
        let mut cache = Cache::default();
        cache.observe(&batches, 32, 1);
        let mut draws = [a, b].map(|key| Draw {
            key,
            ranges: ranges.clone(),
            start: 0,
            count: 16,
            saved_draws: 3,
            active: false,
        });
        assert_eq!(validate_draws(&mut draws, &batches), 6);
        batches.get_mut(&b).unwrap().next[3].0 = 28;
        cache.observe(&batches, 32, 1 + STABLE_FRAMES);
        assert_eq!(validate_draws(&mut draws, &batches), 3);
        assert!(draws[0].active);
        assert!(!draws[1].active);
        assert!(cache.tracked[0].stable(1 + STABLE_FRAMES));
        assert!(!cache.tracked[1].stable(1 + STABLE_FRAMES));
        batches.remove(&a);
        assert_eq!(validate_draws(&mut draws, &batches), 0);
    }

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
