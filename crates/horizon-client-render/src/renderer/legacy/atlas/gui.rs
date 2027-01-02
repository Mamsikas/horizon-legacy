//! One optional GUI-only page. Inventory icons and glyphs are otherwise
//! scattered across pages assigned in world draw order. Keep virtual UVs,
//! filter gutters and the original draw order. Never recycle a cached slot.
use super::*;

pub(in crate::renderer::legacy) const PAGE: usize = 1 << (usize::BITS - 1);
pub(in crate::renderer::legacy) fn dimensions(layout: u8) -> [u32; 2] {
    match layout {
        2 => [2048, 1024],
        _ => [1024, 1024],
    }
}

// Dedicated comparison blocks need exactly the requested layout. Outside
// them the original square page is still useful on constrained adapters.
pub(in crate::renderer::legacy) fn choose(
    layout: u8,
    allow_smaller: bool,
    wide: bool,
    free: u64,
) -> Option<[u32; 2]> {
    let size = dimensions(layout);
    if (layout != 2 || wide) && bytes(size) <= free {
        Some(size)
    } else if layout == 2 && allow_smaller && bytes(dimensions(1)) <= free {
        Some(dimensions(1))
    } else {
        None
    }
}

pub(in crate::renderer::legacy) fn bytes([w, h]: [u32; 2]) -> u64 {
    u64::from(w) * u64::from(h) * 4
}

#[derive(Default)]
pub(super) struct GuiPage {
    pub(super) pages: Option<RefCell<PixelPages>>,
    active: bool,
}

impl GuiPage {
    pub(super) fn layout(&self) -> Option<&RefCell<PixelPages>> {
        self.pages.as_ref().filter(|_| self.active)
    }

    pub(super) fn finish(&mut self, out: &mut EffectStats, cell: u32) {
        let Some(layout) = &mut self.pages else {
            return;
        };
        let pages = layout.get_mut();
        let stats = pages.stats.take().unwrap_or_default();
        out.gui_slots = u64::from(pages.slots);
        out.gui_alloc_bytes = pages.bytes();
        if self.active {
            out.gui_capacity = u64::from((pages.side / cell) * (pages.page_height / cell));
        }
        out.gui_page_writes = stats.writes;
        out.gui_page_bytes = stats.bytes;
        out.gui_patch_locks = stats.locks;
        out.gui_locked_bytes = stats.locked_bytes;
        out.gui_patch_peak = stats.peak;
        out.partial += stats.partial;
        out.deferred += stats.deferred;
        out.catchups += stats.catchups;
        out.atlas_upload_us += stats.us;
        out.tracked += stats.tracked;
        let (n, bytes, area) = stats.totals([pages.side, pages.page_height]);
        out.dirty_pages += n;
        out.dirty_page_bytes += bytes;
        out.dirty_bounds_bytes += area;
    }
}

pub(in crate::renderer::legacy) struct Census {
    cell: usize,
    // Page dimensions and the base bit for each layout.
    grids: [[usize; 3]; 2],
    bits: Vec<u64>,
}

impl Census {
    pub(in crate::renderer::legacy) fn record(&mut self, page: usize, vertices: &[dx::Vertex]) {
        let [w, h, offset] = self.grids[usize::from(page == PAGE)];
        let cols = w / self.cell;
        let base = if page == PAGE {
            offset
        } else {
            page * cols * cols
        };
        for triangle in vertices.chunks_exact(3) {
            let [u, v] = triangle[0].uv;
            let x = (u * w as f32) as usize / self.cell;
            let y = (v * h as f32) as usize / self.cell;
            let slot = base + y * cols + x;
            if let Some(word) = self.bits.get_mut(slot >> 6) {
                *word |= 1 << (slot & 63);
            }
        }
    }

    pub(in crate::renderer::legacy) fn counts(&self) -> (u64, u64) {
        let (main, gui) = self.bits.split_at(self.grids[1][2] / 64);
        let count = |v: &[u64]| v.iter().map(|x| u64::from(x.count_ones())).sum::<u64>();
        let fallback = count(main);
        (fallback + count(gui), fallback)
    }
}

impl Pixels {
    pub(in crate::renderer::legacy) fn gui_census(&self) -> Census {
        let cell = self.image.borrow().cell() as usize;
        let main = self.main.borrow();
        let side = main.side as usize;
        let offset = (main.slots as usize).next_multiple_of(64);
        let [w, h] = self.gui.layout().map_or([0, 0], |p| {
            let p = p.borrow();
            [p.side as usize, p.page_height as usize]
        });
        Census {
            cell,
            grids: [[side, side, 0], [w, h, offset]],
            bits: vec![0; (offset + (w / cell) * (h / cell)).div_ceil(64)],
        }
    }

