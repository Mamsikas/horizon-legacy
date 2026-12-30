use super::*;
use std::cell::{Ref, RefCell};
mod beam;
mod changes;
mod deferred;
pub(super) mod gui;
pub(super) use deferred::Deferred;
mod usage;
use changes::Region;
use usage::Usage;
mod entity_uv;
pub(super) use entity_uv::UvCache;

pub(super) struct Sprites {
    pub layout: Arc<dx::AtlasSet>,
    pub pages: Vec<dx::Texture>,
    pub animations: Vec<(SpriteAnimation, usize)>,
    mips: Vec<crate::mipmap::Settings>,
    pub frame_cache: dx::AnimationCache,
    frame_scratch: Vec<u8>,
    minimum_size: u32,
    mipmap_option: Option<u32>,
}
impl Sprites {
    pub fn new(
        device: &mut dx::Device,
        pixels: &[u8],
        size: u32,
        minimum_size: u32,
        layers: u32,
        settings: &[crate::mipmap::Settings],
        animations: &[SpriteAnimation],
    ) -> Result<Self> {
        if pixels.len() != size as usize * size as usize * 4 * layers as usize {
            return Err("D3D9 sprite pixels do not match their declared size/layers".into());
        }
        let sizes: Vec<_> = (0..layers as usize)
            .map(|i| {
                let native = settings.get(i).map_or(0, |s| s.native_size);
                if native == 0 {
                    size
                } else {
                    native.min(size).next_power_of_two()
                }
            })
            .collect();
        let animated: Vec<_> = animations.iter().map(|a| a.layer).collect();
        let layout = Arc::new(dx::AtlasSet::new(
            &sizes,
            &animated,
            device.caps.max_texture,
        )?);
        let mut pages = Vec::new();
        for (group, plan) in layout.layouts.iter().enumerate() {
            let mut sources = vec![0; plan.layers as usize];
            for (layer, &(g, local)) in layout.locations.iter().enumerate() {
                if g == group {
                    sources[local as usize] = layer;
                }
            }
            let per_page = plan.columns * plan.columns;
            // Use the same native-size, linear-light, alpha-coverage mip chains
            // as the main renderer, including solidified RGB behind cutout alpha.
            let chains: Vec<_> = sources
                .iter()
                .map(|&layer| {
                    let start = layer * size as usize * size as usize * 4;
                    sprite_mips(
                        &pixels[start..start + size as usize * size as usize * 4],
                        settings.get(layer).copied().unwrap_or_default(),
                    )
                })
                .collect();
            for page in 0..plan.pages {
                let mut texture = None;
                for level in 0..plan.levels {
                    let side = (plan.side >> level).max(1);
                    let mut out = vec![0; side as usize * side as usize * 4];
                    for local in page * per_page..((page + 1) * per_page).min(plan.layers) {
                        let chain = &chains[local as usize];
                        let mip = &chain[chain.len() - plan.levels as usize + level as usize];
                        let tile = plan.tile(level, bytemuck::cast_slice(&mip.pixels))?;
                        let (_, x, y) = plan.placement(local)?;
                        let cell = (plan.cell >> level).max(1);
                        blit(&mut out, side, x >> level, y >> level, cell, cell, &tile);
                    }
                    if level == 0 {
                        texture = Some(device.texture(side, side, plan.levels, &out)?);
                    } else {
                        device.patch(
                            texture.as_ref().ok_or("D3D9 atlas not initialized")?,
                            level,
                            0,
                            0,
                            side,
                            side,
                            &out,
                        )?;
                    }
                }
                pages.push(texture.ok_or("D3D9 atlas has no mip levels")?);
            }
        }
        log::info!(
            "D3D9 sprites: {layers} native-resolution layers -> {} pages ({} animated layers isolated), {} bytes",
            pages.len(),
            animated.len(),
            layout.bytes()
        );
        Ok(Self {
            layout,
            pages,
            mips: settings.to_vec(),
            animations: animations
                .iter()
                .cloned()
                .map(|a| (a, usize::MAX))
                .collect(),
            frame_cache: dx::AnimationCache::new(4 << 20),
            frame_scratch: Vec::new(),
            minimum_size: minimum_size.max(1),
            mipmap_option: None,
        })
    }
    pub fn animate(
        &mut self,
        device: &mut dx::Device,
        ticks: u64,
        stats: Option<&mut EffectStats>,
    ) -> Result<()> {
        self.update_animations(device, Some(ticks), stats)
    }
    fn update_animations(
        &mut self,
        device: &mut dx::Device,
        ticks: Option<u64>,
        mut stats: Option<&mut EffectStats>,
    ) -> Result<()> {
        for (animation, previous) in &mut self.animations {
            let frame = match ticks {
                Some(ticks) => animation.frame(ticks),
                None if *previous != usize::MAX => *previous,
                None => continue,
            };
            if ticks.is_some() && *previous == frame {
                continue;
            }
            let (group, local) = self.layout.locations[animation.layer as usize];
            let plan = &self.layout.layouts[group];
            let (page, x, y) = plan.placement(local)?;
            let page = self.layout.offsets[group] + page;
            if !self
                .frame_cache
                .decode(animation.layer, frame, &mut self.frame_scratch)?
            {
                let chain = sprite_mips(
                    animation.pixels(frame),
                    self.mips
                        .get(animation.layer as usize)
                        .copied()
                        .unwrap_or_default(),
                );
                self.frame_scratch.clear();
                for level in 0..plan.levels {
                    let mip = &chain[chain.len() - plan.levels as usize + level as usize];
                    let pixels = plan.tile(level, bytemuck::cast_slice(&mip.pixels))?;
                    self.frame_scratch.extend_from_slice(&pixels);
                }
                self.frame_cache
                    .insert(animation.layer, frame, &self.frame_scratch);
            }
            let mut at = 0;
            for level in 0..self.pages[page].levels {
                let cell = (plan.cell >> level).max(1);
                let len = (cell * cell * 4) as usize;
                device.patch(
                    &self.pages[page],
                    level,
                    x >> level,
                    y >> level,
                    cell,
                    cell,
                    &self.frame_scratch[at..at + len],
                )?;
                at += len;
            }
            *previous = frame;
            if let Some(stats) = &mut stats {
                stats.terrain_anim_updates += 1;
            }
        }
        Ok(())
    }
    pub fn cpu_bytes(&self) -> usize {
        self.frame_cache.bytes()
            + self.frame_scratch.capacity()
            + self
                .pages
                .iter()
                .map(dx::Texture::mip_cpu_bytes)
                .sum::<usize>()
    }
    pub fn set_mipmap_levels(&mut self, device: &mut dx::Device, requested: u32) -> Result<()> {
        if self.mipmap_option == Some(requested) {
            return Ok(());
        }
        self.mipmap_option = Some(requested);
        let changed = (|| -> Result<()> {
            for (group, plan) in self.layout.layouts.iter().enumerate() {
                let levels = crate::sprites::sprite_mipmap_limit(
                    requested,
                    plan.size,
                    self.minimum_size,
                    plan.levels,
                ) + 1;
                for page in
                    self.layout.offsets[group]..self.layout.offsets[group] + plan.pages as usize
                {
                    device.limit_texture_levels(&mut self.pages[page], levels)?;
                }
            }
            Ok(())
        })();
        // Restore currently displayed frames, including when Animated Textures is Off.
        let refreshed = self.update_animations(device, None, None);
        changed?;
        refreshed?;
        log::info!(
            "D3D9 mipmap option={requested} native_levels={:?} retained_tail_bytes={}",
            self.pages.iter().map(|p| p.levels).collect::<Vec<_>>(),
            self.pages
                .iter()
                .map(dx::Texture::mip_cpu_bytes)
                .sum::<usize>()
        );
        Ok(())
    }
    pub fn quad(
        &self,
        layer: u32,
        vertices: &[dx::Vertex; 4],
        emit: impl FnMut(usize, &[dx::Vertex]),
    ) -> Result<()> {
        sprite_quad(&self.layout, layer, vertices, emit)
    }
}

pub(super) fn sprite_quad(
    layout: &dx::AtlasSet,
    layer: u32,
    vertices: &[dx::Vertex; 4],
    mut emit: impl FnMut(usize, &[dx::Vertex]),
) -> Result<()> {
    let mapping = layout.transform(layer)?;
    let min = std::array::from_fn::<_, 2, _>(|k| {
        vertices
            .iter()
            .map(|v| v.uv[k])
            .fold(f32::INFINITY, f32::min)
    });
    let max = std::array::from_fn::<_, 2, _>(|k| {
        vertices
            .iter()
            .map(|v| v.uv[k])
            .fold(f32::NEG_INFINITY, f32::max)
    });
    let lower = min.map(|v| v.floor() as i32);
    let upper = std::array::from_fn::<_, 2, _>(|k| (max[k].ceil() as i32).max(lower[k] + 1));
    if upper[0] - lower[0] > 32 || upper[1] - lower[1] > 32 {
        return Err("D3D9 sprite quad repeats more than 32 times per axis".into());
    }
    if lower == [0, 0] && upper == [1, 1] {
        let mut out = *vertices;
        for v in &mut out {
            v.uv = mapping.map(v.uv);
        }
        emit(mapping.page, &out);
        return Ok(());
    }
    for y in lower[1]..upper[1] {
        for x in lower[0]..upper[0] {
            let mut polygon = clip_rect(
                vertices.to_vec(),
                [x as f32, y as f32, (x + 1) as f32, (y + 1) as f32],
            );
            if polygon.len() < 3 {
                continue;
            }
            for v in &mut polygon {
                v.uv = mapping.map([v.uv[0] - x as f32, v.uv[1] - y as f32]);
            }
            emit(mapping.page, &polygon);
        }
    }
    Ok(())
}
fn sprite_mips(pixels: &[u8], settings: crate::mipmap::Settings) -> Vec<crate::mipmap::Image> {
    let size = (pixels.len() / 4).isqrt() as u32;
    crate::mipmap::generate(
        crate::mipmap::Image {
            width: size,
            height: size,
            pixels: pixels
                .chunks_exact(4)
                .map(|p| [p[0], p[1], p[2], p[3]])
                .collect(),
        },
        size.ilog2(),
        settings,
    )
}

