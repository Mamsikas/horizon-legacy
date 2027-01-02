//! Item icons alternate base and glint after each clipped triangle. Adjacent
//! triangles often share an edge. Keep all colour and foil vertices intact,
//! moving a foil run only across base pixels it cannot cover.
use super::{Blend, GuiCommand, dx};

pub(super) fn flat_foil(commands: &[GuiCommand]) -> bool {
    let mut found = false;
    for cmd in commands {
        if let GuiCommand::Draw { state, .. } = cmd
            && state.glint != 0
        {
            if state.depth_test || state.depth_write || state.scissor.is_some() {
                return false;
            }
            found = true;
        }
    }
    found
}

type Point = [f32; 2];

// The side must stay the same even if each projected coordinate moves by
// half a pixel when snapped to the raster grid. Differences change by <= 1.
fn side(a: Point, b: Point, c: Point) -> i8 {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let (u, v) = (c[0] - a[0], c[1] - a[1]);
    let area = x * v - u * y;
    let error = x.abs() + y.abs() + u.abs() + v.abs() + 2.;
    if area > error {
        1
    } else if area < -error {
        -1
    } else {
        0
    }
}

fn separate(a: [Point; 3], b: [Point; 3], scale: f32) -> bool {
    let project = |[x, y]: Point| [x * scale, y * scale];
    for k in 0..2 {
        let [x, y, z] = a.map(|p| p[k] * scale);
        let [u, v, w] = b.map(|p| p[k] * scale);
        if x.max(y).max(z) + 1. < u.min(v).min(w) || u.max(v).max(w) + 1. < x.min(y).min(z) {
            return true;
        }
    }
    // With the same projection, a reversed shared edge has identical
    // snapped endpoints and D3D9's top-left rule gives it a single owner.
    for i in 0..3 {
        let (p, q) = (a[i], a[(i + 1) % 3]);
        for j in 0..3 {
            if p == b[(j + 1) % 3] && q == b[j] {
                // Match the original endpoints before scaling. Distinct
                // floats could round to the same pixel on the CPU alone.
                let (p, q) = (project(p), project(q));
                let s = side(p, q, project(a[(i + 2) % 3]));
                return s != 0 && side(p, q, project(b[(j + 2) % 3])) == -s;
            }
        }
    }
    false
}

fn independent(a: &[dx::Vertex], b: &[dx::Vertex], scale: f32, size: [u32; 2]) -> bool {
    // Keep the worst case bounded even when the next base includes a whole
    // text panel, or a resource pack supplies a complex model.
    if a.is_empty() || b.is_empty() || a.len().saturating_mul(b.len()) > 9 * 64 {
        return false;
    }
    let screen = |v: &dx::Vertex| [v.pos[0] * scale, v.pos[1] * scale];
    if !a.iter().chain(b).all(|v| {
        let [x, y] = screen(v);
        v.pos[2] == 0.
            && x >= 0.
            && y >= 0.
            && x <= size[0].min(16384) as f32
            && y <= size[1].min(16384) as f32
    }) {
        return false;
    }
    let tri = |v: &[dx::Vertex]| std::array::from_fn(|i| [v[i].pos[0], v[i].pos[1]]);
    a.chunks_exact(3).all(|left| {
        let x = tri(left);
        b.chunks_exact(3)
            .all(|right| separate(x, tri(right), scale))
    })
}

// Replace base A, foil A, base B, foil B with base AB, foil AB.
// Reorder only the frame scratch copy. Cached draws and dependencies retain
// their original order, and barriers can never be crossed.
fn merge(
    commands: &mut [GuiCommand],
    vertices: &mut [dx::Vertex],
    scale: f32,
    size: [u32; 2],
) -> bool {
    use GuiCommand::Draw;
    let [
        Draw {
            page: p,
            state: base,
            picture: None,
            range: a,
        },
        Draw {
            page: q,
            state: foil,
            picture: None,
            range: f,
        },
        Draw {
            page: r,
            state: other,
            picture: None,
            range: b,
        },
        Draw {
            page: s,
            state: next,
            picture: None,
            range: g,
        },
    ] = commands
    else {
        return false;
    };
    if base.glint != 0
        || foil.glint == 0
        || *base != *other
        || *foil != *next
        || *p != *r
        || *q != *s
        || base.blend != Blend::Alpha
        || foil.blend != Blend::Additive
        || base.scissor.is_some()
        || foil.scissor.is_some()
        || base.depth_test
        || foil.depth_test
        || base.depth_write
        || foil.depth_write
        || a.end != f.start
        || f.end != b.start
        || b.end != g.start
    {
        return false;
    }
    let middle = &mut vertices[f.start as usize..b.end as usize];
    let (left, right) = middle.split_at(f.len());
    if !independent(left, right, scale, size) {
        return false;
    }
    middle.rotate_left(f.len());
    a.end += b.len() as u32;
    f.start = a.end;
    f.end = g.end;
    true
}

