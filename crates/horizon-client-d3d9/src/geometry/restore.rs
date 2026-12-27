//! Reconstruct four byte planes at once. Each input plane holds one byte
//! of XOR deltas for sixteen vertices. Words are opaque, including FP bits.
use super::SHADOW_BLOCK_VERTICES;
#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[inline]
#[target_feature(enable = "sse2")]
fn interleave([a, b, c, d]: [__m128i; 4]) -> [__m128i; 4] {
    let ab_lo = _mm_unpacklo_epi8(a, b);
    let ab_hi = _mm_unpackhi_epi8(a, b);
    let cd_lo = _mm_unpacklo_epi8(c, d);
    let cd_hi = _mm_unpackhi_epi8(c, d);
    [
        _mm_unpacklo_epi16(ab_lo, cd_lo),
        _mm_unpackhi_epi16(ab_lo, cd_lo),
        _mm_unpacklo_epi16(ab_hi, cd_hi),
        _mm_unpackhi_epi16(ab_hi, cd_hi),
    ]
}

pub(super) fn blocks<const STRIDE: usize>(bytes: &mut [u8]) {
    const {
        assert!(matches!(STRIDE, 20 | 28 | 32) && SHADOW_BLOCK_VERTICES == 16);
    }
    let mut previous = [0u32; 8];
    let mut planes = [0u8; 32 * SHADOW_BLOCK_VERTICES];
    let mut blocks = bytes.chunks_exact_mut(STRIDE * SHADOW_BLOCK_VERTICES);
    for dst in &mut blocks {
        // Copy only this block so interleaved writes cannot destroy unread planes.
        planes[..dst.len()].copy_from_slice(dst);
        let out = dst.as_chunks_mut::<4>().0;
        for i in 0..STRIDE / 4 {
            let input = bytemuck::pod_read_unaligned(&planes[i * 64..][..64]);
            // SAFETY: this module is compiled only for x86 targets with SSE2.
            let words: [u32; 16] = bytemuck::cast(unsafe { interleave(input) });
            let mut value = previous[i];
            for v in 0..16 {
                value ^= words[v];
                out[v * (STRIDE / 4) + i] = value.to_ne_bytes();
            }
            previous[i] = value;
        }
    }
    // Short final planes are packed without padding. Carry the last
    // complete vertex into the tail, and never read across section boundaries.
    let tail = blocks.into_remainder();
    if !tail.is_empty() {
        let count = tail.len() / STRIDE;
        planes[..tail.len()].copy_from_slice(tail);
        for (b, byte) in bytemuck::bytes_of_mut(&mut previous)[..STRIDE]
            .iter_mut()
            .enumerate()
        {
            for v in 0..count {
                *byte ^= planes[b * count + v];
                tail[v * STRIDE + b] = *byte;
            }
        }
    }
}
