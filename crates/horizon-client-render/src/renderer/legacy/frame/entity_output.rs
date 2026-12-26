//! CPU-side destinations for the three ordered dynamic entity draw lists.
use super::*;

#[derive(Default)]
pub(in crate::renderer::legacy) struct EntityScratch {
    pub(super) lists: [Vec<Batch>; 3],
}

impl EntityScratch {
    pub(in crate::renderer::legacy) fn bytes(&self) -> usize {
        self.lists
            .iter()
            .map(|list| {
                list.capacity() * size_of::<Batch>()
                    + list
                        .iter()
                        .map(|batch| batch.vertices.capacity() * size_of::<dx::Vertex>())
                        .sum::<usize>()
            })
            .sum()
    }

    pub(super) fn retain(&mut self, lists: [Vec<Batch>; 3]) {
        // Keep a typical base pass. An unusually large scene is still
        // drawn in full and its temporary storage is released after submission.
        self.lists = lists;
        if self.bytes() > 2 << 20 {
            *self = Self::default();
        }
    }
}

// Only enabled on the regular pixel list in phase zero. A binary mob
// sample can still use alpha blending, and Dual is valid for every face.
// Downgrade a mixed draw to the common state without reordering vertices.
struct MobJoins {
    previous: (Blend, dx::FogProgram),
    mixed_fog: bool,
    joins: usize,
    rechecked: usize,
}

impl MobJoins {
    fn append(&mut self, last: &mut Batch, page: usize, state: DrawState) -> bool {
        use dx::FogProgram::{Dual, Unfogged};
        if last.page != page || last.beam_v.is_some() {
            return false;
        }
        let input = (state.blend, state.fog_program);
        // Only the two specialisations may differ. Match all remaining
        // fields even when a previous join already relaxed the draw state.
        let same = DrawState {
            blend: last.state.blend,
            fog_program: last.state.fog_program,
            ..state
        };
        if last.state != same {
            return false;
        }
        if input != self.previous {
            if !matches!(state.blend, Blend::Opaque | Blend::Alpha)
                || !matches!(last.state.blend, Blend::Opaque | Blend::Alpha)
                || !matches!(state.fog_program, Dual | Unfogged)
                || !matches!(last.state.fog_program, Dual | Unfogged)
                || !state.alpha_test
                || !state.depth_test
                || !state.depth_write
                || !state.lightmap
                || state.hurt_overlay.is_some()
                || state.glint != 0
                || (last.state.fog_program != state.fog_program && state.fog.is_none())
            {
                return false;
            }
            if state.blend == Blend::Alpha {
                last.state.blend = Blend::Alpha;
            }
            if state.fog_program != last.state.fog_program {
                last.state.fog_program = Dual;
                self.mixed_fog = true;
            }
            // Count transitions between original inputs, even if the
            // combined draw already has the requested common state.
            self.joins += 1;
            self.previous = input;
        }
        true
    }

    fn close(&mut self, batch: &mut Batch) {
        if !std::mem::take(&mut self.mixed_fog) {
            return;
        }
        // A constituent was already Unfogged, so the device has that
        // shader. Recheck only mixed draws, on final post-atlas positions.
        let Some(fog) = batch.state.fog else { return };
        self.rechecked += 1;
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for v in &batch.vertices {
            let p = Vec3::from_array(v.pos);
            if !p.is_finite() {
                return;
            }
            lo = lo.min(p);
            hi = hi.max(p);
        }
        if fog.program([lo.to_array(), hi.to_array()]) == dx::FogProgram::Unfogged {
            batch.state.fog_program = dx::FogProgram::Unfogged;
        }
    }
}

pub(super) struct Output {
    list: Vec<Batch>,
    used: usize,
    barrier: bool,
    mob: Option<MobJoins>,
}

impl Output {
    pub(super) fn new(list: Vec<Batch>) -> Self {
        Self {
            list,
            used: 0,
            barrier: false,
            mob: None,
        }
    }

    pub(super) fn join_mob_states(&mut self) {
        debug_assert_eq!(self.used, 0);
        self.mob = Some(MobJoins {
            previous: (Blend::Alpha, dx::FogProgram::Dual),
            mixed_fog: false,
            joins: 0,
            rechecked: 0,
        });
    }

    pub(super) fn finish_mob_states(&mut self) -> (usize, usize) {
        let Some(mut mob) = self.mob.take() else {
            return (0, 0);
        };
        if self.used != 0 {
            mob.close(&mut self.list[self.used - 1]);
        }
        (mob.joins, mob.rechecked)
    }

