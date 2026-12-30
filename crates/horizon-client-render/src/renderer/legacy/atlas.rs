use super::*;
use std::cell::{Ref, RefCell};
use std::rc::Rc;
mod beam;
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
    pub fn animate(&mut self, device: &mut dx::Device, ticks: u64) -> Result<()> {
        self.update_animations(device, Some(ticks))
    }
    fn update_animations(&mut self, device: &mut dx::Device, ticks: Option<u64>) -> Result<()> {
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
        let refreshed = self.update_animations(device, None);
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
    image: dx::TileImage,
    main: RefCell<PixelPages>,
    entities: Option<RefCell<PixelPages>>,
    stream: Option<dx::StreamPage>,
    beams: RefCell<beam::Sprites>,
    pub(super) entity_uv: RefCell<UvCache>,
    pub(in crate::renderer::legacy) entity_faces: RefCell<frame::entity_faces::FaceCache>,
}
struct PixelPages {
    side: u32,
    inverse_side: f32,
    compact: Option<CompactSlots>,
    locations: Vec<Option<(usize, u32, u32)>>,
    pages: Vec<Option<dx::Texture>>,
    slots: u32,
    pending: Vec<usize>,
    dirty: Vec<bool>,
    walk: Option<Rc<WalkPages>>,
}

// Shared only by the HUD atlas and its optional compact layout. Dropping a
// failed compact page must not lose the work already charged to this frame.
struct WalkPages {
    direct: bool,
    grouped: bool,
    sparse: bool,
    rows: bool,
    frame: RefCell<PageFrame>,
}

#[derive(Default)]
struct PageFrame {
    dirty: u64,
    unchanged: u64,
    page_new_n: u64,
    page_new_bytes: u64,
    page_new: Duration,
    compact_new_n: u64,
    compact_new: Duration,
    tile_n: u64,
    tile_bytes: u64,
    tile_decode: Duration,
    tile_patch: Duration,
    tile_pack: Duration,
    rects: u64,
    main_rects: Vec<u32>,
    compact_tiles: u64,
    compact_rects: u64,
    compact_prepares: u64,
    compact_runs: u64,
    sparse_patches: u64,
    sparse_extra_bytes: u64,
    sparse_fallbacks: u64,
    stream_page_n: u64,
    stream_page: Duration,
    stream_steps: [Duration; 3],
    stream_restore_n: u64,
    stream_strip_n: u64,
    stream_strip: Duration,
    stream_strip_bytes: u64,
    stream_fallback_n: u64,
    stream_failure_code: u64,
    prepare: Duration,
}

impl PageFrame {
    fn allocation(&mut self, compact: bool, bytes: u64) -> &mut Duration {
        if compact {
            self.compact_new_n += 1;
            &mut self.compact_new
        } else {
            self.page_new_n += 1;
            self.page_new_bytes += bytes;
            &mut self.page_new
        }
    }

    fn patch(&mut self, compact: bool, page: usize, tiles: usize, bytes: u64) -> &mut Duration {
        self.rects += 1;
        if compact {
            self.compact_tiles += tiles as u64;
            self.compact_rects += 1;
        } else {
            if self.main_rects.len() <= page {
                self.main_rects.resize(page + 1, 0);
            }
            self.main_rects[page] += 1;
        }
        self.tile_n += tiles as u64;
        self.tile_bytes += bytes;
        &mut self.tile_patch
    }
}

// Time attempts, including failures. Sum before rounding each frame to µs.
fn page_step<T>(timer: Option<&mut Duration>, run: impl FnOnce() -> T) -> T {
    let Some(timer) = timer else { return run() };
    let start = Instant::now();
    let result = run();
    *timer += start.elapsed();
    result
}

struct CompactSlots {
    tiles: Vec<usize>,
    last_seen: Vec<u64>,
    frame: u64,
    uploads_left: u32,
    can_recycle: bool,
    streamed: bool,
    recycled: u64,
    overflow: u64,
}

/// Both layouts use the same virtual texels and clipping rules. Physical UVs
/// belong to the layout they were built for.
#[derive(Clone, Copy)]
pub(super) struct PixelView<'a> {
    image: &'a dx::TileImage,
    layout: &'a RefCell<PixelPages>,
    compact: Option<&'a RefCell<PixelPages>>,
    stream: Option<&'a dx::StreamPage>,
    beams: &'a RefCell<beam::Sprites>,
}

pub(super) struct PixelTextures<'a> {
    main: Ref<'a, [Option<dx::Texture>]>,
    compact: Option<Ref<'a, PixelPages>>,
    stream: Option<Ref<'a, dx::Texture>>,
    beams: Ref<'a, beam::Sprites>,
}

