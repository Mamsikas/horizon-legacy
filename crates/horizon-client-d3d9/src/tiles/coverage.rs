//! Conservative zero-alpha proof in virtual atlas coordinates. Only B requests
//! it, on ordinary non-repeating, non-mipmapped point or bilinear mob quads.
use super::TileImage;

// At most 64 * 129² * 2 bytes for the DX9 HUD atlas. Never evict a busy tile
// in the middle of a crowd just to decode it again on the next model.
const MAX_TILES: usize = 64;

#[derive(Default)]
pub(super) struct Coverage {
    sums: Vec<Option<Box<[u16]>>>,
    count: usize,
    scratch: Vec<u8>,
}

impl Coverage {
    pub(super) fn invalidate(&mut self, id: usize) {
        if self
            .sums
            .get_mut(id)
            .is_some_and(|slot| slot.take().is_some())
        {
            self.count -= 1;
        }
    }

    pub(super) fn bytes(&self, tile: u32) -> usize {
        self.sums.capacity() * size_of::<Option<Box<[u16]>>>()
            + self.scratch.capacity()
            + self.count * (tile as usize + 1).pow(2) * size_of::<u16>()
    }
}

// Texel centres lie on half-integers. Include the bilinear footprint plus
// 1/4 texel for atlas conversion and interpolation error, even for point
// sampling. The atlas's external gutter repeats its last texel.
fn bounds(min: f32, max: f32, extent: u32) -> Option<(u32, u32)> {
    if !(0.0 <= min && min < max && max <= 1.0) {
        return None;
    }
    let lo = (min * extent as f32 - 0.75).floor().max(0.) as u32;
    let hi = ((max * extent as f32 + 0.75).ceil() as u32).min(extent);
    (lo < hi).then_some((lo, hi))
}