    fn start(&mut self, page: usize, state: DrawState, beam_v: Option<[f32; 2]>) -> &mut Batch {
        if let Some(mob) = &mut self.mob {
            if self.used != 0 {
                mob.close(&mut self.list[self.used - 1]);
            }
            mob.previous = (state.blend, state.fog_program);
        }
        if self.used == self.list.len() {
            self.list.push(Batch {
                page,
                state,
                vertices: Vec::new(),
                beam_v,
            });
        } else {
            let slot = &mut self.list[self.used];
            slot.vertices.clear();
            slot.page = page;
            slot.state = state;
            slot.beam_v = beam_v;
        }
        let batch = &mut self.list[self.used];
        self.used += 1;
        self.barrier = false;
        batch
    }

    // A resident draw will appear between these two dynamic runs.
    pub(super) fn boundary(&mut self) -> usize {
        self.barrier = true;
        self.used
    }

    pub(super) fn material(&mut self, page: usize, state: DrawState) -> &mut Batch {
        if !self.barrier && self.used != 0 {
            let last = &mut self.list[self.used - 1];
            let reuse = match &mut self.mob {
                Some(mob) => mob.append(last, page, state),
                None => last.continues(page, state),
            };
            if reuse {
                return &mut self.list[self.used - 1];
            }
        }
        self.start(page, state, None)
    }

    pub(super) fn quad(&mut self, page: usize, state: DrawState, poly: &[dx::Vertex]) {
        atlas::quads(poly, &mut self.material(page, state).vertices);
    }

    pub(super) fn beam(&mut self, state: DrawState, bounds: [f32; 2], quad: &[dx::Vertex; 4]) {
        self.start(0, state, Some(bounds))
            .vertices
            .extend_from_slice(quad);
    }

