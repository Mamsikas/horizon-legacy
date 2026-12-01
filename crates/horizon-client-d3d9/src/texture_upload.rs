//! Copy tight RGBA rows into the texel bytes of a D3D9 A8R8G8B8 lock.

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