/// Virtual shared-atlas coordinates stay unchanged. Used 128px tiles are packed
/// into managed physical pages in access order, keeping HUD fonts/fills together.
pub(super) struct Pixels {
    pub width: u32,
    pub height: u32,
    image: RefCell<dx::TileImage>,
    deferred: RefCell<Deferred>,
    gui: gui::GuiPage,
    main: RefCell<PixelPages>,
    entities: Option<RefCell<PixelPages>>,
    beams: RefCell<beam::Sprites>,
    pub(super) entity_uv: RefCell<UvCache>,
    pub(in crate::renderer::legacy) entity_faces: RefCell<frame::entity_faces::FaceCache>,
}
#[derive(Default)]
struct UploadStats {
    writes: u64,
    bytes: u64,
    partial: u64,
    deferred: u64,
    us: u64,
    catchups: u64,
    tracked: u64,
    pinned: u64,
    // One entry per touched physical texture. A dirty bounding box is a
    // diagnostic for upload spread, not a measurement of driver traffic.
    bounds: Vec<(usize, [u32; 4])>,
}

impl UploadStats {
    fn write(&mut self, page: usize, x: u32, y: u32, w: u32, h: u32) {
        if let Some((_, b)) = self.bounds.iter_mut().find(|(p, _)| *p == page) {
            *b = [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)];
        } else {
            self.bounds.push((page, [x, y, x + w, y + h]));
        }
    }

    fn totals(&self, [width, height]: [u32; 2]) -> (u64, u64, u64) {
        let pages = self.bounds.len() as u64;
        let area = self
            .bounds
            .iter()
            .map(|(_, [x0, y0, x1, y1])| u64::from(x1 - x0) * u64::from(y1 - y0) * 4)
            .sum();
        (
            pages,
            pages * u64::from(width) * u64::from(height) * 4,
            area,
        )
    }
}

struct PixelPages {
    side: u32,
    page_height: u32,
    inverse_size: [f32; 2],
    compact: Option<CompactSlots>,
    locations: Vec<Option<(usize, u32, u32)>>,
    pages: Vec<Option<dx::Texture>>,
    slots: u32,
    pending: Vec<usize>,
    dirty: Vec<bool>,
    // None on a dirty tile means a full write, including new/recycled slots.
    region: Vec<Option<Region>>,
    usage: Vec<Option<Box<Usage>>>,
    stats: Option<UploadStats>,
    row_copies: bool,
}

struct CompactSlots {
    tiles: Vec<usize>,
    last_seen: Vec<u64>,
    frame: u64,
    uploads_left: u32,
    can_recycle: bool,
    recycled: u64,
    overflow: u64,
}

/// Both layouts use the same virtual texels and clipping rules. Physical UVs
/// belong to the layout they were built for.
#[derive(Clone, Copy)]
pub(super) struct PixelView<'a> {
    image: &'a RefCell<dx::TileImage>,
    deferred: &'a RefCell<Deferred>,
    layout: &'a RefCell<PixelPages>,
    compact: Option<&'a RefCell<PixelPages>>,
    beams: &'a RefCell<beam::Sprites>,
}

pub(super) struct PixelTextures<'a> {
    main: Ref<'a, [Option<dx::Texture>]>,
    compact: Option<Ref<'a, PixelPages>>,
    beams: Ref<'a, beam::Sprites>,
}

impl PixelTextures<'_> {
    pub fn get(&self, page: usize) -> Option<&dx::Texture> {
        if page == ENTITY_PAGE {
            self.compact.as_ref()?.pages.first()?.as_ref()
        } else if beam::Sprites::uses_page(page) {
            self.beams.get(page)
        } else {
            self.main[page].as_ref()
        }
    }
}

const ENTITY_PAGE_SIDE: u32 = 2048;
pub(super) const ENTITY_PAGE: usize = usize::MAX;
pub(super) const ENTITY_PAGE_BYTES: u64 = ENTITY_PAGE_SIDE as u64 * ENTITY_PAGE_SIDE as u64 * 4;
// Limit compulsory tile uploads while the camera moves into new material runs.
// Existing texture patches still update both layouts.
const ENTITY_TILE_UPLOAD_BYTES: u32 = 512 << 10;

impl CompactSlots {
    fn uploads_per_frame(cell: u32) -> u32 {
        ENTITY_TILE_UPLOAD_BYTES / (cell * cell * 4)
    }

    fn new(image: &dx::TileImage, capacity: usize) -> Result<Self> {
        let mut tiles = Vec::new();
        let mut last_seen = Vec::new();
        tiles.try_reserve_exact(capacity)?;
        last_seen.try_reserve_exact(image.len())?;
        last_seen.resize(image.len(), 0);
        Ok(Self {
            tiles,
            last_seen,
            frame: 0,
            uploads_left: Self::uploads_per_frame(image.cell()),
            can_recycle: true,
            recycled: 0,
            overflow: 0,
        })
    }

    fn begin_frame(&mut self, cell: u32) {
        self.frame += 1;
        self.uploads_left = Self::uploads_per_frame(cell);
        self.can_recycle = true;
    }

    fn oldest_unused(&self) -> Option<(usize, usize)> {
        self.tiles
            .iter()
            .copied()
            .enumerate()
            // Both phases of the current frame protect their coordinates.
            // Keep the previous frame's tiles, too, to avoid cycling through
            // a working set which does not all fit on this page.
            .filter(|&(_, id)| self.frame.saturating_sub(self.last_seen[id]) > 1)
            .min_by_key(|&(_, id)| self.last_seen[id])
    }
}

impl PixelPages {
    fn new(image: &dx::TileImage, side: u32, single_page: bool) -> Result<Self> {
        // Both layouts allocate power-of-two pages, so the reciprocal is exact.
        debug_assert!(side.is_power_of_two());
        let mut locations = Vec::new();
        let mut dirty = Vec::new();
        let mut pending = Vec::new();
        let mut pages = Vec::new();
        locations.try_reserve_exact(image.len())?;
        dirty.try_reserve_exact(image.len())?;
        locations.resize(image.len(), None);
        dirty.resize(image.len(), false);
        let compact = if single_page {
            let capacity = ((side / image.cell()).pow(2) as usize).min(image.len());
            pending.try_reserve_exact(capacity)?;
            pages.try_reserve_exact(1)?;
            Some(CompactSlots::new(image, capacity)?)
        } else {
            None
        };
        Ok(Self {
            side,
            page_height: side,
            inverse_size: [(side as f32).recip(); 2],
            compact,
            locations,
            pages,
            slots: 0,
            pending,
            dirty,
            region: vec![None; image.len()],
            usage: (0..image.len()).map(|_| None).collect(),
            stats: None,
            row_copies: false,
        })
    }

    fn queue(&mut self, id: usize) {
        self.region[id] = None;
        if let Some(usage) = &mut self.usage[id] {
            usage.refreshed();
        }
        if self.locations[id].is_some() && !self.dirty[id] {
            self.pending.push(id);
            self.dirty[id] = true;
        }
    }

    fn animation(&mut self, id: usize, change: Option<Region>, demand: bool) {
        // Layouts created without a sprite manifest can still discover
        // animated tiles before first placement. Unknown histories stay live.
        if self.locations[id].is_none() {
            if change.is_some() {
                self.usage[id].get_or_insert_with(Default::default);
            }
            return;
        }
        let Some(change) = change else {
            self.queue(id);
            return;
        };
        if self.dirty[id] && self.region[id].is_none() {
            return;
        }
        if let Some(usage) = &mut self.usage[id] {
            let upload = if let Some((active, pinned)) = usage.schedule(change, demand) {
                if let Some(stats) = &mut self.stats {
                    stats.tracked += 1;
                    stats.pinned += u64::from(pinned);
                }
                active
            } else {
                usage.changed(change)
            };
            if !upload {
                if let Some(stats) = &mut self.stats {
                    stats.deferred += 1;
                }
                return;
            }
        }
        self.queue_region(id, change);
    }

    fn catch_up(&mut self, id: usize, change: Region) {
        if let Some(stats) = &mut self.stats {
            stats.catchups += 1;
        }
        self.queue_region(id, change);
    }

    fn queue_region(&mut self, id: usize, change: Region) {
        if self.dirty[id] && self.region[id].is_none() {
            return;
        }
        if !self.dirty[id] {
            self.pending.push(id);
            self.dirty[id] = true;
        }
        self.region[id] = Some(self.region[id].map_or(change, |r| r.union(change)));
    }

    fn observe(
        &mut self,
        image: &dx::TileImage,
        id: usize,
        input: &[dx::Vertex],
        gui: Option<&mut Vec<(usize, usize)>>,
    ) {
        let Some(usage) = &mut self.usage[id] else {
            return;
        };
        let x = id as u32 % image.columns;
        let y = id as u32 / image.columns;
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for v in input {
            let local = local_uv(image, x, y, v.uv);
            for k in 0..2 {
                let p = local[k] + image.padding as f32;
                if !p.is_finite() {
                    self.usage[id] = None;
                    self.queue(id);
                    return;
                }
                min[k] = min[k].min(p);
                max[k] = max[k].max(p);
            }
        }
        let late = usage.observe(min, max, image.cell(), id, gui);
        if usage.sample(min, max, image.cell()) {
            self.queue(id);
        } else if let Some(change) = late {
            self.catch_up(id, change);
        }
    }

    fn replay_gui(&mut self, dependencies: &[(usize, usize)]) {
        for &(id, index) in dependencies {
            if let Some(usage) = &mut self.usage[id]
                && let Some(change) = usage.replay(index)
            {
                self.catch_up(id, change);
            }
        }
    }

