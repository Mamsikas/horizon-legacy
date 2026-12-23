//! Conservative eye-dependent windows into an existing solid packet.
//! Vertex order, quad indices and material boundaries never change.
use crate::Vertex;
use std::ops::Range;

pub(super) const TIGHT_GAP: u32 = 128;

#[derive(Default)]
pub struct SolidFaceBands {
    entries: Box<[Band]>,
}

struct Band {
    plane: u8,
    first: u32,
    end: u32,
}

// Same directions as the section mesher's one-pass side buckets. Verify both
// triangles against this direction before trusting it for any rejection.
fn direction(bucket: u8) -> Option<(usize, bool)> {
    match bucket {
        0 => Some((0, true)),
        1 => Some((2, true)),
        3 => Some((1, true)),
        4 => Some((2, false)),
        5 => Some((0, false)),
        6 => Some((1, false)),
        _ => None,
    }
}

impl SolidFaceBands {
    // Outside the section slab the ordinary side mask already handles that
    // axis. Leave overhanging model packets on their existing path there.
    pub fn partial_buckets(eye: [f32; 3]) -> u8 {
        let inside = |p: f32| (-0.0625..=16.0625).contains(&p);
        let mut mask = 0;
        if inside(eye[0]) {
            mask |= (1 << 0) | (1 << 5);
        }
        if inside(eye[1]) {
            mask |= (1 << 3) | (1 << 6);
        }
        if inside(eye[2]) {
            mask |= (1 << 1) | (1 << 4);
        }
        mask
    }

