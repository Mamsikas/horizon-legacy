//! Alpha classification in virtual atlas coordinates for non-repeating,
//! non-mipmapped mob faces. All three proofs use the same padded footprint.
use super::TileImage;

// At most 64 * 129² * 4 bytes of summed tiles and 1024 two-way sets. Never
// evict a busy tile in a crowd just to decode it again on the next model.
const MAX_TILES: usize = 64;
const SETS: usize = 1024;
type Uv = [[u32; 2]; 4];

#[derive(Default)]
struct TileSums {
    sums: Option<Box<[u32]>>,
    changed: u64,
    tracked: bool,
}

#[derive(Clone, Copy)]
struct Face {
    uv: Uv,
    result: (bool, bool, bool),
    revision: u64,
    first: u32,
    width: u8,
    height: u8,
}

/// Texture dependencies of one set of model faces. Keep this with the
/// TileImage that produced it and discard both together on atlas reload.
#[derive(Default, Debug)]
pub struct CoverageStamp {
    revision: u64,
    epoch: u64,
    tiles: Vec<u32>,
}

impl CoverageStamp {
    pub fn bytes(&self) -> usize {
        self.tiles.capacity() * size_of::<u32>()
    }

    fn include(&mut self, face: &Face, columns: u32) -> Option<()> {
        // Record original tiles, even when their contents are currently
        // empty or the renderer sampled them through a model window.
        for row in 0..u32::from(face.height) {
            let first = face.first + row * columns;
            for id in first..first + u32::from(face.width) {
                if !self.tiles.contains(&id) {
                    self.tiles.try_reserve(1).ok()?;
                    self.tiles.push(id);
                }
            }
        }
        Some(())
    }
}

fn index(uv: &Uv) -> usize {
    let h =
        uv[0][0] ^ uv[0][1].rotate_left(11) ^ uv[2][0].rotate_left(17) ^ uv[2][1].rotate_left(23);
    (h.wrapping_mul(0x9e37_79b9) >> (32 - SETS.ilog2())) as usize
}

#[derive(Default)]
pub(super) struct Coverage {
    tiles: Vec<TileSums>,
    count: usize,
    scratch: Vec<u8>,
    faces: Vec<[Option<Face>; 2]>,
    revision: u64,
    epoch: u64,
}

impl Coverage {
    pub(super) fn invalidate(&mut self, id: usize) {
        let Some(tile) = self.tiles.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut tile.tracked) {
            return;
        }
        if tile.sums.take().is_some() {
            self.count -= 1;
        }
        // Even an empty tile can be a dependency, including through a gutter.
        // Never walk the face cache when an atlas animation updates.
        self.revision = self.revision.wrapping_add(1);
        tile.changed = self.revision;
        if self.revision == 0 {
            // Stamps can outlive entries in the per-face cache.
            self.epoch = self.epoch.saturating_add(1);
            self.faces.clear();
            for tile in &mut self.tiles {
                tile.changed = 0;
            }
        }
    }

    fn lookup(&mut self, set: usize, uv: &Uv, columns: u32) -> Option<&Face> {
        for face in self.faces.get_mut(set)?.iter_mut().flatten() {
            if face.uv != *uv {
                continue;
            }
            if face.revision != self.revision {
                // At most three by three tiles. Most faces touch just one.
                for row in 0..u32::from(face.height) {
                    let start = (face.first + row * columns) as usize;
                    for tile in &self.tiles[start..start + usize::from(face.width)] {
                        if tile.changed > face.revision {
                            return None;
                        }
                    }
                }
                face.revision = self.revision;
            }
            return Some(face);
        }
        None
    }

    pub(super) fn bytes(&self, tile: u32) -> usize {
        self.tiles.capacity() * size_of::<TileSums>()
            + self.faces.capacity() * size_of::<[Option<Face>; 2]>()
            + self.scratch.capacity()
            + self.count * (tile as usize + 1).pow(2) * size_of::<u32>()
    }
}

