//! Cache the virtual atlas mapping of a quad independently of its pose and lighting.
//! Locations on physical pages are resolved in visitation order on every use.
use super::*;
use smallvec::SmallVec;

const ENTRIES: usize = 256;
const MAX_TILES: u64 = 4;

#[derive(Default)]
pub(in crate::renderer::legacy) struct UvCache {
    slots: Vec<Option<Entry>>,
}

struct Entry {
    uv: [[u32; 2]; 4],
    plan: Plan,
}

enum Plan {
    Whole { id: usize, local: [[f32; 2]; 4] },
    Split(Box<[Piece]>),
    Live,
}

struct Piece {
    id: usize,
    cuts: Box<[Cut]>,
    output: Box<[(u8, [f32; 2])]>,
}

struct Cut {
    from: u8,
    to: u8,
    fraction: f32,
}

impl UvCache {
    pub(in crate::renderer::legacy) fn bytes(&self) -> usize {
        self.slots.capacity() * size_of::<Option<Entry>>()
            + self
                .slots
                .iter()
                .flatten()
                .map(|e| match &e.plan {
                    Plan::Split(p) => {
                        size_of_val(&p[..])
                            + p.iter()
                                .map(|piece| {
                                    size_of_val(&piece.cuts[..]) + size_of_val(&piece.output[..])
                                })
                                .sum::<usize>()
                    }
                    _ => 0,
                })
                .sum::<usize>()
    }

    pub(in crate::renderer::legacy) fn polygon(
        &mut self,
        pixels: PixelView<'_>,
        quad: &[dx::Vertex; 4],
        mut emit: impl FnMut(usize, &[dx::Vertex], Option<FaceTile>),
        stats: &mut [u64; 3],
    ) {
        if self.slots.is_empty() {
            self.slots.resize_with(ENTRIES, || None);
        }
        let uv = quad.each_ref().map(|v| v.uv.map(f32::to_bits));
        let hash = uv[0][0]
            ^ uv[0][1].rotate_left(7)
            ^ uv[2][0].rotate_left(13)
            ^ uv[2][1].rotate_left(19);
        let slot =
            &mut self.slots[(hash.wrapping_mul(0x9e37_79b9) >> (32 - ENTRIES.ilog2())) as usize];
        let hit = slot.as_ref().is_some_and(|entry| entry.uv == uv);
        if !hit {
            *slot = Some(Entry {
                uv,
                plan: Plan::build(pixels.image, quad),
            });
        }
        stats[0] += 1;
        let image = pixels.image;
        let plan = &slot.as_ref().unwrap().plan;
        if matches!(plan, Plan::Live) {
            pixels.polygon_tiles(quad, emit);
            return;
        }
        stats[1] += u64::from(hit);
        let mut main = pixels.layout.borrow_mut();
        let mut compact = pixels.compact.map(RefCell::borrow_mut);
        let mut place = |id| place_tile(image, id, &mut main, compact.as_deref_mut());
        match plan {
            Plan::Whole { id, local } => {
                if image.present(*id) {
                    let (tile, scale) = place(*id);
                    let mut mapped = *quad;
                    for (v, uv) in mapped.iter_mut().zip(local) {
                        v.uv = tile.map_uv(*uv, image.padding, scale);
                    }
                    emit(tile.page, &mapped, Some(tile));
                }
            }
            Plan::Split(pieces) => {
                stats[2] += u64::from(hit);
                for p in pieces {
                    if image.present(p.id) {
                        let (tile, scale) = place(p.id);
                        if p.output.len() >= 3 {
                            let mut nodes = SmallVec::<[dx::Vertex; 16]>::from_slice(quad);
                            for cut in &p.cuts {
                                nodes.push(interpolate(
                                    nodes[usize::from(cut.from)],
                                    nodes[usize::from(cut.to)],
                                    cut.fraction,
                                ));
                            }
                            let mapped: SmallVec<[dx::Vertex; 8]> = p
                                .output
                                .iter()
                                .map(|&(index, uv)| dx::Vertex {
                                    uv: tile.map_uv(uv, image.padding, scale),
                                    ..nodes[usize::from(index)]
                                })
                                .collect();
                            emit(tile.page, &mapped, None);
                        }
                    }
                }
            }
            Plan::Live => unreachable!(),
        }
    }
}

