//! Once a sprite is pending, only the common clock advances. CPU texels
//! are shared by all page layouts. A late write must not schedule a second
//! upload or reset the usage records of another view.
use super::*;
use crate::sprites::FrameBlend;

pub(super) fn pixels(clip: &SpriteAnimation, state: FrameBlend, w: u32, h: u32) -> Vec<u8> {
    let mut out = clip.resized_pixels(state.frame, w, h);
    let t = state.millis;
    if t != 0 {
        let next = clip.resized_pixels(state.next, w, h);
        for (a, b) in out.iter_mut().zip(next) {
            *a = ((u32::from(*a) * (1000 - t) + u32::from(b) * t + 500) / 1000) as u8;
        }
    }
    out
}

#[derive(Default)]
enum State {
    #[default]
    Current,
    Waiting,
    Written(FrameBlend),
}

struct Source {
    rect: [u32; 4],
    clip: SpriteAnimation,
    tiles: Vec<(usize, Region)>,
    state: State,
}

#[derive(Default)]
pub(in crate::renderer::legacy) struct Deferred {
    sources: Vec<Source>,
    by_tile: Vec<Vec<(usize, Region)>>,
    ticks: u64,
    pending: usize,
    count: u64,
    us: u64,
    profile: bool,
}

fn overlaps([x, y, w, h]: [u32; 4], [a, b, c, d]: [u32; 4]) -> bool {
    x < a + c && a < x + w && y < b + d && b < y + h
}

impl Deferred {
    pub(super) fn init(
        &mut self,
        ticks: u64,
        image: &dx::TileImage,
        clips: &[(Rect, SpriteAnimation, (usize, usize, u32))],
    ) {
        self.ticks = ticks;
        if !self.by_tile.is_empty() {
            return;
        }
        self.by_tile.resize_with(image.len(), Vec::new);
        for (index, (sprite, clip, _)) in clips.iter().enumerate() {
            let rect = sprite_region(sprite, image.width, image.height);
            let mut tiles = Vec::new();
            animation_regions(image, rect, |id, r| tiles.push((id, r)));
            for &(id, region) in &tiles {
                self.by_tile[id].push((index, region));
            }
            // Aliases need the original write order. Model windows have an
            // additional mapping outside the row-major grid. Keep both eager.
            if image.cell() > 130
                || tiles
                    .iter()
                    .any(|(id, _)| image.window_for(*id, |_| true).is_some())
            {
                tiles.clear();
            }
            self.sources.push(Source {
                rect,
                clip: clip.clone(),
                tiles,
                state: State::Current,
            });
        }
        for entries in &self.by_tile {
            for (i, &(idx, region)) in entries.iter().enumerate() {
                for &(other, r) in &entries[..i] {
                    if overlaps(region.xywh(), r.xywh()) {
                        self.sources[idx].tiles.clear();
                        self.sources[other].tiles.clear();
                    }
                }
            }
        }
    }

    pub(super) fn bytes(&self) -> usize {
        // The frame data is shared with the HUD through Arc.
        self.sources.capacity() * size_of::<Source>()
            + self.by_tile.capacity() * size_of::<Vec<(usize, Region)>>()
            + (self
                .sources
                .iter()
                .map(|s| s.tiles.capacity())
                .sum::<usize>()
                + self.by_tile.iter().map(Vec::capacity).sum::<usize>())
                * size_of::<(usize, Region)>()
    }

    pub(super) fn begin(&mut self, profile: bool) {
        self.profile = profile;
        self.count = 0;
        self.us = 0;
    }

    pub(super) fn finish(&self, out: &mut EffectStats) {
        out.hud_deferred = self.pending as u64;
        out.hud_late_updates = self.count;
        out.hud_late_us = self.us;
        out.hud_anim_updates += self.count;
        out.hud_anim_us += self.us;
        out.anim_us += self.us;
    }

    // Previous belongs to the original animation list. Synchronize a late
    // read once. An unseen sprite skips even the clip lookup on later ticks.
    pub(super) fn waiting(
        &mut self,
        index: usize,
        previous: &mut (usize, usize, u32),
        lazy: bool,
    ) -> bool {
        let Some(source) = self.sources.get_mut(index) else {
            return false;
        };
        match source.state {
            State::Current => return false,
            State::Waiting if lazy => return true,
            State::Waiting => {
                // Re-entering the eager path. Recompute directly at the new
                // time, even if the test clock was rewound.
                self.pending -= 1;
                previous.0 = usize::MAX;
            }
            State::Written(state) => *previous = (state.frame, state.next, state.millis),
        }
        source.state = State::Current;
        false
    }

    pub(super) fn schedule(
        &mut self,
        image: &mut dx::TileImage,
        index: usize,
        main: &mut PixelPages,
        mut extra: [Option<&mut PixelPages>; 2],
        beams: &mut beam::Sprites,
    ) -> bool {
        let src = &mut self.sources[index];
        if src.tiles.is_empty() {
            return false;
        }
        src.state = State::Waiting;
        self.pending += 1;
        for &(id, region) in &src.tiles {
            // No cached alpha classification may survive a logical change.
            image.invalidate_coverage(id);
            if main.locations[id].is_some() {
                main.animation(id, Some(region), true);
            }
            for pages in extra.iter_mut().flatten() {
                if pages.locations[id].is_some() {
                    pages.animation(id, Some(region), true);
                }
            }
        }
        beams.dirty(src.rect);
        true
    }