    // Register the same cell-local rectangles produced by TileImage::patch,
    // including adjacent seam copies. Model windows retain full updates.
    fn register_animation(&mut self, image: &dx::TileImage, rect: [u32; 4]) {
        animation_regions(image, rect, |id, region| {
            self.usage[id]
                .get_or_insert_with(Default::default)
                .register(region);
        });
    }

    fn place(&mut self, image: &dx::TileImage, id: usize) -> Option<(usize, u32, u32)> {
        if let Some(location) = self.locations[id] {
            if let Some(compact) = &mut self.compact {
                compact.last_seen[id] = compact.frame;
            }
            return Some(location);
        }
        let mut location = image.placement(self.slots, self.side)?;
        let append = self.compact.is_none() || location.0 == 0;
        if let Some(compact) = &mut self.compact {
            if compact.uploads_left == 0 || (!append && !compact.can_recycle) {
                compact.overflow += 1;
                return None;
            }
            if append {
                compact.tiles.push(id);
            } else if let Some((slot, old)) = compact.oldest_unused() {
                location = self.locations[old].take().unwrap();
                if std::mem::take(&mut self.dirty[old]) {
                    self.pending.retain(|&queued| queued != old);
                }
                compact.tiles[slot] = id;
                compact.recycled += 1;
            } else {
                // Eligibility can only decrease again within this frame.
                compact.can_recycle = false;
                compact.overflow += 1;
                return None;
            }
            compact.uploads_left -= 1;
            compact.last_seen[id] = compact.frame;
        }
        self.slots += u32::from(append);
        if location.0 == self.pages.len() {
            self.pages.push(None);
        }
        self.locations[id] = Some(location);
        self.queue(id);
        Some(location)
    }

    fn bytes(&self) -> u64 {
        self.pages.iter().flatten().map(|p| p.bytes).sum()
    }

    fn cpu_bytes(&self) -> usize {
        self.locations.capacity() * size_of::<Option<(usize, u32, u32)>>()
            + self.pending.capacity() * size_of::<usize>()
            + self.dirty.capacity()
            + self.region.capacity() * size_of::<Option<Region>>()
            + self.usage.capacity() * size_of::<Option<Box<Usage>>>()
            + self
                .usage
                .iter()
                .flatten()
                .map(|u| u.bytes())
                .sum::<usize>()
            + self.pages.capacity() * size_of::<Option<dx::Texture>>()
            + self.compact.as_ref().map_or(0, |compact| {
                compact.tiles.capacity() * size_of::<usize>()
                    + compact.last_seen.capacity() * size_of::<u64>()
            })
    }
}

// Rect.w/h are logical GUI dimensions, which can differ from a pack's texel size.
fn sprite_region(rect: &Rect, width: u32, height: u32) -> [u32; 4] {
    let x = (rect.u0 * width as f32).round() as u32;
    let y = (rect.v0 * height as f32).round() as u32;
    let (w, h) = rect.texels((width, height));
    [x, y, w, h]
}

fn animation_regions(image: &dx::TileImage, rect: [u32; 4], mut visit: impl FnMut(usize, Region)) {
    let [x, y, w, h] = rect;
    if w == 0
        || h == 0
        || x.checked_add(w).is_none_or(|end| end > image.width)
        || y.checked_add(h).is_none_or(|end| end > image.height)
    {
        return;
    }
    let range = |start: u32, len: u32, extent: u32| {
        start.saturating_sub(image.padding) / image.tile
            ..=(start + len - 1)
                .saturating_add(image.padding)
                .min(extent - 1)
                / image.tile
    };
    for row in range(y, h, image.height) {
        for col in range(x, w, image.width) {
            let id = (row * image.columns + col) as usize;
            if let Some(region) = Region::changed(
                id,
                image.tile,
                image.padding,
                [image.width, image.height],
                rect,
            ) {
                visit(id, region);
            }
        }
    }
}

impl Hud {
    pub(super) fn animate(
        &mut self,
        ticks: u64,
        mut stats: Option<&mut EffectStats>,
        demand: bool,
        lazy: bool,
    ) -> Result<()> {
        let atlas = &mut self.atlas;
        if lazy {
            atlas
                .deferred
                .get_mut()
                .init(ticks, atlas.image.get_mut(), &self.sprite_animations);
        }
        for (index, (rect, animation, previous)) in self.sprite_animations.iter_mut().enumerate() {
            if atlas.deferred.get_mut().waiting(index, previous, lazy) {
                continue;
            }
            let blend = animation.blend(ticks);
            let state = (blend.frame, blend.next, blend.millis);
            if state == *previous {
                continue;
            }
            // Write the first frame eagerly. Sparse placement and cached UV
            // plans must see newly present tiles before their first lookup.
            if lazy
                && previous.0 != usize::MAX
                && atlas.deferred.get_mut().schedule(
                    atlas.image.get_mut(),
                    index,
                    atlas.main.get_mut(),
                    [
                        atlas.entities.as_mut().map(RefCell::get_mut),
                        atlas.gui.pages.as_mut().map(RefCell::get_mut),
                    ],
                    atlas.beams.get_mut(),
                )
            {
                continue;
            }
            let [x, y, w, h] = sprite_region(rect, atlas.width, atlas.height);
            let pixels = deferred::pixels(animation, blend, w, h);
            atlas.patch_sprite([x, y, w, h], &pixels, demand)?;
            *previous = state;
            if let Some(stats) = &mut stats {
                stats.hud_anim_updates += 1;
            }
        }
        Ok(())
    }
}

impl Pixels {
    pub fn new(
        device: &mut dx::Device,
        pixels: &[u8],
        width: u32,
        height: u32,
        page_budget: u64,
    ) -> Result<Self> {
        Self::with_model_windows(device, pixels, width, height, page_budget, None)
    }

    pub(super) fn with_model_windows(
        device: &mut dx::Device,
        pixels: &[u8],
        width: u32,
        height: u32,
        page_budget: u64,
        atlas: Option<&crate::hud::HudAtlas>,
    ) -> Result<Self> {
        let tile = width.max(height).min(128).next_power_of_two();
        let mut image = dx::TileImage::new(pixels, width, height, tile, 1)?;
        if let Some(atlas) = atlas {
            for (name, rect) in &atlas.sprites {
                if !(name.starts_with("entity/banner/")
                    || name.starts_with("entity/villager/")
                    || name.starts_with("entity/zombie_villager/"))
                {
                    continue;
                }
                let [x, y, w, h] = sprite_region(rect, width, height);
                // Large pack textures keep native resolution. Register windows
                // in model UV space for each portion that fits one hardware tile.
                for dy in (0..h).step_by(tile as usize) {
                    for dx in (0..w).step_by(tile as usize) {
                        image.register_window([
                            x + dx,
                            y + dy,
                            (w - dx).min(tile),
                            (h - dy).min(tile),
                        ]);
                    }
                }
            }
        }
        let mut side =
            device
                .caps
                .max_texture
                .min(if page_budget >= 64 << 20 { 2048 } else { 1024 });
        while u64::from(side).pow(2) * 4 > page_budget {
            side /= 2;
        }
        side = 1u32 << side.max(1).ilog2();
        // Standalone small pictures must not reserve an entire HUD-sized page.
        while side / 2 >= image.cell()
            && u64::from(side / 2 / image.cell()).pow(2) >= image.len() as u64
        {
            side /= 2;
        }
        if side < image.cell() {
            return Err("D3D9 caps/budget cannot hold a GUI tile".into());
        }
        let mut pages = PixelPages::new(&image, side, false)?;
        if let Some(atlas) = atlas {
            for (rect, _) in &atlas.sprite_animations {
                pages.register_animation(&image, sprite_region(rect, width, height));
            }
        }
        let main = RefCell::new(pages);
        Ok(Self {
            width,
            height,
            image: RefCell::new(image),
            deferred: Default::default(),
            gui: Default::default(),
            main,
            entities: None,
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
        })
    }

