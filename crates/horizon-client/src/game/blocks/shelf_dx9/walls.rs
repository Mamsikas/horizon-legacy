//! Optional synchronous visibility test for SWVP shelf draws. One set of
//! readiness lookups lasts for this shelf pass only. No cross-frame proof.
use super::{Game, Mat4, ShelfDraw, Vec4};
use crate::game::dx9_scene::Work;
use glam::DVec3;
use horizon_client::voxel_occlusion::Culler;
use horizon_client_gameplay::occlusion_culling::{SyncOccluder, opaque};

const PROBES: usize = 4096;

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

// A wall immediately next to the eye can be cut open by the near
// plane. Require separation from the whole cell on at least one axis.
fn clear_of_eye(eye: [f64; 3], cell: [i32; 3]) -> bool {
    (0..3).any(|i| (f64::from(cell[i]) + 0.5 - eye[i]).abs() >= 1.)
}

pub(in crate::game) struct Walls<'a> {
    culler: Culler,
    blocks: SyncOccluder<'a>,
    queries: u64,
    candidates: u64,
    hidden: u64,
    vertices: u64,
    refused: u64,
}

impl<'a> Walls<'a> {
    pub(in crate::game) fn new(game: &'a Game<'_>, eye: DVec3) -> Option<Self> {
        if game.player.is_none()
            || game.spectator()
            || !game.model_packs_are_vanilla()
            || game.pack_ids.is_some()
            || game.occlusion.shadow_casters.0
            || game.native_shaders.ray_reach.is_some()
        {
            return None;
        }
        let [x, y, z] = eye.floor().as_ivec3().to_array();
        let facts = game.res.facts();
        if opaque(facts.get(game.world.block(x, y, z))) {
            return None;
        }
        Some(Self {
            culler: Culler::new(eye.to_array(), PROBES),
            blocks: SyncOccluder::new(
                &game.world,
                facts,
                game.renderer.as_ref(),
                &game.streaming,
                &game.pending_uploads,
            ),
            queries: 0,
            candidates: 0,
            hidden: 0,
            vertices: 0,
            refused: 0,
        })
    }

    pub(in crate::game) fn hidden(
        &mut self,
        draw: &ShelfDraw,
        camera: DVec3,
        in_column: impl Fn([i32; 3]) -> bool,
    ) -> bool {
        let Some([lo, hi]) = draw.shelf_wall_bounds(camera) else {
            self.refused += 1;
            return false;
        };
        if self.culler.remaining() == 0 {
            self.refused += 1;
            return false;
        }
        let n = draw.template.vertices.len() as u64;
        self.queries += 1;
        self.candidates += n;
        // SyncOccluder checks full opacity, section residency and every
        // pending edit/upload. A single open cell invalidates that plane.
        let eye = self.culler.camera;
        let hidden = self.culler.occluded(lo, hi, |cell| {
            self.blocks.ready(cell) && clear_of_eye(eye, cell) && in_column(cell)
        });
        if hidden {
            self.hidden += 1;
            self.vertices += n;
        }
        hidden
    }

    pub(in crate::game) fn report(self, work: &mut Work) {
        work.shelf_wall_frames += 1;
        work.shelf_wall_queries += self.queries;
        work.shelf_wall_candidates += self.candidates;
        work.shelf_wall_hidden += self.hidden;
        work.shelf_wall_vertices += self.vertices;
        work.shelf_wall_probes += (PROBES - self.culler.remaining()) as u64;
        work.shelf_wall_refused += self.refused;
        work.shelf_wall_exhausted += u64::from(self.culler.remaining() == 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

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

    #[test]
    fn a_wall_at_the_near_plane_is_never_an_occluder() {
        for x in [-0.01, 0., 0.01] {
            assert!(!clear_of_eye([x, 0.5, 0.5], [-1, 0, 0]));
            assert!(!clear_of_eye([x, 0.5, 0.5], [0, 0, 0]));
            assert!(clear_of_eye([x, 0.5, 0.5], [1, 0, 0]));
        }
    }

    #[test]
    fn any_gap_unready_cell_or_exhausted_budget_keeps_the_shelf() {
        let lo = [-0.35, 0.1, 6.1];
        let hi = [0.35, 0.9, 6.4];
        let visible = |budget, hole| {
            let culler = Culler::new([0., 0.5, 0.], budget);
            !culler.occluded(lo, hi, |[x, _, z]| z == 3 && Some(x) != hole)
        };
        assert!(!visible(20, None));
        assert!(visible(20, Some(0)));
        assert!(visible(20, Some(-1)));
        assert!(visible(4, None));
        assert!(visible(0, None));
    }
}