    pub(super) fn finish(mut self) -> Vec<Batch> {
        self.list.truncate(self.used);
        self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary(blend: Blend, fog_program: dx::FogProgram) -> DrawState {
        DrawState {
            blend,
            fog_program,
            fog: Some(dx::Fog {
                color: [1.; 4],
                environment: [8., 16.],
                distance: [10., 20.],
            }),
            alpha_ref: 25,
            cull: false,
            mipmaps: false,
            ..Default::default()
        }
    }

    fn quad(z: f32) -> [dx::Vertex; 4] {
        [dx::Vertex {
            pos: [0., 0., z],
            color: u32::MAX,
            uv: [0.; 2],
            light: [0.; 2],
        }; 4]
    }

    #[test]
    fn joined_materials_count_source_transitions_and_preserve_order() {
        use dx::FogProgram::{Dual, Unfogged};
        let base = ordinary(Blend::Alpha, Dual);
        let fast = ordinary(Blend::Opaque, Unfogged);
        for enabled in [false, true] {
            let mut out = Output::new(Vec::new());
            if enabled {
                out.join_mob_states();
            }
            for (i, state) in [base, fast, fast, base, fast].into_iter().enumerate() {
                out.quad(0, state, &quad(i as f32));
            }
            let counts = out.finish_mob_states();
            let draws = out.finish();
            if enabled {
                assert_eq!(counts, (3, 1));
                assert_eq!(draws.len(), 1);
                assert_eq!(draws[0].state, ordinary(Blend::Alpha, Unfogged));
            } else {
                assert_eq!(counts, (0, 0));
                assert_eq!(draws.len(), 4);
                assert_eq!(draws[0].state, base);
                assert_eq!(draws[1].state, fast);
            }
            let z: Vec<_> = draws
                .iter()
                .flat_map(|b| b.vertices.chunks_exact(4).map(|q| q[0].pos[2]))
                .collect();
            assert_eq!(z, [0., 1., 2., 3., 4.]);
        }
    }

    #[test]
    fn only_mixed_fog_draws_recheck_their_complete_bounds() {
        use dx::FogProgram::{Dual, Unfogged};
        let full = ordinary(Blend::Opaque, Dual);
        let plain = ordinary(Blend::Opaque, Unfogged);
        let mut out = Output::new(Vec::new());
        out.join_mob_states();
        for (page, z) in [(0, 2.), (1, 12.), (2, f32::NAN)] {
            out.quad(page, plain, &quad(1.));
            out.quad(page, full, &quad(z));
        }
        // A blend-only join does not turn a Dual draw into Unfogged.
        out.quad(3, full, &quad(2.));
        out.quad(3, ordinary(Blend::Alpha, Dual), &quad(3.));
        assert_eq!(out.finish_mob_states(), (4, 3));
        let draws = out.finish();
        assert_eq!(draws.len(), 4);
        assert_eq!(draws[0].state, plain);
        assert_eq!(draws[1].state, full);
        assert_eq!(draws[2].state, full);
        assert_eq!(draws[3].state, ordinary(Blend::Alpha, Dual));
    }

    #[test]
    fn joins_stop_at_resident_boundaries_beams_pages_and_other_states() {
        use dx::FogProgram::{Dual, Unfogged};
        let base = ordinary(Blend::Alpha, Dual);
        let fast = ordinary(Blend::Opaque, Unfogged);
        let mut out = Output::new(Vec::new());
        out.join_mob_states();
        out.quad(1, fast, &quad(1.));
        out.quad(0, base, &quad(1.));
        assert_eq!(out.boundary(), 2);
        out.quad(0, fast, &quad(1.));
        out.beam(base, [0., 0.5], &quad(1.));
        out.quad(0, fast, &quad(1.));
        for state in [
            DrawState {
                alpha_ref: 127,
                ..base
            },
            DrawState {
                alpha_test: false,
                ..base
            },
            DrawState {
                fog_program: dx::FogProgram::Environment,
                ..base
            },
            DrawState {
                blend: Blend::Additive,
                ..base
            },
            DrawState {
                hurt_overlay: Some(42),
                ..base
            },
        ] {
            out.quad(0, state, &quad(1.));
            out.quad(0, fast, &quad(1.));
        }
        assert_eq!(out.finish_mob_states(), (0, 0));
        assert_eq!(out.finish().len(), 15);
    }

    #[test]
    fn inserted_buffer_splits_even_equal_materials() {
        let mut out = Output::new(Vec::new());
        assert_eq!(out.boundary(), 0);
        out.material(1, DrawState::default());
        assert_eq!(out.boundary(), 1);
        out.material(1, DrawState::default());
        out.material(1, DrawState::default());
        assert_eq!(out.finish().len(), 2);
    }

    #[test]
    fn reused_lists_emit_only_current_vertices_and_materials() {
        let state = DrawState::default();
        let foil = DrawState { glint: 1, ..state };
        let points = [0, 1, 2, 3, 4].map(|i| dx::Vertex {
            pos: [i as f32, -0., 2.],
            color: i,
            uv: [0., i as f32],
            light: [0.5, 1.],
        });
        let quad: &[dx::Vertex; 4] = points[..4].try_into().unwrap();
        let mut old = Output::new(Vec::new());
        for page in 0..6 {
            for _ in 0..4 {
                old.quad(page, foil, &points);
            }
        }
        let mut scratch = EntityScratch::default();
        scratch.retain([old.finish(), Vec::new(), Vec::new()]);
        let first_buffer = scratch.lists[0][0].vertices.as_ptr();

        let [prev, _, _] = std::mem::take(&mut scratch.lists);
        let mut out = Output::new(prev);
        let mut expected = Vec::new();
        for (page, state, polygon) in [
            (5, state, &points[..]),
            (5, state, &points[1..]),
            (5, foil, &points[..3]),
        ] {
            out.quad(page, state, polygon);
            batch(&mut expected, page, state, polygon, false);
        }
        out.beam(state, [0.25, 0.5], quad);
        expected.push(Batch {
            page: 0,
            state,
            beam_v: Some([0.25, 0.5]),
            vertices: quad.to_vec(),
        });
        // A following ordinary range on the same page cannot merge into the beam.
        out.quad(0, state, quad);
        batch(&mut expected, 0, state, quad, false);
        let actual = out.finish();
        assert_eq!(actual[0].vertices.as_ptr(), first_buffer);
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(&expected) {
            assert_eq!((a.page, a.state, a.beam_v), (b.page, b.state, b.beam_v));
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&a.vertices),
                bytemuck::cast_slice::<_, u8>(&b.vertices)
            );
        }
        assert!(Output::new(actual).finish().is_empty());

        let mut large = Output::new(Vec::new());
        large
            .material(0, state)
            .vertices
            .reserve((2 << 20) / size_of::<dx::Vertex>());
        scratch.retain([large.finish(), Vec::new(), Vec::new()]);
        assert_eq!(scratch.bytes(), 0);
    }
}