    pub fn view(&self) -> PixelView<'_> {
        PixelView {
            image: &self.image,
            deferred: &self.deferred,
            layout: &self.main,
            compact: None,
            beams: &self.beams,
        }
    }

    pub fn entity_view(&self) -> Option<PixelView<'_>> {
        Some(PixelView {
            image: &self.image,
            deferred: &self.deferred,
            layout: &self.main,
            compact: Some(self.entities.as_ref()?),
            beams: &self.beams,
        })
    }

    pub fn entity_or_main(&self, compact: bool) -> PixelView<'_> {
        if compact && let Some(view) = self.entity_view() {
            return view;
        }
        self.view()
    }

    pub fn supports_entity_page(&self, device: &dx::Device) -> bool {
        self.main.borrow().side < ENTITY_PAGE_SIDE && device.caps.max_texture >= ENTITY_PAGE_SIDE
    }

    pub fn enable_entity_page(&mut self) -> Result<()> {
        let mut pages = PixelPages::new(self.image.get_mut(), ENTITY_PAGE_SIDE, true)?;
        for (id, usage) in self.main.get_mut().usage.iter().enumerate() {
            if let Some(usage) = usage {
                pages.usage[id] = Some(Box::new(usage.empty_copy()));
            }
        }
        self.entities = Some(RefCell::new(pages));
        Ok(())
    }

    pub fn drop_entity_page(&mut self) {
        self.entities = None;
    }

    pub fn begin_entity_frame(&mut self) {
        if let Some(page) = &mut self.entities {
            page.get_mut()
                .compact
                .as_mut()
                .unwrap()
                .begin_frame(self.image.get_mut().cell());
        }
    }

    pub fn entity_page_stats(&self) -> (u32, u64, u64) {
        self.entities.as_ref().map_or((0, 0, 0), |page| {
            let page = page.borrow();
            let compact = page.compact.as_ref().unwrap();
            (page.slots, compact.recycled, compact.overflow)
        })
    }

    pub fn bytes(&self) -> u64 {
        self.main.borrow().bytes()
            + self.beams.borrow().bytes()
            + self.gui.pages.as_ref().map_or(0, |p| p.borrow().bytes())
            + self
                .entities
                .as_ref()
                .map_or(0, |pages| pages.borrow().bytes())
    }

    pub fn cpu_bytes(&self) -> usize {
        self.image.borrow().bytes()
            + self.deferred.borrow().bytes()
            + self.entity_faces.borrow().bytes()
            + self.entity_uv.borrow().bytes()
            + self.main.borrow().cpu_bytes()
            + self
                .gui
                .pages
                .as_ref()
                .map_or(0, |p| p.borrow().cpu_bytes())
            + self
                .entities
                .as_ref()
                .map_or(0, |pages| pages.borrow().cpu_bytes())
    }

    pub fn textures(&self) -> std::cell::Ref<'_, [Option<dx::Texture>]> {
        self.view().textures()
    }

    pub fn prepare(&self, device: &mut dx::Device) -> Result<()> {
        self.view().prepare(device)
    }

    pub fn patch(&mut self, x: u32, y: u32, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
        let image = self.image.get_mut();
        self.deferred.get_mut().read(image, [x, y, width, height])?;
        for id in image.patch(x, y, width, height, rgba)? {
            self.main.get_mut().queue(id);
            for pages in [&mut self.entities, &mut self.gui.pages]
                .into_iter()
                .flatten()
            {
                pages.get_mut().queue(id);
            }
        }
        self.beams.get_mut().dirty([x, y, width, height]);
        Ok(())
    }

    pub(super) fn start_upload_stats(&mut self, active: bool, rows: bool) {
        self.deferred.get_mut().begin(active);
        self.main.get_mut().row_copies = rows;
        self.main.get_mut().stats = active.then(UploadStats::default);
        for p in [&mut self.entities, &mut self.gui.pages]
            .into_iter()
            .flatten()
        {
            p.get_mut().row_copies = rows;
            p.get_mut().stats = active.then(UploadStats::default);
        }
    }

    pub(super) fn finish_upload_stats(&mut self, out: &mut EffectStats) {
        self.deferred.get_mut().finish(out);
        let a = self.main.get_mut().stats.take().unwrap_or_default();
        let b = self
            .entities
            .as_mut()
            .and_then(|p| p.get_mut().stats.take())
            .unwrap_or_default();
        out.hud_uploads = a.writes;
        out.hud_bytes = a.bytes;
        out.compact_uploads = b.writes;
        out.compact_bytes = b.bytes;
        out.partial = a.partial + b.partial;
        out.deferred = a.deferred + b.deferred;
        out.atlas_upload_us = a.us + b.us;
        out.catchups = a.catchups + b.catchups;
        out.tracked = a.tracked + b.tracked;
        out.pinned = a.pinned + b.pinned;
        let (pages, bytes, area) = a.totals([self.main.get_mut().side; 2]);
        let (pages_b, bytes_b, area_b) = b.totals([ENTITY_PAGE_SIDE; 2]);
        out.dirty_pages = pages + pages_b;
        out.dirty_page_bytes = bytes + bytes_b;
        out.dirty_bounds_bytes = area + area_b;
        self.gui.finish(out, self.image.get_mut().cell());
    }

    fn patch_sprite(&mut self, rect: [u32; 4], rgba: &[u8], demand: bool) -> Result<()> {
        let [x, y, w, h] = rect;
        // CPU image, alpha coverage, beams and virtual model windows all
        // continue seeing the exact same texels as a full update.
        let image = self.image.get_mut();
        let changed = if self.main.get_mut().row_copies {
            image.patch_rows(x, y, w, h, rgba)?
        } else {
            image.patch(x, y, w, h, rgba)?
        };
        for id in changed {
            let change = (image.cell() <= 130)
                .then(|| {
                    Region::changed(
                        id,
                        image.tile,
                        image.padding,
                        [image.width, image.height],
                        rect,
                    )
                })
                .flatten();
            self.main.get_mut().animation(id, change, demand);
            for pages in [&mut self.entities, &mut self.gui.pages]
                .into_iter()
                .flatten()
            {
                pages.get_mut().animation(id, change, demand);
            }
        }
        self.beams.get_mut().dirty(rect);
        Ok(())
    }

    pub(super) fn mob_coverage(&mut self) -> frame::mob_faces::Atlas<'_> {
        frame::mob_faces::Atlas {
            image: self.image.get_mut(),
            deferred: self
                .deferred
                .get_mut()
                .active()
                .then(|| self.deferred.get_mut()),
            layouts: &mut self.entity_faces.get_mut().layouts,
        }
    }

    pub fn revision(&self) -> u64 {
        self.image.borrow().presence_revision()
    }

    pub fn polygon(&self, input: &[dx::Vertex], emit: impl FnMut(usize, &[dx::Vertex])) {
        self.view().polygon(input, emit);
    }

    pub(super) fn gui_polygon(
        &self,
        input: &[dx::Vertex],
        deps: &mut Vec<(usize, usize)>,
        mut emit: impl FnMut(usize, &[dx::Vertex]),
    ) {
        let mut view = self.view();
        view.compact = self.gui.layout();
        view.map_parts(input, Some(deps), |tile, p, _| emit(tile.page, p));
    }

    pub(super) fn replay_gui(&self, deps: &[(usize, usize)]) {
        if deps.is_empty() {
            return;
        }
        let mut main = self.main.borrow_mut();
        if let Some(layout) = self.gui.layout() {
            let mut gui = layout.borrow_mut();
            for dep in deps {
                let pages = if gui.locations[dep.0].is_some() {
                    &mut gui
                } else {
                    &mut main
                };
                pages.replay_gui(std::slice::from_ref(dep));
            }
        } else {
            main.replay_gui(deps);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FaceTile {
    id: usize,
    pub(super) page: usize,
    x: u32,
    y: u32,
}

impl<'a> PixelView<'a> {
    pub fn textures(self) -> Ref<'a, [Option<dx::Texture>]> {
        Ref::map(self.layout.borrow(), |s| s.pages.as_slice())
    }

    pub fn draw_textures(self) -> PixelTextures<'a> {
        PixelTextures {
            main: self.textures(),
            compact: self.compact.map(RefCell::borrow),
            beams: self.beams.borrow(),
        }
    }

    pub fn repeat_v_texture(
        self,
        device: &mut dx::Device,
        rect: [f32; 4],
    ) -> Result<Option<(usize, u32)>> {
        // Beam geometry passes an absolute right edge, weather passes a span.
        let [u0, v0, u1, h] = rect;
        self.beams.borrow_mut().prepare(
            &mut self.image.borrow_mut(),
            &mut self.deferred.borrow_mut(),
            device,
            [u0, v0, u1 - u0, h],
            false,
        )
    }

    pub fn weather_texture(
        self,
        device: &mut dx::Device,
        rect: [f32; 4],
    ) -> Result<Option<(usize, u32)>> {
        self.beams.borrow_mut().prepare(
            &mut self.image.borrow_mut(),
            &mut self.deferred.borrow_mut(),
            device,
            rect,
            true,
        )
    }

    pub fn prepare(self, device: &mut dx::Device) -> Result<()> {
        self.prepare_layout(device, self.layout)
    }

    pub fn prepare_compact(self, device: &mut dx::Device) -> Result<()> {
        if let Some(page) = self.compact {
            self.prepare_layout(device, page)?;
        }
        Ok(())
    }

    fn prepare_layout(self, device: &mut dx::Device, layout: &RefCell<PixelPages>) -> Result<()> {
        let mut s = layout.borrow_mut();
        if s.pending.is_empty() {
            return Ok(());
        }
        let mut scratch = Vec::new();
        let side = s.side;
        let height = s.page_height;
        let image = &mut *self.image.borrow_mut();
        let mut deferred = self.deferred.borrow_mut();
        if deferred.active() {
            for &id in &s.pending {
                deferred.upload(image, id, s.region[id])?;
            }
        }
        let start = s.stats.as_ref().map(|_| std::time::Instant::now());
        // Remove only after all writes succeed; device-loss recovery may retry.
        for i in 0..s.pending.len() {
            let id = s.pending[i];
            let (page, x, y) = s.locations[id].unwrap();
            if s.pages[page].is_none() {
                let texture = if s.compact.is_some() {
                    let _init = crate::spans::guard("d3d9_entity_page_init");
                    device.zeroed_texture(side, height)?
                } else {
                    let bytes = (side * height * 4) as usize;
                    let mut blank = Vec::new();
                    blank.try_reserve_exact(bytes)?;
                    blank.resize(bytes, 0);
                    device.texture(side, height, 1, &blank)?
                };
                s.pages[page] = Some(texture);
            }
            let cell = image.cell();
            let area = s.region[id].map_or([0, 0, cell, cell], Region::xywh);
            let data = if s.row_copies
                && s.region[id].is_some()
                && image.raw_region(id, area, &mut scratch)
            {
                scratch.as_slice()
            } else {
                image.decode(id, &mut scratch)?;
                match s.region[id] {
                    Some(r) => r.pack(cell, &mut scratch),
                    None => scratch.as_slice(),
                }
            };
            let [left, top, width, height] = area;
            device.patch(
                s.pages[page].as_ref().unwrap(),
                0,
                x + left,
                y + top,
                width,
                height,
                data,
            )?;
            if let Some(stats) = &mut s.stats {
                stats.write(page, x + left, y + top, width, height);
                stats.writes += 1;
                stats.bytes += data.len() as u64;
                stats.partial += u64::from(width < cell || height < cell);
            }
        }
        if let (Some(stats), Some(start)) = (&mut s.stats, start) {
            stats.us += start.elapsed().as_micros() as u64;
        }
        while let Some(id) = s.pending.pop() {
            s.region[id] = None;
            s.dirty[id] = false;
        }
        Ok(())
    }
    /// Route every tile through its assigned layout in polygon order. A miss
    /// on the compact page can always use the corresponding main-atlas tile.
    pub fn polygon(self, input: &[dx::Vertex], mut emit: impl FnMut(usize, &[dx::Vertex])) {
        self.polygon_tiles(input, |page, vertices, _| emit(page, vertices));
    }

    /// Base and foil share the mask UVs. Only the other vertex attributes
    /// differ. Across a seam each layer needs its own interpolated vertices.
    pub(super) fn entity_quad_with_foil(
        self,
        base: &[dx::Vertex; 4],
        mut foil: [dx::Vertex; 4],
        mut emit_base: impl FnMut(usize, &[dx::Vertex]),
        mut emit_foil: impl FnMut(usize, &[dx::Vertex]),
    ) {
        let mut clipped = false;
        self.polygon_tiles(base, |page, mapped, tile| {
            emit_base(page, mapped);
            if tile.is_some() {
                for (v, mask) in foil.iter_mut().zip(mapped) {
                    v.uv = mask.uv;
                }
                emit_foil(page, &foil);
            } else {
                clipped = true;
            }
        });
        if clipped {
            self.polygon(&foil, emit_foil);
        }
    }

    /// The main layout never relocates tiles. Compact slots may be recycled;
    /// a hit must pin the tile just like place() on the ordinary mapping path.
    pub(super) fn touch_face_tile(self, tile: FaceTile) -> bool {
        match self.compact {
            None => tile.page != ENTITY_PAGE,
            Some(layout) if tile.page == ENTITY_PAGE => {
                let mut pages = layout.borrow_mut();
                if pages.locations[tile.id] != Some((0, tile.x, tile.y)) {
                    return false;
                }
                let slots = pages.compact.as_mut().unwrap();
                slots.last_seen[tile.id] = slots.frame;
                true
            }
            // A main-page fallback can become compact as soon as a slot opens.
            Some(_) => false,
        }
    }

    pub(super) fn polygon_tiles(
        self,
        input: &[dx::Vertex],
        mut emit: impl FnMut(usize, &[dx::Vertex], Option<FaceTile>),
    ) {
        self.polygon_parts(input, |tile, poly, whole| {
            emit(tile.page, poly, whole.then_some(tile));
        });
    }

    /// Keep every compact placement used by a resident buffer valid until
    /// submission. Validate the entire set before protecting any of it.
    pub(super) fn pin_resident(self, tiles: &[FaceTile]) -> bool {
        if tiles.is_empty() {
            return true;
        }
        let Some(layout) = self.compact else {
            return false;
        };
        let mut pages = layout.borrow_mut();
        if tiles.iter().any(|t| {
            t.page != ENTITY_PAGE || pages.locations.get(t.id) != Some(&Some((0, t.x, t.y)))
        }) {
            return false;
        }
        let slots = pages.compact.as_mut().unwrap();
        for t in tiles {
            slots.last_seen[t.id] = slots.frame;
        }
        true
    }

    // Every polygon needs its tile for resident storage, including both
    // sides of a seam. Only a whole face can be replayed by the UV cache.
    pub(super) fn polygon_parts(
        self,
        input: &[dx::Vertex],
        emit: impl FnMut(FaceTile, &[dx::Vertex], bool),
    ) {
        self.map_parts(input, None, emit);
    }

    fn map_parts(
        self,
        input: &[dx::Vertex],
        mut gui: Option<&mut Vec<(usize, usize)>>,
        mut emit: impl FnMut(FaceTile, &[dx::Vertex], bool),
    ) {
        if input.is_empty() {
            return;
        }
        let mut main = self.layout.borrow_mut();
        let mut compact = self.compact.map(RefCell::borrow_mut);
        let image = &*self.image.borrow();
        let (start, end) = tile_bounds(image, input);
        if start != end
            && let Some((id, origin)) = model_window(image, start, input)
        {
            let (placement, scale) = place_tile(
                image,
                id,
                input,
                &mut main,
                compact.as_deref_mut(),
                gui.as_deref_mut(),
            );
            let mut polygon = smallvec::SmallVec::<[dx::Vertex; 8]>::from_slice(input);
            for v in &mut polygon {
                v.uv = placement.map_uv(window_uv(image, origin, v.uv), image.padding, scale);
            }
            emit(placement, &polygon, true);
            return;
        }
        for y in start[1]..=end[1] {
            for x in start[0]..=end[0] {
                let id = (y * image.columns + x) as usize;
                if !image.present(id) {
                    continue;
                }
                let (placement, inverse_size) = place_tile(
                    image,
                    id,
                    input,
                    &mut main,
                    compact.as_deref_mut(),
                    gui.as_deref_mut(),
                );
                let mut polygon: smallvec::SmallVec<[dx::Vertex; 8]> = if start == end {
                    smallvec::SmallVec::from_slice(input)
                } else {
                    clip_rect(input.to_vec(), tile_rect(image, x, y))
                        .into_iter()
                        .collect()
                };
                if polygon.len() < 3 {
                    continue;
                }
                for v in &mut polygon {
                    v.uv =
                        placement.map_uv(local_uv(image, x, y, v.uv), image.padding, inverse_size);
                }
                emit(placement, &polygon, start == end);
            }
        }
    }
}