impl Plan {
    fn build(image: &dx::TileImage, quad: &[dx::Vertex; 4]) -> Self {
        let (lo, hi) = tile_bounds(image, quad);
        let id = |x, y| (y * image.columns + x) as usize;
        if lo == hi {
            return Self::Whole {
                id: id(lo[0], lo[1]),
                local: quad.each_ref().map(|v| local_uv(image, lo[0], lo[1], v.uv)),
            };
        }
        let count = (u64::from(hi[0] - lo[0]) + 1) * (u64::from(hi[1] - lo[1]) + 1);
        if count > MAX_TILES {
            return Self::Live;
        }
        let mut pieces = Vec::with_capacity(count as usize);
        for y in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                let mut cuts = Vec::new();
                let nodes = (0..4u8).map(|i| (i, quad[usize::from(i)].uv)).collect();
                let clipped = clip_polygon(
                    nodes,
                    tile_rect(image, x, y),
                    |(_, uv)| uv,
                    |(from, a), (to, b), fraction| {
                        // Each of four clip planes can at most double the polygon.
                        let index = (4 + cuts.len()) as u8;
                        cuts.push(Cut { from, to, fraction });
                        (
                            index,
                            std::array::from_fn(|k| a[k] + (b[k] - a[k]) * fraction),
                        )
                    },
                );
                pieces.push(Piece {
                    id: id(x, y),
                    cuts: cuts.into_boxed_slice(),
                    output: clipped
                        .into_iter()
                        .map(|(i, uv)| (i, local_uv(image, x, y, uv)))
                        .collect(),
                });
            }
        }
        Self::Split(pieces.into_boxed_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas() -> Pixels {
        let mut rgba = vec![255; 40 * 24 * 4];
        for row in rgba.chunks_exact_mut(40 * 4) {
            row[15 * 4..26 * 4].fill(0);
        }
        let image = dx::TileImage::new(&rgba, 40, 24, 8, 1).unwrap();
        Pixels {
            width: 40,
            height: 24,
            main: RefCell::new(PixelPages::new(&image, 32, false).unwrap()),
            entities: Some(RefCell::new(PixelPages::new(&image, 16, true).unwrap())),
            #[cfg(feature = "legacy-d3d9-dev")]
            static_page: None,
            beams: Default::default(),
            entity_faces: Default::default(),
            entity_uv: Default::default(),
            image,
        }
    }

    #[test]
    fn reused_uv_plans_emit_the_same_live_vertices_pages_and_order() {
        let mut reference = atlas();
        let mut candidate = atlas();
        let mut cache = UvCache::default();
        let mut stats = [0; 3];
        let mut check =
            |reference: &Pixels, candidate: &Pixels, coords: [[f32; 2]; 4], seed: u32, compact| {
                let q = std::array::from_fn(|k| {
                    let n = seed + k as u32;
                    dx::Vertex {
                        pos: [n as f32 * 0.37, -(n as f32), 0.625],
                        color: 0xf1030709u32.wrapping_mul(n + 1),
                        light: [n as f32 / 11., -(n as f32) / 23.],
                        uv: [coords[k][0] / 40., coords[k][1] / 24.],
                    }
                });
                let bytes = |page, p: &[dx::Vertex], t: Option<FaceTile>| {
                    (
                        page,
                        bytemuck::cast_slice::<_, u8>(p).to_vec(),
                        t.map(|t| (t.id, t.x, t.y)),
                    )
                };
                let mut expected = Vec::new();
                reference
                    .entity_or_main(compact)
                    .polygon_tiles(&q, |page, p, t| expected.push(bytes(page, p, t)));
                let mut actual = Vec::new();
                cache.polygon(
                    candidate.entity_or_main(compact),
                    &q,
                    |page, p, t| actual.push(bytes(page, p, t)),
                    &mut stats,
                );
                assert_eq!(actual, expected);
            };
        let single = [[1., 1.], [6., 2.], [7., 7.], [2., 6.]];
        let seam = [[5.5, 1.25], [13.25, 4.5], [10.75, 14.], [1.75, 10.25]];
        let mut swapped = seam;
        swapped.swap(1, 3); // same hash endpoints but different winding
        let empty = [[17., 1.], [22., 1.], [22., 6.], [17., 6.]];
        let broad = [[1., 1.], [39., 1.], [39., 23.], [1., 23.]];
        for compact in [false, true] {
            for coords in [single, seam, swapped, seam, empty, broad] {
                for seed in [3, 53] {
                    check(&reference, &candidate, coords, seed, compact);
                }
            }
        }
        for atlas in [&mut reference, &mut candidate] {
            atlas.patch(19, 4, 1, 1, &[37, 52, 89, 255]).unwrap();
            atlas.begin_entity_frame();
            atlas.begin_entity_frame();
        }
        // A formerly absent tile is now present and may evict the first compact tile.
        for coords in [empty, empty, single, seam] {
            check(&reference, &candidate, coords, 71, true);
        }
        assert!(stats[1] > stats[2] && stats[2] > 0);
    }
}
