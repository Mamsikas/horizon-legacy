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

pub(super) struct Output {
    list: Vec<Batch>,
    used: usize,
    barrier: bool,
}

impl Output {
    pub(super) fn new(list: Vec<Batch>) -> Self {
        Self {
            list,
            used: 0,
            barrier: false,
        }
    }

    fn start(&mut self, page: usize, state: DrawState, beam_v: Option<[f32; 2]>) -> &mut Batch {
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
        if !self.barrier && self.used != 0 && self.list[self.used - 1].continues(page, state) {
            return &mut self.list[self.used - 1];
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
