//! Extra proofs for DX9 SWVP only. Let the normal renderer make all
//! visibility decisions first. The worker has no mesh proof for a
//! translated eye. In that case check selected surviving DX9 draws.
use super::{Game, Mat4, ShelfDraw, Vec4, Vertex};
use crate::game::dx9_scene::Work;
use glam::DVec3;
use horizon_client::{graphics::EntityCullingMode, voxel_occlusion::Culler};
use horizon_client_gameplay::occlusion_culling::{SyncOccluder, opaque};

#[path = "grid.rs"]
mod grid;
use grid::Grid;

pub(in crate::game) fn wall_eye(camera: DVec3, pose: Mat4, yaw: f32, pitch: f32) -> Option<DVec3> {
    if !camera.is_finite()
        || !pose.is_finite()
        || pose.row(3) != Vec4::W
        || !yaw.is_finite()
        || !pitch.is_finite()
    {
        return None;
    }
    if pose == Mat4::IDENTITY {
        return Some(camera);
    }
    let world_view = pose * horizon_client::camera::view_matrix(yaw, pitch);
    if world_view.determinant().abs() < 1e-5 {
        return None;
    }
    let offset = world_view.as_dmat4().inverse().w_axis.truncate();
    (offset.is_finite() && offset.abs().max_element() <= 2.).then_some(camera + offset)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::game) enum Pass {
    Shelf,
    Frames,
    Carts,
    Stands,
    Blocks,
}
impl Pass {
    fn enabled(self, mode: EntityCullingMode, translated: bool, motion: bool) -> bool {
        match mode {
            EntityCullingMode::Off => false,
            _ if self == Self::Shelf => true,
            EntityCullingMode::Asynchronous if translated => motion,
            _ => false,
        }
    }

    fn budget(self) -> usize {
        match self {
            Self::Shelf | Self::Blocks => 4096,
            Self::Frames => 3072,
            Self::Carts | Self::Stands => 1024,
        }
    }
}

pub(in crate::game) struct Walls<'a, F> {
    pass: Pass,
    grid: Grid,
    blocks: SyncOccluder<'a>,
    keep: F,
    camera: DVec3,
    queries: u64,
    candidates: u64,
    hidden: u64,
    vertices: u64,
    refused: u64,
}

impl Game<'_> {
    pub(in crate::game) fn dx9_walls(
        &self,
        camera: DVec3,
        pass: Pass,
    ) -> Option<Walls<'_, impl Fn([i32; 3]) -> bool + '_>> {
        let mode = self.settings.horizon.entity_culling;
        let eye = self.dx9_shelves.borrow().wall_eye?;
        let translated = self
            .occlusion
            .asynchronous()
            .is_some_and(|c| !c.camera_is_stationary());
        if !pass.enabled(
            mode,
            translated,
            self.settings.horizon.d3d9_async_motion_culling,
        ) {
            return None;
        }
        if self.player.is_none()
            || self.spectator()
            || !self.model_packs_are_vanilla()
            || self.pack_ids.is_some()
            || self.occlusion.shadow_casters.0
            || self.native_shaders.ray_reach.is_some()
        {
            return None;
        }
        let grid = Grid::new(eye.to_array(), pass.budget())?;
        let [x, y, z] = eye.floor().as_ivec3().to_array();
        let facts = self.res.facts();
        if opaque(facts.get(self.world.block(x, y, z))) {
            return None;
        }
        Some(Walls {
            pass,
            grid,
            keep: self.dx9_block_model_columns(camera)?,
            camera,
            blocks: SyncOccluder::new(
                &self.world,
                facts,
                self.renderer.as_ref(),
                &self.streaming,
                &self.pending_uploads,
            ),
            queries: 0,
            candidates: 0,
            hidden: 0,
            vertices: 0,
            refused: 0,
        })
    }
}

