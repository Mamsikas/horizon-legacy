//! A virtual tile can hold dozens of unrelated HUD, model and item sprites.
//! Track every filter footprint ever mapped to a resident tile, including
//! vertices now owned by cached buffers. A new footprint that reaches an
//! unuploaded change forces a refresh before the draw.
use super::changes::Region;

#[derive(Default)]
pub(super) struct Usage {
    // One bit per 8x8 texels in a cell of up to 130x130. Sampling a small
    // fraction of a block marks the entire block as used, never less.
    rows: [u32; 17],
    deferred: Option<Region>,
    // Stable indices for the lifetime of the atlas. Register before any
    // placement, so a cached draw can never predate its dependencies.
    sprites: Vec<Sprite>,
}

struct Sprite {
    region: Region,
    // World buffers can outlive their producers. Keep those footprints live.
    pinned: bool,
    gui_seen: bool,
    pending: bool,
}

impl Sprite {
    fn sample(&mut self) -> Option<Region> {
        std::mem::take(&mut self.pending).then_some(self.region)
    }
}

impl Usage {
    pub(super) fn register(&mut self, region: Region) {
        if !self.sprites.iter().any(|s| s.region == region) {
            self.sprites.push(Sprite {
                region,
                pinned: false,
                gui_seen: false,
                pending: false,
            });
        }
    }

    pub(super) fn empty_copy(&self) -> Self {
        let mut other = Self::default();
        for s in &self.sprites {
            other.register(s.region);
        }
        other
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + self.sprites.capacity() * size_of::<Sprite>()
    }

    // A GUI use predicts the next update only. Cached GUI batches replay
    // the same dependencies, even on frames that reuse all their vertices.
    pub(super) fn schedule(&mut self, region: Region, demand: bool) -> Option<(bool, bool)> {
        let sprite = self.sprites.iter_mut().find(|s| s.region == region)?;
        let active = std::mem::take(&mut sprite.gui_seen) || sprite.pinned;
        if !demand {
            return None;
        }
        sprite.pending = !active;
        Some((active, sprite.pinned))
    }

    pub(super) fn replay(&mut self, index: usize) -> Option<Region> {
        let s = &mut self.sprites[index];
        s.gui_seen = true;
        s.sample()
    }

    pub(super) fn observe(
        &mut self,
        min: [f32; 2],
        max: [f32; 2],
        cell: u32,
        id: usize,
        mut gui: Option<&mut Vec<(usize, usize)>>,
    ) -> Option<Region> {
        // Retain the same conservative filter margin as the fallback mask.
        let clamp = |p: f32| (p as u32).min(cell - 1);
        let [x0, y0] = min.map(|p| clamp(p - 1.));
        let [x1, y1] = max.map(|p| clamp(p + 1.));
        let mut late: Option<Region> = None;
        for (index, s) in self.sprites.iter_mut().enumerate() {
            let [x, y, w, h] = s.region.xywh();
            if x > x1 || x0 >= x + w || y > y1 || y0 >= y + h {
                continue;
            }
            if let Some(list) = &mut gui {
                let key = (id, index);
                if list.last() != Some(&key) {
                    list.push(key);
                }
                s.gui_seen = true;
            } else {
                s.pinned = true;
            }
            if let Some(region) = s.sample() {
                late = Some(late.map_or(region, |prev| prev.union(region)));
            }
        }
        late
    }

    pub(super) fn changed(&mut self, region: Region) -> bool {
        let [x, y, w, h] = region.xywh();
        let mask = columns(x, x + w - 1);
        if self.rows[(y / 8) as usize..=((y + h - 1) / 8) as usize]
            .iter()
            .any(|r| r & mask != 0)
        {
            return true;
        }
        self.deferred = Some(self.deferred.map_or(region, |old| old.union(region)));
        false
    }

    // Accept the bounding box of the *unclipped* polygon, in local texel
    // coordinates. This also covers a split polygon and the UV cache.
    pub(super) fn sample(&mut self, min: [f32; 2], max: [f32; 2], cell: u32) -> bool {
        let clamp = |p: f32| (p as u32).min(cell - 1);
        let [x0, y0] = min.map(|p| clamp(p - 1.));
        let [x1, y1] = max.map(|p| clamp(p + 1.));
        let mask = columns(x0, x1);
        for row in &mut self.rows[(y0 / 8) as usize..=(y1 / 8) as usize] {
            *row |= mask;
        }
        if let Some(region) = self.deferred {
            let [x, y, w, h] = region.xywh();
            if x <= x1 && x0 < x + w && y <= y1 && y0 < y + h {
                self.deferred = None;
                return true;
            }
        }
        false
    }

    pub(super) fn refreshed(&mut self) {
        self.deferred = None;
        for s in &mut self.sprites {
            s.pending = false;
        }
    }
}

fn columns(first: u32, last: u32) -> u32 {
    (u32::MAX << (first / 8)) & ((1u32 << (last / 8 + 1)) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_use_after_skipped_updates_catches_up_and_stays_live_for_cached_geometry() {
        let mut u = Usage::default();
        let r = Region::changed(0, 128, 1, [256, 256], [64, 64, 16, 16]).unwrap();
        assert!(!u.sample([1., 1.], [20., 20.], 130));
        assert!(!u.changed(r));
        assert!(!u.sample([30., 30.], [44., 44.], 130));
        assert!(u.sample([64., 64.], [65., 65.], 130));
        assert!(u.changed(r));
        u.refreshed();
        assert!(u.changed(r));
    }

    #[test]
    fn neighbour_gutter_and_a_crossing_polygon_are_covered() {
        let mut u = Usage::default();
        let r = Region::changed(0, 128, 1, [256, 256], [128, 128, 1, 1]).unwrap();
        assert!(!u.changed(r));
        assert!(u.sample([128.5, 128.5], [230., 300.], 130));
        assert!(u.changed(r));
    }
}