impl PixelTextures<'_> {
    pub fn get(&self, page: usize) -> Option<&dx::Texture> {
        if page == ENTITY_PAGE {
            self.stream
                .as_deref()
                .or_else(|| self.compact.as_ref()?.pages.first()?.as_ref())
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

// On the N455, seven dirty rectangles on the same live managed page
// correlated with long stalls on the next draw. This is a trial target,
// not an API limit. Keep the ordinary row path for small or dense updates.
const SPARSE_TARGET: usize = 5;
const SPARSE_BATCH: usize = 7;
const SPARSE_MAX: usize = SPARSE_TARGET * SPARSE_BATCH;
const EXTRA_CELLS: u32 = 24;
const _: () = assert!(SPARSE_MAX <= u64::BITS as usize);

#[derive(Clone, Copy, Default)]
struct DirtyGroup {
    tiles: u64,
    lo: [u32; 2],
    hi: [u32; 2],
}

impl DirtyGroup {
    fn area(self) -> u32 {
        (self.hi[0] - self.lo[0] + 1) * (self.hi[1] - self.lo[1] + 1)
    }

    fn join(self, other: Self) -> Self {
        Self {
            tiles: self.tiles | other.tiles,
            lo: std::array::from_fn(|i| self.lo[i].min(other.lo[i])),
            hi: std::array::from_fn(|i| self.hi[i].max(other.hi[i])),
        }
    }
}

// Merge the closest physical runs first. The mask indexes pending, never
// the full virtual atlas. Bound both temporary storage and extra dirty area.
fn sparse_groups(s: &PixelPages, cell: u32, target: usize) -> Option<[DirtyGroup; SPARSE_TARGET]> {
    let limit = SPARSE_BATCH.min(CompactSlots::uploads_per_frame(cell) as usize);
    if !(1..=SPARSE_TARGET).contains(&target) || s.pending.len() > target * limit {
        return None;
    }
    let mut groups = [DirtyGroup::default(); SPARSE_MAX];
    let mut start = 0;
    let mut n = 0;
    while start < s.pending.len() {
        let len = s.row_run(start, cell, limit);
        let (_, x, y) = s.locations[s.pending[start]]?;
        groups[n] = DirtyGroup {
            tiles: ((1 << len) - 1) << start,
            lo: [x / cell, y / cell],
            hi: [x / cell + len as u32 - 1, y / cell],
        };
        n += 1;
        start += len;
    }
    while n > target {
        let mut best = None;
        for i in 0..n {
            for j in i + 1..n {
                let merged = groups[i].join(groups[j]);
                if merged.tiles.count_ones() as usize <= limit {
                    let cost = merged.area() as i32 - (groups[i].area() + groups[j].area()) as i32;
                    best = Some(best.map_or((cost, i, j), |v| std::cmp::min(v, (cost, i, j))));
                }
            }
        }
        let (_, i, j) = best?;
        groups[i] = groups[i].join(groups[j]);
        n -= 1;
        groups[j] = groups[n];
    }
    let cells: u32 = groups[..n].iter().map(|g| g.area()).sum();
    if cells > s.pending.len() as u32 + EXTRA_CELLS {
        return None;
    }
    Some(std::array::from_fn(|i| {
        if i < n {
            groups[i]
        } else {
            DirtyGroup::default()
        }
    }))
}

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
            streamed: false,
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
            inverse_side: (side as f32).recip(),
            compact,
            locations,
            pages,
            slots: 0,
            pending,
            dirty,
            walk: None,
        })
    }

    // Slots may be reused or separated by a clean cell. Only join writes
    // whose entire rectangle would be overwritten by the individual patches.
    fn row_run(&self, start: usize, cell: u32, limit: usize) -> usize {
        let (page, x, y) = self.locations[self.pending[start]].unwrap();
        let mut count = 1;
        while count < limit
            && start + count < self.pending.len()
            && self.locations[self.pending[start + count]]
                == Some((page, x + count as u32 * cell, y))
        {
            count += 1;
        }
        count
    }

    fn direct_init(&self) -> bool {
        self.compact.is_some() || self.walk.as_ref().is_some_and(|walk| walk.direct)
    }

    // After a Reset or a backend failure the entire physical page is
    // invalid. The current slot owners include clean and recycled cells.
    fn requeue_compact(&mut self) {
        let Some(compact) = &self.compact else { return };
        self.pending.clear();
        for &id in &compact.tiles {
            self.dirty[id] = true;
            self.pending.push(id);
        }
    }

    fn queue(&mut self, id: usize) {
        if self.locations[id].is_some() && !self.dirty[id] {
            self.pending.push(id);
            self.dirty[id] = true;
        }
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
            + self.pages.capacity() * size_of::<Option<dx::Texture>>()
            + self.compact.as_ref().map_or(0, |compact| {
                compact.tiles.capacity() * size_of::<usize>()
                    + compact.last_seen.capacity() * size_of::<u64>()
            })
    }
}