impl TileImage {
    /// None on unsupported UVs or a cache limit. The caller draws on uncertainty.
    pub fn transparent_face(&mut self, uv: [[f32; 2]; 4]) -> Option<bool> {
        if self.tile > 128 || self.padding == 0 || !self.tile.is_power_of_two() {
            return None;
        }
        let mut lo = [1f32; 2];
        let mut hi = [0f32; 2];
        for p in uv {
            for i in 0..2 {
                if !p[i].is_finite() {
                    return None;
                }
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let (x0, x1) = bounds(lo[0], hi[0], self.width)?;
        let (y0, y1) = bounds(lo[1], hi[1], self.height)?;
        let tile = self.tile;
        if x1 - x0 > tile + 2 || y1 - y0 > tile + 2 {
            return None;
        }
        let shift = tile.trailing_zeros();
        // Windows and compact placements copy the same virtual texels, including
        // the gutters at tile seams. Check every touched original tile.
        for ty in (y0 >> shift)..=((y1 - 1) >> shift) {
            for tx in (x0 >> shift)..=((x1 - 1) >> shift) {
                let id = (ty * self.columns + tx) as usize;
                if !self.present(id) {
                    continue;
                }
                if !self.coverage.sums.get(id).is_some_and(Option::is_some) {
                    self.build_coverage(id)?;
                }
                let table = self.coverage.sums[id].as_deref()?;
                let (x, y) = (tx * tile, ty * tile);
                let at = |a: u32, b: u32| {
                    let col = a.saturating_sub(x).min(tile);
                    let row = b.saturating_sub(y).min(tile);
                    table[(row * (tile + 1) + col) as usize] as u32
                };
                if at(x1, y1) + at(x0, y0) != at(x1, y0) + at(x0, y1) {
                    return Some(false);
                }
            }
        }
        Some(true)
    }

    fn build_coverage(&mut self, id: usize) -> Option<()> {
        if self.coverage.count >= MAX_TILES {
            return None;
        }
        let tile = self.tile as usize;
        let cell = self.cell() as usize;
        let pad = self.padding as usize;
        let mut rgba = std::mem::take(&mut self.coverage.scratch);
        rgba.try_reserve((cell * cell * 4).saturating_sub(rgba.len()))
            .ok()?;
        self.decode(id, &mut rgba).ok()?;
        let stride = tile + 1;
        let mut sums = Vec::<u16>::new();
        sums.try_reserve_exact(stride * stride).ok()?;
        sums.resize(stride * stride, 0);
        for y in 0..tile {
            let start = ((y + pad) * cell + pad) * 4;
            let mut row = 0;
            for x in 0..tile {
                row += u16::from(rgba[start + 4 * x + 3] != 0);
                let at = y * stride + x + 1;
                sums[at + stride] = sums[at] + row;
            }
        }
        let c = &mut self.coverage;
        c.scratch = rgba;
        if c.sums.is_empty() {
            let n = (self.columns * self.rows) as usize;
            c.sums.try_reserve_exact(n).ok()?;
            c.sums.resize_with(n, || None);
        }
        c.sums[id] = Some(sums.into_boxed_slice());
        c.count += 1;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(l: u32, t: u32, r: u32, b: u32) -> [[f32; 2]; 4] {
        [[l, t], [r, t], [r, b], [l, b]].map(|p| p.map(|v| v as f32 / 32.))
    }

    #[test]
    fn a_single_nonzero_texel_or_a_changed_neighbour_keeps_the_face() {
        let mut image = TileImage::new(&[1; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        let uv = face(8, 8, 14, 14);
        assert_eq!(image.transparent_face(uv), Some(false));
        image.patch(7, 7, 8, 8, &[0; 8 * 8 * 4]).unwrap();
        assert_eq!(image.transparent_face(uv), Some(true));
        for (x, y) in [(7, 7), (14, 8), (7, 14), (12, 10)] {
            image.patch(x, y, 1, 1, &[0, 0, 0, 1]).unwrap();
            assert_eq!(image.transparent_face(uv), Some(false));
            image.patch(x, y, 1, 1, &[255, 255, 255, 0]).unwrap();
            assert_eq!(image.transparent_face(uv), Some(true));
        }
    }

    #[test]
    fn summed_tiles_match_brute_force_through_seams_windows_and_patches() {
        let mut data = vec![0u8; 32 * 32 * 4];
        for p in data.chunks_exact_mut(4) {
            p[0] = 255;
        }
        let mut image = TileImage::new(&data, 32, 32, 8, 1).unwrap();
        image.register_window([6, 7, 8, 8]);
        for i in 0..48 {
            let (x, y) = ((i * 7 + 3) % 32, (i * 3 + 9) % 32);
            let a = if i < 32 { 1 } else { 0 };
            data[((y * 32 + x) * 4 + 3) as usize] = a;
            image.patch(x, y, 1, 1, &[255, 0, 0, a]).unwrap();
            for t in 0u32..26 {
                for l in 0u32..28 {
                    let b = t + 6;
                    let r = l + 4;
                    let clear = (t.saturating_sub(1)..(b + 1).min(32)).all(|y| {
                        (l.saturating_sub(1)..(r + 1).min(32))
                            .all(|x| data[((y * 32 + x) * 4 + 3) as usize] == 0)
                    });
                    assert_eq!(image.transparent_face(face(l, t, r, b)), Some(clear));
                }
            }
        }
    }

    #[test]
    fn unknown_or_degenerate_coordinates_and_budget_exhaustion_keep_geometry() {
        let mut img = TileImage::new(&[0; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        for bad in [-0.001, f32::INFINITY, f32::NAN, 1.001] {
            let mut f = face(1, 2, 4, 5);
            f[1][1] = bad;
            assert_eq!(img.transparent_face(f), None);
        }
        assert_eq!(img.transparent_face(face(4, 4, 4, 7)), None);
        assert_eq!(img.transparent_face(face(0, 0, 6, 6)), Some(true));
        img.patch(0, 0, 1, 1, &[255; 4]).unwrap();
        assert_eq!(img.transparent_face(face(0, 0, 6, 6)), Some(false));
        let mut full = TileImage::new(&[1; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        full.coverage.count = MAX_TILES;
        assert_eq!(full.transparent_face(face(1, 1, 6, 6)), None);
    }
}