fn model_window(
    image: &dx::TileImage,
    first: [u32; 2],
    input: &[dx::Vertex],
) -> Option<(usize, [u32; 2])> {
    image.window_for(
        (first[1] * image.columns + first[0]) as usize,
        |[x, y, w, h]| {
            input.iter().all(|v| {
                let [u, v] = window_uv(image, [x, y], v.uv);
                u >= 0.0 && u <= w as f32 && v >= 0.0 && v <= h as f32
            })
        },
    )
}

fn window_uv(image: &dx::TileImage, origin: [u32; 2], uv: [f32; 2]) -> [f32; 2] {
    [
        uv[0] * image.width as f32 - origin[0] as f32,
        uv[1] * image.height as f32 - origin[1] as f32,
    ]
}

fn tile_bounds(image: &dx::TileImage, input: &[dx::Vertex]) -> ([u32; 2], [u32; 2]) {
    let tile = image.tile;
    debug_assert!(tile.is_power_of_two());
    let tile_shift = tile.trailing_zeros();
    let min = std::array::from_fn::<_, 2, _>(|k| {
        input
            .iter()
            .map(|v| v.uv[k])
            .fold(f32::INFINITY, f32::min)
            .clamp(0.0, 1.0)
    });
    let max = std::array::from_fn::<_, 2, _>(|k| {
        input
            .iter()
            .map(|v| v.uv[k])
            .fold(f32::NEG_INFINITY, f32::max)
            .clamp(0.0, 1.0)
    });
    let axis = [image.width, image.height];
    let tile_counts = [image.columns, image.rows];
    let tile_at =
        |texel: u32, axis_index: usize| (texel >> tile_shift).min(tile_counts[axis_index] - 1);
    let start = std::array::from_fn::<_, 2, _>(|k| tile_at((min[k] * axis[k] as f32) as u32, k));
    let end = std::array::from_fn::<_, 2, _>(|k| {
        tile_at((max[k] * axis[k] as f32).ceil().max(1.0) as u32 - 1, k).max(start[k])
    });
    (start, end)
}

fn tile_rect(image: &dx::TileImage, x: u32, y: u32) -> [f32; 4] {
    let tile = image.tile as f32;
    [
        x as f32 * tile / image.width as f32,
        y as f32 * tile / image.height as f32,
        (x + 1) as f32 * tile / image.width as f32,
        (y + 1) as f32 * tile / image.height as f32,
    ]
}

fn local_uv(image: &dx::TileImage, x: u32, y: u32, uv: [f32; 2]) -> [f32; 2] {
    [
        uv[0] * image.width as f32 - x as f32 * image.tile as f32,
        uv[1] * image.height as f32 - y as f32 * image.tile as f32,
    ]
}

fn place_tile(
    image: &dx::TileImage,
    id: usize,
    input: &[dx::Vertex],
    main: &mut PixelPages,
    compact: Option<&mut PixelPages>,
    mut gui: Option<&mut Vec<(usize, usize)>>,
) -> (FaceTile, [f32; 2]) {
    if let Some(pages) = compact {
        let placement = if gui.is_some() {
            pages.gui_slot(image, id).map(|(x, y)| (gui::PAGE, x, y))
        } else {
            pages.place(image, id).map(|(_, x, y)| (ENTITY_PAGE, x, y))
        };
        if let Some((page, x, y)) = placement {
            pages.observe(image, id, input, gui.as_deref_mut());
            return (FaceTile { id, page, x, y }, pages.inverse_size);
        }
    }
    let (page, x, y) = main.place(image, id).unwrap();
    main.observe(image, id, input, gui);
    let inverse_size = main.inverse_size;
    (FaceTile { id, page, x, y }, inverse_size)
}

