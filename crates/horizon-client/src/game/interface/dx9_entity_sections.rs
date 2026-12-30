// game-module-cfg: all(windows, feature = "legacy-d3d9")
//! Java 26.3 LevelExtractor checks the owner's current block position.
//! A server can keep tracking an entity after its terrain leaves the view.
//! Distance, frustum and wall tests remain independent of section membership.
use super::Game;
use horizon_client::renderer::Renderer;

impl Game<'_> {
    pub(super) fn dx9_terrain_columns(
        &self,
        camera: glam::DVec3,
        radius: i32,
    ) -> Option<impl Fn([i32; 3]) -> bool + Copy + '_> {
        if !self.renderer.as_ref().is_some_and(|r| r.is_d3d9()) {
            return None;
        }
        let near = Renderer::block_model_columns(camera, radius);
        let chunks = &self.world.chunks;
        Some(move |pos: [i32; 3]| {
            let column = (pos[0] >> 4, pos[2] >> 4);
            near(column.0, column.1) && chunks.contains_key(&column)
        })
    }

    /// The streaming margin and far LODs are outside the effective radius.
    pub(super) fn dx9_block_model_columns(
        &self,
        camera: glam::DVec3,
    ) -> Option<impl Fn([i32; 3]) -> bool + Copy + '_> {
        let radius = self
            .effective_render_distance()
            .min(self.terrain_distance());
        self.dx9_terrain_columns(camera, radius)
    }

    /// Build once per batch. DX9 has no section fade. The resident set
    /// includes completed empty sky sections and retains meshes during edits.
    pub(super) fn dx9_entity_sections(
        &self,
        camera: glam::DVec3,
    ) -> impl Fn([f64; 3]) -> bool + Copy + '_ {
        let view = self
            .dx9_block_model_columns(camera)
            .zip(self.renderer.as_ref());
        let layout = self.world.layout();
        move |at| {
            view.is_none_or(|(near, renderer)| {
                in_section(at, layout.min_y(), layout.max_y(), near, |key| {
                    renderer.has_section(key)
                })
            })
        }
    }
}

#[inline]
fn in_section(
    [x, y, z]: [f64; 3],
    bottom: i32,
    top: i32,
    near: impl FnOnce([i32; 3]) -> bool,
    ready: impl FnOnce((i32, i32, i32)) -> bool,
) -> bool {
    let y = y.floor() as i32;
    // LevelExtractor bypasses the section test outside build height.
    if y < bottom || y >= top {
        return true;
    }
    let (x, z) = (x.floor() as i32, z.floor() as i32);
    near([x, y, z]) && ready((x >> 4, (y - bottom) >> 4, z >> 4))
}

#[cfg(test)]
mod tests {
    use super::{Renderer, in_section};
    use glam::DVec3;

    #[test]
    fn every_vanilla_distance_includes_the_correct_columns() {
        // Column counts from ChunkTrackingView.isInViewDistance, 2..=32.
        let counts = [
            25, 49, 77, 109, 157, 201, 257, 321, 385, 461, 533, 621, 721, 817, 921, 1025, 1149,
            1277, 1405, 1537, 1689, 1833, 1981, 2141, 2317, 2501, 2673, 2849, 3049, 3245, 3461,
        ];
        for (i, count) in counts.into_iter().enumerate() {
            let radius = i as i32 + 2;
            let near = Renderer::block_model_columns(DVec3::new(-0.01, 70., 16.), radius);
            let visible = |x, z| {
                let pos = [f64::from(x * 16) - 0.01, 64., f64::from(z * 16) + 16.];
                in_section(
                    pos,
                    -64,
                    320,
                    |[cx, _, cz]| near(cx >> 4, cz >> 4),
                    |_| true,
                )
            };
            let mut seen = 0;
            for x in -radius - 1..=radius + 1 {
                for z in -radius - 1..=radius + 1 {
                    seen += i32::from(visible(x, z));
                }
            }
            assert_eq!(seen, count, "distance {radius}");
            assert!(visible(radius, 1));
            assert!(!visible(radius + 1, 0));
            assert_eq!(visible(radius, radius), radius <= 3);
        }
    }

    #[test]
    fn strafe_and_chunk_crossing() {
        let visible = |x, z| {
            let near = Renderer::block_model_columns(DVec3::new(x, 70., z), 2);
            in_section(
                [48., 64., 4.],
                -64,
                320,
                |[x, _, z]| near(x >> 4, z >> 4),
                |_| true,
            )
        };
        for z in [0.0, 4., 15.99] {
            assert!(!visible(15.99, z));
            assert!(visible(16., z));
        }
    }

    #[test]
    fn section_readiness_and_dimension_height() {
        for (bottom, top) in [(-64, 320), (0, 256), (-128, 128)] {
            let y = f64::from(bottom);
            assert!(!in_section(
                [0., y, 0.],
                bottom,
                top,
                |_| false,
                |_| panic!("unloaded column")
            ));
            assert!(!in_section([0., y, 0.], bottom, top, |_| true, |_| false));
            let test = |h| {
                in_section(
                    [-0.01, h, -16.01],
                    bottom,
                    top,
                    |_| true,
                    |key| key == (-1, 1, -2),
                )
            };
            assert!(test(y - 0.01));
            assert!(!test(y));
            assert!(!test(y + 15.99));
            assert!(test(y + 16.));
            assert!(!test(f64::from(top) - 0.01));
            assert!(test(f64::from(top)));
        }
    }
}
