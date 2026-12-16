//! Shared only by carts in one DX9 geometry pass. A new pass starts empty,
//! so resource/atlas changes and model selection cannot leave stale UVs.
use super::{BlockStateId, CartKind, Poses, Vertex};
use glam::{Mat4, Vec3};

const MAX_VERTICES: usize = (128 << 10) / size_of::<Vertex>();

#[derive(Default)]
pub(super) struct Models {
    displays: Vec<(BlockStateId, Vec<Vertex>)>,
    vertices: usize,
    poses: Vec<(CartKind, Poses)>,
    pub(super) shared_vertices: u64,
    pub(super) shared_poses: u64,
}

impl Models {
    /// The display block uses seed 0, default tint and terrain face shades.
    /// Its light and whole matrix (including jitter and swelling) are live.
    pub(super) fn display(
        &mut self,
        state: BlockStateId,
        matrix: Mat4,
        light: u32,
        out: &mut Vec<Vertex>,
        prepare: impl FnOnce(&mut Vec<Vertex>),
    ) -> bool {
        let source = if let Some((_, vs)) = self.displays.iter().find(|(id, _)| *id == state) {
            self.shared_vertices += vs.len() as u64;
            vs
        } else {
            if self.displays.len() >= 8 || self.vertices == MAX_VERTICES {
                return false;
            }
            let mut vs = Vec::new();
            prepare(&mut vs);
            if vs.capacity() > MAX_VERTICES - self.vertices {
                self.vertices = MAX_VERTICES;
                return false;
            }
            self.vertices += vs.capacity();
            self.displays.push((state, vs));
            &self.displays.last().unwrap().1
        };
        out.extend(source.iter().map(|v| Vertex {
            pos: matrix.transform_point3(Vec3::from(v.pos)).to_array(),
            light,
            ..*v
        }));
        true
    }

    /// Each kind has one immutable part tree. The outer transform stays
    /// with the caller, including rail interpolation and hurt animation.
    pub(super) fn poses(&mut self, kind: CartKind, make: impl FnOnce() -> Poses) -> &Poses {
        if let Some(i) = self.poses.iter().position(|(k, _)| *k == kind) {
            self.shared_poses += 1;
            return &self.poses[i].1;
        }
        self.poses.push((kind, make()));
        &self.poses.last().unwrap().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_display_follows_the_live_cart_and_light_and_is_scoped_to_one_pass() {
        let src = Vertex {
            normal: [0; 4],
            pos: [0.25, 0.5, 0.125],
            light: 0,
            layer: 0,
            uv: [0.12, 0.45],
            color: 0xff009911,
            glint_uv: [0.; 2],
        };
        let mut models = Models::default();
        let mut out = Vec::new();
        for i in 0..40 {
            let state = BlockStateId(i % 2);
            let m = Mat4::from_translation(Vec3::new(i as f32 / 3., 0., -25.))
                * Mat4::from_rotation_y(0.45 * i as f32)
                * Mat4::from_scale(Vec3::splat(0.75));
            let light = (i % 16) << 12;
            let first = out.len();
            assert!(models.display(state, m, light, &mut out, |v| {
                assert!(i < 2);
                v.extend(
                    [Vertex {
                        color: src.color + state.0,
                        ..src
                    }; 4],
                );
            }));
            for p in &out[first..] {
                assert_eq!(p.pos, m.transform_point3(Vec3::from(src.pos)).to_array());
                assert_eq!(
                    (p.color, p.uv, p.light),
                    (src.color + state.0, src.uv, light)
                );
            }
            out[first].layer = 5;
            assert_eq!(out[first + 1].layer, 0);
        }
        assert_eq!(models.shared_vertices, 38 * 4);
        let mut next = Models::default();
        assert!(
            next.display(BlockStateId(0), Mat4::IDENTITY, 0, &mut out, |v| {
                v.extend([Vertex { color: 5, ..src }; 4]);
            })
        );
        assert_eq!(out.last().unwrap().color, 5);
        let n = out.len();
        assert!(
            !next.display(BlockStateId(2), Mat4::IDENTITY, 0, &mut out, |v| {
                v.resize(MAX_VERTICES + 1, src);
            })
        );
        assert_eq!(out.len(), n);
    }
}
