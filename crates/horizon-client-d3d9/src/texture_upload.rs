//! Copy tight RGBA rows into the texel bytes of a D3D9 A8R8G8B8 lock.

use crate::TexturePatch;

pub(crate) type RowCopy = unsafe fn(&mut [u8], &[u8]);

pub(crate) struct PatchGroup<'a> {
    patches: &'a [TexturePatch<'a>],
    bounds: [u32; 4],
    pub bytes: u64,
}

impl<'a> PatchGroup<'a> {
    // Validate the entire group before taking the lock or changing any texels.
    pub fn new(width: u32, height: u32, patches: &'a [TexturePatch<'a>]) -> Option<Self> {
        if patches.is_empty() || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return None;
        }
        let mut bounds = [width, height, 0, 0];
        let mut bytes = 0u64;
        for patch in patches {
            let [x, y, w, h] = patch.rect;
            let right = x.checked_add(w)?;
            let bottom = y.checked_add(h)?;
            if w == 0
                || h == 0
                || right > width
                || bottom > height
                || (w as usize).checked_mul(4)?.checked_mul(h as usize)? != patch.rgba.len()
            {
                return None;
            }
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(right);
            bounds[3] = bounds[3].max(bottom);
            bytes = bytes.checked_add(patch.rgba.len() as u64)?;
        }
        Some(Self {
            patches,
            bounds,
            bytes,
        })
    }

    pub fn bounds(&self) -> [u32; 4] {
        self.bounds
    }

    // Pass only modified row fragments to the writer. The gap between
    // rectangles and pitch padding need not be read or initialized.
    pub fn write_rows(&self, pitch: i32, mut write: impl FnMut(usize, &[u8], RowCopy)) -> bool {
        let [left, top, right, bottom] = self.bounds;
        if pitch <= 0
            || (pitch as u32) / 4 < right - left
            || u64::from(bottom - top) * (pitch as u64) > isize::MAX as u64
        {
            return false;
        }
        let pitch = pitch as usize;
        for patch in self.patches {
            let [x, y, w, _] = patch.rect;
            let start = (y - top) as usize * pitch + (x - left) as usize * 4;
            let row_bytes = w as usize * 4;
            let copy = row_copy(row_bytes);
            for (i, row) in patch.rgba.chunks_exact(row_bytes).enumerate() {
                write(start + i * pitch, row, copy);
            }
        }
        true
    }
}

pub(crate) fn row_copy(_row_bytes: usize) -> RowCopy {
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
    fn grouped_writes_preserve_gaps_pitch_and_last_writer() {
        let patches = [
            TexturePatch {
                rect: [5, 6, 5, 2],
                rgba: &std::array::from_fn::<_, 40, _>(|i| i as u8),
            },
            TexturePatch {
                rect: [2, 3, 1, 2],
                rgba: &[1, 2, 3, 4, 5, 6, 7, 8],
            },
            TexturePatch {
                rect: [6, 6, 1, 1],
                rgba: &[101, 102, 103, 104],
            },
        ];
        let group = PatchGroup::new(10, 8, &patches).unwrap();
        assert_eq!(group.bounds(), [2, 3, 10, 8]);
        assert_eq!(group.bytes, 52);
        let mut dest = [0x9b; 48 * 8];
        let mut expected = dest;
        // Reference: individual writes in absolute texture coordinates.
        for patch in patches {
            let [x, y, w, _] = patch.rect.map(|v| v as usize);
            for (i, row) in patch.rgba.chunks_exact(w * 4).enumerate() {
                let at = (y + i) * 48 + x * 4;
                copy_scalar(&mut expected[at..at + row.len()], row);
            }
        }
        assert!(group.write_rows(48, |offset, src, copy| {
            let at = 3 * 48 + 2 * 4 + offset;
            // SAFETY: write_rows selects a copier supported by this CPU.
            unsafe { copy(&mut dest[at..at + src.len()], src) }
        }));
        assert_eq!(dest, expected);
    }

    #[test]
    fn rejects_invalid_groups_and_pitch_before_writing() {
        let valid = TexturePatch {
            rect: [2, 2, 1, 1],
            rgba: &[0; 4],
        };
        assert!(PatchGroup::new(4, 4, &[]).is_none());
        for rect in [
            [4, 0, 1, 1],
            [0, 4, 1, 1],
            [u32::MAX, 0, 1, 1],
            [0, 0, 2, 1],
            [0, 0, 0, 1],
        ] {
            let invalid = TexturePatch { rect, ..valid };
            assert!(PatchGroup::new(4, 4, &[valid, invalid]).is_none());
        }
        let patches = [
            TexturePatch {
                rect: [0, 0, 1, 1],
                ..valid
            },
            valid,
        ];
        let group = PatchGroup::new(4, 4, &patches).unwrap();
        for pitch in [-1, 0, 11] {
            assert!(!group.write_rows(pitch, |_, _, _| panic!("invalid lock written")));
        }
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
