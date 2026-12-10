use super::*;
use crate::block_entity_render::StaticSectionSnapshot;

const MAX_SECTIONS: usize = 256;
const BUILDS_PER_FRAME: usize = 4;
const UPLOAD_BYTES_PER_FRAME: usize = 512 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Context {
    reset: u64,
    atlas_presence: u64,
    nether_lighting: bool,
}

#[derive(Default)]
struct Section {
    revision: u64,
    // None records an unsupported section or a failed optional allocation.
    buffer: Option<Buffer>,
    #[cfg(feature = "legacy-d3d9-dev")]
    page_mesh: Option<Buffer>,
    #[cfg(feature = "legacy-d3d9-dev")]
    page_tried: bool,
}

impl Section {
    fn buffers(&self) -> impl Iterator<Item = &Buffer> {
        let buffers = self.buffer.iter();
        #[cfg(feature = "legacy-d3d9-dev")]
        let buffers = buffers.chain(&self.page_mesh);
        buffers
    }
}

struct Buffer {
    mesh: dx::Mesh,
    ranges: Box<[DrawRange]>,
}

struct DrawRange {
    page: usize,
    state: DrawState,
    first: u32,
    count: u32,
}

impl Buffer {
    fn bytes(&self) -> usize {
        self.mesh.bytes() as usize + std::mem::size_of_val(self.ranges.as_ref())
    }

    fn upload(
        device: &mut dx::Device,
        staging: &mut Vec<dx::Vertex>,
        batches: &[Batch],
    ) -> Result<Self> {
        staging.clear();
        let mut ranges = Vec::with_capacity(batches.len());
        for batch in batches {
            ranges.push(DrawRange {
                page: batch.page,
                state: DrawState {
                    fog: None,
                    ..batch.state
                },
                first: staging.len() as u32,
                count: batch.vertices.len() as u32,
            });
            staging.extend_from_slice(&batch.vertices);
        }
        let mesh = device.mesh(staging);
        staging.clear();
        Ok(Self {
            mesh: mesh?,
            ranges: ranges.into_boxed_slice(),
        })
    }
}

pub(in crate::renderer::legacy) struct Cache {
    sections: HashMap<[i32; 3], Section>,
    context: Option<Context>,
    catalog: Option<u64>,
    budget: usize,
    bytes: usize,
    uploads_left: usize,
    builds_left: usize,
    hits: u64,
    misses: u64,
    fallbacks: u64,
    draws: u64,
    uploaded_bytes: u64,
    warned: bool,
    #[cfg(feature = "legacy-d3d9-dev")]
    work: StaticWork,
    #[cfg(feature = "legacy-d3d9-dev")]
    page_disabled: bool,
}

#[cfg(feature = "legacy-d3d9-dev")]
#[derive(Default)]
struct StaticWork {
    resident_vertices: u64,
    submitted_vertices: u64,
    draws_saved: u64,
    fallback_source_vertices: u64,
    draws: u64,
}

impl Cache {
    pub fn new(budget: usize) -> Self {
        Self {
            sections: HashMap::default(),
            context: None,
            catalog: None,
            budget,
            bytes: 0,
            uploads_left: 0,
            builds_left: 0,
            hits: 0,
            misses: 0,
            fallbacks: 0,
            draws: 0,
            uploaded_bytes: 0,
            warned: false,
            #[cfg(feature = "legacy-d3d9-dev")]
            work: StaticWork::default(),
            #[cfg(feature = "legacy-d3d9-dev")]
            page_disabled: false,
        }
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) fn record_frame(&mut self, frame: &Frame) {
        use horizon_perf_format::{Counter, counter};
        static COUNTERS: std::sync::OnceLock<[Counter; 7]> = std::sync::OnceLock::new();
        let counters = COUNTERS.get_or_init(|| {
            [
                "dx9.entity.static_resident_vertices",
                "dx9.entity.static_sent_vertices",
                "dx9.entity.static_draws_saved",
                "dx9.entity.static_fallback_source_vertices",
                "dx9.entity.static_resident_draws",
                "dx9.entity.static_catalog_sections",
                "dx9.entity.static_visible_sections",
            ]
            .map(|name| counter(name, &[]))
        });
        let work = std::mem::take(&mut self.work);
        for (counter, delta) in counters.iter().zip([
            work.resident_vertices,
            work.submitted_vertices,
            work.draws_saved,
            work.fallback_source_vertices,
            work.draws,
            frame.static_block_entities.len() as u64,
            frame.visible_static_block_entity_sections.len() as u64,
        ]) {
            counter.add(delta);
        }
    }

    pub fn enabled(&self) -> bool {
        self.budget != 0
    }