    pub(in crate::renderer::legacy) fn gui_allocated_bytes(&self) -> u64 {
        self.gui.pages.as_ref().map_or(0, |p| p.borrow().bytes())
    }

    pub(in crate::renderer::legacy) fn has_gui_page(&self) -> bool {
        self.gui.pages.is_some()
    }

    pub(in crate::renderer::legacy) fn gui_page_active(&self) -> bool {
        self.gui.active
    }

    pub(in crate::renderer::legacy) fn drop_gui_page(&mut self) {
        self.gui = GuiPage::default();
    }

    pub(in crate::renderer::legacy) fn select_gui_page(
        &mut self,
        device: &mut dx::Device,
        enabled: bool,
        [width, height]: [u32; 2],
    ) -> Result<()> {
        // A resident page can be the square fallback for a wide request.
        // Keep using its original physical coordinates until eviction.
        if !enabled || self.gui.pages.is_some() {
            self.gui.active = enabled;
            return Ok(());
        }
        self.gui.active = false;
        let supported = if width == height {
            device.caps.max_texture >= width
        } else {
            device.supports_wide_gui_page()
        };
        if !supported {
            return Ok(());
        }
        let mut pages = PixelPages::for_gui(self.image.get_mut(), [width, height])?;
        for (id, usage) in self.main.get_mut().usage.iter().enumerate() {
            if let Some(usage) = usage {
                pages.usage[id] = Some(Box::new(usage.empty_copy()));
            }
        }
        // Allocate before converting any UVs. An allocation failure can
        // still use the main pages for the entire frame.
        pages
            .pages
            .push(Some(device.zeroed_texture(width, height)?));
        self.gui.pages = Some(RefCell::new(pages));
        self.gui.active = true;
        Ok(())
    }

    pub(in crate::renderer::legacy) fn prepare_gui_page(
        &self,
        device: &mut dx::Device,
    ) -> Result<()> {
        if let Some(layout) = self.gui.layout() {
            self.view().prepare_layout(device, layout)?;
        }
        Ok(())
    }

    pub(in crate::renderer::legacy) fn gui_texture(&self) -> Option<Ref<'_, dx::Texture>> {
        Ref::filter_map(self.gui.layout()?.borrow(), |p| p.pages.first()?.as_ref()).ok()
    }
}

impl PixelPages {
    fn for_gui(image: &dx::TileImage, [width, height]: [u32; 2]) -> Result<Self> {
        let mut pages = Self::new(image, width, false)?;
        pages.fresh_gui = true;
        pages.page_height = height;
        pages.inverse_size[1] = (height as f32).recip();
        Ok(pages)
    }

