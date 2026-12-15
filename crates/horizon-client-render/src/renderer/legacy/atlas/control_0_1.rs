//! DX9 0.1 control, from e976bb861b.
//! Compiled only for the single-executable regression benchmark.
use super::*;

impl PixelView<'_> {
    pub fn reference_polygon(
        self,
        input: &[dx::Vertex],
        mut emit: impl FnMut(usize, &[dx::Vertex]),
    ) {
        if input.is_empty() {
            return;
        }
        let mut main = self.layout.borrow_mut();
        let mut compact = self.compact.map(RefCell::borrow_mut);
        let image = self.image;
        let tile = image.tile;
        debug_assert!(tile.is_power_of_two());
        let tile_shift = tile.trailing_zeros();
        let min = std::array::from_fn::<_, 2, _>(|k| {
            input
                .iter()
                .map(|v| v.uv[k])
                .fold(f32::INFINITY, f32::min)
                .clamp(0.0, 1.0)
        });
        let max = std::array::from_fn::<_, 2, _>(|k| {
            input
                .iter()
                .map(|v| v.uv[k])
                .fold(f32::NEG_INFINITY, f32::max)
                .clamp(0.0, 1.0)
        });
        let axis = [image.width, image.height];
        let tile_counts = [image.columns, image.rows];
        let tile_at =
            |texel: u32, axis_index: usize| (texel >> tile_shift).min(tile_counts[axis_index] - 1);
        let start =
            std::array::from_fn::<_, 2, _>(|k| tile_at((min[k] * axis[k] as f32) as u32, k));
        let end = std::array::from_fn::<_, 2, _>(|k| {
            tile_at((max[k] * axis[k] as f32).ceil().max(1.0) as u32 - 1, k).max(start[k])
        });
        for y in start[1]..=end[1] {
            for x in start[0]..=end[0] {
                let id = (y * image.columns + x) as usize;
                if !image.present(id) {
                    continue;
                }
                let (page, ox, oy, inverse_side) = compact
                    .as_mut()
                    .and_then(|s| {
                        s.place(image, id)
                            .map(|(_, x, y)| (ENTITY_PAGE, x, y, s.inverse_side))
                    })
                    .unwrap_or_else(|| {
                        let (page, x, y) = main.place(image, id).unwrap();
                        (page, x, y, main.inverse_side)
                    });
                let mut polygon: smallvec::SmallVec<[dx::Vertex; 8]> = if start == end {
                    smallvec::SmallVec::from_slice(input)
                } else {
                    clip_rect(
                        input.to_vec(),
                        [
                            x as f32 * tile as f32 / image.width as f32,
                            y as f32 * tile as f32 / image.height as f32,
                            ((x + 1) * tile) as f32 / image.width as f32,
                            ((y + 1) * tile) as f32 / image.height as f32,
                        ],
                    )
                    .into_iter()
                    .collect()
                };
                if polygon.len() < 3 {
                    continue;
                }
                let normalize = |texel: f32| texel * inverse_side;
                for v in &mut polygon {
                    v.uv = [
                        normalize(
                            v.uv[0] * image.width as f32 - x as f32 * tile as f32
                                + ox as f32
                                + image.padding as f32,
                        ),
                        normalize(
                            v.uv[1] * image.height as f32 - y as f32 * tile as f32
                                + oy as f32
                                + image.padding as f32,
                        ),
                    ];
                }
                emit(page, &polygon);
            }
        }
    }
}

pub(super) fn clip_rect(mut poly: Vec<dx::Vertex>, rect: [f32; 4]) -> Vec<dx::Vertex> {
    for (axis, limit, below) in [
        (0, rect[0], false),
        (0, rect[2], true),
        (1, rect[1], false),
        (1, rect[3], true),
    ] {
        let inside = |v: &dx::Vertex| {
            if below {
                v.uv[axis] <= limit
            } else {
                v.uv[axis] >= limit
            }
        };
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let ia = inside(&a);
            let ib = inside(&b);
            if ia {
                out.push(a);
            }
            if ia != ib {
                let t = (limit - a.uv[axis]) / (b.uv[axis] - a.uv[axis]);
                let lerp = |x: f32, y: f32| x + (y - x) * t;
                let color = (0..4)
                    .map(|c| {
                        let shift = c * 8;
                        let x = (a.color >> shift & 255) as f32;
                        let y = (b.color >> shift & 255) as f32;
                        (lerp(x, y).clamp(0.0, 255.0) as u32) << shift
                    })
                    .fold(0, |a, b| a | b);
                out.push(dx::Vertex {
                    pos: std::array::from_fn(|i| lerp(a.pos[i], b.pos[i])),
                    uv: std::array::from_fn(|i| lerp(a.uv[i], b.uv[i])),
                    light: std::array::from_fn(|i| lerp(a.light[i], b.light[i])),
                    color,
                });
            }
        }
        poly = out;
    }
    poly
}

impl Pixels {
    pub(in crate::renderer::legacy) fn reference_polygon(
        &self,
        input: &[dx::Vertex],
        emit: impl FnMut(usize, &[dx::Vertex]),
    ) {
        self.view().reference_polygon(input, emit);
    }
}