impl<F: Fn([i32; 3]) -> bool> Walls<'_, F> {
    fn check(&mut self, lo: [f64; 3], hi: [f64; 3], n: usize) -> bool {
        if self.grid.left == 0 {
            self.refused += 1;
            return false;
        }
        self.queries += 1;
        self.candidates += n as u64;
        if self
            .grid
            .hidden(lo, hi, |p| self.blocks.ready(p) && (self.keep)(p))
        {
            self.hidden += 1;
            self.vertices += n as u64;
            return true;
        }
        false
    }
    pub(in crate::game) fn block(&mut self, lo: DVec3, hi: DVec3) -> bool {
        // Use the full rendered-model envelope with extra margin.
        let pad = DVec3::splat(1. / 16.);
        self.check((lo - pad).to_array(), (hi + pad).to_array(), 0)
    }
    pub(in crate::game) fn draw(&mut self, draw: &ShelfDraw) -> bool {
        let Some([lo, hi]) = draw.wall_bounds(self.camera) else {
            self.refused += 1;
            return false;
        };
        self.check(lo, hi, draw.template.vertices.len())
    }
    pub(in crate::game) fn mesh(&mut self, vertices: &[Vertex]) -> bool {
        if self.grid.left == 0 || vertices.is_empty() || vertices.len() > 8192 {
            return false;
        }
        let Some((lo, hi)) = Culler::bounds(self.camera.to_array(), vertices, 0) else {
            return false;
        };
        self.check(lo, hi, vertices.len())
    }

    pub(in crate::game) fn report(&self, work: &mut Work) {
        let probes = (self.pass.budget() - self.grid.left) as u64;
        if self.pass == Pass::Shelf {
            work.shelf_wall_frames += 1;
            work.shelf_wall_queries += self.queries;
            work.shelf_wall_candidates += self.candidates;
            work.shelf_wall_hidden += self.hidden;
            work.shelf_wall_vertices += self.vertices;
            work.shelf_wall_probes += probes;
            work.shelf_wall_lookups += self.grid.lookups as u64;
            work.shelf_wall_refused += self.refused;
            work.shelf_wall_exhausted += u64::from(self.grid.left == 0);
        } else {
            work.moving_wall_passes += 1;
            work.moving_wall_queries += self.queries;
            work.moving_wall_hidden += self.hidden;
            work.moving_wall_probes += probes;
            work.moving_wall_lookups += self.grid.lookups as u64;
            work.moving_wall_exhausted += u64::from(self.grid.left == 0);
            work.moving_vertices += self.vertices;
            match self.pass {
                Pass::Carts => work.moving_carts += self.hidden,
                Pass::Stands => work.moving_stands += self.hidden,
                Pass::Blocks => work.moving_blocks += self.hidden,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn motion_switch_only_changes_translated_async_checks() {
        use EntityCullingMode::*;
        for on in [false, true] {
            for moved in [false, true] {
                for mode in [Off, Synchronous, Asynchronous] {
                    assert_eq!(Pass::Shelf.enabled(mode, moved, on), mode != Off);
                    for pass in [Pass::Frames, Pass::Carts, Pass::Stands, Pass::Blocks] {
                        assert_eq!(
                            pass.enabled(mode, moved, on),
                            mode == Asynchronous && moved && on
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn translated_eye_includes_bob_and_rejects_bad_transforms() {
        let camera = DVec3::new(30_000., 64.75, -16384.);
        let pose = Mat4::from_translation(Vec3::new(0.04, -0.02, 0.)) * Mat4::from_rotation_z(0.07);
        for yaw in [-180., -30., 0., 45., 310.] {
            let eye = wall_eye(camera, pose, yaw, 25.).unwrap();
            let view = pose * horizon_client::camera::view_matrix(yaw, 25.);
            assert!(view.transform_point3((eye - camera).as_vec3()).length() < 1e-6);
            assert_eq!(wall_eye(camera, Mat4::IDENTITY, yaw, 25.), Some(camera));
        }
        assert!(wall_eye(camera, Mat4::NAN, 0., 0.).is_none());
        assert!(wall_eye(camera, Mat4::ZERO, 0., 0.).is_none());
    }
}
