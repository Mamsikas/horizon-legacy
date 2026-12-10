//! Conservative region-local bounds for the original DX9 Solid draw ranges.
use crate::{Fog, FogProgram};
use glam::Vec3;
use std::ops::Range;

type Bounds = [Vec3; 2];
const LIMIT: usize = 2048;
const UNKNOWN: Bounds = [Vec3::NAN; 2];

#[derive(Default)]
pub struct SolidFogRanges {
    pieces: Vec<(Range<u32>, Bounds)>,
    draws: Vec<Bounds>,
    programs: Vec<FogProgram>,
    key: Option<(Vec3, Fog, FogProgram, u8)>,
    specialized: bool,
    overflow: bool,
}

impl SolidFogRanges {
    pub fn clear(&mut self) {
        self.pieces.clear();
        self.draws.clear();
        self.programs.clear();
        self.key = None;
        self.specialized = false;
        self.overflow = false;
    }

    pub fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.pieces.capacity() * size_of::<(Range<u32>, Bounds)>()
            + self.draws.capacity() * size_of::<Bounds>()
            + self.programs.capacity() * size_of::<FogProgram>()
    }

    pub fn add(&mut self, range: Range<u32>, bounds: Bounds) {
        if self.pieces.len() < LIMIT {
            self.pieces.push((range, bounds));
        } else {
            self.overflow = true;
        }
    }

    /// Map a packet-local slice onto the arena. A slice can start inside a cluster.
    pub fn add_clusters(
        &mut self,
        local: Range<u32>,
        gpu_first: u32,
        width: u32,
        clusters: &[Bounds],
    ) {
        if self.overflow || local.is_empty() || width == 0 {
            return;
        }
        if local.end.div_ceil(width) as usize > clusters.len()
            || gpu_first.checked_add(local.end - local.start).is_none()
        {
            return;
        }
        for index in local.start / width..local.end.div_ceil(width) {
            let start = (index * width).max(local.start) - local.start;
            let end = (index + 1).saturating_mul(width).min(local.end) - local.start;
            self.add(gpu_first + start..gpu_first + end, clusters[index as usize]);
        }
    }

    /// Include every submitted vertex, including culled vertices reintroduced to bridge gaps.
    pub fn finish(&mut self, ranges: &[(u32, u32)]) {
        if self.overflow || ranges.len() > LIMIT || ranges.is_empty() {
            return;
        }
        self.pieces.sort_unstable_by_key(|(range, _)| range.start);
        if self.pieces.windows(2).any(|p| p[0].0.end > p[1].0.start) {
            return;
        }
        for &(first, count) in ranges {
            let Some(end) = first.checked_add(count) else {
                self.draws.push(UNKNOWN);
                continue;
            };
            let mut cursor = first;
            let mut lo = Vec3::splat(f32::INFINITY);
            let mut hi = Vec3::splat(f32::NEG_INFINITY);
            let start = self.pieces.partition_point(|(p, _)| p.end <= first);
            for (part, [a, b]) in &self.pieces[start..] {
                if part.start > cursor || !a.is_finite() || !b.is_finite() || !a.cmple(*b).all() {
                    break;
                }
                lo = lo.min(*a);
                hi = hi.max(*b);
                cursor = part.end;
                if cursor >= end {
                    break;
                }
            }
            self.draws
                .push(if cursor >= end { [lo, hi] } else { UNKNOWN });
        }
        self.pieces.clear();
    }

    /// None lets the caller use the original batch submission unchanged.
    pub fn programs(
        &mut self,
        origin: Vec3,
        fog: Fog,
        parent: FogProgram,
        supported: u8,
    ) -> Option<&[FogProgram]> {
        // Daylight can change RGB every frame. Only validity and alpha affect classification.
        if fog.color.iter().any(|c| !c.is_finite()) {
            return None;
        }
        let key = (
            origin,
            Fog {
                color: [0., 0., 0., fog.color[3]],
                ..fog
            },
            parent,
            supported,
        );
        if self.key != Some(key) {
            self.programs.clear();
            self.specialized = false;
            let pad = Vec3::splat(
                1.0 / 64.0 + 16.0 * f32::EPSILON * (origin.abs().max_element() + 128.0),
            );
            for &[lo, hi] in &self.draws {
                let child = fog.program([
                    (lo + origin - pad).to_array(),
                    (hi + origin + pad).to_array(),
                ]);
                // A wide union or an unknown bound can rule out fewer curves than the section.
                let simpler = parent.position()
                    && child != parent
                    && child != FogProgram::Dual
                    && (parent == FogProgram::Dual || !child.position())
                    && supported & (1 << child as u8) != 0;
                self.specialized |= simpler;
                self.programs.push(if simpler { child } else { parent });
            }
            self.key = Some(key);
        }
        self.specialized.then_some(&self.programs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ALL: u8 = 0xff;
    fn bounds(x: f32) -> Bounds {
        [Vec3::new(x, 0., 0.), Vec3::new(x + 1., 1., 1.)]
    }
    fn fog() -> Fog {
        Fog {
            color: [1.; 4],
            environment: [12., 18.],
            distance: [14., 20.],
        }
    }

    #[test]
    fn full_coverage_in_arena_order_includes_bridges_unknowns_and_partial_slices() {
        use FogProgram::*;
        let mut plan = SolidFogRanges::default();
        for (r, b) in [
            (24..32, bounds(2.)),
            (12..20, bounds(1.)),
            (8..12, bounds(30.)),
            (0..8, bounds(1.)),
            (32..36, UNKNOWN),
        ] {
            plan.add(r, b);
        }
        plan.finish(&[(0, 4), (4, 12), (16, 12), (28, 8)]);
        assert_eq!(
            plan.programs(Vec3::ZERO, fog(), Dual, ALL).unwrap(),
            [Unfogged, Dual, Dual, Dual]
        );
        assert!(plan.programs(Vec3::ZERO, fog(), Dual, 0).is_none());
        assert_eq!(
            plan.programs(Vec3::new(100., 0., 0.), fog(), Dual, ALL)
                .unwrap(),
            [FullyFogged, FullyFogged, Dual, Dual]
        );
        let mut fog = fog();
        fog.color[3] = 0.;
        assert_eq!(
            plan.programs(Vec3::ZERO, fog, Dual, ALL).unwrap(),
            [Unfogged, Unfogged, Dual, Dual]
        );
    }

    #[test]
    fn arena_slices_map_to_their_own_clusters_including_bridged_quads() {
        use FogProgram::*;
        let clusters = [bounds(3.), bounds(28.), bounds(4.)];
        let mut plan = SolidFogRanges::default();
        plan.add_clusters(12..84, 200, 32, &clusters);
        plan.finish(&[(204, 16), (220, 32), (252, 16)]);
        assert_eq!(
            plan.programs(Vec3::ZERO, fog(), Dual, ALL).unwrap(),
            [Unfogged, FullyFogged, Unfogged]
        );
        plan.clear();
        plan.add_clusters(12..84, 200, 32, &clusters);
        plan.finish(&[(208, 60)]);
        assert!(plan.programs(Vec3::ZERO, fog(), Dual, ALL).is_none());
    }

    #[test]
    fn padded_boundaries_and_budget_overflow_use_the_original_program() {
        let mut plan = SolidFogRanges::default();
        plan.add(0..4, [Vec3::new(11.999, 0., 0.); 2]);
        plan.finish(&[(0, 4)]);
        assert!(
            plan.programs(Vec3::ZERO, fog(), FogProgram::Environment, ALL)
                .is_none()
        );
        plan.clear();
        for i in 0..=LIMIT as u32 {
            plan.add(i * 4..i * 4 + 4, bounds(1.));
        }
        plan.finish(&[(0, 4)]);
        assert!(
            plan.programs(Vec3::ZERO, fog(), FogProgram::Dual, ALL)
                .is_none()
        );
    }
}
