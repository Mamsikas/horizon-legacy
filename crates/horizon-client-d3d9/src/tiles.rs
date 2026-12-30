//! Sparse CPU backing for a legacy 2D atlas. GPU placement is independent of
//! virtual atlas coordinates; immutable tiles compress, patched tiles stay raw.
mod coverage;
pub use coverage::CoverageStamp;

enum Tile {
    Empty,
    Window([u32; 4]),
    Packed(Vec<u8>),
    Raw(Vec<u8>),
}
pub struct TileImage {
    pub width: u32,
    pub height: u32,
    pub tile: u32,
    pub padding: u32,
    pub columns: u32,
    pub rows: u32,
    tiles: Vec<Tile>,
    // Only original tiles touched by a registered sprite have entries.
    windows: std::collections::BTreeMap<usize, Vec<usize>>,
    presence_revision: u64,
    coverage: coverage::Coverage,
}
impl TileImage {
    pub fn new(
        rgba: &[u8],
        width: u32,
        height: u32,
        tile: u32,
        padding: u32,
    ) -> Result<Self, String> {
        if width == 0
            || height == 0
            || tile == 0
            || padding > tile
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                != Some(rgba.len())
        {
            return Err("D3D9 invalid tiled image dimensions".into());
        }
        let columns = width.div_ceil(tile);
        let rows = height.div_ceil(tile);
        let cell = tile + padding * 2;
        let mut tiles = Vec::new();
        for y in 0..rows {
            for x in 0..columns {
                let mut pixels = Vec::with_capacity((cell * cell * 4) as usize);
                for cy in 0..cell {
                    let sy = (i64::from(y * tile + cy) - i64::from(padding))
                        .clamp(0, i64::from(height - 1)) as u32;
                    for cx in 0..cell {
                        let sx = (i64::from(x * tile + cx) - i64::from(padding))
                            .clamp(0, i64::from(width - 1)) as u32;
                        let at = ((sy * width + sx) * 4) as usize;
                        pixels.extend_from_slice(&rgba[at..at + 4]);
                    }
                }
                if pixels.iter().all(|&b| b == 0) {
                    tiles.push(Tile::Empty);
                } else {
                    let packed = lz4_flex::block::compress(&pixels);
                    tiles.push(if packed.len() < pixels.len() {
                        Tile::Packed(packed)
                    } else {
                        Tile::Raw(pixels)
                    });
                }
            }
        }
        Ok(Self {
            width,
            height,
            tile,
            padding,
            columns,
            rows,
            tiles,
            windows: Default::default(),
            presence_revision: 0,
            coverage: Default::default(),
        })
    }
    /// A differently aligned view of the same native texels. A layered model
    /// face that fits here keeps its original triangle diagonal on every pass.
    pub fn register_window(&mut self, rect: [u32; 4]) {
        let [x, y, w, h] = rect;
        if w == 0
            || h == 0
            || w > self.tile
            || h > self.tile
            || x.checked_add(w).is_none_or(|end| end > self.width)
            || y.checked_add(h).is_none_or(|end| end > self.height)
        {
            return;
        }
        let lo = [x / self.tile, y / self.tile];
        let hi = [(x + w - 1) / self.tile, (y + h - 1) / self.tile];
        if lo == hi {
            return;
        }
        let id = self.tiles.len();
        self.tiles.push(Tile::Window(rect));
        for row in lo[1]..=hi[1] {
            for col in lo[0]..=hi[0] {
                self.windows
                    .entry((row * self.columns + col) as usize)
                    .or_default()
                    .push(id);
            }
        }
    }

    pub fn window_for(
        &self,
        first: usize,
        contains: impl Fn([u32; 4]) -> bool,
    ) -> Option<(usize, [u32; 2])> {
        self.windows.get(&first)?.iter().find_map(|&id| {
            let Tile::Window(rect) = self.tiles[id] else {
                unreachable!()
            };
            contains(rect).then_some((id, [rect[0], rect[1]]))
        })
    }