impl FaceTile {
    fn map_uv(self, local: [f32; 2], padding: u32, inverse_size: [f32; 2]) -> [f32; 2] {
        [
            (local[0] + self.x as f32 + padding as f32) * inverse_size[0],
            (local[1] + self.y as f32 + padding as f32) * inverse_size[1],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Pixels {
        pub(in crate::renderer::legacy) fn single_slot_fixture() -> Self {
            let image = dx::TileImage::new(&[255; 32 * 8 * 4], 32, 8, 8, 1).unwrap();
            Pixels {
                width: 32,
                height: 8,
                main: RefCell::new(PixelPages::new(&image, 16, false).unwrap()),
                entities: Some(RefCell::new(PixelPages::new(&image, 16, true).unwrap())),
                beams: Default::default(),
                entity_faces: Default::default(),
                entity_uv: Default::default(),
                image: RefCell::new(image),
                deferred: Default::default(),
                gui: Default::default(),
            }
        }
    }

    #[test]
    fn animation_deferred_until_first_reference_then_patched_even_with_cached_geometry() {
        let image = dx::TileImage::new(&vec![255; 128 * 128 * 4], 128, 128, 128, 1).unwrap();
        let region = Region::changed(0, 128, 1, [128, 128], [64, 64, 16, 16]).unwrap();
        for compact in [false, true] {
            let mut p = PixelPages::new(&image, 256, compact).unwrap();
            if let Some(slots) = &mut p.compact {
                slots.begin_frame(image.cell());
            }
            p.animation(0, Some(region), false);
            assert!(p.place(&image, 0).is_some());
            let at = |x: f32| dx::Vertex {
                uv: [x / 128.; 2],
                pos: [0.; 3],
                color: 0,
                light: [0.; 2],
            };
            p.observe(&image, 0, &[at(0.), at(16.)], None);
            let uploaded = |p: &mut PixelPages| {
                assert_eq!(p.pending.as_slice(), &[0]);
                p.pending.clear();
                p.region[0] = None;
                p.dirty[0] = false;
            };
            uploaded(&mut p);
            p.animation(0, Some(region), true);
            assert!(p.pending.is_empty());
            p.observe(&image, 0, &[at(70.)], None);
            assert!(p.region[0].is_none());
            uploaded(&mut p);
            p.animation(0, Some(region), true);
            assert_eq!(p.region[0].unwrap().xywh(), [65, 65, 16, 16]);
            uploaded(&mut p);
            // Cached UVs can be drawn again without calling observe().
            p.animation(0, Some(region), true);
            assert_eq!(p.region[0], Some(region));
            // A normal patch or a new slot always supersedes narrow writes.
            p.queue(0);
            p.animation(0, Some(region), true);
            assert!(p.region[0].is_none());
            uploaded(&mut p);
        }
    }

    #[test]
    fn candidate_skips_neighbours_and_refreshes_cached_gui_before_draw() {
        let image = dx::TileImage::new(&vec![255; 128 * 128 * 4], 128, 128, 128, 1).unwrap();
        let rect = [70, 70, 8, 8];
        let region = Region::changed(0, 128, 1, [128, 128], rect).unwrap();
        let mut p = PixelPages::new(&image, 256, false).unwrap();
        p.register_animation(&image, rect);
        p.register_animation(&image, rect);
        p.place(&image, 0).unwrap();
        let vertex = |x: f32| dx::Vertex {
            uv: [x / 128.; 2],
            pos: [0.; 3],
            color: 0,
            light: [0.; 2],
        };
        let uploaded = |p: &mut PixelPages| {
            assert_eq!(p.pending.as_slice(), &[0]);
            p.pending.clear();
            p.dirty[0] = false;
            p.region[0] = None;
        };
        // Same 8x8 bucket as the sprite, no overlap even with the filter margin.
        p.observe(&image, 0, &[vertex(65.)], None);
        uploaded(&mut p);
        p.animation(0, Some(region), false);
        assert_eq!(p.region[0], Some(region));
        uploaded(&mut p);
        p.animation(0, Some(region), true);
        assert!(p.pending.is_empty());

        let mut gui = Vec::new();
        p.observe(&image, 0, &[vertex(70.)], Some(&mut gui));
        p.observe(&image, 0, &[vertex(72.)], Some(&mut gui));
        assert_eq!(gui, [(0, 0)]);
        assert_eq!(p.region[0], Some(region));
        uploaded(&mut p);
        // A recently drawn widget predicts one early update. After closing
        // it, animations must not keep dirtying the whole physical texture.
        p.animation(0, Some(region), true);
        uploaded(&mut p);
        for _ in 0..4 {
            p.animation(0, Some(region), true);
        }
        assert!(p.pending.is_empty());
        p.replay_gui(&gui);
        p.replay_gui(&gui);
        assert_eq!(p.region[0], Some(region));
        uploaded(&mut p);
        // A resident world face bypasses per-frame observation on cache hits.
        p.observe(&image, 0, &[vertex(69.)], None);
        for _ in 0..3 {
            p.animation(0, Some(region), true);
            uploaded(&mut p);
        }
    }

    #[test]
    fn delayed_sprites_remain_independent_and_union_before_submission() {
        let image = dx::TileImage::new(&vec![255; 256 * 128 * 4], 256, 128, 128, 1).unwrap();
        let mut p = PixelPages::new(&image, 512, false).unwrap();
        let rects = [[48, 48, 8, 8], [128, 48, 8, 8]];
        for rect in rects {
            p.register_animation(&image, rect);
        }
        let [a, b] = rects.map(|rect| Region::changed(0, 128, 1, [256, 128], rect).unwrap());
        assert!(p.usage[1].is_some()); // neighbouring gutter is animated too
        p.place(&image, 0).unwrap();
        p.pending.clear();
        p.dirty[0] = false;
        p.animation(0, Some(a), true);
        p.animation(0, Some(b), true);
        assert!(p.pending.is_empty());
        let mut deps = Vec::new();
        let vertex = |x: f32| dx::Vertex {
            uv: [x / 256., 50. / 128.],
            pos: [0.; 3],
            color: 0,
            light: [0.; 2],
        };
        p.observe(&image, 0, &[vertex(50.)], Some(&mut deps));
        assert_eq!(p.region[0], Some(a));
        p.observe(&image, 0, &[vertex(128.)], Some(&mut deps));
        assert_eq!(p.region[0], Some(a.union(b)));
        assert_eq!(p.pending, [0]);
        p.queue(0);
        p.replay_gui(&deps);
        assert_eq!(p.region[0], None);
    }

    #[test]
    fn physical_page_stats_include_gaps_between_dirty_rectangles() {
        let mut stats = UploadStats::default();
        stats.write(1, 20, 40, 3, 4);
        stats.write(1, 10, 40, 4, 4);
        stats.write(0, 20, 40, 6, 7);
        assert_eq!(stats.totals([1024; 2]), (2, 8 << 20, 4 * (13 * 4 + 6 * 7)));
    }

    #[test]
    fn animated_sprite_uses_atlas_origin_and_physical_size() {
        let sprite = Rect {
            u0: 0.75,
            v0: 0.25,
            u1: 0.875,
            v1: 0.75,
            w: 2,
            h: 2,
        };
        let clip = crate::sprites::test_clip(4, 0, r#"{"frametime":2,"interpolate":true}"#);
        let mut hud = Hud {
            atlas: Pixels::single_slot_fixture(),
            sprite_animations: vec![(sprite, clip, (usize::MAX, 0, 0))],
        };
        let mut stats = EffectStats::default();
        hud.animate(1, Some(&mut stats), true, false).unwrap();
        hud.animate(1, Some(&mut stats), true, false).unwrap();
        assert_eq!(stats.hud_anim_updates, 1);
        let pixel = |x, y| hud.atlas.image.borrow().copy_rect([x, y, 1, 1]).unwrap();
        assert_eq!(pixel(24, 2), [0, 0, 50, 255]);
        assert_eq!(pixel(27, 5), [3, 3, 50, 255]);
        assert_eq!(pixel(4, 4), [255; 4]);
        hud.animate(2, None, true, false).unwrap();
        assert_eq!(
            hud.atlas.image.borrow().copy_rect([24, 2, 1, 1]).unwrap(),
            [0, 0, 99, 255]
        );
    }

    #[test]
    fn entity_face_replay_matches_live_vertices_and_rejects_recycled_tiles() {
        use frame::entity_faces::Face;
        let mut pixels = Pixels::single_slot_fixture();
        let sources = [[0.0, 0.0], [0.25, 0.0], [0.25, 1.0], [0.0, 1.0]].map(|uv| Vertex {
            uv,
            pos: [1.0; 3],
            color: 0x12345678,
            normal: [0; 4],
            light: 1234,
            layer: 0,
            glint_uv: [0.0; 2],
        });
        let make_face = |view: PixelView<'_>| {
            let mut result = None;
            view.polygon_tiles(&sources.each_ref().map(vertex), |_, poly, tile| {
                result = Some(Face::new(
                    &sources,
                    false,
                    tile.unwrap(),
                    poly.try_into().unwrap(),
                ));
            });
            result.unwrap()
        };
        let face = make_face(pixels.entity_view().unwrap());
        let main = make_face(pixels.view());
        let mut moved = sources;
        for (i, v) in moved.iter_mut().enumerate() {
            v.pos = [i as f32, -0.0, 7.5];
        }
        pixels.begin_entity_frame();
        let view = pixels.entity_view().unwrap();
        let (page, cached) = face.replay(&moved, false, view).unwrap();
        view.polygon(&moved.each_ref().map(vertex), |live_page, live| {
            assert_eq!(page, live_page);
            assert_eq!(
                bytemuck::bytes_of(&cached),
                bytemuck::cast_slice::<_, u8>(live)
            );
        });
        assert!(main.replay(&moved, false, view).is_none());
        assert!(face.replay(&moved, false, pixels.view()).is_none());
        assert!(face.replay(&moved, true, view).is_none());
        let mut changed = moved;
        changed[2].color ^= 1;
        assert!(face.replay(&changed, false, view).is_none());
        changed = moved;
        changed[1].normal[1] = 127;
        assert!(face.replay(&changed, false, view).is_none());
        changed = moved;
        changed[3].light ^= 1;
        assert!(face.replay(&changed, false, view).is_none());
        changed = moved;
        changed[0].uv[0] = -0.0;
        assert!(face.replay(&changed, false, view).is_none());
        for _ in 0..2 {
            pixels.begin_entity_frame();
        }
        let view = pixels.entity_view().unwrap();
        // One compact slot. Replaying the face protects its tile in this frame.
        assert!(face.replay(&moved, false, view).is_some());
        let other = moved.map(|mut v| {
            v.uv[0] += 0.25;
            vertex(&v)
        });
        view.polygon(&other, |page, _| assert_ne!(page, ENTITY_PAGE));
        for _ in 0..2 {
            pixels.begin_entity_frame();
        }
        let view = pixels.entity_view().unwrap();
        view.polygon(&other, |page, _| assert_eq!(page, ENTITY_PAGE));
        assert!(face.replay(&moved, false, view).is_none());
        assert!(main.replay(&moved, false, pixels.view()).is_some());
        let mut seam = moved.each_ref().map(vertex);
        seam[2].uv[0] = 0.5;
        let mut pieces = 0;
        view.polygon_tiles(&seam, |_, _, tile| {
            assert!(tile.is_none());
            pieces += 1;
        });
        assert!(pieces > 1);
    }

    #[test]
    fn face_history_reuses_evicted_attributes_with_live_positions() {
        use frame::entity_faces::{Face, FaceCache};
        let image = dx::TileImage::new(&[255; 8 * 8 * 4], 8, 8, 8, 1).unwrap();
        let pixels = Pixels {
            width: 8,
            height: 8,
            main: RefCell::new(PixelPages::new(&image, 16, false).unwrap()),
            entities: None,
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image: RefCell::new(image),
            deferred: Default::default(),
            gui: Default::default(),
        };
        let view = pixels.view();
        let quad = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|uv| Vertex {
            uv,
            pos: [1.; 3],
            color: 0x12345678,
            normal: [0; 4],
            light: 1234,
            layer: 0,
            glint_uv: [0.; 2],
        });
        let mut other = quad;
        other[0].color ^= 0xff;
        let mut cache = FaceCache::default();
        let len = cache.prepare_history(2);
        for (i, source) in [&quad, &other].into_iter().enumerate() {
            view.polygon_tiles(&source.each_ref().map(vertex), |_, poly, tile| {
                cache.slots(source, i, len).store(Face::new(
                    source,
                    false,
                    tile.unwrap(),
                    poly.try_into().unwrap(),
                ));
            });
        }
        let mut moved = quad;
        moved[2].pos = [12.5, -0.0, -37.0];
        assert!(
            cache
                .slots(&moved, 0, 0)
                .replay(&moved, false, view)
                .is_none()
        );
        assert!(
            cache
                .slots(&moved, 1, len)
                .replay(&moved, false, view)
                .is_none()
        );
        assert!(
            cache
                .slots(&moved, 2, len)
                .replay(&moved, false, view)
                .is_none()
        );
        assert!(
            cache
                .slots(&moved, 0, len)
                .replay(&moved, true, view)
                .is_none()
        );
        let (page, cached) = cache
            .slots(&moved, 0, len)
            .replay(&moved, false, view)
            .unwrap();
        view.polygon(&moved.each_ref().map(vertex), |live_page, poly| {
            assert_eq!(page, live_page);
            assert_eq!(
                bytemuck::bytes_of(&cached),
                bytemuck::cast_slice::<_, u8>(poly)
            );
        });
    }

    fn face_run_fixture() -> (Pixels, [Vertex; 4]) {
        let pixels = Pixels::single_slot_fixture();
        let quad = [[0., 0.], [0.25, 0.], [0.25, 1.], [0., 1.]].map(|uv| Vertex {
            uv,
            pos: [1.; 3],
            color: 0x23456789,
            normal: [0; 4],
            light: 1234,
            layer: 0,
            glint_uv: [0.; 2],
        });
        (pixels, quad)
    }

    #[test]
    fn long_face_runs_follow_a_translating_camera() {
        use frame::entity_faces::{Face, FaceCache};
        let (pixels, quad) = face_run_fixture();
        let view = pixels.entity_view().unwrap();
        let mut cache = FaceCache::default();
        let len = cache.prepare_history(24);
        view.polygon_tiles(&quad.each_ref().map(vertex), |_, poly, tile| {
            for i in 0..len {
                cache.slots(&quad, i, len).store(Face::new(
                    &quad,
                    false,
                    tile.unwrap(),
                    poly.try_into().unwrap(),
                ));
            }
        });
        let mut batches = Vec::new();
        let batch = frame::material_batch(&mut batches, ENTITY_PAGE, Default::default());
        for eye_x in [0.0, 0.18, -0.18, 2.5] {
            let mut live = [quad; 24];
            let mut expected = Vec::new();
            for (i, face) in live.iter_mut().enumerate().skip(1) {
                for v in &mut *face {
                    v.pos[0] += i as f32 - eye_x;
                }
                view.polygon(&face.each_ref().map(vertex), |_, poly| {
                    expected.extend_from_slice(poly)
                });
            }
            batch.vertices.clear();
            assert_eq!(
                cache.append_run(1, &live[1..], &quad[0], false, view, batch),
                len - 1
            );
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&batch.vertices),
                bytemuck::cast_slice::<_, u8>(&expected)
            );
        }
    }

    #[test]
    fn face_runs_preserve_live_positions_and_stop_at_the_first_changed_face() {
        use frame::entity_faces::{Face, FaceCache};
        let (mut pixels, quad) = face_run_fixture();
        let mut cache = FaceCache::default();
        let len = cache.prepare_history(3);
        let view = pixels.entity_view().unwrap();
        view.polygon_tiles(&quad.each_ref().map(vertex), |_, poly, tile| {
            cache.slots(&quad, 0, len).store(Face::new(
                &quad,
                false,
                tile.unwrap(),
                poly.try_into().unwrap(),
            ));
        });
        for i in 1..3 {
            // Other instances can populate adjacent history slots via the shared cache.
            cache
                .slots(&quad, i, len)
                .replay(&quad, false, view)
                .unwrap();
        }
        let mut live = [quad; 3];
        let mut expected = Vec::new();
        for (i, q) in live.iter_mut().enumerate() {
            for (j, v) in q.iter_mut().enumerate() {
                v.pos = [i as f32, -0., j as f32];
            }
            view.polygon(&q.each_ref().map(vertex), |page, vs| {
                assert_eq!(page, ENTITY_PAGE);
                expected.extend_from_slice(vs);
            });
        }
        let mut batches = Vec::new();
        let batch = frame::material_batch(&mut batches, ENTITY_PAGE, Default::default());
        assert_eq!(cache.append_run(0, &live, &quad[0], false, view, batch), 3);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&batch.vertices),
            bytemuck::cast_slice::<_, u8>(&expected)
        );
        for field in 0..4 {
            let mut changed = live;
            match field {
                0 => changed[1][0].layer = 36,    // foil needs its own pass
                1 => changed[1][0].normal[3] = 1, // culling state
                2 => changed[1][2].color ^= 1,
                _ => changed[1][3].uv[0] = -0.,
            }
            batch.vertices.clear();
            assert_eq!(
                cache.append_run(0, &changed, &quad[0], false, view, batch),
                1
            );
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&batch.vertices),
                bytemuck::cast_slice::<_, u8>(&expected[..4])
            );
        }
        assert_eq!(cache.append_run(0, &live, &quad[0], true, view, batch), 0);
        assert_eq!(cache.append_run(2, &live, &quad[0], false, view, batch), 1);
        for _ in 0..2 {
            pixels.begin_entity_frame();
        }
        let view = pixels.entity_view().unwrap();
        let other = quad.map(|mut v| {
            v.uv[0] += 0.25;
            vertex(&v)
        });
        view.polygon(&other, |page, _| assert_eq!(page, ENTITY_PAGE));
        assert_eq!(cache.append_run(0, &live, &quad[0], false, view, batch), 0);
    }

    #[test]
    fn shared_foil_masks_match_separate_passes_even_across_layouts_and_seams() {
        let mut rgba = [0; 32 * 8 * 4];
        for row in rgba.chunks_exact_mut(32 * 4) {
            row[..16 * 4].fill(255);
        }
        let image = dx::TileImage::new(&rgba, 32, 8, 8, 1).unwrap();
        let pixels = Pixels {
            width: 32,
            height: 8,
            main: RefCell::new(PixelPages::new(&image, 16, false).unwrap()),
            // One tile fits. A seam uses both the compact and main layout.
            entities: Some(RefCell::new(PixelPages::new(&image, 16, true).unwrap())),
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image: RefCell::new(image),
            deferred: Default::default(),
            gui: Default::default(),
        };
        let view = pixels.entity_view().unwrap();
        for (left, right, pieces) in [(1., 7., 1), (6., 12., 2), (10., 14., 1), (26., 30., 0)] {
            let base =
                [[left, 1.], [right, 1.], [right, 7.], [left, 7.]].map(|[x, y]| dx::Vertex {
                    pos: [x, y, x - y],
                    uv: [x / 32., y / 8.],
                    color: 0xa0806040,
                    light: [0.3, 0.8],
                });
            let foil = base.map(|v| dx::Vertex {
                color: 0x10203040 * v.pos[1] as u32,
                light: [v.pos[0] + 0.625, -v.pos[1]],
                ..v
            });
            let bytes =
                |page, poly: &[dx::Vertex]| (page, bytemuck::cast_slice::<_, u8>(poly).to_vec());
            let mut base_draws = Vec::new();
            let mut foil_draws = Vec::new();
            view.entity_quad_with_foil(
                &base,
                foil,
                |page, poly| base_draws.push(bytes(page, poly)),
                |page, poly| foil_draws.push(bytes(page, poly)),
            );
            assert_eq!(foil_draws.len(), pieces);
            for (source, draws) in [(&base, base_draws), (&foil, foil_draws)] {
                let mut reference = Vec::new();
                view.polygon(source, |page, poly| reference.push(bytes(page, poly)));
                assert_eq!(draws, reference);
                if pieces == 2 {
                    assert_eq!(draws[0].0, ENTITY_PAGE);
                    assert_ne!(draws[1].0, ENTITY_PAGE);
                }
            }
        }
    }

    #[test]
    fn physical_uvs_match_division_for_fractional_texel_positions() {
        let image = dx::TileImage::new(&[255; 17 * 13 * 4], 17, 13, 8, 1).unwrap();
        let pixels = Pixels {
            width: 17,
            height: 13,
            main: RefCell::new(PixelPages::new(&image, 16, false).unwrap()),
            entities: Some(RefCell::new(PixelPages::new(&image, 32, true).unwrap())),
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image: RefCell::new(image),
            deferred: Default::default(),
            gui: Default::default(),
        };
        let quad = |left, right| {
            [[left, 0.13], [right, 0.13], [right, 0.52], [left, 0.52]].map(|uv| dx::Vertex {
                pos: [0.0; 3],
                uv,
                color: 0xffffffff,
                light: [0.5; 2],
            })
        };
        for (view, side, pages, offset) in [
            (pixels.view(), 16.0, [0, 1], 0.0),
            (pixels.entity_view().unwrap(), 32.0, [ENTITY_PAGE; 2], 10.0),
        ] {
            let mut draws = 0;
            view.polygon(&quad(0.14, 8.0 / 17.0), |page, vertices| {
                assert_eq!(page, pages[0]);
                assert_eq!(vertices.len(), 4);
                draws += 1;
            });
            assert_eq!(draws, 1);
            let input = quad(0.52, 0.84);
            let mut draws = 0;
            view.polygon(&input, |page, vertices| {
                assert_eq!(page, pages[1]);
                assert_eq!(vertices.len(), input.len());
                for (vertex, source) in vertices.iter().zip(input) {
                    let old_u = (source.uv[0] * 17.0 - 8.0 + offset + 1.0) / side;
                    let old_v = (source.uv[1] * 13.0 + 1.0) / side;
                    assert_eq!(
                        vertex.uv.map(f32::to_bits),
                        [old_u, old_v].map(f32::to_bits)
                    );
                }
                draws += 1;
            });
            assert_eq!(draws, 1);
        }
    }

    #[test]
    fn compact_page_keeps_seam_texels_and_falls_back_when_full() {
        // Nine padded 8px tiles fit in the compact page and one in each
        // ordinary page. The quad covers the seam between the first two.
        let image = dx::TileImage::new(&[255; 128 * 8 * 4], 128, 8, 8, 1).unwrap();
        let mut pixels = Pixels {
            width: 128,
            height: 8,
            main: RefCell::new(PixelPages::new(&image, 16, false).unwrap()),
            entities: Some(RefCell::new(PixelPages::new(&image, 32, true).unwrap())),
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image: RefCell::new(image),
            deferred: Default::default(),
            gui: Default::default(),
        };
        let quad = [[6.0, 2.0], [10.0, 2.0], [10.0, 6.0], [6.0, 6.0]].map(|[x, y]| dx::Vertex {
            pos: [x, y, 0.0],
            uv: [x / 128.0, y / 8.0],
            color: 0xffffffff,
            light: [0.5; 2],
        });
        for (view, side, pages, offsets) in [
            (pixels.view(), 16.0, [0, 1], [0.0, 0.0]),
            (
                pixels.entity_view().unwrap(),
                32.0,
                [ENTITY_PAGE; 2],
                [0.0, 10.0],
            ),
        ] {
            let mut at = 0;
            view.polygon(&quad, |page, poly| {
                assert_eq!(page, pages[at]);
                assert_eq!(poly.len(), 4);
                for v in poly {
                    assert_eq!(
                        v.uv[0] * side - offsets[at],
                        v.pos[0] - (8 * at) as f32 + 1.0
                    );
                    assert_eq!(v.uv[1] * side, v.pos[1] + 1.0);
                    assert_eq!(v.light, [0.5; 2]);
                    assert_eq!(v.color, 0xffffffff);
                }
                at += 1;
            });
            assert_eq!(at, 2);
        }
        // Simulate completion of those uploads, then change texels across the
        // gutter boundary. Both layouts must queue both existing tiles.
        for layout in [&mut pixels.main, pixels.entities.as_mut().unwrap()] {
            let layout = layout.get_mut();
            layout.pending.clear();
            layout.dirty.fill(false);
        }
        pixels.patch(7, 3, 2, 1, &[23; 8]).unwrap();
        assert_eq!(pixels.main.borrow().pending, [0, 1]);
        assert_eq!(pixels.entities.as_ref().unwrap().borrow().pending, [0, 1]);

        let mut full = quad;
        full[0].uv[0] = 0.0;
        full[3].uv[0] = 0.0;
        full[1].uv[0] = 80.0 / 128.0;
        full[2].uv[0] = 80.0 / 128.0;
        let mut pages = Vec::new();
        pixels
            .entity_view()
            .unwrap()
            .polygon(&full, |page, _| pages.push(page));
        assert_eq!(&pages[..9], &[ENTITY_PAGE; 9]);
        assert_eq!(&pages[9..], &[2]);
        assert_eq!(pixels.entity_page_stats(), (9, 0, 1));
    }

    #[test]
    fn resident_seams_track_both_halves_and_detect_stale_mappings() {
        let mut p = Pixels::single_slot_fixture();
        // Just one half of the seam fits the compact page.
        let q = [[5., 1.], [10., 1.], [10., 7.], [5., 7.]].map(|[x, y]| dx::Vertex {
            pos: [x, y, 0.],
            uv: [x / 32., y / 8.],
            light: [0.; 2],
            color: 0xff00ff00,
        });
        let mut tiles = Vec::new();
        let mut output = Vec::new();
        p.entity_view()
            .unwrap()
            .polygon_parts(&q, |tile, poly, whole| {
                assert!(!whole);
                tiles.push(tile);
                output.push((tile.page, poly.len()));
            });
        assert_eq!(output, [(ENTITY_PAGE, 4), (0, 4)]);
        assert_ne!(tiles[0].id, tiles[1].id);
        assert!(!p.view().pin_resident(&tiles[..1]));
        assert!(!p.entity_view().unwrap().pin_resident(&tiles));
        p.begin_entity_frame();
        p.begin_entity_frame();
        assert!(p.entity_view().unwrap().pin_resident(&tiles[..1]));
        let probe = |p: &Pixels| {
            let mut page = None;
            let q = q.map(|mut v| {
                v.uv[0] = (v.pos[0] + 12.) / 32.;
                v
            });
            p.entity_view()
                .unwrap()
                .polygon(&q, |id, _| page = Some(id));
            page.unwrap()
        };
        assert_ne!(probe(&p), ENTITY_PAGE);
        p.begin_entity_frame();
        p.begin_entity_frame();
        assert_eq!(probe(&p), ENTITY_PAGE);
        assert!(!p.entity_view().unwrap().pin_resident(&tiles[..1]));
    }

    #[test]
    fn compact_slots_recycle_only_old_tiles_within_the_frame_budget() {
        let image = dx::TileImage::new(&[255; 128 * 8 * 4], 128, 8, 8, 1).unwrap();
        let mut page = PixelPages::new(&image, 32, true).unwrap();
        for id in 0..9 {
            assert!(page.place(&image, id).is_some());
        }
        let replace_at = page.locations[2];
        page.compact.as_mut().unwrap().begin_frame(image.cell());
        assert!(page.place(&image, 9).is_none());
        assert!(page.place(&image, 1).is_some());

        let compact = page.compact.as_mut().unwrap();
        compact.begin_frame(image.cell());
        compact.uploads_left = 1;
        assert!(page.place(&image, 0).is_some());
        assert_eq!(page.place(&image, 9), replace_at);
        assert!(page.place(&image, 10).is_none());
        assert_eq!(page.slots, 9);
        assert_eq!(page.locations[2], None);
        assert!(!page.dirty[2]);
        assert!(!page.pending.contains(&2));
        assert!(page.pending.contains(&9));
        let compact = page.compact.unwrap();
        assert_eq!((compact.recycled, compact.overflow), (1, 2));
    }
}