impl Pixels {
    pub(super) fn set_walk_pages(
        &mut self,
        direct: Option<bool>,
        grouped: bool,
        sparse: bool,
        stream: bool,
        rows: bool,
    ) {
        // Leave live pages alone on stop, including one that needs a Reset
        // restore. Changing policy must never invalidate a resident item's UV.
        if stream {
            self.stream.get_or_insert_with(Default::default);
        } else if !self.streamed_layout() {
            self.stream = None;
        }
        let walk = direct.map(|direct| {
            Rc::new(WalkPages {
                direct,
                grouped,
                sparse,
                rows,
                frame: RefCell::default(),
            })
        });
        if let Some(pages) = &mut self.entities {
            pages.get_mut().walk = walk.clone();
        }
        self.main.get_mut().walk = walk;
    }

    pub(super) fn walk_rows(&self) -> bool {
        self.main.borrow().walk.as_ref().is_some_and(|w| w.rows)
    }

    pub(super) fn streamed_layout(&self) -> bool {
        self.entities
            .as_ref()
            .is_some_and(|p| p.borrow().compact.as_ref().is_some_and(|c| c.streamed))
    }

    pub(super) fn compact_state(&self) -> (&'static str, usize) {
        let Some(pages) = &self.entities else {
            return ("absent", 0);
        };
        let pages = pages.borrow();
        let state = if self
            .stream
            .as_ref()
            .and_then(dx::StreamPage::texture)
            .is_some()
        {
            "streamed"
        } else if matches!(pages.pages.first(), Some(Some(_))) {
            "managed"
        } else if pages.compact.as_ref().is_some_and(|c| c.streamed) {
            "lost"
        } else {
            // A reserved slot alone does not imply a resident texture.
            "absent"
        };
        (state, pages.slots as usize)
    }

    pub(super) fn walk_page_stats(&self) -> (u64, u64, u64) {
        self.main.borrow().walk.as_ref().map_or((0, 0, 0), |walk| {
            let frame = walk.frame.borrow();
            (chunks::us(frame.prepare), frame.tile_n, frame.rects)
        })
    }

    pub(super) fn has_pending_tiles(&self) -> bool {
        !self.main.borrow().pending.is_empty()
            || self
                .entities
                .as_ref()
                .is_some_and(|page| !page.borrow().pending.is_empty())
    }

    pub(super) fn take_walk_pages(&mut self, out: &mut chunks::Sample) {
        let Some(walk) = &self.main.get_mut().walk else {
            return;
        };
        let frame = walk.frame.take();
        out.atlas_dirty_n += frame.dirty;
        out.atlas_unchanged_n += frame.unchanged;
        out.page_new_n += frame.page_new_n;
        out.page_new_bytes += frame.page_new_bytes;
        out.page_new_us += chunks::us(frame.page_new);
        out.compact_new_n += frame.compact_new_n + frame.stream_page_n;
        out.compact_new_us += chunks::us(frame.compact_new + frame.stream_page);
        out.tile_n += frame.tile_n;
        out.tile_bytes += frame.tile_bytes;
        out.tile_decode_us += chunks::us(frame.tile_decode);
        out.tile_patch_us += chunks::us(frame.tile_patch + frame.stream_strip);
        out.tile_pack_us += chunks::us(frame.tile_pack);
        out.tile_rect_n += frame.rects;
        out.compact_tile_n += frame.compact_tiles;
        out.compact_rect_n += frame.compact_rects;
        out.compact_prepare_n += frame.compact_prepares;
        out.compact_run_n += frame.compact_runs;
        out.sparse_patch_n += frame.sparse_patches;
        out.sparse_extra_bytes += frame.sparse_extra_bytes;
        out.sparse_fallback_n += frame.sparse_fallbacks;
        out.stream_page_n += frame.stream_page_n;
        out.stream_page_us += chunks::us(frame.stream_page);
        let [create, clear, stage] = frame.stream_steps;
        out.stream_create_us += chunks::us(create);
        out.stream_clear_us += chunks::us(clear);
        out.stream_stage_us += chunks::us(stage);
        out.stream_restore_n += frame.stream_restore_n;
        out.stream_strip_n += frame.stream_strip_n;
        out.stream_strip_us += chunks::us(frame.stream_strip);
        out.stream_strip_bytes += frame.stream_strip_bytes;
        out.stream_fallback_n += frame.stream_fallback_n;
        out.stream_failure_code = frame.stream_failure_code;
        if let Some(stream) = &self.stream {
            out.stream_live = u64::from(stream.texture().is_some());
            out.stream_staging_bytes = stream.staging_bytes() as u64;
        }
        out.main_rect_peak = out.main_rect_peak.max(u64::from(
            frame.main_rects.into_iter().max().unwrap_or_default(),
        ));
        out.pixel_prepare_us += chunks::us(frame.prepare);
    }

