//! Copy tight RGBA rows into the texel bytes of a D3D9 A8R8G8B8 lock.

/// Tight [left, top, width, height] for a nonempty batch of square tiles.
pub(crate) fn tile_rect(cell: u32, origins: &[[u32; 2]], bytes: usize) -> Option<[u32; 4]> {
    let &[mut left, mut top] = origins.first()?;
    let size = cell as usize;
    if cell == 0
        || size
            .checked_mul(size)?
            .checked_mul(4)?
            .checked_mul(origins.len())?
            != bytes
    {
        return None;
    }
    let (mut right, mut bottom) = (left, top);
    for &[x, y] in origins {
        left = left.min(x);
        top = top.min(y);
        right = right.max(x);
        bottom = bottom.max(y);
    }
    Some([
        left,
        top,
        right.checked_add(cell)? - left,
        bottom.checked_add(cell)? - top,
    ])
}

/// # Safety
/// `dest` must be the top-left of a writable lock on the rectangle returned by
/// `tile_rect(cell, origins, rgba.len())`, with `pitch` bytes between rows.
pub(crate) unsafe fn copy_tiles(
    dest: *mut u8,
    pitch: usize,
    [left, top, _, _]: [u32; 4],
    cell: u32,
    origins: &[[u32; 2]],
    rgba: &[u8],
) {
    let row_bytes = cell as usize * 4;
    let copy = row_copy(row_bytes);
    for (&[x, y], tile) in origins
        .iter()
        .zip(rgba.chunks_exact(row_bytes * cell as usize))
    {
        let offset = (y - top) as usize * pitch + (x - left) as usize * 4;
        for (row, source) in tile.chunks_exact(row_bytes).enumerate() {
            // SAFETY: each tile lies inside the lock. Only borrow its own
            // texels, skipping clean cells and padding. row_copy checks SIMD.
            unsafe {
                let target = dest.add(offset + row * pitch);
                copy(std::slice::from_raw_parts_mut(target, row_bytes), source);
            }
        }
    }
}

pub(crate) fn row_copy(_row_bytes: usize) -> unsafe fn(&mut [u8], &[u8]) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if _row_bytes >= 16 && std::arch::is_x86_feature_detected!("ssse3") {
        return copy_ssse3;
    }
    copy_scalar
}

fn copy_scalar(dest: &mut [u8], source: &[u8]) {
    for (d, s) in dest
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(source.as_chunks::<4>().0)
    {
        d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "ssse3")]
fn copy_ssse3(dest: &mut [u8], source: &[u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let mask = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
    let (dest, tail_dest) = dest.as_chunks_mut::<16>();
    let (source, tail_source) = source.as_chunks::<16>();
    for (d, s) in dest.iter_mut().zip(source) {
        // SAFETY: each chunk is 16 bytes and the load and store accept unaligned pointers.
        unsafe {
            let pixels = _mm_loadu_si128(s.as_ptr().cast());
            _mm_storeu_si128(d.as_mut_ptr().cast(), _mm_shuffle_epi8(pixels, mask));
        }
    }
    copy_scalar(tail_dest, tail_source);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_tiles_preserve_holes_pitch_and_neighbors() {
        let origins = [[13, 8], [5, 12], [5, 8]];
        let rgba = std::array::from_fn::<_, 192, _>(|i| i as u8);
        let rect = tile_rect(4, &origins, rgba.len()).unwrap();
        assert_eq!(rect, [5, 8, 12, 8]);
        for pitch in [48, 56] {
            let mut actual = [0xff; 456];
            let mut expected = actual;
            for (i, [x, y]) in origins.into_iter().enumerate() {
                for row in 0..4 {
                    let start = 4 + ((y - 8) as usize + row) * pitch + (x - 5) as usize * 4;
                    let src = 64 * i + 16 * row;
                    copy_scalar(&mut expected[start..start + 16], &rgba[src..src + 16]);
                }
            }
            // SAFETY: the 8 rows at byte offset 4 fit for both tested pitches.
            unsafe { copy_tiles(actual.as_mut_ptr().add(4), pitch, rect, 4, &origins, &rgba) };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn sparse_tiles_reject_invalid_batches_before_locking() {
        assert_eq!(tile_rect(1, &[], 0), None);
        assert_eq!(tile_rect(0, &[[0, 0]], 0), None);
        assert_eq!(tile_rect(2, &[[3, 4], [5, 4]], 16), None);
        assert_eq!(tile_rect(1, &[[u32::MAX, 0]], 4), None);
        assert_eq!(tile_rect(1, &[[0, u32::MAX]], 4), None);
        assert_eq!(tile_rect(1 << 31, &[[0, 0]], 0), None);
    }

    #[test]
    fn swizzle_preserves_alpha_and_stays_inside_each_locked_row() {
        let source = std::array::from_fn::<_, 132, _>(|i| i as u8);
        for width in 0..=32 {
            let len = 4 * width;
            let rgba = &source[1..1 + len];
            let mut expected = [0xff; 133];
            let mut selected = expected;
            copy_scalar(&mut expected[2..2 + len], rgba);
            let copy = row_copy(len);
            // SAFETY: row_copy selects only instructions available on the test CPU.
            unsafe { copy(&mut selected[2..2 + len], rgba) };
            assert_eq!(selected, expected);
            assert_eq!(selected[0..2], [0xff; 2]);
            assert!(selected[2 + len..].iter().all(|&byte| byte == 0xff));
            for (s, d) in rgba
                .chunks_exact(4)
                .zip(selected[2..2 + len].chunks_exact(4))
            {
                assert_eq!(d, [s[2], s[1], s[0], s[3]]);
            }
        }
    }
}