fn blit(dest: &mut [u8], stride: u32, x: u32, y: u32, width: u32, height: u32, src: &[u8]) {
    for row in 0..height {
        let start = ((y + row) * stride + x) as usize * 4;
        dest[start..start + width as usize * 4].copy_from_slice(
            &src[row as usize * width as usize * 4..(row + 1) as usize * width as usize * 4],
        );
    }
}
pub(super) fn clip_rect(poly: Vec<dx::Vertex>, rect: [f32; 4]) -> Vec<dx::Vertex> {
    clip_polygon(poly, rect, |v| v.uv, interpolate)
}

fn interpolate(a: dx::Vertex, b: dx::Vertex, t: f32) -> dx::Vertex {
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    let color = (0..4)
        .map(|c| {
            let shift = c * 8;
            let x = (a.color >> shift & 255) as f32;
            let y = (b.color >> shift & 255) as f32;
            (lerp(x, y).clamp(0.0, 255.0) as u32) << shift
        })
        .fold(0, |a, b| a | b);
    dx::Vertex {
        pos: std::array::from_fn(|i| lerp(a.pos[i], b.pos[i])),
        uv: std::array::from_fn(|i| lerp(a.uv[i], b.uv[i])),
        light: std::array::from_fn(|i| lerp(a.light[i], b.light[i])),
        color,
    }
}
fn clip_polygon<T: Copy>(
    mut poly: Vec<T>,
    rect: [f32; 4],
    uv: impl Fn(T) -> [f32; 2],
    mut split: impl FnMut(T, T, f32) -> T,
) -> Vec<T> {
    for (axis, limit, below) in [
        (0, rect[0], false),
        (0, rect[2], true),
        (1, rect[1], false),
        (1, rect[3], true),
    ] {
        let inside = |v: T| {
            if below {
                uv(v)[axis] <= limit
            } else {
                uv(v)[axis] >= limit
            }
        };
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let ia = inside(a);
            let ib = inside(b);
            if ia {
                out.push(a);
            }
            if ia != ib {
                let t = (limit - uv(a)[axis]) / (uv(b)[axis] - uv(a)[axis]);
                out.push(split(a, b, t));
            }
        }
        poly = out;
    }
    poly
}
pub(super) fn quads(poly: &[dx::Vertex], out: &mut Vec<dx::Vertex>) {
    if poly.len() == 4 {
        out.extend_from_slice(poly);
    } else {
        for i in 1..poly.len().saturating_sub(1) {
            out.extend_from_slice(&[poly[0], poly[i], poly[i + 1], poly[i + 1]]);
        }
    }
}
pub(super) fn triangles(poly: &[dx::Vertex], out: &mut Vec<dx::Vertex>) {
    for i in 1..poly.len().saturating_sub(1) {
        out.extend_from_slice(&[poly[0], poly[i], poly[i + 1]]);
    }
}
