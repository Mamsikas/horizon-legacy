//! Read the completed SWVP plan once per roof direction, outside draw submission.
//! Section rows are source locations. They say nothing about depth-test survivors.
use super::Renderer;
use std::{collections::BTreeMap, fmt::Write};

fn intersection(first: u32, count: u32, ranges: &[(u32, u32)]) -> u64 {
    let lo = u64::from(first);
    let hi = lo + u64::from(count);
    let at = ranges.partition_point(|&(s, n)| u64::from(s) + u64::from(n) <= lo);
    ranges[at..]
        .iter()
        .take_while(|&&(s, _)| u64::from(s) < hi)
        .map(|&(s, n)| {
            let start = u64::from(s);
            (start + u64::from(n)).min(hi).saturating_sub(start.max(lo))
        })
        .sum()
}

impl Renderer {
    pub(in crate::renderer) fn roof_solid_snapshot(&self) -> String {
        let mut rows = BTreeMap::<i32, (usize, u64)>::new();
        let mut resident = 0u64;
        let mut cold = 0;
        let mut attributed = 0u64;
        let mut ranges = 0;
        for batch in self.solid_batches.values() {
            resident += batch.next.iter().map(|&(_, n)| u64::from(n)).sum::<u64>();
            ranges += batch.next.len();
        }
        for v in &self.visible {
            let section = self.sections.at(v.slot);
            if section.solid.is_empty() {
                continue;
            }
            if section.gpu.is_empty() {
                cold += 1;
                continue;
            }
            let mut n = 0u64;
            // A run may span neighboring sections. Intersect each final
            // arena interval with the resident slices, even when the plan
            // was reused. Never count an entire arena as a single section.
            for slice in &section.gpu {
                for (&(_, _, id, _), batch) in &self.solid_batches {
                    if id == slice.arena {
                        n += intersection(
                            slice.first,
                            slice.source.end - slice.source.start,
                            &batch.next,
                        );
                    }
                }
            }
            if n != 0 {
                let y = self.layout.min_y() + v.key.1 * 16;
                let row = rows.entry(y).or_default();
                row.0 += 1;
                row.1 += n;
                attributed += n;
            }
        }
        let mut s = format!(
            "reused={} selected={} cold={} ranges={} resident={} attributed={}",
            self.solid_reused,
            self.visible.len(),
            cold,
            ranges,
            resident,
            attributed
        );
        for (y, (sections, vertices)) in rows {
            let _ = write!(s, " row={y},{sections},{vertices}");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merged_trimmed_and_boundary_runs_are_charged_once() {
        let runs = [(12, 40), (56, 8), (64, 8), (76, 4)];
        assert_eq!(intersection(0, 12, &runs), 0);
        assert_eq!(intersection(12, 20, &runs), 20);
        assert_eq!(intersection(32, 24, &runs), 20);
        assert_eq!(intersection(56, 28, &runs), 20);
        assert_eq!(intersection(80, 4, &runs), 0);
        assert_eq!(intersection(0, 100, &runs), 60);
        assert_eq!(intersection(u32::MAX - 3, 4, &[(u32::MAX - 3, 4)]), 4);
    }
}
