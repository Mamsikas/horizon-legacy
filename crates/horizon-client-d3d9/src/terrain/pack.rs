//! Hardware terrain packing. The VS2 declarations and byte stream are the
//! same as the scalar encoder, including its all-or-nothing fallback.
use super::{EncodedVertices, Vertex};

impl EncodedVertices {
    pub fn pack_terrain(vertices: &[Vertex]) -> Self {
        #[cfg(all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        ))]
        {
            // SAFETY: SSE2 is a compile-time target requirement in this branch.
            unsafe { sse2::pack(vertices) }
        }
        #[cfg(not(all(
            any(target_arch = "x86", target_arch = "x86_64"),
            target_feature = "sse2"
        )))]
        Self::new(vertices, true)
    }
}

#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
))]
mod sse2 {
    use super::super::{Compact, EncodedVertices, Vertex, VertexEncoding, Wide};
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    // Convert both halves at once, then reconstruct *from the saturated i16s*.
    // An exact bit comparison rejects overflow, non-finite input, fractions
    // between representable values and negative zero in the same check.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn narrow(pos: __m128, texture: __m128) -> Option<[i16; 8]> {
        let xyz = _mm_cvttps_epi32(_mm_mul_ps(pos, _mm_set1_ps(128.0)));
        let uv_light = _mm_cvttps_epi32(_mm_mul_ps(texture, _mm_set1_ps(32768.0)));
        let packed = _mm_packs_epi32(xyz, uv_light);
        let lo = _mm_srai_epi32::<16>(_mm_unpacklo_epi16(packed, packed));
        let hi = _mm_srai_epi32::<16>(_mm_unpackhi_epi16(packed, packed));
        let p = _mm_mul_ps(_mm_cvtepi32_ps(lo), _mm_set1_ps(1.0 / 128.0));
        let t = _mm_mul_ps(_mm_cvtepi32_ps(hi), _mm_set1_ps(1.0 / 32768.0));
        let same = _mm_and_si128(
            _mm_cmpeq_epi32(_mm_castps_si128(pos), _mm_castps_si128(p)),
            _mm_cmpeq_epi32(_mm_castps_si128(texture), _mm_castps_si128(t)),
        );
        (_mm_movemask_epi8(same) == 0xffff).then(|| bytemuck::cast(packed))
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn compact(v: &Vertex) -> Option<Compact> {
        let [x, y, z, w, u, t, sky, block] = narrow(
            _mm_setr_ps(v.pos[0], v.pos[1], v.pos[2], 0.0),
            _mm_setr_ps(v.uv[0], v.uv[1], v.light[0], v.light[1]),
        )?;
        Some(Compact {
            position: [x, y, z, w],
            color: v.color,
            uv: [u, t],
            light: [sky, block],
        })
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn wide(v: &Vertex) -> Option<Wide> {
        let [_, _, _, _, sky, block, ..] = narrow(
            _mm_setzero_ps(),
            _mm_setr_ps(v.light[0], v.light[1], 0.0, 0.0),
        )?;
        Some(Wide {
            position: v.pos,
            color: v.color,
            uv: v.uv,
            light: [sky, block],
        })
    }

    #[inline]
    fn encode<T: bytemuck::Pod>(
        vertices: &[Vertex],
        pack: impl Fn(&Vertex) -> Option<T>,
    ) -> Option<Vec<u8>> {
        let mut bytes = Vec::with_capacity(vertices.len() * size_of::<T>());
        for vertex in vertices {
            bytes.extend_from_slice(bytemuck::bytes_of(&pack(vertex)?));
        }
        Some(bytes)
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn pack(vertices: &[Vertex]) -> EncodedVertices {
        // The TS tail can require floating-point UVs even when the whole
        // Solid prefix fits. Reject early before allocating a Compact buffer.
        let (encoding, bytes) = if vertices.last().is_none_or(|v| compact(v).is_some())
            && let Some(bytes) = encode(vertices, |v| compact(v))
        {
            (VertexEncoding::Compact, bytes)
        } else if let Some(bytes) = encode(vertices, |v| wide(v)) {
            (VertexEncoding::Wide, bytes)
        } else {
            (
                VertexEncoding::Full,
                bytemuck::cast_slice(vertices).to_vec(),
            )
        };
        EncodedVertices {
            bytes,
            encoding,
            count: vertices.len(),
            reservation: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_reference_for_every_lane_including_late_fallbacks_and_nan_payloads() {
        fn check(vertices: &[Vertex]) {
            let reference = EncodedVertices::new(vertices, true);
            let packed = EncodedVertices::pack_terrain(vertices);
            assert_eq!(packed.encoding(), reference.encoding());
            assert_eq!(packed.len(), vertices.len());
            assert_eq!(packed.bytes(), reference.bytes());
        }
        let mut seed = 0xa382_9fd1_u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let vertices: Vec<_> = (0..257)
            .map(|_| Vertex {
                pos: std::array::from_fn(|_| f32::from((next() >> 16) as i16) / 128.0),
                color: next(),
                uv: std::array::from_fn(|_| f32::from((next() >> 16) as i16) / 32768.0),
                light: std::array::from_fn(|_| f32::from((next() >> 16) as i16) / 32768.0),
            })
            .collect();
        for n in [0, 1, 4, 33, vertices.len()] {
            check(&vertices[..n]);
        }
        // Change just one component so an invalid preceding lane cannot
        // mask an error in the lane under test.
        for lane in 0..7 {
            let scale = if lane < 3 { 128.0 } else { 32768.0 };
            for value in [
                -32769.0 / scale,
                -32768.0 / scale,
                32767.0 / scale,
                32768.0 / scale,
                0.0,
                -0.0,
                0.5 / scale,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::from_bits(1),
                f32::from_bits(0xffa1_2345),
                f32::MAX,
            ]
            .into_iter()
            .chain((0..64).map(|_| f32::from_bits(next())))
            {
                let mut input = vertices[..17].to_vec();
                let index = value.to_bits() as usize % input.len();
                let v = &mut input[index];
                match lane {
                    0..=2 => v.pos[lane] = value,
                    3..=4 => v.uv[lane - 3] = value,
                    _ => v.light[lane - 5] = value,
                }
                check(&input);
            }
        }
        let mut input = vertices;
        let n = input.len();
        input[n - 2].uv[0] = -0.0;
        check(&input);
        input[n - 1].light[1] = 1.0;
        check(&input);
    }
}