    pub(super) fn live_main_pages(&self) -> usize {
        self.main.borrow().pages.iter().flatten().count()
    }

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
                let x = (rect.u0 * width as f32).round() as u32;
                let y = (rect.v0 * height as f32).round() as u32;
                let (w, h) = rect.texels((width, height));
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
        let main = RefCell::new(PixelPages::new(&image, side, false)?);
        Ok(Self {
            width,
            height,
            image,
            main,
            entities: None,
            beams: Default::default(),
            stream: None,
            entity_faces: Default::default(),
            entity_uv: Default::default(),
        })
    }

    pub fn view(&self) -> PixelView<'_> {
        PixelView {
            image: &self.image,
            layout: &self.main,
            compact: None,
            stream: None,
            beams: &self.beams,
        }
    }

    pub fn entity_view(&self) -> Option<PixelView<'_>> {
        Some(PixelView {
            image: &self.image,
            layout: &self.main,
            compact: Some(self.entities.as_ref()?),
            stream: self.stream.as_ref(),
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
        let mut pages = PixelPages::new(&self.image, ENTITY_PAGE_SIDE, true)?;
        pages.walk = self.main.get_mut().walk.clone();
        self.entities = Some(RefCell::new(pages));
        Ok(())
    }

    pub fn drop_entity_page(&mut self) {
        self.stream = None;
        self.entities = None;
    }

    pub fn begin_entity_frame(&mut self) {
        if let Some(page) = &mut self.entities {
            page.get_mut()
                .compact
                .as_mut()
                .unwrap()
                .begin_frame(self.image.cell());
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
            + self
                .stream
                .as_ref()
                .and_then(dx::StreamPage::texture)
                .map_or(0, |t| t.bytes)
            + self.beams.borrow().bytes()
            + self
                .entities
                .as_ref()
                .map_or(0, |pages| pages.borrow().bytes())
    }

    pub fn cpu_bytes(&self) -> usize {
        self.image.bytes()
            + self.entity_faces.borrow().bytes()
            + self.entity_uv.borrow().bytes()
            + self
                .stream
                .as_ref()
                .map_or(0, dx::StreamPage::staging_bytes)
            + self.main.borrow().cpu_bytes()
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
        let main = self.main.get_mut();
        let dirty = if let Some(walk) = &main.walk {
            let (dirty, unchanged) = if walk.rows {
                self.image.patch_rows([x, y, width, height], rgba)?
            } else {
                (self.image.patch(x, y, width, height, rgba)?, 0)
            };
            let mut frame = walk.frame.borrow_mut();
            frame.dirty += dirty.len() as u64;
            frame.unchanged += unchanged as u64;
            dirty
        } else {
            self.image.patch(x, y, width, height, rgba)?
        };
        for id in dirty {
            main.queue(id);
            if let Some(pages) = &mut self.entities {
                pages.get_mut().queue(id);
            }
        }
        self.beams.get_mut().dirty([x, y, width, height]);
        Ok(())
    }

    pub(super) fn mob_coverage(&mut self) -> frame::mob_faces::Atlas<'_> {
        frame::mob_faces::Atlas {
            image: &mut self.image,
            layouts: &mut self.entity_faces.get_mut().layouts,
        }
    }

    pub fn revision(&self) -> u64 {
        self.image.presence_revision()
    }

    pub fn polygon(&self, input: &[dx::Vertex], emit: impl FnMut(usize, &[dx::Vertex])) {
        self.view().polygon(input, emit);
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
            stream: self.stream.and_then(dx::StreamPage::texture),
            beams: self.beams.borrow(),
        }
    }

    pub fn repeat_v_texture(
        self,
        device: &mut dx::Device,
        rect: [f32; 4],
    ) -> Result<Option<(usize, u32)>> {
        self.beams.borrow_mut().prepare(self.image, device, rect)
    }

    pub fn prepare(self, device: &mut dx::Device) -> Result<()> {
        self.prepare_layout(device, self.layout)
    }

    // The fallback beam creates more geometry after compact uploads.
    // Keep its late strips on the main page, which draw_pixels prepares.
    pub fn late_pixels(self) -> Self {
        if self.stream.is_some() {
            Self {
                compact: None,
                stream: None,
                ..self
            }
        } else {
            self
        }
    }

    pub fn prepare_compact(self, device: &mut dx::Device) -> Result<()> {
        if let Some(page) = self.compact {
            self.prepare_layout(device, page)?;
        }
        Ok(())
    }

    fn prepare_layout(self, device: &mut dx::Device, layout: &RefCell<PixelPages>) -> Result<()> {
        let mut s = layout.borrow_mut();
        // A compact layout either owns a managed texture in pages[0] or
        // uses the separate reset-aware stream handle. Main is always managed.
        let stream = self
            .stream
            .filter(|_| s.compact.is_some() && matches!(s.pages.first(), Some(None)));
        if s.pending.is_empty() && stream.is_none_or(|p| p.texture().is_some()) {
            return Ok(());
        }
        let walk = s.walk.clone();
        let mut frame = walk.as_ref().map(|w| w.frame.borrow_mut());
        let started = frame.as_ref().map(|_| Instant::now());
        let result = if let Some(page) = stream {
            self.stream_tiles(device, &mut s, page, frame.as_deref_mut())
        } else {
            self.write_tiles(device, &mut s, None, frame.as_deref_mut())
        };
        if let (Some(mut f), Some(start)) = (frame, started) {
            f.prepare += start.elapsed();
        }
        result
    }

    fn stream_tiles(
        self,
        device: &mut dx::Device,
        s: &mut PixelPages,
        page: &dx::StreamPage,
        mut frame: Option<&mut PageFrame>,
    ) -> Result<()> {
        let attempt = (|| -> Result<()> {
            if page.texture().is_none() {
                let restoring = s.compact.as_ref().unwrap().streamed;
                s.requeue_compact();
                let cell = self.image.cell();
                let width = s.side.min(cell * CompactSlots::uploads_per_frame(cell));
                let (timer, steps) = if let Some(f) = frame.as_deref_mut() {
                    f.stream_page_n += 1;
                    f.stream_restore_n += u64::from(restoring);
                    (Some(&mut f.stream_page), Some(&mut f.stream_steps))
                } else {
                    (None, None)
                };
                page_step(timer, || {
                    device.allocate_stream_page(page, s.side, width, cell, steps)
                })?;
                s.compact.as_mut().unwrap().streamed = true;
            }
            self.write_tiles(device, s, Some(page), frame.as_deref_mut())
        })();
        match attempt {
            Ok(()) => Ok(()),
            Err(error) if dx::is_device_lost(error.as_ref()) => Err(error),
            Err(error) => {
                // Retry even a partially written page before issuing any draw.
                // The resulting managed page stays selected for this layout.
                if let Some(f) = frame.as_deref_mut() {
                    f.stream_fallback_n += 1;
                    f.stream_failure_code = dx::stream_error_code(error.as_ref());
                }
                page.release();
                s.compact.as_mut().unwrap().streamed = false;
                s.requeue_compact();
                self.write_tiles(device, s, None, frame)
            }
        }
    }

    fn write_tiles(
        self,
        device: &mut dx::Device,
        s: &mut PixelPages,
        stream: Option<&dx::StreamPage>,
        mut frame: Option<&mut PageFrame>,
    ) -> Result<()> {
        let mut scratch = Vec::new();
        let side = s.side;
        let cell = self.image.cell();
        let mut strip = Vec::new();
        let mut max_run = 1;
        if s.pending.len() > 1
            && (stream.is_some() || s.walk.as_ref().is_some_and(|walk| walk.grouped))
        {
            // Reorder pending writes only. No UV, LRU or draw order changes.
            page_step(frame.as_deref_mut().map(|f| &mut f.tile_pack), || {
                let locations = &s.locations;
                s.pending.sort_unstable_by_key(|&id| {
                    let (page, x, y) = locations[id].unwrap();
                    (page, y, x)
                });
            });
            // Reuse the compact page byte limit as a scratch bound on either layout.
            max_run = CompactSlots::uploads_per_frame(cell).max(1) as usize;
        }
        // Count the G layout even when H uses fewer dirty rectangles. Multiple
        // preparations can touch this same managed texture during one frame.
        let mut i = 0;
        if s.compact.is_some()
            && let Some(f) = frame.as_deref_mut()
        {
            f.compact_prepares += 1;
            let mut runs = 0;
            let mut start = 0;
            while start < s.pending.len() {
                start += s.row_run(start, cell, max_run);
                runs += 1;
            }
            f.compact_runs += runs as u64;
            let target = SPARSE_TARGET
                .saturating_sub(f.compact_rects as usize)
                .max(1);
            if runs > target
                && s.walk.as_ref().is_some_and(|walk| walk.sparse)
                && let Some(Some(texture)) = s.pages.first()
            {
                if self.write_sparse(device, s, texture, f, target)? {
                    i = s.pending.len();
                } else {
                    f.sparse_fallbacks += 1;
                }
            }
        }
        // Remove only after all writes succeed. Device-loss recovery may retry.
        while i < s.pending.len() {
            let id = s.pending[i];
            let (page, x, y) = s.locations[id].unwrap();
            if stream.is_none() && s.pages[page].is_none() {
                let bytes = u64::from(side).pow(2) * 4;
                let compact = s.compact.is_some();
                let timer = frame.as_deref_mut().map(|f| f.allocation(compact, bytes));
                let texture = page_step(timer, || {
                    if s.direct_init() {
                        let _init = compact.then(|| crate::spans::guard("d3d9_entity_page_init"));
                        return device.zeroed_texture(side, side);
                    }
                    let mut blank = Vec::new();
                    blank.try_reserve_exact(bytes as usize)?;
                    blank.resize(bytes as usize, 0);
                    device.texture(side, side, 1, &blank)
                })?;
                if !compact && let Some(calls) = &mut device.walk_submit {
                    calls.watch_main_page(&texture);
                }
                s.pages[page] = Some(texture);
            }
            let mut count = s.row_run(i, cell, max_run);
            let row = cell as usize * 4;
            if count > 1 {
                page_step(frame.as_deref_mut().map(|f| &mut f.tile_pack), || {
                    let bytes = row * cell as usize * count;
                    let extra = bytes.saturating_sub(strip.len());
                    if strip.try_reserve_exact(extra).is_ok() {
                        strip.resize(bytes, 0);
                    } else {
                        // Keep the single-tile path available under memory pressure.
                        max_run = 1;
                        count = 1;
                    }
                });
            }
            for (column, &tile) in s.pending[i..i + count].iter().enumerate() {
                page_step(frame.as_deref_mut().map(|f| &mut f.tile_decode), || {
                    self.image.decode(tile, &mut scratch)
                })?;
                if count > 1 {
                    page_step(frame.as_deref_mut().map(|f| &mut f.tile_pack), || {
                        for (src, dst) in scratch
                            .chunks_exact(row)
                            .zip(strip.chunks_exact_mut(row * count))
                        {
                            dst[column * row..(column + 1) * row].copy_from_slice(src);
                        }
                    });
                }
            }
            let data = if count == 1 { &scratch } else { &strip };
            let timer = frame.as_deref_mut().map(|f| {
                f.patch(s.compact.is_some(), page, count, data.len() as u64);
                if stream.is_some() {
                    f.stream_strip_n += 1;
                    f.stream_strip_bytes += data.len() as u64;
                    &mut f.stream_strip
                } else {
                    &mut f.tile_patch
                }
            });
            page_step(timer, || {
                if let Some(dest) = stream {
                    device.upload_strip(dest, [x, y, cell * count as u32, cell], data)
                } else {
                    device.patch(
                        s.pages[page].as_ref().unwrap(),
                        0,
                        x,
                        y,
                        cell * count as u32,
                        cell,
                        data,
                    )
                }
            })?;
            i += count;
        }
        while let Some(id) = s.pending.pop() {
            s.dirty[id] = false;
        }
        Ok(())
    }
    fn write_sparse(
        self,
        device: &mut dx::Device,
        s: &PixelPages,
        texture: &dx::Texture,
        frame: &mut PageFrame,
        target: usize,
    ) -> Result<bool> {
        let cell = self.image.cell();
        let tile_bytes = cell as usize * cell as usize * 4;
        let mut data = Vec::new();
        let Some(groups) = page_step(Some(&mut frame.tile_pack), || {
            let groups = sparse_groups(s, cell, target)?;
            let biggest = groups.iter().map(|g| g.tiles.count_ones()).max()?;
            data.try_reserve_exact(biggest as usize * tile_bytes).ok()?;
            Some(groups)
        }) else {
            return Ok(false);
        };
        let mut scratch = Vec::new();
        for group in groups.into_iter().filter(|g| g.tiles != 0) {
            data.clear();
            let mut origins = [[0; 2]; SPARSE_BATCH];
            let count = group.tiles.count_ones() as usize;
            let mut bits = group.tiles;
            for origin in &mut origins[..count] {
                let id = s.pending[bits.trailing_zeros() as usize];
                bits &= bits - 1;
                let (page, x, y) = s.locations[id].unwrap();
                debug_assert_eq!(page, 0);
                *origin = [x, y];
                page_step(Some(&mut frame.tile_decode), || {
                    self.image.decode(id, &mut scratch)
                })?;
                page_step(Some(&mut frame.tile_pack), || {
                    data.extend_from_slice(&scratch)
                });
            }
            frame.sparse_patches += 1;
            frame.sparse_extra_bytes += u64::from(group.area() - count as u32) * tile_bytes as u64;
            let timer = frame.patch(true, 0, count, data.len() as u64);
            page_step(Some(timer), || {
                device.patch_tiles(texture, cell, &origins[..count], &data)
            })?;
        }
        Ok(true)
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
        mut emit: impl FnMut(FaceTile, &[dx::Vertex], bool),
    ) {
        if input.is_empty() {
            return;
        }
        let mut main = self.layout.borrow_mut();
        let mut compact = self.compact.map(RefCell::borrow_mut);
        let image = self.image;
        let (start, end) = tile_bounds(image, input);
        if start != end
            && let Some((id, origin)) = model_window(image, start, input)
        {
            let (placement, scale) = place_tile(image, id, &mut main, compact.as_deref_mut());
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
                let (placement, inverse_side) =
                    place_tile(image, id, &mut main, compact.as_deref_mut());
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
                        placement.map_uv(local_uv(image, x, y, v.uv), image.padding, inverse_side);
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
    main: &mut PixelPages,
    compact: Option<&mut PixelPages>,
) -> (FaceTile, f32) {
    let (page, x, y, inverse_side) = compact
        .and_then(|s| {
            s.place(image, id)
                .map(|(_, x, y)| (ENTITY_PAGE, x, y, s.inverse_side))
        })
        .unwrap_or_else(|| {
            let (page, x, y) = main.place(image, id).unwrap();
            (page, x, y, main.inverse_side)
        });
    (FaceTile { id, page, x, y }, inverse_side)
}

impl FaceTile {
    fn map_uv(self, local: [f32; 2], padding: u32, inverse_side: f32) -> [f32; 2] {
        [
            (local[0] + self.x as f32 + padding as f32) * inverse_side,
            (local[1] + self.y as f32 + padding as f32) * inverse_side,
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
                stream: None,
                entity_faces: Default::default(),
                entity_uv: Default::default(),
                image,
            }
        }
    }

    #[test]
    fn atlas_runs_stop_at_clean_cells_row_ends_page_boundaries_and_the_scratch_limit() {
        let image = dx::TileImage::new(&[255; 96 * 8 * 4], 96, 8, 8, 1).unwrap();
        let mut pages = PixelPages::new(&image, 32, false).unwrap();
        for id in 0..12 {
            pages.place(&image, id).unwrap();
        }
        let cell = image.cell();
        assert_eq!(pages.row_run(0, cell, 7), 3);
        assert_eq!(pages.row_run(0, cell, 2), 2);
        assert_eq!(pages.row_run(6, cell, 7), 3);
        assert_eq!(pages.row_run(9, cell, 7), 3);
        pages.pending = vec![0, 2, 4, 5, 6, 9, 10, 11];
        assert_eq!(pages.row_run(0, cell, 7), 1);
        assert_eq!(pages.row_run(2, cell, 7), 2);
        // Adjacent X coordinates across pages must never share a lock.
        pages.pending = vec![0, 10];
        assert_eq!(pages.row_run(0, cell, 7), 1);
        pages.pending = vec![0, 4];
        assert_eq!(pages.row_run(0, cell, 7), 1);
        assert_eq!(CompactSlots::uploads_per_frame(130), 7);
    }

    #[test]
    fn sparse_groups_cover_every_update_once_and_bound_extra_area() {
        let image = dx::TileImage::new(&vec![255; 64 * 64 * 4], 64, 64, 8, 1).unwrap();
        let mut pages = PixelPages::new(&image, 128, true).unwrap();
        for id in 0..64 {
            pages.place(&image, id).unwrap();
        }
        // More input than fits in the five scratch batches.
        assert!(sparse_groups(&pages, 10, 5).is_none());
        pages.pending = vec![0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 28, 30, 32];
        let groups = sparse_groups(&pages, 10, 5).unwrap();
        let mut seen = 0;
        let mut cells = 0;
        for g in groups {
            assert!((1..=7).contains(&g.tiles.count_ones()));
            assert_eq!(seen & g.tiles, 0);
            seen |= g.tiles;
            cells += g.area();
            for (i, &id) in pages.pending.iter().enumerate() {
                if g.tiles & (1 << i) != 0 {
                    let (_, x, y) = pages.locations[id].unwrap();
                    assert!((g.lo[0]..=g.hi[0]).contains(&(x / 10)));
                    assert!((g.lo[1]..=g.hi[1]).contains(&(y / 10)));
                }
            }
        }
        assert_eq!(seen, (1 << pages.pending.len()) - 1);
        assert!(cells <= pages.pending.len() as u32 + EXTRA_CELLS);
        // Opposite corners would make a nearly empty lock too expensive.
        pages.pending = vec![0, 59];
        assert!(sparse_groups(&pages, 10, 1).is_none());
    }

    #[test]
    fn compact_state_distinguishes_reserved_slots_from_lost_storage() {
        let mut atlas = Pixels::single_slot_fixture();
        assert_eq!(atlas.compact_state(), ("absent", 0));
        let page = atlas.entities.as_ref().unwrap();
        page.borrow_mut().place(&atlas.image, 0).unwrap();
        assert_eq!(atlas.compact_state(), ("absent", 1));
        page.borrow_mut().compact.as_mut().unwrap().streamed = true;
        assert_eq!(atlas.compact_state(), ("lost", 1));
        atlas.drop_entity_page();
        assert_eq!(atlas.compact_state(), ("absent", 0));
    }

    #[test]
    fn restoring_compact_page_requeues_current_owners_once() {
        let mut atlas = Pixels::single_slot_fixture();
        let page = atlas.entities.as_mut().unwrap().get_mut();
        page.place(&atlas.image, 0).unwrap();
        page.pending.clear();
        page.dirty[0] = false;
        page.requeue_compact();
        assert_eq!(page.pending, [0]);

        let cell = atlas.image.cell();
        for _ in 0..2 {
            page.compact.as_mut().unwrap().begin_frame(cell);
        }
        page.place(&atlas.image, 1).unwrap();
        page.requeue_compact();
        page.requeue_compact();
        assert_eq!(page.pending, [1]);
        assert!(!page.dirty[0] && page.dirty[1]);
    }

    #[test]
    fn walk_page_policy_is_local_and_preserves_costs_when_compact_drops() {
        let mut atlas = Pixels::single_slot_fixture();
        let plain = Pixels::single_slot_fixture();
        let direct = |a: &Pixels| {
            (
                a.main.borrow().direct_init(),
                a.entities.as_ref().unwrap().borrow().direct_init(),
            )
        };
        assert_eq!(direct(&atlas), (false, true));
        atlas.set_walk_pages(Some(false), false, false, false, false);
        assert_eq!(direct(&atlas), (false, true));
        atlas.set_walk_pages(Some(true), true, false, false, false);
        assert_eq!(direct(&atlas), (true, true));
        assert_eq!(direct(&plain), (false, true));
        {
            let main = atlas.main.get_mut();
            main.place(&atlas.image, 0).unwrap();
            let mut frame = main.walk.as_ref().unwrap().frame.borrow_mut();
            *frame.allocation(false, 1024) += Duration::from_micros(5);
            *frame.patch(false, 2, 1, 400) += Duration::from_micros(2);
            frame.prepare += Duration::from_micros(8);
        }
        // A pending tile has only reserved a slot. There is no GPU page yet.
        assert_eq!(atlas.live_main_pages(), 0);
        atlas.enable_entity_page().unwrap();
        {
            let compact = atlas.entities.as_mut().unwrap().get_mut();
            let mut frame = compact.walk.as_ref().unwrap().frame.borrow_mut();
            *frame.allocation(true, ENTITY_PAGE_BYTES) += Duration::from_micros(4);
            frame.prepare += Duration::from_micros(6);
        }
        atlas.drop_entity_page();
        assert_eq!(atlas.walk_page_stats(), (14, 1, 1));
        let mut sample = chunks::Sample::default();
        atlas.take_walk_pages(&mut sample);
        assert_eq!(atlas.walk_page_stats(), (0, 0, 0));
        assert!(atlas.main.get_mut().direct_init());
        atlas.take_walk_pages(&mut sample);
        assert_eq!(
            (sample.page_new_n, sample.page_new_bytes, sample.page_new_us),
            (1, 1024, 5)
        );
        assert_eq!((sample.compact_new_n, sample.compact_new_us), (1, 4));
        assert_eq!(
            (sample.tile_n, sample.tile_bytes, sample.tile_patch_us),
            (1, 400, 2)
        );
        assert_eq!((sample.tile_rect_n, sample.main_rect_peak), (1, 1));
        assert_eq!(sample.pixel_prepare_us, 14);
        atlas.set_walk_pages(None, false, false, false, false);
        assert!(!atlas.main.get_mut().direct_init());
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
            stream: None,
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image,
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
            stream: None,
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image,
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
            stream: None,
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image,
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
            stream: None,
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image,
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
