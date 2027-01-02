//! Keep sparse level-zero writes on the same managed texture under a
//! measured cliff in draw submission time. Group within one upload only.
//! The rectangle between the writes is locked, but never overwritten.
use super::*;
use smallvec::SmallVec;

// GMA 3150: six ordinary dirty rectangles were cheap. Seven caused a spike
// when drawing from the texture. This is a trial parameter, not a D3D limit.
const LIMIT: usize = 6;

struct Group {
    bounds: [u32; 4], // exclusive right and bottom
    ids: SmallVec<[usize; 4]>,
}

fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn area([left, top, right, bottom]: [u32; 4]) -> i64 {
    i64::from(right - left) * i64::from(bottom - top)
}

// At most 21 candidate pairs per new rectangle, even on first population.
// Keep the pair whose union adds the fewest unused texels to the locks.
fn plan(rects: impl Iterator<Item = (usize, [u32; 4])>) -> SmallVec<[Group; 7]> {
    let mut groups = SmallVec::<[Group; 7]>::new();
    for (id, bounds) in rects {
        groups.push(Group {
            bounds,
            ids: smallvec::smallvec![id],
        });
        if groups.len() <= LIMIT {
            continue;
        }
        let mut best = (i64::MAX, 0, 0);
        for j in 1..groups.len() {
            let b = groups[j].bounds;
            for i in 0..j {
                let a = groups[i].bounds;
                best = best.min((area(union(a, b)) - area(a) - area(b), i, j));
            }
        }
        let (_, i, j) = best;
        let other = groups.swap_remove(j);
        groups[i].bounds = union(groups[i].bounds, other.bounds);
        groups[i].ids.extend(other.ids);
    }
    groups
}

impl PixelPages {
    fn rect(&self, id: usize, cell: u32) -> [u32; 4] {
        let (_, x, y) = self.locations[id].unwrap();
        let [l, t, w, h] = self.region[id].map_or([0, 0, cell, cell], Region::xywh);
        [x + l, y + t, w, h]
    }

