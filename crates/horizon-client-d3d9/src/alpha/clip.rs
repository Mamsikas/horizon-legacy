//! Trim the ends of a TS1 draw only when complete groups miss the view.
//! The bounds follow the immutable vertex stream, including any bridged back faces.
use super::*;
use glam::Vec3;

const MAX_GROUPS: usize = 64;
const MIN_GROUP_VERTICES: usize = 64;

pub(super) struct ViewClip {
    first: u32,
    shift: u32,
    bounds: Box<[[Vec3; 2]]>,
    cache: RefCell<ViewCache>,
}

#[derive(Default)]
struct ViewCache {
    generation: Option<u64>,
    draws: Vec<AlphaDraw>,
}

impl ViewClip {
    pub(super) fn new(first: u32, vertices: &[Vertex]) -> Option<Box<Self>> {
        if vertices.len() < MIN_GROUP_VERTICES {
            return None;
        }
        let width = vertices
            .len()
            .div_ceil(MAX_GROUPS)
            .next_power_of_two()
            .max(MIN_GROUP_VERTICES);
        let bounds = vertices
            .chunks(width)
            .map(|group| {
                let mut lo = Vec3::splat(f32::INFINITY);
                let mut hi = Vec3::splat(f32::NEG_INFINITY);
                for vertex in group {
                    let p = Vec3::from_array(vertex.pos);
                    if !p.is_finite() {
                        return [Vec3::NAN; 2];
                    }
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
                [lo, hi]
            })
            .collect();
        Some(Box::new(Self {
            first,
            shift: width.trailing_zeros(),
            bounds,
            cache: RefCell::default(),
        }))
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + size_of_val(self.bounds.as_ref())
            + self.cache.borrow().draws.capacity() * size_of::<AlphaDraw>()
    }

    pub(super) fn draws<'a>(
        &self,
        generation: u64,
        source: impl FnOnce() -> Ref<'a, [AlphaDraw]>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) -> Ref<'_, [AlphaDraw]> {
        self.draws_with(generation, source, |src, dst| {
            self.trim(src, dst, &mut outside)
        })
    }

    pub(super) fn draws_with<'a>(
        &self,
        generation: u64,
        source: impl FnOnce() -> Ref<'a, [AlphaDraw]>,
        trim: impl FnOnce(&[AlphaDraw], &mut Vec<AlphaDraw>),
    ) -> Ref<'_, [AlphaDraw]> {
        let mut cache = self.cache.borrow_mut();
        if cache.generation != Some(generation) {
            cache.draws.clear();
            trim(&source(), &mut cache.draws);
            cache.generation = Some(generation);
        }
        drop(cache);
        Ref::map(self.cache.borrow(), |c| c.draws.as_slice())
    }

    pub(super) fn trim(
        &self,
        source: &[AlphaDraw],
        draws: &mut Vec<AlphaDraw>,
        mut outside: impl FnMut([Vec3; 2]) -> bool,
    ) {
        let mut tested = 0u64;
        let mut rejected = 0u64;
        let mut misses = |group: u32| {
            let bit = 1u64 << group;
            if tested & bit == 0 {
                tested |= bit;
                if outside(self.bounds[group as usize]) {
                    rejected |= bit;
                }
            }
            rejected & bit != 0
        };
        for draw in source {
            let start = draw.first - self.first;
            let end = start + draw.count;
            let mut lo = start >> self.shift;
            let mut hi = (end - 1) >> self.shift;
            while lo <= hi && misses(lo) {
                lo += 1;
            }
            if lo > hi {
                continue;
            }
            while hi > lo && misses(hi) {
                hi -= 1;
            }
            let kept_start = start.max(lo << self.shift);
            let kept_end = (u64::from(hi + 1) << self.shift).min(u64::from(end)) as u32;
            draws.push(AlphaDraw {
                first: self.first + kept_start,
                count: kept_end - kept_start,
                page: draw.page,
            });
        }
    }
}