    pub fn build(bucket: u8, vertices: &[Vertex]) -> Self {
        let Some((axis, positive)) = direction(bucket) else {
            return Self::default();
        };
        let (quads, rest) = vertices.as_chunks::<4>();
        if quads.len() < 8 || !rest.is_empty() {
            return Self::default();
        }
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let mut bins = [(u32::MAX, 0); 17];
        for (i, quad) in quads.iter().enumerate() {
            let p = quad[0].pos[axis];
            if !(0.0..=16.0).contains(&p) || quad.iter().any(|q| q.pos[axis] != p) {
                return Self::default();
            }
            let cross = |i: usize, j: usize| {
                let a = quad[i].pos;
                let b = quad[j].pos;
                let o = quad[0].pos;
                (a[u] - o[u]) * (b[v] - o[v]) - (a[v] - o[v]) * (b[u] - o[u])
            };
            if ![cross(1, 2), cross(2, 3)]
                .into_iter()
                .all(|area| area.is_finite() && if positive { area >= 0.0 } else { area <= 0.0 })
            {
                return Self::default();
            }
            // Rounding down can only keep extra faces. Bin in either direction
            // from 0 to 16 so the same lookup works for all six windings.
            let plane = if positive { p } else { 16.0 - p };
            let (first, end) = &mut bins[plane as usize];
            *first = (*first).min(i as u32 * 4);
            *end = (i as u32 + 1) * 4;
        }
        let mut extent = (u32::MAX, 0);
        let mut bands = Vec::new();
        for (plane, (first, end)) in bins.into_iter().enumerate() {
            let next = (extent.0.min(first), extent.1.max(end));
            if next != extent {
                bands.push(Band {
                    plane: plane as u8,
                    first: next.0,
                    end: next.1,
                });
                extent = next;
            }
        }
        Self {
            entries: bands.into_boxed_slice(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        size_of_val(self.entries.as_ref())
    }

    pub fn trim(&self, bucket: u8, eye: [f32; 3], range: Range<u32>) -> Range<u32> {
        if self.entries.is_empty() || range.is_empty() {
            return range;
        }
        match at_eye(&self.entries, bucket, eye) {
            // A non-finite eye keeps the caller's full window.
            None => range,
            Some(extent) => intersection(range, extent),
        }
    }
}

fn at_eye(entries: &[Band], bucket: u8, eye: [f32; 3]) -> Option<Range<u32>> {
    let (axis, positive) = direction(bucket)?;
    let p = eye[axis];
    if !p.is_finite() {
        return None;
    }
    let limit = (if positive { p } else { 16.0 - p }) + 1.0 / 16.0;
    let n = entries.partition_point(|b| f32::from(b.plane) <= limit);
    Some(entries[..n].last().map_or(0..0, |b| b.first..b.end))
}

fn intersection(a: Range<u32>, b: Range<u32>) -> Range<u32> {
    let first = a.start.max(b.start);
    let end = a.end.min(b.end);
    if first < end { first..end } else { 0..0 }
}

/// All ranges are in section vertex coordinates. Preserve even fully hidden
/// spans in the original draw's footprint for the existing gap coalescer.
#[derive(PartialEq, Eq)]
pub struct SolidWindow {
    pub kept: Range<u32>,
    pub gap: Range<u32>,
}

impl SolidWindow {
    pub fn emit_slice(
        &self,
        source: Range<u32>,
        gpu_first: u32,
        mut emit: impl FnMut(Range<u32>, Range<u32>),
    ) {
        let start = source.start;
        let gpu = |v| gpu_first + (v - start);
        let mut part = |full: Range<u32>, keep: Range<u32>| {
            let keep = intersection(full.clone(), keep);
            let keep = if keep.is_empty() {
                0..0
            } else {
                gpu(keep.start)..gpu(keep.end)
            };
            emit(gpu(full.start)..gpu(full.end), keep);
        };
        if self.gap.is_empty() || self.gap.end <= source.start || self.gap.start >= source.end {
            part(source, self.kept.clone());
            return;
        }
        let split = self.gap.end.min(source.end);
        part(source.start..split, self.kept.start..self.gap.start);
        if split < source.end {
            part(split..source.end, self.gap.end..self.kept.end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(axis: usize, positive: bool, p: f32) -> [Vertex; 4] {
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[a, b]| {
            let mut pos = [p; 3];
            pos[(axis + 1) % 3] = if positive { a } else { b };
            pos[(axis + 2) % 3] = if positive { b } else { a };
            Vertex {
                pos,
                color: 0,
                uv: [0.; 2],
                light: [0.; 2],
            }
        })
    }
    #[test]
    fn windows_keep_every_front_facing_quad_in_its_original_order() {
        for b in [0, 1, 3, 4, 5, 6] {
            let (axis, positive) = direction(b).unwrap();
            let mut isolated = [32.; 3];
            isolated[axis] = 0.;
            assert_ne!(SolidFaceBands::partial_buckets(isolated) & (1 << b), 0);
            let depth = [15., 9.75, 7., 4., 11., 2., 9., 13., 16.];
            let vertices: Vec<_> = depth
                .iter()
                .flat_map(|&p| face(axis, positive, p))
                .collect();
            let plan = SolidFaceBands::build(b, &vertices);
            assert!(plan.bytes() > 0);
            for e in -32..=288 {
                let eye = e as f32 / 16.;
                for clip in [0..36, 8..28, 28..36, 0..0] {
                    let kept = plan.trim(b, [eye; 3], clip.clone());
                    for (i, &p) in depth.iter().enumerate() {
                        let visible = if positive { eye >= p } else { eye <= p };
                        if visible && clip.contains(&(i as u32 * 4)) {
                            assert!(kept.contains(&(i as u32 * 4)));
                        }
                    }
                }
            }
        }
        let vertices: Vec<_> = (0..16)
            .rev()
            .flat_map(|p| face(0, true, p as f32))
            .collect();
        let plan = SolidFaceBands::build(0, &vertices);
        assert_eq!(plan.trim(0, [3.; 3], 0..64), 48..64);
        assert_eq!(plan.trim(0, [2.96; 3], 0..64), 48..64);
        assert_eq!(plan.trim(0, [f32::NAN; 3], 0..64), 0..64);
        let mut unknown = vertices;
        unknown[2].pos[0] = 9.5;
        assert_eq!(SolidFaceBands::build(0, &unknown).bytes(), 0);
        assert_eq!(SolidFaceBands::build(5, &unknown[4..]).bytes(), 0);
    }
    #[test]
    fn clipped_parts_cover_each_arena_slice_and_keep_the_expected_indices() {
        let window = SolidWindow {
            kept: 36..256,
            gap: 72..208,
        };
        for start in (0..280).step_by(4) {
            for end in (start + 4..=280).step_by(4) {
                let mut cursor = 2000;
                let mut drawn = Vec::new();
                window.emit_slice(start..end, 2000, |full, kept| {
                    assert_eq!(full.start, cursor);
                    cursor = full.end;
                    if !kept.is_empty() {
                        assert!(kept.start >= full.start && kept.end <= full.end);
                    }
                    drawn.extend(kept);
                });
                assert_eq!(cursor, 2000 + end - start);
                let expected: Vec<_> = (start..end)
                    .filter(|i| window.kept.contains(i) && !window.gap.contains(i))
                    .map(|i| 2000 + i - start)
                    .collect();
                assert_eq!(drawn, expected);
            }
        }
    }
}
