//! Dirty texels in a decoded atlas cell, including its filtering gutters.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Region {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Region {
    /// Invert TileImage's clamped sampling on an ordinary row-major tile.
    /// Model windows have their own mapping and require a full upload.
    pub(super) fn changed(
        id: usize,
        tile: u32,
        pad: u32,
        [width, height]: [u32; 2],
        [x, y, w, h]: [u32; 4],
    ) -> Option<Self> {
        if tile == 0
            || pad > tile
            || w == 0
            || h == 0
            || x.checked_add(w)? > width
            || y.checked_add(h)? > height
        {
            return None;
        }
        let cell = tile.checked_add(pad.checked_mul(2)?)?;
        let columns = width.div_ceil(tile) as usize;
        let row = id / columns;
        if row >= height.div_ceil(tile) as usize {
            return None;
        }
        let axis = |index: u32, extent: u32, start: u32, end: u32| {
            let origin = i64::from(index * tile) - i64::from(pad);
            let local = |p| (i64::from(p) - origin).clamp(0, i64::from(cell)) as u32;
            // The first and last source texels extend all the way to the
            // cell edges, including any unused space in a partial last tile.
            let lo = if start == 0 { 0 } else { local(start) };
            let hi = if end == extent { cell } else { local(end) };
            (lo < hi).then_some((lo, hi))
        };
        let (left, right) = axis((id % columns) as u32, width, x, x + w)?;
        let (top, bottom) = axis(row as u32, height, y, y + h)?;
        Some(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub(super) fn xywh(self) -> [u32; 4] {
        [
            self.left,
            self.top,
            self.right - self.left,
            self.bottom - self.top,
        ]
    }

    /// Supply tightly packed RGBA rows from a decoded cell without allocating.
    pub(super) fn pack(self, cell: u32, rgba: &mut [u8]) -> &[u8] {
        debug_assert!(self.right <= cell && self.bottom <= cell);
        let [x, y, w, h] = self.xywh().map(|n| n as usize);
        let pitch = cell as usize * 4;
        let start = y * pitch + x * 4;
        let bytes = w * 4;
        if bytes == pitch || h == 1 {
            return &rgba[start..start + bytes * h];
        }
        // Moving rows forward cannot overwrite any later source row.
        for row in 0..h {
            let src = start + row * pitch;
            rgba.copy_within(src..src + bytes, row * bytes);
        }
        &rgba[..bytes * h]
    }
}

#[cfg(test)]
mod tests {
    use super::Region;

    fn check_tiles(size: [u32; 2], tile: u32, pad: u32, patch: [u32; 4]) {
        let [width, height] = size;
        let [x, y, w, h] = patch;
        let columns = width.div_ceil(tile);
        for id in 0..columns * height.div_ceil(tile) {
            let changed = Region::changed(id as usize, tile, pad, size, patch).map(Region::xywh);
            let source = |index: u32, local: u32, extent: u32| {
                (index * tile + local).saturating_sub(pad).min(extent - 1)
            };
            for cy in 0..tile + 2 * pad {
                for cx in 0..tile + 2 * pad {
                    let sx = source(id % columns, cx, width);
                    let sy = source(id / columns, cy, height);
                    let expected = (x..x + w).contains(&sx) && (y..y + h).contains(&sy);
                    let actual = changed.is_some_and(|[l, t, w, h]| {
                        (l..l + w).contains(&cx) && (t..t + h).contains(&cy)
                    });
                    assert_eq!(
                        actual, expected,
                        "{size:?} {tile}+{pad} {id} {patch:?} ({cx},{cy})"
                    );
                }
            }
        }
    }

    #[test]
    fn every_patch_matches_clamped_texels_including_seams() {
        for [width, height] in [[1, 1], [4, 4], [7, 5]] {
            for (tile, pad) in [(1, 0), (2, 1), (4, 1), (4, 4), (8, 1)] {
                for x in 0..width {
                    for y in 0..height {
                        for w in 1..=width - x {
                            for h in 1..=height - y {
                                check_tiles([width, height], tile, pad, [x, y, w, h]);
                            }
                        }
                    }
                }
            }
        }
        for patch in [[128, 127, 16, 2], [258, 129, 1, 1], [0, 0, 259, 130]] {
            check_tiles([259, 130], 128, 1, patch);
        }
    }

    #[test]
    fn windows_and_invalid_inputs_fall_back() {
        let rect = [0, 0, 1, 1];
        assert_eq!(Region::changed(6, 4, 1, [9, 6], rect), None);
        assert_eq!(Region::changed(usize::MAX, 4, 1, [9, 6], rect), None);
        assert_eq!(Region::changed(0, 0, 0, [9, 6], rect), None);
        assert_eq!(Region::changed(0, 4, 5, [9, 6], rect), None);
        assert_eq!(Region::changed(0, 4, 1, [0, 6], rect), None);
        assert_eq!(Region::changed(0, u32::MAX, 1, [9, 6], rect), None);
        for patch in [[0, 0, 0, 1], [0, 5, 1, 2], [1, 0, u32::MAX, 1]] {
            assert_eq!(Region::changed(0, 4, 1, [9, 6], patch), None);
        }
    }

    #[test]
    fn union_packs_the_bounding_rectangle_including_unchanged_pixels() {
        let region = |patch| Region::changed(0, 8, 0, [8, 8], patch).unwrap();
        let a = region([2, 1, 2, 2]);
        let b = region([6, 4, 2, 3]);
        assert_eq!(a.union(b), b.union(a));
        assert_eq!(a.union(b).xywh(), [2, 1, 6, 6]);
        for r in [
            a.union(b),
            region([0, 0, 7, 8]),
            region([0, 3, 8, 4]),
            region([5, 2, 2, 1]),
        ] {
            let [x, y, w, h] = r.xywh().map(|n| n as usize);
            let mut cell: Vec<u8> = (0..=255).collect();
            let expected: Vec<_> = cell
                .chunks_exact(32)
                .skip(y)
                .take(h)
                .flat_map(|line| &line[x * 4..(x + w) * 4])
                .copied()
                .collect();
            assert_eq!(r.pack(8, &mut cell), expected);
        }
    }
}
