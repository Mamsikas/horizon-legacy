//! Ordered virtual UVs only. One entry can be shared by different entities,
//! bones, poses, light levels and cameras. A bit represents one source quad.
use super::{MobSample, Mode, Runs, Vertex, append, dx};

const WIDTH: usize = u32::BITS as usize;
const SETS: usize = 64;
type Quad = [Vertex; 4];
type Uv = [[u32; 2]; 4];

#[derive(Clone, Copy, Default)]
struct Mask {
    empty: u32,
    binary: u32,
    opaque: u32,
}

struct Entry {
    stamp: dx::CoverageStamp,
    uv: [Uv; WIDTH],
    len: usize,
    eligible: u32,
    mask: Mask,
}

#[derive(Default)]
pub(in crate::renderer::legacy) struct Layouts {
    sets: Vec<Set>,
    stamp_bytes: usize,
    // Scratch for one model, reused even for large custom meshes.
    blocks: Vec<(u32, u32)>,
}

#[derive(Default)]
struct Set {
    entries: [Option<Entry>; 2],
    next: usize,
}

impl Layouts {
    pub(in crate::renderer::legacy) fn bytes(&self) -> usize {
        self.sets.capacity() * size_of::<Set>()
            + self.stamp_bytes
            + self.blocks.capacity() * size_of::<(u32, u32)>()
    }
}

pub(in crate::renderer::legacy) struct Atlas<'a> {
    pub image: &'a mut dx::TileImage,
    pub layouts: &'a mut Layouts,
}

fn coords(q: &Quad) -> Uv {
    q.each_ref().map(|v| v.uv.map(f32::to_bits))
}

// The hash only selects two candidates. Check every ordered UV before use.
fn index(q: &[Quad]) -> usize {
    let mut h = q.len() as u32;
    for i in [0, q.len() / 2, q.len() - 1] {
        let [x, y] = q[i][0].uv.map(f32::to_bits);
        h = (h ^ x.rotate_left(9) ^ y).wrapping_mul(0x9e37_79b9);
    }
    (h >> (32 - SETS.ilog2())) as usize
}

impl Atlas<'_> {
    fn classify(&mut self, q: &[Quad], eligible: u32, s: &mut MobSample) -> Mask {
        let cache = &mut *self.layouts;
        s.layouts += 1;
        if cache.sets.is_empty() && cache.sets.try_reserve_exact(SETS).is_ok() {
            cache.sets.resize_with(SETS, Set::default);
        }
        let mut pair = cache.sets.get_mut(index(q));
        let mut replace = 0;
        if let Some(set) = pair.as_deref_mut() {
            replace = set.next;
            for (i, slot) in set.entries.iter_mut().enumerate() {
                let Some(entry) = slot else { break };
                if entry.len == q.len()
                    && entry.eligible == eligible
                    && q.iter()
                        .zip(&entry.uv)
                        .all(|(quad, key)| coords(quad) == *key)
                {
                    if self.image.coverage_valid(&mut entry.stamp) {
                        s.layout_hits += 1;
                        s.reused += eligible.count_ones() as usize;
                        return entry.mask;
                    }
                    replace = i;
                    break;
                }
            }
        }
        let mut stamp = dx::CoverageStamp::default();
        let mut mask = Mask::default();
        let mut unknown = 0;
        for (i, quad) in q.iter().enumerate() {
            let bit = 1 << i;
            if eligible & bit == 0 {
                continue;
            }
            let uv = quad.each_ref().map(|v| v.uv);
            match self.image.mob_face_tracked(uv, &mut stamp) {
                Some((empty, binary, opaque)) => {
                    if empty {
                        mask.empty |= bit;
                    }
                    if binary {
                        mask.binary |= bit;
                    }
                    if opaque {
                        mask.opaque |= bit;
                    }
                }
                None => unknown += 1,
            }
        }
        s.checked += eligible.count_ones() as usize;
        s.unknown += unknown;
        if unknown == 0
            && let Some(set) = pair
        {
            set.next = replace ^ 1;
            let slot = &mut set.entries[replace];
            if let Some(old) = slot {
                cache.stamp_bytes -= old.stamp.bytes();
            }
            cache.stamp_bytes += stamp.bytes();
            let mut uv = [[[0; 2]; 4]; WIDTH];
            for (dst, quad) in uv.iter_mut().zip(q) {
                *dst = coords(quad);
            }
            *slot = Some(Entry {
                stamp,
                uv,
                len: q.len(),
                eligible,
                mask,
            });
        }
        mask
    }

    pub(super) fn apply(
        &mut self,
        group: &[Quad],
        first: usize,
        plain: bool,
        linear: bool,
        s: &mut MobSample,
        runs: &mut Runs,
    ) {
        // Disable blending only if every retained ordinary face in this
        // model permits it. Alternating alpha on fins or a custom skin must
        // not split one draw into dozens. Defer two masks per block so we
        // can make the decision without revisiting the vertices.
        self.layouts.blocks.clear();
        if self
            .layouts
            .blocks
            .try_reserve(group.len().div_ceil(WIDTH))
            .is_err()
        {
            return;
        }
        let mut no_blend = true;
        let mut retained = 0;
        // Start each model at a fresh block so a changing neighbour cannot
        // shift the keys. Eligibility and vertex opacity stay live.
        for q in group.chunks(WIDTH) {
            let mut eligible = 0u32;
            let mut solid = 0u32;
            for (i, quad) in q.iter().enumerate() {
                if quad.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
                    eligible |= 1 << i;
                    if quad.iter().all(|v| v.color >> 24 == 255) {
                        solid |= 1 << i;
                    }
                }
            }
            if eligible == 0 {
                self.layouts.blocks.push((0, 0));
                continue;
            }
            s.eligible += eligible.count_ones() as usize;
            let mask = self.classify(q, eligible, s);
            let kept = eligible & !mask.empty;
            // Linear filtering can mix zero and full alpha. In that case only
            // an entirely opaque padded texture footprint permits a plain write.
            let binary = solid & if linear { mask.opaque } else { mask.binary };
            no_blend &= kept & !binary == 0;
            retained += kept.count_ones() as usize;
            self.layouts.blocks.push((mask.empty, kept));
            s.skipped += mask.empty.count_ones() as usize;
        }
        if no_blend {
            s.no_blend += retained;
        }
        if plain {
            s.unfogged += retained;
        }
        let mode = Mode {
            skip: false,
            plain,
            binary: no_blend,
        };
        // Most models are one continuous range, even across mask words.
        if retained == group.len() {
            if plain || no_blend {
                append(runs, first..first + retained, mode);
            }
            return;
        }
        for (block, &(empty, kept)) in self.layouts.blocks.iter().enumerate() {
            let base = first + block * WIDTH;
            let mut pending = empty | if plain || no_blend { kept } else { 0 };
            while pending != 0 {
                let i = pending.trailing_zeros();
                let skip = empty & (1 << i) != 0;
                let same = if skip { empty } else { kept };
                let n = (same >> i).trailing_ones();
                let start = base + i as usize;
                let state = if skip {
                    Mode {
                        skip,
                        ..Mode::default()
                    }
                } else {
                    mode
                };
                append(runs, start..start + n as usize, state);
                // The run may cover the entire word, including bit 31.
                pending &= !((u32::MAX >> (u32::BITS - n)) << i);
            }
        }
    }
}
