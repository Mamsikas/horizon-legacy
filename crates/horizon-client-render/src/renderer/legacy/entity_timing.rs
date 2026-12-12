//! F3 attribution for the opaque entity pass. One draw can contain both kinds
//! of model. Keep the original batch intact and time its shared work once.
use std::{ops::Range, time::Duration};

#[derive(Default)]
pub(super) struct EntityTiming {
    pub(super) blocks: Range<usize>,
    pub(super) block_cpu: Duration,
    pub(super) entity_cpu: Duration,
    shared: Duration,
}

impl EntityTiming {
    pub(super) fn new(vertices: Range<usize>) -> Self {
        Self {
            blocks: vertices.start / 4..vertices.end / 4,
            ..Default::default()
        }
    }

    // Conversion can replay whole runs of faces. Bound runs at the two
    // source transitions while timing, keeping absolute history indices.
    pub(super) fn ranges(blocks: Range<usize>, len: usize) -> [Range<usize>; 3] {
        if blocks.is_empty() || blocks.end > len {
            return [0..len, 0..0, 0..0];
        }
        [0..blocks.start, blocks.clone(), blocks.end..len]
    }

    pub(super) fn finish_dynamic(&mut self, len: usize, elapsed: Duration) {
        if self.blocks == (0..len) && len != 0 {
            self.block_cpu = elapsed;
        } else if !self.blocks.is_empty() && self.blocks.end <= len {
            self.shared = elapsed.saturating_sub(self.block_cpu + self.entity_cpu);
        }
    }

    pub(super) fn report(self, total: Duration, timings: &mut Vec<(&'static str, f32)>) {
        // Remaining work includes world primitives and the boat depth mask.
        let entities = total.saturating_sub(self.block_cpu + self.shared);
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        timings.push(("entities", ms(entities)));
        timings.push(("block entities", ms(self.block_cpu)));
        if !self.shared.is_zero() {
            timings.push(("shared entity submit", ms(self.shared)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_preserve_every_quad_and_its_ordinal() {
        for range in [0..0, 2..2, 0..8, 0..3, 4..8, 2..6, 4..10] {
            let [before, blocks, after] = EntityTiming::ranges(range.clone(), 8);
            let expected = if range.end <= 8 { range.len() } else { 0 };
            assert_eq!(blocks.len(), expected);
            assert!(before.chain(blocks).chain(after).eq(0..8));
        }
    }

    #[test]
    fn charge_submission_once_even_with_cached_sections() {
        let ms = Duration::from_millis;
        for (vertices, entity, block, shared) in [
            (4..12, 3., 6., 3.),
            (0..16, 1., 11., 0.),
            (8..8, 8., 4., 0.),
        ] {
            let mut times = EntityTiming::new(vertices);
            if !times.blocks.is_empty() {
                times.block_cpu = ms(2);
            }
            times.entity_cpu = ms(2);
            times.finish_dynamic(4, ms(7));
            times.block_cpu += ms(4);
            let mut rows = Vec::new();
            times.report(ms(12), &mut rows);
            assert_eq!(rows[0], ("entities", entity));
            assert_eq!(rows[1], ("block entities", block));
            assert_eq!(rows.get(2).map_or(0., |p| p.1), shared);
            assert_eq!(rows.iter().map(|p| p.1).sum::<f32>(), 12.);
        }
    }
}