// Texel centres lie on half-integers. Include the bilinear footprint plus
// 1/4 texel for atlas conversion and interpolation error, even for point
// sampling. The atlas's external gutter repeats its last texel.
fn bounds(min: f32, max: f32, extent: u32) -> Option<(u32, u32)> {
    // Thin parts such as fins have faces with a constant U or V. A line
    // or point still samples texels. Pad both sides, including at seams.
    if !(0.0 <= min && min <= max && max <= 1.0) {
        return None;
    }
    let lo = (min * extent as f32 - 0.75).floor().max(0.) as u32;
    let hi = ((max * extent as f32 + 0.75).ceil() as u32).min(extent);
    (lo < hi).then_some((lo, hi))
}

impl TileImage {
    #[cfg(test)]
    fn transparent_face(&mut self, uv: [[f32; 2]; 4]) -> Option<bool> {
        self.mob_face_coverage(uv).map(|flags| flags.0)
    }

    /// (fully transparent, binary alpha, fully opaque). A binary texture
    /// can still yield fractional samples with linear filtering. None means
    /// the caller must draw with the original state.
    pub fn mob_face_coverage(&mut self, uv: [[f32; 2]; 4]) -> Option<(bool, bool, bool)> {
        self.with_mob_face(uv, |face| Some(face.result))
    }

    /// As mob_face_coverage, collecting the padded footprint of every
    /// successful lookup. Start a fresh stamp when rebuilding a layout.
    pub fn mob_face_tracked(
        &mut self,
        uv: [[f32; 2]; 4],
        stamp: &mut CoverageStamp,
    ) -> Option<(bool, bool, bool)> {
        if !self.coverage_valid(stamp) {
            return None;
        }
        let columns = self.columns;
        self.with_mob_face(uv, |face| {
            stamp.include(face, columns)?;
            Some(face.result)
        })
    }

    /// Recheck only this layout's original tiles after tracked atlas patches.
    /// An unrelated change advances the stamp once for all sharing instances.
    pub fn coverage_valid(&self, stamp: &mut CoverageStamp) -> bool {
        let c = &self.coverage;
        if c.epoch == u64::MAX {
            return false;
        }
        if stamp.epoch != c.epoch {
            if !stamp.tiles.is_empty() {
                return false;
            }
            stamp.epoch = c.epoch;
        }
        if stamp.revision != c.revision {
            for &id in &stamp.tiles {
                if c.tiles
                    .get(id as usize)
                    .is_none_or(|t| t.changed > stamp.revision)
                {
                    return false;
                }
            }
            stamp.revision = c.revision;
        }
        true
    }

    #[inline]
    fn with_mob_face(
        &mut self,
        uv: [[f32; 2]; 4],
        consume: impl FnOnce(&Face) -> Option<(bool, bool, bool)>,
    ) -> Option<(bool, bool, bool)> {
        if self.tile > 128 || self.padding == 0 || !self.tile.is_power_of_two() {
            return None;
        }
        let key = uv.map(|p| p.map(f32::to_bits));
        let set = index(&key);
        if let Some(face) = self.coverage.lookup(set, &key, self.columns) {
            return consume(face);
        }
        consume(self.build_face(uv, key, set)?)
    }

    /// A delayed sprite patch invalidates proofs as soon as its logical
    /// pixels change, even if no page has requested the new texels yet.
    pub fn invalidate_coverage(&mut self, id: usize) {
        self.coverage.invalidate(id);
    }

    /// The exact padded native footprint consumed by the alpha classifier.
    pub fn mob_face_rect(&self, uv: [[f32; 2]; 4]) -> Option<[u32; 4]> {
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
        Some([x0, y0, x1 - x0, y1 - y0])
    }

