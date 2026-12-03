//! Vanilla's 2r+1 box filter, using one linear sample for each pair of pixels.
pub(super) const MAX_TAPS: usize = 24;

pub(super) fn taps(radius: u32) -> impl Iterator<Item = (f32, f32)> {
    let radius = radius as f32;
    let weight = 1.0 / (radius + 0.5);
    (0..radius as u32)
        .map(move |i| (-radius + 0.5 + 2.0 * i as f32, weight))
        .chain(std::iter::once((radius, weight * 0.5)))
}

/// D3D9 shader tokens for the following unrolled ps_2_0 program. Each
/// c[i].xy is a sample offset in UV, and c[i].z is that sample's weight.
///
/// dcl t0.xy
/// dcl_2d s0
/// add r1.xy, t0, c[i]
/// texld r2, r1, s0
/// mul r0, r2, c[0].z        (first tap)
/// mad r0, r2, c[i].z, r0    (later taps)
/// mov oC0, r0
pub(super) fn words(taps: usize) -> Vec<u32> {
    assert!((1..=MAX_TAPS).contains(&taps));
    // At most 24 texture and 49 arithmetic instructions, with 24 constant
    // registers, all within the base ps_2_0 limits.
    let mut words = vec![
        0xffff0200, 0x0200001f, 0x80000000, 0xb0030000, 0x0200001f, 0x90000000, 0xa00f0800,
    ];
    for i in 0..taps as u32 {
        words.extend([0x03000002, 0x80030001, 0xb0e40000, 0xa0e40000 | i]);
        words.extend([0x03000042, 0x800f0002, 0x80e40001, 0xa0e40800]);
        if i == 0 {
            words.extend([0x03000005, 0x800f0000, 0x80e40002, 0xa0aa0000]);
        } else {
            words.extend([
                0x04000004,
                0x800f0000,
                0x80e40002,
                0xa0aa0000 | i,
                0x80e40000,
            ]);
        }
    }
    words.extend([0x02000001, 0x800f0800, 0x80e40000, 0x0000ffff]);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_taps_match_a_box_even_at_the_window_edges() {
        let pixels = [11.0_f32, 32.0, 64.0, 9.0, 6.0, 95.0, 39.0];
        let pixel = |i: i32| pixels[i.clamp(0, pixels.len() as i32 - 1) as usize];
        for radius in [1, 5, 10, 24, 64] {
            for index in 0..pixels.len() as i32 {
                let reference: f32 = (-radius..=radius).map(|i| pixel(index + i)).sum::<f32>()
                    / (2 * radius + 1) as f32;
                let filtered: f32 = taps(radius as u32)
                    .map(|(offset, weight)| {
                        let i = offset.floor() as i32 + index;
                        let value = pixel(i) + (pixel(i + 1) - pixel(i)) * offset.rem_euclid(1.0);
                        value * weight
                    })
                    .sum();
                assert!((reference - filtered).abs() < 0.0002);
            }
        }
    }

    #[test]
    fn largest_batch_fits_ps2_instruction_and_constant_limits() {
        let program = words(MAX_TAPS);
        let mut at = 1;
        let mut loads = 0;
        let mut arithmetic = 0;
        while program[at] != 0xffff {
            let token = program[at];
            match token & 0xffff {
                66 => loads += 1,
                31 => (),
                _ => arithmetic += 1,
            }
            let operands = ((token >> 24) & 15) as usize;
            for operand in &program[at + 1..=at + operands] {
                // COLOROUT and SAMPLER have a split register type.
                if operand & 0x7000_1800 == 0x2000_0000 {
                    assert!(operand & 0x7ff < 32);
                }
            }
            at += 1 + operands;
        }
        assert_eq!(at + 1, program.len());
        assert_eq!(loads, MAX_TAPS);
        assert!(loads <= 32 && arithmetic <= 64);
    }
}