    pub fn clear(&mut self) {
        self.sections.clear();
        self.context = None;
        self.catalog = None;
        self.bytes = 0;
    }

    pub fn begin(&mut self, frame: &Frame, reset: u64, atlas_presence: u64) {
        let context = Context {
            reset,
            atlas_presence,
            nether_lighting: frame.nether_lighting,
        };
        if self.context != Some(context) {
            self.clear();
            self.context = Some(context);
        }
        self.retain_catalog(
            frame.static_block_entity_stats.snapshot_revision,
            frame.static_block_entities,
        );
        self.uploads_left = UPLOAD_BYTES_PER_FRAME;
        self.builds_left = BUILDS_PER_FRAME;
    }

    fn retain_catalog(&mut self, revision: u64, snapshots: &[StaticSectionSnapshot]) {
        if self.catalog == Some(revision) {
            return;
        }
        // Published snapshots are sorted by section. Drop unloaded and changed
        // buffers without walking the catalog while its revision is stable.
        self.sections.retain(|key, entry| {
            snapshots
                .binary_search_by_key(key, |s| s.section)
                .is_ok_and(|at| snapshots[at].revision == entry.revision)
        });
        self.bytes = self
            .sections
            .values()
            .flat_map(Section::buffers)
            .map(Buffer::bytes)
            .sum();
        self.catalog = Some(revision);
    }

    fn can_build(&self, section: &StaticSectionSnapshot, capacity: usize) -> bool {
        let vertices = section.vertices.len();
        self.builds_left != 0
            && self.sections.len() < MAX_SECTIONS
            && !self.sections.contains_key(&section.section)
            && (4..=capacity).contains(&vertices)
            && vertices * size_of::<dx::Vertex>() <= self.uploads_left
            && vertices * size_of::<dx::Vertex>() <= self.budget - self.bytes
    }

    pub fn vertex_bytes(&self) -> u64 {
        self.sections
            .values()
            .flat_map(Section::buffers)
            .map(|b| b.mesh.bytes())
            .sum()
    }

    pub fn cpu_bytes(&self) -> usize {
        self.sections.capacity() * size_of::<([i32; 3], Section)>() + self.bytes
    }

