//! F3 attribution for the opaque entity pass. One draw can contain both kinds
//! of model. Keep the original batch intact and time its shared work once.
use std::{ops::Range, time::Duration};

#[derive(Default)]
pub(super) struct EntityTiming {
    blocks: [Range<usize>; 2],
    pub(super) block_cpu: Duration,
    pub(super) entity_cpu: Duration,
    shared: Duration,
}

impl EntityTiming {
    pub(super) fn new(vertices: [Range<usize>; 2]) -> Self {
        Self {
            blocks: vertices.map(|range| range.start / 4..range.end / 4),
            ..Default::default()
        }
    }

    // Split only at ownership changes. Odd ranges belong to block entities.
    // Replay runs stay inside a range and keep absolute history indices.
    pub(super) fn ranges(timing: Option<&Self>, len: usize) -> [Range<usize>; 5] {
        let whole = [0..len, 0..0, 0..0, 0..0, 0..0];
        let Some(t) = timing else { return whole };
        let [a, b] = &t.blocks;
        if a.end > b.start || b.end > len || a.start > a.end || b.start > b.end {
            return whole;
        }
        let (a, b) = match (a.is_empty(), b.is_empty()) {
            (true, true) => return whole,
            (true, false) => (b.clone(), len..len),
            (false, true) => (a.clone(), len..len),
            (false, false) if a.end == b.start => (a.start..b.end, len..len),
            _ => (a.clone(), b.clone()),
        };
        [0..a.start, a.clone(), a.end..b.start, b.clone(), b.end..len]
    }

    pub(super) fn finish_dynamic(&mut self, len: usize, elapsed: Duration) {
        let [_, items, _, models, _] = Self::ranges(Some(self), len);
        let block_quads = items.len() + models.len();
        if block_quads == 0 {
            return;
        }
        if block_quads == len {
            self.block_cpu = elapsed;
        } else {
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
        for (spans, expected) in [
            ([0..0, 8..8], vec![]),
            ([0..2, 4..7], vec![0, 1, 4, 5, 6]),
            ([1..2, 2..5], vec![1, 2, 3, 4]),
            ([1..1, 4..8], vec![4, 5, 6, 7]),
            ([1..3, 5..5], vec![1, 2]),
            ([0..4, 4..8], (0..8).collect()),
            ([0..3, 2..8], vec![]),
            ([1..2, 4..10], vec![]),
        ] {
            let times = EntityTiming::new(spans.map(|r| r.start * 4..r.end * 4));
            let ranges = EntityTiming::ranges(Some(&times), 8);
            assert!(ranges.iter().cloned().flatten().eq(0..8));
            assert!(ranges[1].clone().chain(ranges[3].clone()).eq(expected));
        }
    }

    #[test]
    fn charge_submission_once_even_with_cached_sections() {
        let ms = Duration::from_millis;
        for (vertices, entity, block, shared) in [
            ([4..8, 12..16], 3., 6., 3.),
            ([0..16, 16..16], 1., 11., 0.),
            ([8..8, 8..8], 8., 4., 0.),
        ] {
            let mut times = EntityTiming::new(vertices);
            if times.blocks.iter().any(|r| !r.is_empty()) {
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
