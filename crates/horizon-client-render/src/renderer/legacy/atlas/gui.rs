//! One optional GUI-only page. Inventory icons and glyphs are otherwise
//! scattered across pages assigned in world draw order. Keep virtual UVs,
//! filter gutters and the original draw order. Never recycle a cached slot.
use super::*;

pub(in crate::renderer::legacy) const PAGE: usize = 1 << (usize::BITS - 1);
const SIDE: u32 = 1024;
pub(in crate::renderer::legacy) const BYTES: u64 = 4 * SIDE as u64 * SIDE as u64;

#[derive(Default)]
pub(super) struct GuiPage {
    pub(super) pages: Option<RefCell<PixelPages>>,
    active: bool,
}

impl GuiPage {
    pub(super) fn layout(&self) -> Option<&RefCell<PixelPages>> {
        self.pages.as_ref().filter(|_| self.active)
    }

    pub(super) fn finish(&mut self, out: &mut EffectStats) {
        let Some(layout) = &mut self.pages else {
            return;
        };
        let pages = layout.get_mut();
        let stats = pages.stats.take().unwrap_or_default();
        out.gui_slots = u64::from(pages.slots);
        out.gui_page_writes = stats.writes;
        out.gui_page_bytes = stats.bytes;
        out.partial += stats.partial;
        out.deferred += stats.deferred;
        out.catchups += stats.catchups;
        out.atlas_upload_us += stats.us;
        out.tracked += stats.tracked;
        let (n, bytes, area) = stats.totals(pages.side);
        out.dirty_pages += n;
        out.dirty_page_bytes += bytes;
        out.dirty_bounds_bytes += area;
    }
}

impl Pixels {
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
    ) -> Result<()> {
        self.gui.active = false;
        if !enabled || device.caps.max_texture < SIDE {
            return Ok(());
        }
        if self.gui.pages.is_none() {
            let mut pages = PixelPages::new(self.image.get_mut(), SIDE, false)?;
            for (id, usage) in self.main.get_mut().usage.iter().enumerate() {
                if let Some(usage) = usage {
                    pages.usage[id] = Some(Box::new(usage.empty_copy()));
                }
            }
            // Allocate before converting any UVs. An allocation failure can
            // still use the main pages for the entire frame.
            pages.pages.push(Some(device.zeroed_texture(SIDE, SIDE)?));
            self.gui.pages = Some(RefCell::new(pages));
        }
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
    // Only placements on physical page zero belong to this layout.
    // Overflow stays in main forever, so replay can use the same decision.
    pub(super) fn gui_slot(&mut self, image: &dx::TileImage, id: usize) -> Option<(u32, u32)> {
        if self.locations[id].is_none() && image.placement(self.slots, self.side)?.0 != 0 {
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