    pub fn cell(&self) -> u32 {
        self.tile + self.padding * 2
    }
    pub fn len(&self) -> usize {
        self.tiles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
    pub fn placement(&self, slot: u32, side: u32) -> Option<(usize, u32, u32)> {
        let columns = side / self.cell();
        if columns == 0 {
            return None;
        }
        Some((
            (slot / (columns * columns)) as usize,
            (slot % columns) * self.cell(),
            (slot / columns % columns) * self.cell(),
        ))
    }
    pub fn present(&self, id: usize) -> bool {
        !matches!(self.tiles[id], Tile::Empty)
    }
    /// Existing tiles/UVs stay fixed when their pixels change. A newly present
    /// tile can add triangles previously omitted by the sparse GUI mapper.
    pub fn presence_revision(&self) -> u64 {
        self.presence_revision
    }
    pub fn bytes(&self) -> usize {
        self.windows
            .values()
            .map(|ids| ids.capacity() * size_of::<usize>() + size_of::<(usize, Vec<usize>)>())
            .sum::<usize>()
            + self.tiles.capacity() * size_of::<Tile>()
            + self.coverage.bytes(self.tile)
            + self
                .tiles
                .iter()
                .map(|t| match t {
                    Tile::Empty | Tile::Window(_) => 0,
                    Tile::Packed(v) | Tile::Raw(v) => v.capacity(),
                })
                .sum::<usize>()
    }
    pub fn decode(&self, id: usize, out: &mut Vec<u8>) -> Result<(), String> {
        out.resize((self.cell() * self.cell() * 4) as usize, 0);
        match &self.tiles[id] {
            Tile::Empty => out.fill(0),
            Tile::Window([x, y, w, h]) => {
                let pad = self.padding;
                let left = x.saturating_sub(pad);
                let top = y.saturating_sub(pad);
                let width = (x + w).saturating_add(pad).min(self.width) - left;
                let height = (y + h).saturating_add(pad).min(self.height) - top;
                let native = self.copy_rect([left, top, width, height])?;
                let cell = self.cell();
                let row_bytes = cell as usize * 4;
                let inset = pad.saturating_sub(*x) as usize * 4;
                for (row, dest) in out.chunks_exact_mut(row_bytes).enumerate() {
                    let sy = (*y + row as u32)
                        .saturating_sub(pad)
                        .clamp(top, top + height - 1)
                        - top;
                    let begin = (sy * width * 4) as usize;
                    let source = &native[begin..begin + width as usize * 4];
                    let end = inset + source.len();
                    for pixel in dest[..inset].chunks_exact_mut(4) {
                        pixel.copy_from_slice(&source[..4]);
                    }
                    dest[inset..end].copy_from_slice(source);
                    for pixel in dest[end..].chunks_exact_mut(4) {
                        pixel.copy_from_slice(&source[source.len() - 4..]);
                    }
                }
            }
            Tile::Packed(bytes) => {
                let len =
                    lz4_flex::block::decompress_into(bytes, out).map_err(|e| e.to_string())?;
                if len != out.len() {
                    return Err("D3D9 tile shadow length mismatch".into());
                }
            }
            Tile::Raw(bytes) => out.copy_from_slice(bytes),
        }
        Ok(())
    }
    /// Copy native texels across virtual tile seams, excluding the tile gutters.
    pub fn copy_rect(&self, [x, y, w, h]: [u32; 4]) -> Result<Vec<u8>, String> {
        let right = x.checked_add(w).filter(|&end| end <= self.width);
        let bottom = y.checked_add(h).filter(|&end| end <= self.height);
        let (Some(right), Some(bottom)) = (right, bottom) else {
            return Err("D3D9 tiled rectangle outside atlas".into());
        };
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        let len = w as usize * h as usize * 4;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).map_err(|e| e.to_string())?;
        pixels.resize(len, 0);
        let mut tile = Vec::new();
        let cell = self.cell() as usize;
        for ty in y / self.tile..=(bottom - 1) / self.tile {
            for tx in x / self.tile..=(right - 1) / self.tile {
                let id = (ty * self.columns + tx) as usize;
                if !self.present(id) {
                    continue;
                }
                self.decode(id, &mut tile)?;
                let left = (tx * self.tile).max(x);
                let end = ((tx + 1) * self.tile).min(right);
                let columns = (end - left) as usize * 4;
                for row in (ty * self.tile).max(y)..((ty + 1) * self.tile).min(bottom) {
                    let src = ((row % self.tile + self.padding) as usize * cell
                        + (left % self.tile + self.padding) as usize)
                        * 4;
                    let dst = ((row - y) as usize * w as usize + (left - x) as usize) * 4;
                    pixels[dst..dst + columns].copy_from_slice(&tile[src..src + columns]);
                }
            }
        }
        Ok(pixels)
    }
    /// Patch virtual texels and both sides of a tile seam, including the
    /// clamp-to-edge gutters at the outer image boundary.
    pub fn patch(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<Vec<usize>, String> {
        Ok(self.patch_impl::<false>([x, y, w, h], rgba)?.0)
    }

    /// Walk 25. Return dirty tile IDs and the count of unchanged native
    /// cells. The first write to an empty cell still changes its presence,
    /// including a fully transparent write.
    pub fn patch_rows(
        &mut self,
        rect: [u32; 4],
        rgba: &[u8],
    ) -> Result<(Vec<usize>, usize), String> {
        self.patch_impl::<true>(rect, rgba)
    }

    fn patch_impl<const ROWS: bool>(
        &mut self,
        [x, y, w, h]: [u32; 4],
        rgba: &[u8],
    ) -> Result<(Vec<usize>, usize), String> {
        if w == 0 || h == 0 {
            return Ok((Vec::new(), 0));
        }
        if x.checked_add(w).is_none_or(|n| n > self.width)
            || y.checked_add(h).is_none_or(|n| n > self.height)
            || rgba.len() != w as usize * h as usize * 4
        {
            return Err("D3D9 tiled patch outside atlas".into());
        }
        let mut unchanged = 0;
        let mut dirty = Vec::new();
        let cell = self.cell();
        for py in y.saturating_sub(self.padding) / self.tile
            ..=((y + h - 1 + self.padding).min(self.height - 1) / self.tile)
        {
            for px in x.saturating_sub(self.padding) / self.tile
                ..=((x + w - 1 + self.padding).min(self.width - 1) / self.tile)
            {
                let id = (py * self.columns + px) as usize;
                self.coverage.invalidate(id);
                let empty = matches!(self.tiles[id], Tile::Empty);
                if empty {
                    self.presence_revision = self.presence_revision.wrapping_add(1);
                }
                if !matches!(self.tiles[id], Tile::Raw(_)) {
                    let mut raw = Vec::new();
                    self.decode(id, &mut raw)?;
                    self.tiles[id] = Tile::Raw(raw);
                }
                let Tile::Raw(raw) = &mut self.tiles[id] else {
                    unreachable!()
                };
                if ROWS {
                    let changed = patch_cell(
                        raw,
                        cell,
                        [
                            i64::from(px * self.tile) - i64::from(self.padding),
                            i64::from(py * self.tile) - i64::from(self.padding),
                        ],
                        [self.width, self.height],
                        [x, y, w, h],
                        rgba,
                    );
                    if !changed && !empty {
                        unchanged += 1;
                        continue;
                    }
                } else {
                    for cy in 0..cell {
                        let sy = (i64::from(py * self.tile + cy) - i64::from(self.padding))
                            .clamp(0, i64::from(self.height - 1))
                            as u32;
                        if sy < y || sy >= y + h {
                            continue;
                        }
                        for cx in 0..cell {
                            let sx = (i64::from(px * self.tile + cx) - i64::from(self.padding))
                                .clamp(0, i64::from(self.width - 1))
                                as u32;
                            if sx < x || sx >= x + w {
                                continue;
                            }
                            let src = (((sy - y) * w + sx - x) * 4) as usize;
                            let dst = ((cy * cell + cx) * 4) as usize;
                            raw[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
                        }
                    }
                }
                dirty.push(id);
            }
        }
        // Original dirty tiles already include both neighbours of a changed
        // gutter. Only revisit the windows indexed by those tiles.
        if !self.windows.is_empty() {
            let original = dirty.len();
            for i in 0..original {
                if let Some(ids) = self.windows.get(&dirty[i]) {
                    for &id in ids {
                        if !dirty[original..].contains(&id) {
                            dirty.push(id);
                        }
                    }
                }
            }
        }
        Ok((dirty, unchanged))
    }
}

// Coordinates in a physical cell, including its gutters. A patch touching
// the image edge also owns every repeated texel beyond that edge, including
// the unused tail of a partially filled final cell.
fn patch_cell(
    raw: &mut [u8],
    cell: u32,
    [ox, oy]: [i64; 2],
    [width, height]: [u32; 2],
    [x, y, w, h]: [u32; 4],
    rgba: &[u8],
) -> bool {
    let extent = |origin: i64, lo: u32, hi: u32, size: u32| {
        let begin = if lo == 0 {
            0
        } else {
            (i64::from(lo) - origin).max(0)
        };
        let end = if hi == size {
            i64::from(cell)
        } else {
            (i64::from(hi) - origin).min(i64::from(cell))
        };
        begin..end
    };
    let xs = extent(ox, x, x + w, width);
    let ys = extent(oy, y, y + h, height);
    if xs.is_empty() || ys.is_empty() {
        return false;
    }
    let left = (ox + xs.start).max(0);
    let right = (ox + xs.end).min(i64::from(width));
    let src_x = (left - i64::from(x)) as usize * 4;
    let dst_x = xs.start as usize * 4;
    let prefix = (left - ox - xs.start) as usize * 4;
    let len = (right - left) as usize * 4;
    let span = (xs.end - xs.start) as usize * 4;
    let mut changed = false;
    for cy in ys {
        let sy = (oy + cy).clamp(0, i64::from(height) - 1) - i64::from(y);
        let from = sy as usize * w as usize * 4 + src_x;
        let to = cy as usize * cell as usize * 4 + dst_x;
        let src = &rgba[from..from + len];
        let dst = &mut raw[to..to + span];
        let (before, rest) = dst.split_at_mut(prefix);
        let (middle, after) = rest.split_at_mut(len);
        if changed || middle != src {
            middle.copy_from_slice(src);
            changed = true;
        }
        for (edge, pixel) in [(before, &src[..4]), (after, &src[len - 4..])] {
            for texel in edge.chunks_exact_mut(4) {
                if changed || texel != pixel {
                    texel.copy_from_slice(pixel);
                    changed = true;
                }
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_window_keeps_native_pixels_gutters_and_patches_across_both_seams() {
        let mut rgba: Vec<u8> = (0..9 * 7 * 4).map(|n| n as u8).collect();
        let mut image = TileImage::new(&rgba, 9, 7, 4, 1).unwrap();
        let first = image.len();
        image.register_window([2, 3, 4, 4]);
        image.register_window([0, 0, 2, 2]); // fits the original tile
        assert_eq!(image.len(), first + 1);
        assert_eq!(
            image.window_for(0, |r| r == [2, 3, 4, 4]),
            Some((first, [2, 3]))
        );
        assert_eq!(image.window_for(2, |_| true), None);
        assert!(image.patch(6, 6, 1, 1, &[17; 4]).unwrap().contains(&first));
        rgba[(6 * 9 + 6) * 4..(6 * 9 + 7) * 4].fill(17);
        let mut cell = Vec::new();
        image.decode(first, &mut cell).unwrap();
        for row in 0..6 {
            for col in 0..6 {
                let from = ((row + 2).min(6) * 9 + col + 1) * 4;
                let to = (row * 6 + col) * 4;
                assert_eq!(&cell[to..to + 4], &rgba[from..from + 4]);
            }
        }
    }

    #[test]
    fn copy_rect_uses_native_texels_across_tiles_after_a_patch() {
        let pixels: Vec<_> = (0..9 * 6 * 4).map(|i| (i + 1) as u8).collect();
        let mut image = TileImage::new(&pixels, 9, 6, 4, 1).unwrap();
        image.patch(4, 4, 1, 1, &[255; 4]).unwrap();
        let mut expected = Vec::new();
        for y in 2..6 {
            for x in 3..8 {
                let start = (y * 9 + x) * 4;
                expected.extend_from_slice(if (x, y) == (4, 4) {
                    &[255; 4]
                } else {
                    &pixels[start..start + 4]
                });
            }
        }
        assert_eq!(image.copy_rect([3, 2, 5, 4]).unwrap(), expected);
        assert!(image.copy_rect([u32::MAX, 0, 2, 1]).is_err());
    }
    #[test]
    fn patches_only_invalidate_geometry_when_a_sparse_tile_becomes_present() {
        let mut image = TileImage::new(&[0; 128], 8, 4, 4, 0).unwrap();
        assert!(!image.present(0));
        assert!(!image.present(1));
        image.patch(1, 1, 1, 1, &[11, 22, 33, 255]).unwrap();
        let first = image.presence_revision();
        assert!(image.present(0));
        assert!(!image.present(1));
        let mut pixels = Vec::new();
        image.decode(0, &mut pixels).unwrap();
        assert_eq!(&pixels[20..24], &[11, 22, 33, 255]);
        image.patch(2, 1, 1, 1, &[44, 55, 66, 255]).unwrap();
        assert_eq!(image.presence_revision(), first);
        image.patch(5, 1, 1, 1, &[77, 88, 99, 255]).unwrap();
        assert!(image.present(1));
        assert_ne!(image.presence_revision(), first);
    }
    #[test]
    fn physical_tiles_fill_rows_then_pages_without_overlapping() {
        let image = TileImage::new(&[255; 64], 4, 4, 4, 1).unwrap();
        assert_eq!(image.placement(0, 12), Some((0, 0, 0)));
        assert_eq!(image.placement(1, 12), Some((0, 6, 0)));
        assert_eq!(image.placement(2, 12), Some((0, 0, 6)));
        assert_eq!(image.placement(4, 12), Some((1, 0, 0)));
        let slots: std::collections::HashSet<_> =
            (0..100).map(|i| image.placement(i, 12).unwrap()).collect();
        assert_eq!(slots.len(), 100);
    }
    #[test]
    fn virtual_tiles_and_patches_match_the_source_across_seams_and_outer_gutters() {
        let (w, h) = (13u32, 9u32);
        let mut source: Vec<_> = (0..w * h)
            .flat_map(|n| [n as u8, (n * 3) as u8, 77, if n % 3 == 0 { 0 } else { 255 }])
            .collect();
        let mut image = TileImage::new(&source, w, h, 4, 1).unwrap();
        let check = |image: &TileImage, source: &[u8]| {
            let mut decoded = Vec::new();
            for py in 0..image.rows {
                for px in 0..image.columns {
                    image
                        .decode((py * image.columns + px) as usize, &mut decoded)
                        .unwrap();
                    for y in 0..6 {
                        for x in 0..6 {
                            let sx = (px as i32 * 4 + x - 1).clamp(0, w as i32 - 1) as usize;
                            let sy = (py as i32 * 4 + y - 1).clamp(0, h as i32 - 1) as usize;
                            assert_eq!(
                                &decoded[((y * 6 + x) * 4) as usize..][..4],
                                &source[(sy * w as usize + sx) * 4..][..4]
                            );
                        }
                    }
                }
            }
        };
        check(&image, &source);
        for (x, y, pw, ph) in [(3, 3, 3, 3), (0, 0, 2, 2), (11, 7, 2, 2)] {
            let patch = vec![91u8; (pw * ph * 4) as usize];
            image.patch(x, y, pw, ph, &patch).unwrap();
            for row in y..y + ph {
                let at = ((row * w + x) * 4) as usize;
                source[at..at + (pw * 4) as usize].copy_from_slice(&patch[..(pw * 4) as usize]);
            }
            check(&image, &source);
        }
    }
    #[test]
    fn row_patches_preserve_native_cells_windows_and_clamped_seams() {
        // Compare against the original scalar path, including repeated
        // writes, sparse cells and windows whose source spans tile seams.
        for (width, height, tile) in [(1, 1, 4), (9, 7, 4), (8, 8, 4), (7, 9, 3)] {
            for pad in 0..=tile {
                let source = vec![0; (width * height * 4) as usize];
                let mut a = TileImage::new(&source, width, height, tile, pad).unwrap();
                let mut b = TileImage::new(&source, width, height, tile, pad).unwrap();
                let window = [tile - 1, tile - 1, 2, 2];
                a.register_window(window);
                b.register_window(window);
                let rects = [
                    [0, 0, 1, 1],
                    [0, 0, width, height],
                    [width - 1, 0, 1, height],
                    [0, height - 1, width, 1],
                    [0, 0, 1, height],
                    [0, 0, width, 1],
                    [width / 2, height / 2, 1, 1],
                ];
                for (i, [x, y, w, h]) in rects.into_iter().enumerate() {
                    let rgba: Vec<u8> = (0..w * h * 4)
                        .map(|n| (i * (n as usize + 1)) as u8)
                        .collect();
                    let old: Vec<_> = (0..b.len())
                        .map(|id| {
                            let mut pixels = Vec::new();
                            b.decode(id, &mut pixels).unwrap();
                            (b.present(id), pixels)
                        })
                        .collect();
                    let all = a.patch(x, y, w, h, &rgba).unwrap();
                    let (dirty, _) = b.patch_rows([x, y, w, h], &rgba).unwrap();
                    assert_eq!(a.presence_revision(), b.presence_revision());
                    assert!(dirty.iter().all(|id| all.contains(id)));
                    for (id, (present, prev)) in old.into_iter().enumerate() {
                        let (mut reference, mut actual) = (Vec::new(), Vec::new());
                        a.decode(id, &mut reference).unwrap();
                        b.decode(id, &mut actual).unwrap();
                        assert_eq!(a.present(id), b.present(id));
                        assert_eq!(reference, actual);
                        if prev != actual || present != b.present(id) {
                            assert!(dirty.contains(&id));
                        }
                    }
                    let (again, skipped) = b.patch_rows([x, y, w, h], &rgba).unwrap();
                    assert!(again.is_empty() && skipped != 0);
                }
                assert!(b.patch_rows([width, 0, 1, 1], &[0; 4]).is_err());
                assert!(b.patch_rows([0, 0, 1, 1], &[0; 3]).is_err());
                assert_eq!(b.patch_rows([0, 0, 0, 1], &[]).unwrap(), (vec![], 0));
            }
        }
    }
}
