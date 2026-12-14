//! Current-frame proofs for DX9. Preserve normal visibility rules,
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
}
impl Pass {
    fn enabled(self, mode: EntityCullingMode, translated: bool, motion: bool) -> bool {
        match mode {
            EntityCullingMode::Off => false,
            _ if self == Self::Shelf => true,
            EntityCullingMode::Asynchronous if translated => motion,
            EntityCullingMode::Asynchronous => match self {
                Self::Frames | Self::Carts => true,
                #[cfg(feature = "legacy-d3d9-coverage-test")]
                Self::Mobs => true,
                _ => false,
            },
            _ => false,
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
            Self::Carts | Self::Stands => 1024,
        }
    }
}

// Misses can only skip our extra work. Every skipped model still goes
// through Horizon's ordinary visibility and drawing path. Reset this
// schedule every pass, even if the camera has not moved.
#[cfg(feature = "legacy-d3d9-coverage-test")]
#[derive(Default)]
struct MobProbes {
    misses: u8,
    wait: u8,
    skipped: u64,
    skipped_vertices: u64,
}

#[cfg(feature = "legacy-d3d9-coverage-test")]
impl MobProbes {
    fn due(&mut self, vertices: usize) -> bool {
        if self.wait == 0 {
            return true;
        }
        self.wait -= 1;
        self.skipped += 1;
        self.skipped_vertices += vertices as u64;
        false
    }

    fn record(&mut self, hidden: bool) {
        // Probe the first two models, then one in 2, 4, 8 and at most 16.
        // Resume full testing immediately on a confirmed wall.
        self.misses = if hidden { 0 } else { (self.misses + 1).min(5) };
        self.wait = (1 << self.misses.saturating_sub(1)) - 1;
    }
}

pub(in crate::game) struct Walls<'a, F> {
    #[cfg(feature = "legacy-d3d9-coverage-test")]
    probes: Option<MobProbes>,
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
        // Without a worker Horizon falls back to Sync. Do not mistake
        // an unavailable worker for a stationary Async camera.
        let translated =
            pass != Pass::Shelf && !self.occlusion.asynchronous()?.camera_is_stationary();
        let motion = self.settings.horizon.d3d9_async_motion_culling;
        if !pass.enabled(mode, translated, motion) {
            return None;
        }
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        let probes = {
            let (_, direct) = self.renderer.as_ref()?.dx9_trial_device()?;
            let plan = self.profile.dx9_plan(direct);
            let selected = match pass {
                Pass::Shelf => plan.shelves,
                Pass::Mobs => plan.mobs,
                _ if translated => plan.motion,
                _ => plan.stationary,
            };
            if !selected {
                return None;
            }
            (pass == Pass::Mobs && plan.adaptive).then(MobProbes::default)
        };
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
            #[cfg(feature = "legacy-d3d9-coverage-test")]
            probes,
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

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    pub(in crate::game) fn mob_mesh(&mut self, vertices: &[Vertex]) -> bool {
        if vertices.is_empty() || vertices.len() > 8192 || self.grid.left == 0 {
            return false;
        }
        if let Some(probes) = &mut self.probes
            && !probes.due(vertices.len())
        {
            return false;
        }
        let hidden = self.mesh(vertices);
        if let Some(probes) = &mut self.probes {
            probes.record(hidden);
        }
        hidden
    }

    pub(in crate::game) fn report(&self, work: &mut Work) {
        let probes = (self.pass.budget() - self.grid.left) as u64;
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if self.pass == Pass::Mobs {
            if let Some(schedule) = &self.probes {
                work.mob_wall_skipped += schedule.skipped;
                work.mob_wall_skipped_vertices += schedule.skipped_vertices;
            }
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
                        let expected = if moved {
                            on
                        } else {
                            matches!(pass, Pass::Frames | Pass::Carts)
                        };
                        assert_eq!(
                            pass.enabled(mode, moved, on),
                            mode == Asynchronous && expected
                        );
                    }
                    #[cfg(feature = "legacy-d3d9-coverage-test")]
                    assert_eq!(
                        Pass::Mobs.enabled(mode, moved, on),
                        mode == Asynchronous && (!moved || on)
                    );
                }
            }
        }
    }

    #[cfg(feature = "legacy-d3d9-coverage-test")]
    #[test]
    fn open_crowds_back_off_only_the_extra_proof_and_a_hit_restarts_it() {
        let mut probes = MobProbes::default();
        let mut tested = Vec::new();
        for i in 0..68 {
            if probes.due(240) {
                tested.push(i);
                probes.record(false);
            }
        }
        assert_eq!(tested, [0, 1, 3, 7, 15, 31, 47, 63]);
        assert_eq!((probes.skipped, probes.skipped_vertices), (60, 14400));
        // The next group behind a wall must still be sampled, even after
        // many failures. Once confirmed, each model needs its own proof.
        let mut first = None;
        for i in 0..68 {
            if probes.due(240) {
                first.get_or_insert(i);
                probes.record(true);
            } else {
                assert!(first.is_none());
            }
        }
        assert_eq!(first, Some(11));
        let mut next_pass = MobProbes::default();
        assert!(next_pass.due(240));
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