    pub fn log(&self) {
        if self.enabled() {
            log::info!(
                "D3D9 static entity cache entries={} hits_total={} misses_total={} fallback_total={} draws_total={} upload_bytes_total={} retained_bytes={}",
                self.sections.len(),
                self.hits,
                self.misses,
                self.fallbacks,
                self.draws,
                self.uploaded_bytes,
                self.bytes
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_change_retires_changed_and_unloaded_sections() {
        let mut cache = Cache::new(8 << 20);
        for x in 0..3 {
            cache.sections.insert(
                [x, 0, 0],
                Section {
                    revision: 1,
                    buffer: None,
                    ..Default::default()
                },
            );
        }
        let snapshot = |x, revision| StaticSectionSnapshot {
            section: [x, 0, 0],
            origin: [x * 16, 0, 0],
            revision,
            entities: 0,
            vertices: Arc::from([]),
        };
        cache.retain_catalog(2, &[snapshot(0, 1), snapshot(1, 2)]);
        assert_eq!(
            cache.sections.keys().copied().collect::<Vec<_>>(),
            vec![[0, 0, 0]]
        );
    }
}

impl Renderer {
    pub(super) fn draw_static_entity_section(
        &mut self,
        frame: &Frame,
        section: &StaticSectionSnapshot,
        fog: Option<dx::Fog>,
    ) -> Result<()> {
        #[cfg(feature = "legacy-d3d9-dev")]
        let arm = self.device.entity_experiment();
        if !self.static_entities.enabled() {
            #[cfg(feature = "legacy-d3d9-dev")]
            if arm.is_some() {
                self.static_entities.work.fallback_source_vertices += section.vertices.len() as u64;
            }
            return self.draw_entities(frame, &section.vertices, fog, 2);
        }

        #[cfg(feature = "legacy-d3d9-dev")]
        if !self.static_entities.sections.contains_key(&section.section) {
            self.prioritize_ordinary_mesh(section.vertices.len() * size_of::<dx::Vertex>());
        }
        let build = self
            .static_entities
            .can_build(section, self.device.max_vertices());
        let mut uncached = None;
        if build {
            let _span = crate::spans::guard("d3d9_static_entity_build");
            self.static_entities.builds_left -= 1;
            self.static_entities.misses += 1;
            // Plain block-entity quads depend only on the snapshot, light
            // direction and atlas layout. Animated overlays take the live path.
            if section
                .vertices
                .chunks_exact(4)
                .all(|quad| quad[0].layer & 0xffff == 0)
            {
                let batches =
                    self.entity_batches(frame, &section.vertices, fog, 2, EntityLayout::Main)?;
                debug_assert!(batches.sprites.is_empty() && batches.glints.is_empty());
                self.retain_static_entity_buffer(section, &batches.pixels)?;
                uncached = Some(batches.pixels);
            } else {
                self.static_entities.sections.insert(
                    section.section,
                    Section {
                        revision: section.revision,
                        buffer: None,
                        ..Default::default()
                    },
                );
            }
        }

        #[cfg(feature = "legacy-d3d9-dev")]
        let use_page = arm == Some(dx::benchmark::EntityArm::StaticTexturePage)
            && self.prepare_static_page_mesh(frame, section, fog)?;
        let Some(buffer) = self
            .static_entities
            .sections
            .get(&section.section)
            .filter(|entry| entry.revision == section.revision)
            .and_then(|entry| entry.buffer.as_ref())
            .filter(|buffer| buffer.mesh.resident())
        else {
            #[cfg(feature = "legacy-d3d9-dev")]
            if arm.is_some() {
                self.static_entities.work.fallback_source_vertices += section.vertices.len() as u64;
            }
            self.static_entities.fallbacks += 1;
            let _span = crate::spans::guard("d3d9_static_entity_fallback");
            if let Some(batches) = uncached {
                return draw_pixels(
                    &mut self.device,
                    self.hud.atlas.view(),
                    &self.lightmap,
                    &batches,
                    false,
                );
            }
            return self.draw_entities(frame, &section.vertices, fog, 2);
        };

        let _span = crate::spans::guard("d3d9_static_entity_submit");
        self.static_entities.hits += u64::from(!build);
        let pixels = self.hud.atlas.view();
        #[cfg(feature = "legacy-d3d9-dev")]
        let (buffer, pixels) = if use_page {
            let alternate = self.static_entities.sections[&section.section]
                .page_mesh
                .as_ref()
                .unwrap();
            self.static_entities.work.draws_saved +=
                (buffer.ranges.len() - alternate.ranges.len()) as u64;
            (alternate, self.hud.atlas.static_page_view().unwrap())
        } else {
            (buffer, pixels)
        };
        pixels.prepare(&mut self.device)?;
        let textures = pixels.draw_textures();
        let before = self.device.draws;
        for range in &buffer.ranges {
            let Some(texture) = textures.get(range.page) else {
                continue;
            };
            #[cfg(feature = "legacy-d3d9-dev")]
            if arm.is_some() {
                self.static_entities.work.resident_vertices += u64::from(range.count);
                self.static_entities.work.submitted_vertices += u64::from(range.count);
            }
            self.device.state(
                DrawState {
                    fog,
                    linear: self.linear,
                    ..range.state
                },
                texture,
                Some(&self.lightmap),
            )?;
            self.device.draw(&buffer.mesh, range.first, range.count)?;
        }
        #[cfg(feature = "legacy-d3d9-dev")]
        if arm.is_some() {
            self.static_entities.work.draws += self.device.draws - before;
        }
        self.static_entities.draws += self.device.draws - before;
        Ok(())
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    fn prioritize_ordinary_mesh(&mut self, bytes: usize) {
        let cache = &self.static_entities;
        if bytes <= cache.budget
            && bytes > cache.budget - cache.bytes
            && self.hud.atlas.static_page_view().is_some()
        {
            self.discard_static_page();
            log::info!("D3D9 static entity page released for ordinary section residency");
        }
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    pub(in crate::renderer::legacy) fn end_static_page_trial(&mut self) {
        self.discard_static_page();
        self.static_entities.page_disabled = false;
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) fn discard_static_page(&mut self) {
        self.hud.atlas.drop_static_page();
        let cache = &mut self.static_entities;
        for section in cache.sections.values_mut() {
            if let Some(mesh) = section.page_mesh.take() {
                cache.bytes -= mesh.bytes();
            }
            section.page_tried = false;
        }
        cache.page_disabled = true;
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    fn prepare_static_page_mesh(
        &mut self,
        frame: &Frame,
        section: &StaticSectionSnapshot,
        fog: Option<dx::Fog>,
    ) -> Result<bool> {
        let key = section.section;
        let cache = &self.static_entities;
        let Some(entry) = cache
            .sections
            .get(&key)
            .filter(|e| e.revision == section.revision)
        else {
            return Ok(false);
        };
        let Some(ordinary) = entry.buffer.as_ref() else {
            return Ok(false);
        };
        if cache.page_disabled || !ordinary.mesh.resident() || ordinary.ranges.len() < 2 {
            return Ok(false);
        }

        if entry.page_mesh.is_none() {
            let ranges = ordinary.ranges.len();
            let vertices = ordinary.mesh.vertices as usize;
            let bytes = vertices * size_of::<dx::Vertex>();
            if entry.page_tried
                || cache.builds_left == 0
                || bytes > cache.uploads_left
                || ordinary.bytes() > cache.budget - cache.bytes
            {
                return Ok(false);
            }
            let _span = crate::spans::guard("d3d9_static_entity_page_build");
            if self.hud.atlas.static_page_view().is_none() {
                let room = self.texture_budget.saturating_sub(self.texture_bytes());
                match self
                    .hud
                    .atlas
                    .enable_static_page(self.device.caps.max_texture, room)
                {
                    Ok(true) => {}
                    result => {
                        log::info!("D3D9 static entity page unavailable: {result:?}");
                        self.static_entities.page_disabled = true;
                        return Ok(false);
                    }
                }
            }
            self.static_entities.builds_left -= 1;
            self.static_entities
                .sections
                .get_mut(&key)
                .unwrap()
                .page_tried = true;
            let batches =
                self.entity_batches(frame, &section.vertices, fog, 2, EntityLayout::Static)?;
            let batches = &batches.pixels;
            log::info!(
                "D3D9 static entity page section={key:?} revision={} main_ranges={ranges} page_ranges={} vertices={vertices}",
                section.revision,
                batches.len()
            );
            // Only a lossless reduction in contiguous material ranges can pay
            // for an extra resident mesh. Leave the ordinary mesh available.
            if batches.len() >= ranges
                || batches.iter().map(|b| b.vertices.len()).sum::<usize>() != vertices
            {
                return Ok(false);
            }
            match Buffer::upload(&mut self.device, &mut self.entity_stage_vertices, batches) {
                Ok(mesh) => {
                    let cache = &mut self.static_entities;
                    cache.bytes += mesh.bytes();
                    cache.uploads_left -= bytes;
                    cache.uploaded_bytes += bytes as u64;
                    cache.sections.get_mut(&key).unwrap().page_mesh = Some(mesh);
                }
                Err(e) if dx::is_device_lost(e.as_ref()) => return Err(e),
                Err(e) => {
                    log::info!("D3D9 static entity page mesh unavailable: {e}");
                    return Ok(false);
                }
            }
        }
        let view = self
            .hud
            .atlas
            .static_page_view()
            .expect("mesh owns stable page coordinates");
        match view.prepare_compact(&mut self.device) {
            Ok(()) => Ok(self.static_entities.sections[&key]
                .page_mesh
                .as_ref()
                .unwrap()
                .mesh
                .resident()),
            Err(e) if dx::is_device_lost(e.as_ref()) => Err(e),
            Err(e) => {
                log::info!("D3D9 static entity page upload unavailable: {e}");
                self.discard_static_page();
                Ok(false)
            }
        }
    }

    fn retain_static_entity_buffer(
        &mut self,
        section: &StaticSectionSnapshot,
        batches: &[Batch],
    ) -> Result<()> {
        let limit = self
            .device
            .max_vertices()
            .min(UPLOAD_BYTES_PER_FRAME / size_of::<dx::Vertex>());
        let vertices = batches.iter().try_fold(0usize, |n, batch| {
            n.checked_add(batch.vertices.len())
                .filter(|&count| count <= limit)
        });
        let Some(vertices) = vertices else {
            self.static_entities.sections.insert(
                section.section,
                Section {
                    revision: section.revision,
                    buffer: None,
                    ..Default::default()
                },
            );
            return Ok(());
        };
        let bytes = vertices * size_of::<dx::Vertex>();
        let retained = bytes + batches.len() * size_of::<DrawRange>();
        #[cfg(feature = "legacy-d3d9-dev")]
        self.prioritize_ordinary_mesh(retained);
        let cache = &mut self.static_entities;
        if bytes > cache.uploads_left || retained > cache.budget - cache.bytes {
            return Ok(());
        }
        let mut buffer = None;
        if vertices != 0 {
            match Buffer::upload(&mut self.device, &mut self.entity_stage_vertices, batches) {
                Ok(mesh) => {
                    cache.bytes += retained;
                    cache.uploaded_bytes += bytes as u64;
                    cache.uploads_left -= bytes;
                    buffer = Some(mesh);
                }
                Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
                Err(error) if !cache.warned => {
                    log::warn!(
                        "D3D9 static entity buffer unavailable ({error}); drawing the section transiently"
                    );
                    cache.warned = true;
                }
                Err(_) => {}
            }
        }
        cache.sections.insert(
            section.section,
            Section {
                revision: section.revision,
                buffer,
                ..Default::default()
            },
        );
        Ok(())
    }
}