    fn write(&mut self, image: &mut dx::TileImage, index: usize) -> Result<()> {
        let src = &mut self.sources[index];
        let State::Waiting = src.state else {
            return Ok(());
        };
        let start = self.profile.then(Instant::now);
        let [x, y, w, h] = src.rect;
        let state = src.clip.blend(self.ticks);
        let rgba = pixels(&src.clip, state, w, h);
        image.patch_rows(x, y, w, h, &rgba)?;
        src.state = State::Written(state);
        self.pending -= 1;
        if let Some(start) = start {
            self.count += 1;
            self.us += start.elapsed().as_micros() as u64;
        }
        Ok(())
    }

    // Full uploads, including recycled slots, can see multiple animations.
    // Partial writes include filter padding and any intervening texels.
    pub(super) fn upload(
        &mut self,
        image: &mut dx::TileImage,
        id: usize,
        area: Option<Region>,
    ) -> Result<()> {
        if self.pending == 0 {
            return Ok(());
        }
        for i in 0..self.by_tile[id].len() {
            let (index, r) = self.by_tile[id][i];
            if area.is_none_or(|a| overlaps(a.xywh(), r.xywh())) {
                self.write(image, index)?;
            }
        }
        Ok(())
    }

    pub(super) fn active(&self) -> bool {
        self.pending != 0
    }

    // Native atlas reads bypass the page uploader (mob alpha, repeat textures).
    // Resolve before overlapping external patches too, preserving write order.
    pub(in crate::renderer::legacy) fn read(
        &mut self,
        image: &mut dx::TileImage,
        rect: [u32; 4],
    ) -> Result<()> {
        let [x, y, w, h] = rect;
        if self.pending == 0 || w == 0 || h == 0 {
            return Ok(());
        }
        if x.checked_add(w).is_none_or(|end| end > image.width)
            || y.checked_add(h).is_none_or(|end| end > image.height)
        {
            return Err("Invalid DX9 atlas read".into());
        }
        for ty in y / image.tile..=(y + h - 1) / image.tile {
            for tx in x / image.tile..=(x + w - 1) / image.tile {
                let id = (ty * image.columns + tx) as usize;
                for i in 0..self.by_tile[id].len() {
                    let (index, _) = self.by_tile[id][i];
                    if overlaps(self.sources[index].rect, rect) {
                        self.write(image, index)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Hud {
        let mut atlas = Pixels::single_slot_fixture();
        let sprite = Rect {
            u0: 6. / 32.,
            v0: 2. / 8.,
            u1: 10. / 32.,
            v1: 6. / 8.,
            w: 4,
            h: 4,
        };
        let clip = crate::sprites::test_clip(4, 0, r#"{"frametime":2,"interpolate":true}"#);
        atlas
            .main
            .get_mut()
            .register_animation(atlas.image.get_mut(), [6, 2, 4, 4]);
        atlas
            .entities
            .as_mut()
            .unwrap()
            .get_mut()
            .register_animation(atlas.image.get_mut(), [6, 2, 4, 4]);
        Hud {
            atlas,
            sprite_animations: vec![(sprite, clip, (usize::MAX, 0, 0))],
        }
    }

    fn same_cells(a: &Hud, b: &Hud) {
        let mut lhs = Vec::new();
        let mut rhs = Vec::new();
        for id in 0..2 {
            a.atlas.image.borrow().decode(id, &mut lhs).unwrap();
            b.atlas.image.borrow().decode(id, &mut rhs).unwrap();
            assert_eq!(lhs, rhs);
        }
    }

    #[test]
    fn skipped_steps_materialize_once_on_first_read_in_either_layout() {
        let mut a = fixture();
        let mut b = fixture();
        let mut stats = EffectStats::default();
        b.atlas.start_upload_stats(true, true, false);
        for tick in 0..=102 {
            a.animate(tick, None, true, false).unwrap();
            b.animate(tick, Some(&mut stats), true, true).unwrap();
        }
        assert_eq!(stats.hud_anim_updates, 1);
        let image = b.atlas.image.get_mut();
        let d = b.atlas.deferred.get_mut();
        let outside = Region::changed(0, 8, 1, [32, 8], [0, 0, 2, 2]).unwrap();
        d.upload(image, 0, Some(outside)).unwrap();
        assert!(d.active());
        let seam = Region::changed(1, 8, 1, [32, 8], [7, 2, 1, 1]).unwrap();
        d.upload(image, 1, Some(seam)).unwrap();
        assert!(!d.active());
        d.upload(image, 0, None).unwrap();
        b.atlas.finish_upload_stats(&mut stats);
        assert_eq!(stats.hud_late_updates, 1);
        assert_eq!(stats.hud_anim_updates, 2);
        same_cells(&a, &b);
        // A repeat of the same tick must not rewrite either copy.
        b.animate(102, None, true, true).unwrap();
        assert!(!b.atlas.deferred.get_mut().active());
    }

    #[test]
    fn late_reads_preserve_interpolation_rewinds_and_external_patches() {
        let mut a = fixture();
        let mut b = fixture();
        for (tick, lazy) in [
            (0, true),
            (3, true),
            (5, true),
            (8, true),
            (1, true),
            (2, false),
            (3, true),
            (2, false),
        ] {
            a.animate(tick, None, true, false).unwrap();
            b.animate(tick, None, true, lazy).unwrap();
            if tick == 5 {
                let patch = [10, 20, 30, 40];
                a.atlas.patch(7, 3, 1, 1, &patch).unwrap();
                b.atlas.patch(7, 3, 1, 1, &patch).unwrap();
            } else if tick == 1 {
                let image = b.atlas.image.get_mut();
                let rect = image.mob_face_rect([[7. / 32., 3. / 8.]; 4]).unwrap();
                b.atlas.deferred.get_mut().read(image, rect).unwrap();
            } else if lazy {
                continue;
            }
            same_cells(&a, &b);
        }
    }
}
