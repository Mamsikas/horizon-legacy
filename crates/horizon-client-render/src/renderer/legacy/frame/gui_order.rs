//! Keep a run's painter order except for strictly separated polygons. When
//! two pages overlap in one icon, later independent icons can still share
//! their draws. A flush drains `open`, so no search crosses a state barrier.
use super::{Batch, GuiBatches, atlas, dx};

const LOOKBACK: usize = 16;
const MAX_CROSSED_VERTICES: usize = 64 * 3;

// Each GUI unit covers at least one display pixel. Require a full unit of
// separation to allow for subpixel snapping in either projection path.
fn bounds(poly: &[dx::Vertex]) -> Option<[f32; 4]> {
    let mut rect = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for v in poly {
        let [x, y, _] = v.pos;
        if !(x.abs() <= 16384. && y.abs() <= 16384.) {
            return None;
        }
        rect[0] = rect[0].min(x);
        rect[1] = rect[1].min(y);
        rect[2] = rect[2].max(x);
        rect[3] = rect[3].max(y);
    }
    Some(rect)
}

fn can_cross(poly: &[dx::Vertex], intervening: &[Batch]) -> bool {
    let Some([l, t, r, b]) = bounds(poly) else {
        return false;
    };
    let mut left = MAX_CROSSED_VERTICES;
    for batch in intervening.iter().rev() {
        let Some(remaining) = left.checked_sub(batch.vertices.len()) else {
            return false;
        };
        left = remaining;
        // Check each triangle separately. One large bounding box around a
        // batch can include the empty space between unrelated HUD elements.
        for tri in batch.vertices.chunks_exact(3) {
            let Some([x0, y0, x1, y1]) = bounds(tri) else {
                return false;
            };
            if !(r + 1. < x0 || x1 + 1. < l || b + 1. < y0 || y1 + 1. < t) {
                return false;
            }
        }
    }
    true
}

impl GuiBatches {
    pub(super) fn push_ordered(&mut self, page: usize, poly: &[dx::Vertex]) {
        let n = self.open.len();
        // Only the most recent draw on this page is eligible. Appending to
        // it preserves the relative order of all primitives on the page.
        if let Some(distance) = self
            .open
            .iter()
            .rev()
            .take(LOOKBACK)
            .position(|b| b.page == page)
        {
            let at = n - 1 - distance;
            if distance == 0 || can_cross(poly, &self.open[at + 1..]) {
                atlas::triangles(poly, &mut self.open[at].vertices);
                return;
            }
        }

        let mut vertices = self.pool.pop().unwrap_or_default();
        atlas::triangles(poly, &mut vertices);
        self.open.push(Batch {
            page,
            state: self.state,
            vertices,
            beam_v: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle(x: f32, id: u32) -> [dx::Vertex; 3] {
        [[x, 0.], [x + 8., 0.], [x, 8.]].map(|[x, y]| dx::Vertex {
            pos: [x, y, 0.],
            color: id,
            uv: [0.; 2],
            light: [0.; 2],
        })
    }

    #[test]
    fn adjacent_icons_share_draws_while_overlapping_layers_keep_their_order() {
        let mut batches = GuiBatches::new(Default::default());
        for i in 0..12 {
            let x = 12. * i as f32;
            batches.push_ordered(1, &triangle(x, 2 * i));
            batches.push_ordered(2, &triangle(x, 2 * i + 1));
        }
        assert_eq!(batches.open.len(), 2);
        for (layer, batch) in batches.open.iter().enumerate() {
            assert_eq!(batch.page, layer + 1);
            let ids: Vec<_> = batch.vertices.chunks_exact(3).map(|v| v[0].color).collect();
            assert_eq!(
                ids,
                (0..12).map(|i| 2 * i + layer as u32).collect::<Vec<_>>()
            );
        }

        // A new layer over the first icon cannot cross page 2.
        batches.push_ordered(1, &triangle(1., 24));
        batches.push_ordered(3, &triangle(400., 25));
        batches.push_ordered(1, &triangle(1., 26));
        assert_eq!(batches.open.len(), 4);
        assert_eq!(batches.open[2].vertices[3].color, 26);
        batches.flush();
        batches.begin(Default::default());
        batches.push_ordered(1, &triangle(500., 27));
        assert_eq!(batches.ready.len(), 4);
        assert_eq!(batches.open.len(), 1);
    }

    #[test]
    fn uncertain_coverage_and_large_searches_stay_in_source_order() {
        for x in [8., 8.5, f32::NAN] {
            let mut batches = GuiBatches::new(Default::default());
            batches.push_ordered(1, &triangle(20., 0));
            batches.push_ordered(2, &triangle(x, 1));
            batches.push_ordered(1, &triangle(0., 2));
            assert_eq!(batches.open.len(), 3);
        }
        let mut batches = GuiBatches::new(Default::default());
        for page in 0..=LOOKBACK {
            batches.push_ordered(page, &triangle(20., 0));
        }
        batches.push_ordered(0, &triangle(0., 1));
        assert_eq!(batches.open.len(), LOOKBACK + 2);

        let mut batches = GuiBatches::new(Default::default());
        batches.push_ordered(1, &triangle(0., 0));
        for _ in 0..=MAX_CROSSED_VERTICES / 3 {
            batches.push_ordered(2, &triangle(20., 1));
        }
        batches.push_ordered(1, &triangle(0., 2));
        assert_eq!(batches.open.len(), 3);
    }
}
