//! Ordinary DX9 faces with a single colour, light and normal. Share the
//! physical texture coordinates across instances, even when their lighting,
//! orientation or position differs. Positions always come from this frame.
use super::*;
use atlas::{FaceTile, PixelView, UvCache};
use entity_output::Output;

const ENTRIES: usize = 1024;

#[derive(Default)]
pub(super) struct Cache {
    slots: Vec<Option<Mapping>>,
}

struct Mapping {
    source: [[u32; 2]; 4],
    mapped: [[f32; 2]; 4],
    tile: FaceTile,
    paint: Paint,
    nether: bool,
    color: u32,
    light: [f32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Paint {
    color: u32,
    light: u32,
    normal: [i8; 4],
}

impl Paint {
    #[inline]
    fn from(v: &Vertex) -> Self {
        Self {
            color: v.color,
            light: v.light,
            normal: v.normal,
        }
    }

    #[inline]
    fn uniform(q: &[Vertex; 4]) -> Option<Self> {
        let first = Self::from(&q[0]);
        q[1..]
            .iter()
            .all(|v| Self::from(v) == first)
            .then_some(first)
    }

    #[inline]
    fn shaded(self, nether: bool) -> u32 {
        let mut color = dx::rgba_to_argb(self.color);
        let [x, y, z, w] = self.normal;
        if !matches!(w, 0 | 1) {
            let normal = Vec3::new(x as f32, y as f32, z as f32) / 127.;
            color = shade_normal(color, normal, nether);
        }
        color
    }
}

#[inline]
fn coordinates(q: &[Vertex; 4]) -> ([[u32; 2]; 4], usize) {
    let uv = q.each_ref().map(|v| v.uv.map(f32::to_bits));
    let hash =
        uv[0][0] ^ uv[0][1].rotate_left(7) ^ uv[2][0].rotate_left(13) ^ uv[2][1].rotate_left(19);
    (
        uv,
        (hash.wrapping_mul(0x9e37_79b9) >> (32 - ENTRIES.ilog2())) as usize,
    )
}

impl Mapping {
    #[inline]
    fn append(&mut self, q: &[Vertex; 4], paint: Paint, nether: bool, dst: &mut Vec<dx::Vertex>) {
        if self.paint.color != paint.color
            || self.paint.normal != paint.normal
            || self.nether != nether
        {
            self.nether = nether;
            self.paint.color = paint.color;
            self.paint.normal = paint.normal;
            self.color = paint.shaded(nether);
        }
        if self.paint.light != paint.light {
            self.paint.light = paint.light;
            self.light = light_uv(paint.light);
        }
        let vertices: [_; 4] = std::array::from_fn(|i| dx::Vertex {
            pos: q[i].pos,
            uv: self.mapped[i],
            color: self.color,
            light: self.light,
        });
        dst.extend_from_slice(&vertices);
    }
}

impl Cache {
    pub(super) fn bytes(&self) -> usize {
        self.slots.capacity() * size_of::<Option<Mapping>>()
    }

    // Two neighboring entries per set. Repeated texture rectangles
    // whose hashes collide must not evict each other on every model.
    #[inline]
    fn locate(&mut self, source: &[[u32; 2]; 4], index: usize) -> (&mut Option<Mapping>, bool) {
        if let Some(entry) = &self.slots[index] {
            if entry.source == *source {
                return (&mut self.slots[index], true);
            }
            let other = index ^ 1;
            match &self.slots[other] {
                Some(entry) if entry.source == *source => return (&mut self.slots[other], true),
                None => return (&mut self.slots[other], false),
                _ => {}
            }
        }
        (&mut self.slots[index], false)
    }

    /// Only invoked on an ordinary opaque quad. A miss uses the regular
    /// clipping and tile placement code. Keep split polygons on that path.
    /// On a hit, continue into the same batch until any state or page changes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn append(
        &mut self,
        q: &[Vertex; 4],
        tail: &[[Vertex; 4]],
        nether: bool,
        pixels: PixelView<'_>,
        uv: &mut UvCache,
        state: DrawState,
        out: &mut Output,
    ) -> (usize, usize) {
        let Some(paint) = Paint::uniform(q) else {
            return (0, 0);
        };
        if self.slots.is_empty() {
            if self.slots.try_reserve_exact(ENTRIES).is_err() {
                return (0, 0);
            }
            self.slots.resize_with(ENTRIES, || None);
        }
        let (source, index) = coordinates(q);
        let (slot, found) = self.locate(&source, index);
        let Some(mapping) = slot
            .as_mut()
            .filter(|m| found && pixels.touch_face_tile(m.tile))
        else {
            let color = paint.shaded(nether);
            let light = light_uv(paint.light);
            let vertices = q.each_ref().map(|v| dx::Vertex {
                pos: v.pos,
                uv: v.uv,
                color,
                light,
            });
            uv.polygon(pixels, &vertices, |page, poly, tile| {
                out.quad(page, state, poly);
                if let Some(tile) = tile
                    && let Ok(whole) = <&[dx::Vertex; 4]>::try_from(poly)
                {
                    *slot = Some(Mapping {
                        source,
                        mapped: whole.each_ref().map(|v| v.uv),
                        tile,
                        paint,
                        nether,
                        color,
                        light,
                    });
                }
            });
            return (1, 0);
        };
        let mut pinned = mapping.tile;
        let dst = &mut out.material(pinned.page, state).vertices;
        mapping.append(q, paint, nether, dst);
        let mut hits = 1;
        for next in tail {
            if next[0].layer as u16 != 0 || next[0].normal[3] != paint.normal[3] {
                break;
            }
            let Some(live) = Paint::uniform(next) else {
                break;
            };
            let (source, index) = coordinates(next);
            let (slot, found) = self.locate(&source, index);
            let Some(mapping) = slot.as_mut() else {
                break;
            };
            if !found || mapping.tile.page != pinned.page {
                break;
            }
            if mapping.tile != pinned {
                // Nothing can change placement inside this hit-only run.
                if !pixels.touch_face_tile(mapping.tile) {
                    break;
                }
                pinned = mapping.tile;
            }
            mapping.append(next, live, nether, dst);
            hits += 1;
        }
        (hits, hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face() -> [Vertex; 4] {
        [[0., 0.], [0.25, 0.], [0.25, 1.], [0., 1.]].map(|uv| Vertex {
            uv,
            pos: [uv[0], uv[1], -1.],
            layer: 0,
            color: 0x7342ad56,
            light: 0x5070,
            normal: [23, 91, -16, -127],
            glint_uv: [0.; 2],
        })
    }

    fn reference(view: PixelView<'_>, quads: &[[Vertex; 4]], nether: bool) -> Vec<Batch> {
        let mut out = Output::new(Vec::new());
        for q in quads {
            let quad = q.each_ref().map(|v| {
                let mut dst = vertex(v);
                let [x, y, z, w] = v.normal;
                if w != 0 && w != 1 {
                    dst.color = shade_normal(
                        dst.color,
                        Vec3::new(x as f32, y as f32, z as f32) / 127.,
                        nether,
                    );
                }
                dst
            });
            view.polygon(&quad, |page, poly| {
                out.quad(page, DrawState::default(), poly)
            });
        }
        out.finish()
    }

    fn check(
        pixels: &Pixels,
        cache: &mut Cache,
        quads: &[[Vertex; 4]],
        nether: bool,
        compact: bool,
    ) -> usize {
        let view = pixels.entity_or_main(compact);
        let mut out = Output::new(Vec::new());
        let mut uv = pixels.entity_uv.borrow_mut();
        let mut rest = quads;
        let mut hits = 0;
        while let Some((q, tail)) = rest.split_first() {
            let (taken, reused) = cache.append(
                q,
                tail,
                nether,
                view,
                &mut uv,
                DrawState::default(),
                &mut out,
            );
            assert!(taken > 0);
            hits += reused;
            rest = &rest[taken..];
        }
        let got = out.finish();
        let expected = reference(view, quads, nether);
        assert_eq!(got.len(), expected.len());
        for (a, b) in got.iter().zip(&expected) {
            assert_eq!(a.page, b.page);
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&a.vertices),
                bytemuck::cast_slice::<_, u8>(&b.vertices)
            );
        }
        hits
    }

    #[test]
    fn reuse_keeps_live_positions_tint_light_and_normals() {
        let mut pixels = Pixels::single_slot_fixture();
        let mut cache = Cache::default();
        for compact in [false, true] {
            pixels.begin_entity_frame();
            let mut quads = [face(); 32];
            for (i, q) in quads.iter_mut().enumerate() {
                for v in q {
                    v.pos[0] += i as f32 / 3.;
                    v.color ^= i as u32 * 17;
                    v.light = (i as u32 * 0x1710) & 0xf0f0;
                    v.normal[0] = i as i8;
                    v.normal[3] = [-127, 0, 1, 127][i % 4];
                }
            }
            assert_eq!(check(&pixels, &mut cache, &quads, false, compact), 31);
            for q in &mut quads {
                for v in q {
                    v.pos[2] += 0.171875;
                }
            }
            assert_eq!(check(&pixels, &mut cache, &quads, true, compact), 32);
            assert_eq!(
                check(&pixels, &mut cache, &[face(); 20], false, compact),
                20
            );
        }
    }

    #[test]
    fn runs_stop_before_overlays_distinct_states_and_nonuniform_attributes() {
        let pixels = Pixels::single_slot_fixture();
        let mut cache = Cache::default();
        let q = face();
        check(&pixels, &mut cache, &[q], false, false);
        let mut uv = pixels.entity_uv.borrow_mut();
        let mut out = Output::new(Vec::new());
        let mut try_run = |first: &[Vertex; 4], tail: &[[Vertex; 4]]| {
            cache.append(
                first,
                tail,
                false,
                pixels.view(),
                &mut uv,
                DrawState::default(),
                &mut out,
            )
        };
        for i in 0..5 {
            let mut next = q;
            match i {
                0 => next[0].layer = 14,
                1 => next.iter_mut().for_each(|v| v.normal[3] = 1),
                2 => next[3].normal[1] += 1,
                3 => next[2].light += 1,
                _ => next[1].color ^= 1,
            }
            assert_eq!(try_run(&q, &[q, next, q]), (2, 2));
            if i >= 2 {
                assert_eq!(try_run(&next, &[]), (0, 0));
            }
        }
        assert_eq!(out.finish()[0].vertices.len(), 40);
    }

    #[test]
    fn two_uv_rectangles_in_the_same_set_stay_warm_when_only_light_changes() {
        let pixels = Pixels::single_slot_fixture();
        let mut cache = Cache::default();
        let a = face();
        let mut b = a;
        b[1].uv[0] = 0.1875;
        assert_eq!(coordinates(&a).1, coordinates(&b).1);
        assert_eq!(check(&pixels, &mut cache, &[a, b], false, false), 0);
        let mut live = [a, b, a, b];
        for (i, q) in live.iter_mut().enumerate() {
            for v in q {
                v.light = (i as u32) << 12;
            }
        }
        assert_eq!(check(&pixels, &mut cache, &live, false, false), 4);
    }

    #[test]
    fn split_faces_and_recycled_tiles_never_reuse_wrong_uv() {
        let mut pixels = Pixels::single_slot_fixture();
        let mut cache = Cache::default();
        let q = face();
        let mut seam = q;
        seam[1].uv[0] = 0.47;
        // Same hash as q. Every UV bit must still match.
        assert_eq!(
            check(&pixels, &mut cache, &[q, seam, seam, q], false, false),
            1
        );
        pixels.begin_entity_frame();
        assert_eq!(check(&pixels, &mut cache, &[q, q], false, true), 1);
        for _ in 0..2 {
            pixels.begin_entity_frame();
        }
        let other = q.map(|mut v| {
            v.uv[0] += 0.25;
            vertex(&v)
        });
        pixels
            .entity_view()
            .unwrap()
            .polygon(&other, |page, _| assert_ne!(page, 0));
        assert_eq!(check(&pixels, &mut cache, &[q], false, true), 0);
        assert_eq!(check(&pixels, &mut cache, &[q, q], false, false), 2);
    }
}