    fn patch_data<'a>(
        &mut self,
        image: &dx::TileImage,
        id: usize,
        scratch: &'a mut Vec<u8>,
    ) -> Result<dx::TexturePatch<'a>> {
        let cell = image.cell();
        let region = self.region[id];
        let rgba =
            if self.row_copies && region.is_some_and(|r| image.raw_region(id, r.xywh(), scratch)) {
                scratch.as_slice()
            } else {
                image.decode(id, scratch)?;
                match region {
                    Some(r) => r.pack(cell, scratch),
                    None => scratch.as_slice(),
                }
            };
        let rect = self.rect(id, cell);
        if let Some(stats) = &mut self.stats {
            let [x, y, w, h] = rect;
            stats.write(self.locations[id].unwrap().0, x, y, w, h);
            stats.writes += 1;
            stats.bytes += rgba.len() as u64;
            stats.partial += u64::from(w < cell || h < cell);
        }
        Ok(dx::TexturePatch { rect, rgba })
    }

    fn single(
        &mut self,
        device: &mut dx::Device,
        image: &dx::TileImage,
        id: usize,
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let page = self.locations[id].unwrap().0;
        let patch = self.patch_data(image, id, scratch)?;
        let [x, y, w, h] = patch.rect;
        device.patch(
            self.pages[page].as_ref().unwrap(),
            0,
            x,
            y,
            w,
            h,
            patch.rgba,
        )?;
        if let Some(stats) = &mut self.stats {
            stats.locks += 1;
            stats.locked_bytes += patch.rgba.len() as u64;
        }
        Ok(())
    }

    fn grouped(
        &mut self,
        device: &mut dx::Device,
        image: &dx::TileImage,
        page: usize,
        range: std::ops::Range<usize>,
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let groups = plan(self.pending[range].iter().map(|&id| {
            let [x, y, w, h] = self.rect(id, image.cell());
            (id, [x, y, x + w, y + h])
        }));
        let mut buffers = SmallVec::<[Vec<u8>; 4]>::new();
        for group in groups {
            if group.ids.len() == 1 {
                self.single(device, image, group.ids[0], scratch)?;
                continue;
            }
            while buffers.len() < group.ids.len() {
                buffers.push(Vec::new());
            }
            let mut patches = SmallVec::<[dx::TexturePatch<'_>; 4]>::new();
            for (id, buf) in group.ids.into_iter().zip(&mut buffers) {
                patches.push(self.patch_data(image, id, buf)?);
            }
            let (locks, bytes) =
                device.patch_group(self.pages[page].as_ref().unwrap(), &patches)?;
            if let Some(stats) = &mut self.stats {
                stats.locks += locks;
                stats.locked_bytes += bytes;
            }
        }
        Ok(())
    }

    pub(super) fn upload(&mut self, device: &mut dx::Device, image: &dx::TileImage) -> Result<()> {
        let mut scratch = Vec::new();
        // The freshly zeroed GUI texture is dirty in full already. Reuse a
        // single decode buffer for its first population instead of staging
        // dozens of complete cells for a redundant set of combined locks.
        let group = self.group_patches && !self.fresh_gui && self.pending.len() > LIMIT;
        if group && self.pages.len() > 1 {
            // Each id owns one distinct physical cell and appears at most once.
            self.pending
                .sort_unstable_by_key(|&id| self.locations[id].unwrap().0);
        }
        let mut i = 0;
        while i < self.pending.len() {
            let page = self.locations[self.pending[i]].unwrap().0;
            if self.pages[page].is_none() {
                let side = self.side;
                let height = self.page_height;
                let texture = if self.compact.is_some() {
                    let _init = crate::spans::guard("d3d9_entity_page_init");
                    device.zeroed_texture(side, height)?
                } else {
                    let bytes = (side * height * 4) as usize;
                    let mut blank = Vec::new();
                    blank.try_reserve_exact(bytes)?;
                    blank.resize(bytes, 0);
                    device.texture(side, height, 1, &blank)?
                };
                self.pages[page] = Some(texture);
            }
            let start = i;
            i += 1;
            if group {
                while i < self.pending.len() && self.locations[self.pending[i]].unwrap().0 == page {
                    i += 1;
                }
            }
            if i - start > LIMIT {
                self.grouped(device, image, page, start..i, &mut scratch)?;
            } else {
                for j in start..i {
                    self.single(device, image, self.pending[j], &mut scratch)?;
                }
            }
        }
        self.fresh_gui = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seventh_write_joins_the_nearby_pair_even_if_it_arrived_first() {
        let input = [0, 20, 500, 800, 1200, 1600, 2000]
            .into_iter()
            .map(|x| [x, 0, x + 16, 16]);
        let groups = plan(input.enumerate());
        assert_eq!(groups.len(), 6);
        let merged = groups.iter().find(|g| g.ids.len() > 1).unwrap();
        assert_eq!(merged.bounds, [0, 0, 36, 16]);
        assert_eq!(merged.ids.as_slice(), &[0, 1]);
    }

    #[test]
    fn cold_fill_covers_every_changed_cell_exactly_once() {
        for n in [1, 5, 6, 7, 8, 10, 41, 85, 105] {
            let cells: Vec<_> = (0..n)
                .map(|i| {
                    let slot = i * 31 % 105;
                    let x = slot % 15 * 130;
                    let y = slot / 15 * 130;
                    [x, y, x + 130, y + 130]
                })
                .collect();
            let groups = plan(cells.iter().copied().enumerate());
            assert_eq!(groups.len(), cells.len().min(LIMIT));
            let mut seen = vec![0; cells.len()];
            for group in groups {
                assert!(!group.ids.is_empty());
                for id in group.ids {
                    seen[id] += 1;
                    assert_eq!(union(group.bounds, cells[id]), group.bounds);
                }
            }
            assert!(seen.iter().all(|&count| count == 1));
        }
    }
}