    fn build_face(&mut self, uv: [[f32; 2]; 4], key: Uv, set: usize) -> Option<&Face> {
        let [x0, y0, w, h] = self.mob_face_rect(uv)?;
        let (x1, y1) = (x0 + w, y0 + h);
        let tile = self.tile;
        let shift = tile.trailing_zeros();
        let (left, right) = (x0 >> shift, (x1 - 1) >> shift);
        let (top, bottom) = (y0 >> shift, (y1 - 1) >> shift);
        if self.coverage.tiles.is_empty() {
            let n = (self.columns * self.rows) as usize;
            self.coverage.tiles.try_reserve_exact(n).ok()?;
            self.coverage.tiles.resize_with(n, TileSums::default);
        }
        // Windows and compact placements copy the same virtual texels, including
        // the gutters at tile seams. Check every touched original tile.
        let mut counts = 0u32;
        for ty in top..=bottom {
            for tx in left..=right {
                let id = (ty * self.columns + tx) as usize;
                self.coverage.tiles[id].tracked = true;
                if !self.present(id) {
                    continue;
                }
                if self.coverage.tiles[id].sums.is_none() {
                    self.build_coverage(id)?;
                }
                let table = self.coverage.tiles[id].sums.as_deref()?;
                let (x, y) = (tx * tile, ty * tile);
                let at = |a: u32, b: u32| {
                    let col = a.saturating_sub(x).min(tile);
                    let row = b.saturating_sub(y).min(tile);
                    table[(row * (tile + 1) + col) as usize]
                };
                counts += (at(x1, y1) + at(x0, y0)) - (at(x1, y0) + at(x0, y1));
            }
        }
        let nonzero = counts & 0xffff;
        let opaque = counts >> 16;
        let result = (
            nonzero == 0,
            nonzero == opaque,
            opaque == (x1 - x0) * (y1 - y0),
        );
        let c = &mut self.coverage;
        if c.faces.is_empty() {
            c.faces.try_reserve_exact(SETS).ok()?;
            c.faces.resize(SETS, [None; 2]);
        }
        let pair = &mut c.faces[set];
        // Refresh a patched key in place so its neighbour stays cached.
        if pair[0].is_none_or(|f| f.uv != key) {
            pair[1] = pair[0];
        }
        Some(pair[0].insert(Face {
            uv: key,
            result,
            revision: c.revision,
            first: top * self.columns + left,
            width: (right - left + 1) as u8,
            height: (bottom - top + 1) as u8,
        }))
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
        // Pack independent nonzero/opaque counts into low/high 16-bit halves.
        // Even adding two whole 128² prefix values reaches at most 32768 per
        // half. Rectangle subtraction is nonnegative in both halves and the
        // queried area is at most 130², so no cross-half carry or borrow.
        let mut sums = Vec::<u32>::new();
        sums.try_reserve_exact(stride * stride).ok()?;
        sums.resize(stride * stride, 0);
        for y in 0..tile {
            let start = ((y + pad) * cell + pad) * 4;
            let mut row = 0;
            for x in 0..tile {
                let alpha = rgba[start + 4 * x + 3];
                row += u32::from(alpha != 0) | (u32::from(alpha == 255) << 16);
                let at = y * stride + x + 1;
                sums[at + stride] = sums[at] + row;
            }
        }
        let c = &mut self.coverage;
        c.scratch = rgba;
        c.tiles[id].sums = Some(sums.into_boxed_slice());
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
        for (i, p) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[0] = 255;
            p[3] = if (i / 32) < 16 { 255 } else { 0 };
        }
        let mut image = TileImage::new(&data, 32, 32, 8, 1).unwrap();
        image.register_window([6, 7, 8, 8]);
        for i in 0..48 {
            let (x, y) = ((i * 7 + 3) % 32, (i * 3 + 9) % 32);
            let a = [1, 255, 254, 0, 128][i as usize % 5];
            data[((y * 32 + x) * 4 + 3) as usize] = a;
            image.patch(x, y, 1, 1, &[255, 0, 0, a]).unwrap();
            for t in 0u32..26 {
                for l in 0u32..28 {
                    let b = t + 6;
                    let r = l + 4;
                    let mut expected = (true, true, true);
                    for y in t.saturating_sub(1)..(b + 1).min(32) {
                        for x in l.saturating_sub(1)..(r + 1).min(32) {
                            let a = data[((y * 32 + x) * 4 + 3) as usize];
                            expected.0 &= a == 0;
                            expected.1 &= a == 0 || a == 255;
                            expected.2 &= a == 255;
                        }
                    }
                    let uv = face(l, t, r, b);
                    assert_eq!(image.mob_face_coverage(uv), Some(expected));
                    assert_eq!(image.mob_face_coverage(uv), Some(expected));
                }
            }
        }
    }

    #[test]
    fn exact_uv_keys_survive_collisions_and_unrelated_patches() {
        let mut image = TileImage::new(&[0; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        let a = face(4, 1, 5, 5);
        let mut b = a;
        b[1][0] = 12. / 32.;
        let ka = a.map(|p| p.map(f32::to_bits));
        let kb = b.map(|p| p.map(f32::to_bits));
        let set = index(&ka);
        assert_eq!(index(&kb), set);
        let clear = Some((true, true, false));
        let mixed = Some((false, true, false));
        let fractional = Some((false, false, false));
        assert_eq!(image.mob_face_coverage(a), clear);
        assert_eq!(image.mob_face_coverage(b), clear);
        let revision = image.coverage.revision;
        image.patch(28, 28, 1, 1, &[1; 4]).unwrap();
        assert_eq!(image.coverage.revision, revision);
        let lookup = |image: &mut TileImage, key: &Uv| {
            image
                .coverage
                .lookup(set, key, image.columns)
                .map(|f| f.result)
        };
        assert_eq!(lookup(&mut image, &ka), clear);
        assert_eq!(lookup(&mut image, &kb), clear);

        // b touches the formerly empty tile at the right through its border.
        image.patch(12, 4, 1, 1, &[255; 4]).unwrap();
        assert_eq!(lookup(&mut image, &ka), clear);
        assert_eq!(lookup(&mut image, &kb), None);
        assert_eq!(image.mob_face_coverage(b), mixed);
        assert_eq!(image.mob_face_coverage(a), clear);
        for alpha in [1, 127, 254] {
            image.patch(12, 4, 1, 1, &[0, 0, 0, alpha]).unwrap();
            assert_eq!(image.mob_face_coverage(b), fractional);
            assert_eq!(image.mob_face_coverage(a), clear);
        }
        image.patch(12, 4, 1, 1, &[0; 4]).unwrap();
        assert_eq!(image.mob_face_coverage(b), clear);
    }

    #[test]
    fn model_stamp_tracks_empty_gutters_on_hits_and_misses_without_duplicates() {
        let mut image = TileImage::new(&[0; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        image.register_window([6, 6, 6, 6]);
        let seam = face(6, 6, 12, 12);
        let separate = face(18, 18, 20, 20);
        let unrelated = face(26, 26, 28, 28);
        let clear = Some((true, true, false));
        assert_eq!(image.mob_face_coverage(seam), clear);
        let mut stamp = CoverageStamp::default();
        for uv in [seam, separate, seam, separate] {
            assert_eq!(image.mob_face_tracked(uv, &mut stamp), clear);
        }
        assert_eq!(stamp.tiles, [0, 1, 4, 5, 10]);
        assert!(stamp.bytes() >= 5 * size_of::<u32>());
        assert!(image.coverage_valid(&mut stamp));
        let mut other = CoverageStamp::default();
        assert_eq!(image.mob_face_tracked(unrelated, &mut other), clear);
        image.patch(28, 28, 1, 1, &[255; 4]).unwrap();
        assert!(!image.coverage_valid(&mut other));
        assert!(image.coverage_valid(&mut stamp));
        assert_eq!(stamp.revision, image.coverage.revision);

        // The single texel just beyond the UV edge changes only tile 5.
        image.patch(12, 12, 1, 1, &[255; 4]).unwrap();
        assert!(!image.coverage_valid(&mut stamp));
        assert!(image.mob_face_tracked(separate, &mut stamp).is_none());
        let mut fresh = CoverageStamp::default();
        assert_eq!(
            image.mob_face_tracked(seam, &mut fresh),
            Some((false, true, false))
        );
        assert!(!image.coverage_valid(&mut stamp));
        let presence = image.presence_revision();
        image.patch(12, 12, 1, 1, &[1; 4]).unwrap();
        assert_eq!(image.presence_revision(), presence);
        assert!(!image.coverage_valid(&mut fresh));
        assert_eq!(image.mob_face_coverage(seam), Some((false, false, false)));
    }

    #[test]
    fn stamps_survive_face_eviction_but_never_revive_after_revision_wrap() {
        let mut image = TileImage::new(&[255; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        let uv = face(2, 2, 4, 4);
        let mut stamp = CoverageStamp::default();
        assert_eq!(
            image.mob_face_tracked(uv, &mut stamp),
            Some((false, true, true))
        );
        image.coverage.faces.clear();
        assert!(image.coverage_valid(&mut stamp));
        image.coverage.revision = u64::MAX;
        image.patch(3, 3, 1, 1, &[0; 4]).unwrap();
        assert_eq!(stamp.revision, image.coverage.revision);
        assert!(!image.coverage_valid(&mut stamp));
        let mut fresh = CoverageStamp::default();
        assert_eq!(
            image.mob_face_tracked(uv, &mut fresh),
            Some((false, true, false))
        );
        assert!(image.coverage_valid(&mut fresh));
    }

    #[test]
    fn max_size_and_three_tile_spans_preserve_both_counts() {
        let mut image = TileImage::new(&vec![255; 512 * 512 * 4], 512, 512, 128, 1).unwrap();
        let uv = face(8, 8, 16, 16);
        let solid = Some((false, true, true));
        assert_eq!(image.mob_face_coverage(uv), solid);
        // This includes 128² opaque texels and the surrounding 1-texel ring.
        image.patch(256, 256, 1, 1, &[0; 4]).unwrap();
        assert_eq!(image.mob_face_coverage(uv), Some((false, true, false)));
        image.patch(127, 127, 1, 1, &[4; 4]).unwrap();
        assert_eq!(image.mob_face_coverage(uv), Some((false, false, false)));
        image.patch(127, 127, 1, 1, &[255; 4]).unwrap();
        image.patch(256, 256, 1, 1, &[255; 4]).unwrap();
        assert_eq!(image.mob_face_coverage(uv), solid);
        image.coverage.revision = u64::MAX;
        image.patch(184, 183, 1, 1, &[254; 4]).unwrap();
        assert_eq!(image.mob_face_coverage(uv), Some((false, false, false)));
    }

    #[test]
    fn constant_uvs_check_both_sides_of_seams_and_track_the_original_tiles() {
        let mut img = TileImage::new(&[0; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        for uv in [face(8, 4, 8, 12), face(4, 8, 12, 8), face(8, 8, 8, 8)] {
            for (x, y) in [(7, 7), (7, 8), (8, 7), (8, 8)] {
                let mut stamp = CoverageStamp::default();
                assert_eq!(
                    img.mob_face_tracked(uv, &mut stamp),
                    Some((true, true, false))
                );
                img.patch(x, y, 1, 1, &[255; 4]).unwrap();
                assert!(!img.coverage_valid(&mut stamp));
                assert_eq!(img.mob_face_coverage(uv), Some((false, true, false)));
                img.patch(x, y, 1, 1, &[127; 4]).unwrap();
                assert_eq!(img.mob_face_coverage(uv), Some((false, false, false)));
                img.patch(x, y, 1, 1, &[0; 4]).unwrap();
            }
        }
        for edge in [0, 32] {
            let point = face(edge, edge, edge, edge);
            let at = edge.min(31);
            img.patch(at, at, 1, 1, &[255; 4]).unwrap();
            assert_eq!(img.mob_face_coverage(point), Some((false, true, true)));
        }
    }

    #[test]
    fn unknown_coordinates_and_budget_exhaustion_keep_geometry() {
        let mut img = TileImage::new(&[0; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        for bad in [-0.001, f32::INFINITY, f32::NAN, 1.001] {
            let mut f = face(1, 2, 4, 5);
            f[1][1] = bad;
            assert_eq!(img.transparent_face(f), None);
        }
        assert_eq!(img.transparent_face(face(4, 4, 4, 7)), Some(true));
        assert_eq!(img.transparent_face(face(0, 0, 6, 6)), Some(true));
        img.patch(0, 0, 1, 1, &[255; 4]).unwrap();
        assert_eq!(img.transparent_face(face(0, 0, 6, 6)), Some(false));
        let mut full = TileImage::new(&[1; 32 * 32 * 4], 32, 32, 8, 1).unwrap();
        full.coverage.count = MAX_TILES;
        assert_eq!(full.transparent_face(face(1, 1, 6, 6)), None);
    }
}