pub(super) fn group(
    commands: &mut Vec<GuiCommand>,
    vertices: &mut [dx::Vertex],
    scale: f32,
    size: [u32; 2],
) -> u64 {
    let mut out = 0;
    for i in 0..commands.len() {
        if i != out {
            commands.swap(i, out);
        }
        out += 1;
        if out >= 4 && merge(&mut commands[out - 4..out], vertices, scale, size) {
            out -= 2;
        }
    }
    let merged = (commands.len() - out) / 2;
    commands.truncate(out);
    merged as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::legacy::frame::DrawState;

    const LEFT: [Point; 3] = [[4., 4.], [20., 4.], [20., 20.]];
    const RIGHT: [Point; 3] = [[4., 4.], [20., 20.], [4., 20.]];

    fn sequence(triangles: &[[Point; 3]]) -> (Vec<GuiCommand>, Vec<dx::Vertex>) {
        let mut draws = Vec::new();
        let mut vertices = Vec::new();
        for tri in triangles {
            for foil in [false, true] {
                let color = draws.len() as u32;
                let start = vertices.len() as u32;
                vertices.extend(tri.map(|[x, y]| dx::Vertex {
                    pos: [x, y, 0.],
                    uv: [0.125, 0.5],
                    color,
                    light: [x, y],
                }));
                draws.push(GuiCommand::Draw {
                    page: 5,
                    state: DrawState {
                        blend: if foil { Blend::Additive } else { Blend::Alpha },
                        glint: u8::from(foil),
                        depth_test: false,
                        depth_write: false,
                        ..Default::default()
                    },
                    picture: None,
                    range: start..start + 3,
                });
            }
        }
        (draws, vertices)
    }

    #[test]
    fn compacts_pairs_but_keeps_per_pixel_painter_order_and_all_vertices() {
        let far = LEFT.map(|[x, y]| [x + 32., y]);
        let (mut draws, mut vertices) = sequence(&[LEFT, RIGHT, far, RIGHT]);
        assert!(flat_foil(&draws));
        let original = vertices.clone();
        assert_eq!(group(&mut draws, &mut vertices, 1.5, [100, 100]), 2);
        assert_eq!(draws.len(), 4);
        for (cmd, expected) in draws.iter().zip([0..9, 9..18, 18..21, 21..24]) {
            assert!(matches!(cmd,GuiCommand::Draw{range,..} if *range == expected));
        }
        for (tri, idx) in vertices.chunks_exact(3).zip([0, 2, 4, 1, 3, 5, 6, 7]) {
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(tri),
                bytemuck::cast_slice::<_, u8>(&original[3 * idx..3 * idx + 3])
            );
        }
    }

    #[test]
    fn uncertain_edges_barriers_and_incompatible_state_keep_the_original_order() {
        for b in [
            LEFT,
            [[4., 4.], [20., 20.], [19., 18.]],
            [[4., 4.], [20., 20.], [10., 10.1]],
            [[1., 1.], [24., 12.], [8., 20.]],
            [[f32::NAN, 0.], [20., 20.], [4., 20.]],
        ] {
            let (mut draws, mut vertices) = sequence(&[LEFT, b]);
            assert_eq!(group(&mut draws, &mut vertices, 1., [100, 100]), 0);
        }
        for i in 0..7 {
            let (mut draws, mut vertices) = sequence(&[LEFT, RIGHT]);
            let GuiCommand::Draw {
                state,
                page,
                picture,
                ..
            } = &mut draws[1]
            else {
                unreachable!()
            };
            match i {
                0 => {
                    state.depth_test = true;
                    assert!(!flat_foil(&draws));
                }
                1 => *page += 1,
                2 => *picture = Some(1),
                3 => state.scissor = Some([0, 0, 48, 48]),
                4 => draws.insert(2, GuiCommand::Blur(2.)),
                5 => draws.insert(2, GuiCommand::ClearDepth),
                _ => vertices[6].pos[2] = 0.5,
            }
            assert_eq!(group(&mut draws, &mut vertices, 1., [100, 100]), 0);
        }
    }
}
