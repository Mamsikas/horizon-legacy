//! Row copies for the shared animation atlas. Work scales with the changed
//! rectangle, even when a tile also holds many unrelated sprites.
use super::{Tile, TileImage};

impl TileImage {
    /// Gather an already decoded cell's local rectangle, including any gutters.
    /// Other tile kinds and invalid rectangles leave the destination untouched.
    pub fn raw_region(&self, id: usize, [x, y, w, h]: [u32; 4], out: &mut Vec<u8>) -> bool {
        let Some(Tile::Raw(raw)) = self.tiles.get(id) else {
            return false;
        };
        let cell = self.cell();
        if w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|n| n > cell)
            || y.checked_add(h).is_none_or(|n| n > cell)
        {
            return false;
        }
        let pitch = cell as usize * 4;
        let offset = x as usize * 4;
        let bytes = w as usize * 4;
        out.clear();
        out.reserve(bytes * h as usize);
        for row in raw[y as usize * pitch..(y + h) as usize * pitch].chunks_exact(pitch) {
            out.extend_from_slice(&row[offset..offset + bytes]);
        }
        true
    }
}

pub(super) fn patch(
    raw: &mut [u8],
    cell: u32,
    [ox, oy]: [i64; 2],
    [width, height]: [u32; 2],
    [x, y, w, h]: [u32; 4],
    rgba: &[u8],
) {
    // The patch loop visits only cells intersecting the source, including
    // neighbours reached through padding. Copy that intersection in one span.
    let left = i64::from(x).max(ox);
    let right = i64::from(x + w).min(ox + i64::from(cell));
    let src_x = (left - i64::from(x)) as usize * 4;
    let dst_x = (left - ox) as usize * 4;
    let bytes = (right - left) as usize * 4;
    // Out-of-atlas texels repeat the edge only when this patch changes it.
    // The repeated area can exceed padding on a partial final tile.
    let top = if y == 0 {
        0
    } else {
        (i64::from(y) - oy).max(0) as usize
    };
    let bottom = if y + h == height {
        cell as usize
    } else {
        (i64::from(y + h) - oy).min(i64::from(cell)) as usize
    };
    let pitch = cell as usize * 4;
    for cy in top..bottom {
        let sy = (oy + cy as i64 - i64::from(y)).clamp(0, i64::from(h - 1)) as usize;
        let start = sy * w as usize * 4 + src_x;
        let src = &rgba[start..start + bytes];
        let row = &mut raw[cy * pitch..(cy + 1) * pitch];
        row[dst_x..dst_x + bytes].copy_from_slice(src);
        if x == 0 {
            for pixel in row[..dst_x].chunks_exact_mut(4) {
                pixel.copy_from_slice(&src[..4]);
            }
        }
        if x + w == width {
            for pixel in row[dst_x + bytes..].chunks_exact_mut(4) {
                pixel.copy_from_slice(&src[bytes - 4..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_patches_match_scalar_updates_and_window_invalidation() {
        let intervals =
            |size: u32| (0..size).flat_map(move |at| (1..=size - at).map(move |len| (at, len)));
        for (width, height, tile) in [(1, 1, 4), (3, 4, 1), (5, 6, 3), (6, 5, 4)] {
            for pad in 0..=tile {
                let make = || {
                    let pixels = vec![0; (width * height * 4) as usize];
                    let mut image = TileImage::new(&pixels, width, height, tile, pad).unwrap();
                    image.register_window([1, 1, tile, tile]);
                    image
                };
                let (mut scalar, mut rows) = (make(), make());
                let (mut expected, mut actual) = (Vec::new(), Vec::new());
                let mut seed = 0u8;
                for (y, h) in intervals(height) {
                    for (x, w) in intervals(width) {
                        seed = seed.wrapping_add(13);
                        let data: Vec<u8> =
                            (0..4 * w * h).map(|n| seed.wrapping_add(n as u8)).collect();
                        let dirty = scalar.patch(x, y, w, h, &data).unwrap();
                        assert_eq!(rows.patch_rows(x, y, w, h, &data).unwrap(), dirty);
                        assert_eq!(rows.presence_revision(), scalar.presence_revision());
                        for id in dirty {
                            scalar.decode(id, &mut expected).unwrap();
                            rows.decode(id, &mut actual).unwrap();
                            assert_eq!(expected, actual);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn direct_gather_keeps_the_cell_pitch_and_rejects_unknown_bounds() {
        let mut image = TileImage::new(&[0; 6 * 5 * 4], 6, 5, 4, 1).unwrap();
        image.register_window([1, 1, 4, 4]);
        let mut out = vec![42];
        assert!(!image.raw_region(0, [0, 0, 1, 1], &mut out));
        let patch: Vec<u8> = (0..6 * 5 * 4).collect();
        image.patch_rows(0, 0, 6, 5, &patch).unwrap();
        assert!(!image.raw_region(4, [0, 0, 1, 1], &mut out));
        assert!(!image.raw_region(5, [0, 0, 1, 1], &mut out));
        assert!(!image.raw_region(0, [1, 0, u32::MAX, 1], &mut out));
        assert!(!image.raw_region(0, [0, 1, 1, 6], &mut out));
        assert_eq!(out, [42]);
        for id in 0..4 {
            let mut cell = Vec::new();
            image.decode(id, &mut cell).unwrap();
            for [x, y, w, h] in [[0, 0, 6, 6], [1, 2, 3, 4], [5, 5, 1, 1], [0, 0, 1, 6]] {
                assert!(image.raw_region(id, [x, y, w, h], &mut out));
                let expected: Vec<u8> = (y..y + h)
                    .flat_map(|row| {
                        let at = ((row * 6 + x) * 4) as usize;
                        cell[at..at + w as usize * 4].iter().copied()
                    })
                    .collect();
                assert_eq!(out, expected);
            }
        }
    }
}
