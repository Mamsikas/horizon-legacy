//! Current-frame proofs for DX9 SWVP. Preserve normal visibility rules,
//! including outlines, beams and a conservative fallback on uncertainty.
use super::{Game, Mat4, ShelfDraw, Vec4, Vertex};
use crate::game::dx9_scene::Work;
#[cfg(feature = "legacy-d3d9-coverage-test")]
use crate::game::entity_culling::EntityCullDecision;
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
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    Mobs,
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    Paintings,
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    Boats,
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    Cushions,
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    Drops,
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

    // Never override Off or an opt-out from the motion check.
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    fn trial_enabled(
        self,
        mode: EntityCullingMode,
        translated: bool,
        motion: bool,
        extra: bool,
    ) -> bool {
        if mode == EntityCullingMode::Off
            || (self != Self::Shelf
                && mode == EntityCullingMode::Asynchronous
                && translated
                && !motion)
        {
            return false;
        }
        match self {
            Self::Mobs | Self::Paintings | Self::Boats | Self::Cushions | Self::Drops => extra,
            _ => extra || self.enabled(mode, translated, motion),
        }
    }

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    pub(in crate::game) fn eligible_model(
        decision: EntityCullDecision,
        outline: Option<u32>,
        beam: bool,
    ) -> bool {
        outline.is_none()
            && !beam
            && matches!(
                decision,
                EntityCullDecision::CheckVertices | EntityCullDecision::Pending
            )
    }

    fn budget(self) -> usize {
        match self {
            Self::Shelf | Self::Blocks => 4096,
            Self::Frames => 3072,
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            Self::Mobs => 4096,
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            Self::Paintings | Self::Boats | Self::Cushions | Self::Drops => 1024,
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
        let motion = self.settings.horizon.d3d9_async_motion_culling;
        #[cfg(not(feature = "legacy-d3d9-coverage-test"))]
        let enabled = pass.enabled(mode, translated, motion);
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        let enabled = pass.trial_enabled(
            mode,
            translated,
            motion,
            self.profile.extra_wall_checks(pass == Pass::Mobs),
        );
        if !enabled {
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

    /// Test only a completed model after the normal renderer kept it.
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    pub(in crate::game) fn surviving_mesh(
        &mut self,
        decision: EntityCullDecision,
        out: &mut Vec<Vertex>,
        start: usize,
    ) {
        // The caller has already handled the outline. A glowing entity
        // also carries Bypass, which must never enter the wall test.
        if Pass::eligible_model(decision, None, false) && self.mesh(&out[start..]) {
            out.truncate(start);
        }
    }

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    pub(in crate::game) fn report_to(&self, game: &Game<'_>) {
        let mut scene = game.dx9_scene.borrow_mut();
        if scene.active {
            self.report(&mut scene.current);
        }
    }

    pub(in crate::game) fn report(&self, work: &mut Work) {
        let probes = (self.pass.budget() - self.grid.left) as u64;
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if self.pass == Pass::Mobs {
            work.mob_wall_passes += 1;
            work.mob_wall_queries += self.queries;
            work.mob_wall_candidates += self.candidates;
            work.mob_wall_hidden += self.hidden;
            work.mob_wall_vertices += self.vertices;
            work.mob_wall_probes += probes;
            work.mob_wall_lookups += self.grid.lookups as u64;
            work.mob_wall_exhausted += u64::from(self.grid.left == 0);
            return;
        }
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if matches!(
            self.pass,
            Pass::Paintings | Pass::Boats | Pass::Cushions | Pass::Drops
        ) {
            work.other_wall_queries += self.queries;
            work.other_wall_vertices += self.vertices;
            work.other_wall_exhausted += u64::from(self.grid.left == 0);
            work.other_wall_hidden += self.hidden;
            work.other_wall_lookups += self.grid.lookups as u64;
            match self.pass {
                Pass::Paintings => work.wall_paintings += self.hidden,
                Pass::Cushions => work.wall_cushions += self.hidden,
                Pass::Boats => work.wall_boats += self.hidden,
                Pass::Drops => work.wall_drops += self.hidden,
                _ => {}
            }
            return;
        }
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

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    #[test]
    fn extra_checks_preserve_off_and_the_async_motion_opt_out() {
        use EntityCullingMode::*;
        for pass in [
            Pass::Frames,
            Pass::Carts,
            Pass::Stands,
            Pass::Blocks,
            Pass::Mobs,
            Pass::Boats,
            Pass::Paintings,
            Pass::Cushions,
            Pass::Drops,
        ] {
            for extra in [false, true] {
                assert!(!pass.trial_enabled(Off, false, true, extra));
                assert!(!pass.trial_enabled(Off, true, true, extra));
                assert!(!pass.trial_enabled(Asynchronous, true, false, extra));
                assert_eq!(pass.trial_enabled(Asynchronous, false, false, extra), extra);
                assert_eq!(pass.trial_enabled(Synchronous, true, false, extra), extra);
                assert_eq!(
                    pass.trial_enabled(Asynchronous, true, true, extra),
                    extra
                        || matches!(
                            pass,
                            Pass::Frames | Pass::Carts | Pass::Stands | Pass::Blocks
                        )
                );
            }
        }
        assert!(Pass::Shelf.trial_enabled(Asynchronous, true, false, false));
        assert!(!Pass::Shelf.trial_enabled(Off, true, true, true));
    }

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    #[test]
    fn a_pending_worker_result_never_overrides_an_outline_or_guardian_beam() {
        use EntityCullDecision::*;
        for decision in [CheckVertices, Pending] {
            assert!(Pass::eligible_model(decision, None, false));
            assert!(!Pass::eligible_model(decision, Some(0), false));
            assert!(!Pass::eligible_model(decision, Some(0xffffff), true));
            assert!(!Pass::eligible_model(decision, None, true));
        }
        for decision in [Bypass, Hidden, Rays] {
            assert!(!Pass::eligible_model(decision, None, false));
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
