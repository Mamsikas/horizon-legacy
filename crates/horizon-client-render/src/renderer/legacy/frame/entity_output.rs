//! CPU-side destinations for the three ordered dynamic entity draw lists.
use super::*;

#[derive(Default)]
pub(in crate::renderer::legacy) struct EntityScratch {
    pub(super) lists: [Vec<Batch>; 3],
}

impl EntityScratch {
    #[cfg(feature = "legacy-d3d9-dev")]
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

    #[cfg(feature = "legacy-d3d9-dev")]
    pub(super) fn retain(&mut self, lists: [Vec<Batch>; 3]) {
        // Keep a typical SWVP base pass. An unusually large scene is still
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
    #[cfg(feature = "legacy-d3d9-dev")]
    initial_capacity: usize,
    #[cfg(feature = "legacy-d3d9-dev")]
    counts: [u64; 3],
}

impl Output {
    pub(super) fn new(list: Vec<Batch>) -> Self {
        Self {
            list,
            used: 0,
            #[cfg(feature = "legacy-d3d9-dev")]
            initial_capacity: 0,
            #[cfg(feature = "legacy-d3d9-dev")]
            counts: [0; 3],
        }
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    fn count_last(&mut self) {
        if self.used == 0 {
            return;
        }
        let len = self.list[self.used - 1].vertices.len();
        self.counts[0] += len as u64;
        if len <= self.initial_capacity {
            self.counts[1] += len as u64;
        } else {
            self.counts[2] += 1;
        }
    }

    fn start(&mut self, page: usize, state: DrawState, beam_v: Option<[f32; 2]>) -> &mut Batch {
        #[cfg(feature = "legacy-d3d9-dev")]
        self.count_last();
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
        #[cfg(feature = "legacy-d3d9-dev")]
        {
            self.initial_capacity = batch.vertices.capacity();
        }
        self.used += 1;
        batch
    }

    pub(super) fn material(&mut self, page: usize, state: DrawState) -> &mut Batch {
        if self.used != 0 && self.list[self.used - 1].continues(page, state) {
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

    pub(super) fn finish(
        mut self,
        #[cfg(feature = "legacy-d3d9-dev")] totals: &mut [u64; 3],
    ) -> Vec<Batch> {
        #[cfg(feature = "legacy-d3d9-dev")]
        {
            self.count_last();
            for (sum, count) in totals.iter_mut().zip(self.counts) {
                *sum += count;
            }
        }
        self.list.truncate(self.used);
        self.list
    }
}

#[cfg(feature = "legacy-d3d9-dev")]
pub(super) fn record(counts: [u64; 3]) {
    use horizon_perf_format::{Counter, counter};
    static COUNTERS: std::sync::OnceLock<[Counter; 3]> = std::sync::OnceLock::new();
    let counters = COUNTERS.get_or_init(|| {
        [
            "dx9.entity.output_vertices",
            "dx9.entity.output_fit_vertices",
            "dx9.entity.output_grown_ranges",
        ]
        .map(|name| counter(name, &[]))
    });
    for (counter, value) in counters.iter().zip(counts) {
        counter.add(value);
    }
}

#[cfg(all(test, feature = "legacy-d3d9-dev"))]
mod tests {
    use super::*;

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
        let mut counts = [0; 3];
        let mut scratch = EntityScratch::default();
        scratch.retain([old.finish(&mut counts), Vec::new(), Vec::new()]);
        assert_eq!(counts, [6 * 4 * 12, 0, 6]);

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
        let mut counts = [0; 3];
        let actual = out.finish(&mut counts);
        assert_eq!(counts, [28, 28, 0]);
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(&expected) {
            assert_eq!((a.page, a.state, a.beam_v), (b.page, b.state, b.beam_v));
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&a.vertices),
                bytemuck::cast_slice::<_, u8>(&b.vertices)
            );
        }
        assert!(Output::new(actual).finish(&mut [0; 3]).is_empty());

        let mut large = Output::new(Vec::new());
        large
            .material(0, state)
            .vertices
            .reserve((2 << 20) / size_of::<dx::Vertex>());
        scratch.retain([large.finish(&mut counts), Vec::new(), Vec::new()]);
        assert_eq!(scratch.bytes(), 0);
    }
}