    // Only placements on physical page zero belong to this layout.
    // Overflow stays in main forever, so replay can use the same decision.
    pub(super) fn gui_slot(&mut self, image: &dx::TileImage, id: usize) -> Option<(u32, u32)> {
        // placement() uses the page width as its row stride. A wide page
        // runs out of physical rows before it reaches a second square page.
        if self.locations[id].is_none()
            && self.slots >= (self.side / image.cell()) * (self.page_height / image.cell())
        {
            return None;
        }
        let (_, x, y) = self.place(image, id)?;
        Some((x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_wide_when_it_fits_without_displacing_world_textures() {
        assert_eq!(choose(2, true, true, 8 << 20), Some([2048, 1024]));
        assert_eq!(choose(2, true, true, (8 << 20) - 1), Some([1024; 2]));
        assert_eq!(choose(2, true, false, 8 << 20), Some([1024; 2]));
        assert_eq!(choose(2, true, true, (4 << 20) - 1), None);
        assert_eq!(choose(2, false, true, 4 << 20), None);
        assert_eq!(choose(2, false, false, 8 << 20), None);
        assert_eq!(choose(1, false, true, 8 << 20), Some([1024; 2]));
    }

    #[test]
    fn wide_page_uses_physical_rows_and_counts_shared_tiles_once() {
        let mut pixels = Pixels::single_slot_fixture();
        // Four source tiles, three physical cells across and only one row.
        let page = PixelPages::for_gui(pixels.image.get_mut(), [32, 16]).unwrap();
        pixels.gui.pages = Some(RefCell::new(page));
        pixels.gui.active = true;
        let mut draws = Vec::new();
        for id in [0, 1, 2, 3, 0, 3] {
            let tri = [[2., 2.], [6., 2.], [6., 6.]].map(|[x, y]| dx::Vertex {
                pos: [x, y, 0.],
                uv: [(x + 8. * id as f32) / 32., y / 8.],
                light: [0.; 2],
                color: u32::MAX,
            });
            pixels.gui_polygon(&tri, &mut Vec::new(), |page, mapped| {
                let (expected, u) = if id < 3 {
                    (PAGE, (3. + 10. * id as f32) / 32.)
                } else {
                    (0, 3. / 16.)
                };
                assert_eq!(page, expected);
                assert_eq!(mapped[0].uv, [u, 3. / 16.]);
                draws.push((page, mapped.to_vec()));
            });
        }
        assert_eq!(draws.len(), 6);
        let mut census = pixels.gui_census();
        for (page, vertices) in &draws {
            census.record(*page, vertices);
        }
        assert_eq!(census.counts(), (4, 1));
        let mut stats = EffectStats::default();
        pixels.gui.finish(&mut stats, pixels.image.get_mut().cell());
        assert_eq!((stats.gui_slots, stats.gui_capacity), (3, 3));
        assert_eq!(pixels.gui.layout().unwrap().borrow().pending, [0, 1, 2]);
    }

    #[test]
    fn wide_page_clips_and_pads_both_sides_of_a_seam() {
        let mut pixels = Pixels::single_slot_fixture();
        let page = PixelPages::for_gui(pixels.image.get_mut(), [32, 16]).unwrap();
        pixels.gui.pages = Some(RefCell::new(page));
        pixels.gui.active = true;
        let tri = [[6., 2.], [12., 2.], [6., 6.]].map(|[x, y]| dx::Vertex {
            pos: [x, y, 0.],
            uv: [x / 32., y / 8.],
            light: [0.; 2],
            color: u32::MAX,
        });
        let mut seams = Vec::new();
        pixels.gui_polygon(&tri, &mut Vec::new(), |page, mapped| {
            assert_eq!(page, PAGE);
            let mut edge = None;
            for v in mapped {
                assert!((v.uv[1] * 16. - v.pos[1] - 1.).abs() < 0.0001);
                if v.pos[0] == 8. {
                    edge = Some(v.uv[0]);
                }
            }
            seams.push(edge.unwrap());
        });
        assert_eq!(seams, [9. / 32., 11. / 32.]);
    }

    #[test]
    fn overflow_and_cached_animation_reads_keep_their_physical_page() {
        let mut pixels = Pixels::single_slot_fixture();
        let image = pixels.image.get_mut();
        let mut gui = PixelPages::new(image, 16, false).unwrap();
        let areas = [[2, 2, 4, 4], [10, 2, 4, 4]];
        for rect in areas {
            pixels.main.get_mut().register_animation(image, rect);
            gui.register_animation(image, rect);
        }
        pixels.gui.pages = Some(RefCell::new(gui));
        pixels.gui.active = true;
        let mut deps = Vec::new();
        let map = |pixels: &Pixels, id: usize, deps: &mut Vec<_>| {
            let poly = [[2., 2.], [6., 2.], [6., 6.]].map(|[x, y]| dx::Vertex {
                pos: [x, y, 0.],
                uv: [(x + 8. * id as f32) / 32., y / 8.],
                light: [0.; 2],
                color: u32::MAX,
            });
            let mut result = None;
            pixels.gui_polygon(&poly, deps, |page, mapped| {
                assert_eq!(mapped[0].uv, [3. / 16.; 2]);
                assert!(result.replace(page).is_none());
            });
            result.unwrap()
        };
        assert_eq!(map(&pixels, 0, &mut deps), PAGE);
        assert_eq!(map(&pixels, 1, &mut deps), 0);
        assert_eq!(deps, [(0, 0), (1, 0)]);
        let uploaded = |pixels: &mut Pixels| {
            for (layout, id) in [
                (pixels.gui.pages.as_mut().unwrap().get_mut(), 0),
                (pixels.main.get_mut(), 1),
            ] {
                assert_eq!(layout.pending, [id]);
                layout.pending.clear();
                layout.dirty[id] = false;
                layout.region[id] = None;
            }
        };
        uploaded(&mut pixels);
        for value in [64, 128] {
            for rect in areas {
                pixels.patch_sprite(rect, &[value; 64], true).unwrap();
            }
            if value == 64 {
                uploaded(&mut pixels);
            }
        }
        assert!(pixels.main.get_mut().pending.is_empty());
        assert!(pixels.gui.layout().unwrap().borrow().pending.is_empty());
        pixels.replay_gui(&deps);
        uploaded(&mut pixels);
        pixels.gui.active = false;
        assert_eq!(map(&pixels, 0, &mut Vec::new()), 1);
        pixels.gui.active = true;
        assert_eq!(map(&pixels, 0, &mut Vec::new()), PAGE);
        assert_eq!(map(&pixels, 1, &mut Vec::new()), 0);
        pixels.patch(3, 3, 1, 1, &[255; 4]).unwrap();
        assert_eq!(pixels.gui.layout().unwrap().borrow().pending, [0]);
        assert_eq!(pixels.main.get_mut().pending, [0]);
    }
}
