//! Immutable, section-local painter's partitions for the DX9 alpha pass.
//! Cuts never split primitives. Leaves stream tight ranges through the shared quad IB.
use crate::Vertex;
use std::{
    cell::{Ref, RefCell},
    cmp::Ordering,
    ops::Range,
    time::{Duration, Instant},
};

mod clip;
mod reuse;
pub use reuse::AlphaBuilder;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TsMode {
    ViewTrim = 0,
    Spatial,
    Pages,
    // HWVP trials only. All use Spatial's exact cuts and eye traversal.
    Reuse,
    Pack,
    Transfer,
}

impl TsMode {
    pub fn repacks(mode: u8) -> bool {
        mode == Self::Pack as u8 || mode == Self::Transfer as u8
    }

    pub fn replays(mode: u8) -> bool {
        mode == Self::Reuse as u8 || Self::repacks(mode)
    }
}

/// Order counts plane crossings that rebuild ranges. Clip counts all sampled
/// view tests. Prepare includes both and cached order lookups.
#[derive(Default, Clone, Copy)]
pub struct TsTiming {
    pub frames: u64,
    pub pass: Duration,
    pub prepare: Duration,
    pub order: Duration,
    pub clip: Duration,
    pub orders: u64,
    pub clips: u64,
    pub draws: u64,
    pub vertices: u64,
}

const OTHER: u8 = 6;
const MAX_DEPTH: u8 = 3;
// Allow for rounding when the section's vertices are stored relative to its 128-block region.
const MARGIN: f32 = 1.0 / 4096.0;

#[derive(Clone, Copy)]
struct Quad {
    page: usize,
    first: usize,
    face: u8,
    lo: [f32; 3],
    hi: [f32; 3],
}

fn facing(pos: [[f32; 3]; 4], lo: [f32; 3], hi: [f32; 3]) -> u8 {
    for axis in 0..3 {
        if lo[axis] != hi[axis] {
            continue;
        }
        return winding(pos, axis);
    }
    OTHER
}

fn winding(pos: [[f32; 3]; 4], axis: usize) -> u8 {
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let area = |i: usize, j: usize| {
        (pos[i][u] - pos[0][u]) * (pos[j][v] - pos[0][v])
            - (pos[i][v] - pos[0][v]) * (pos[j][u] - pos[0][u])
    };
    let a = area(1, 2);
    let b = area(2, 3);
    if (a > 0.0 || b > 0.0) && a >= 0.0 && b >= 0.0 {
        return axis as u8 * 2;
    }
    if (a < 0.0 || b < 0.0) && a <= 0.0 && b <= 0.0 {
        return axis as u8 * 2 + 1;
    }
    OTHER
}

impl Quad {
    fn new(page: usize, first: usize, quad: &[Vertex; 4]) -> Self {
        let pos = quad.map(|v| v.pos);
        let mut lo = pos[0];
        let mut hi = lo;
        let valid = pos.iter().flatten().all(|x| x.is_finite());
        for p in &pos[1..] {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let face = if valid {
            facing(pos, lo, hi)
        } else {
            lo = [f32::NEG_INFINITY; 3];
            hi = [f32::INFINITY; 3];
            OTHER
        };
        Self {
            page,
            first,
            lo,
            hi,
            face,
        }
    }

    fn level(self) -> f32 {
        if self.face == OTHER {
            0.0
        } else {
            signed(self.face, self.lo)
        }
    }
}

fn signed(face: u8, p: [f32; 3]) -> f32 {
    let value = p[usize::from(face / 2)];
    if face & 1 == 0 { value } else { -value }
}

#[derive(Clone, Copy, PartialEq)]
struct Cut {
    axis: usize,
    plane: f32,
}

impl Cut {
    fn side(self, q: &Quad) -> Option<Ordering> {
        let lo = q.lo[self.axis];
        let hi = q.hi[self.axis];
        if lo == self.plane && hi == self.plane {
            Some(Ordering::Equal)
        } else if hi <= self.plane {
            Some(Ordering::Less)
        } else if lo >= self.plane {
            Some(Ordering::Greater)
        } else {
            None
        }
    }
}

// Test a bounded sample of real surface planes. Prefer cuts that separate many pairs.
// With intersecting models a candidate may cross a quad; leave that case to the leaf.
fn choose_cut(quads: &[Quad]) -> Option<Cut> {
    let first = quads[0];
    if quads
        .iter()
        .all(|q| q.face == first.face && q.page == first.page)
    {
        return None;
    }
    let mut candidates = Vec::with_capacity(12);
    let mut best = None;
    let mut best_score = 0u64;
    for q in quads.iter().step_by(quads.len().div_ceil(12)) {
        if q.face == OTHER {
            continue;
        }
        let axis = usize::from(q.face / 2);
        let cut = Cut {
            axis,
            plane: q.lo[axis],
        };
        if candidates.contains(&cut) {
            continue;
        }
        candidates.push(cut);
        let mut sizes = [0u64; 3];
        let valid = quads.iter().all(|q| {
            let Some(side) = cut.side(q) else {
                return false;
            };
            sizes[(side as i8 + 1) as usize] += 1;
            true
        });
        let [a, b, c] = sizes;
        let score = a * b + a * c + b * c;
        if valid && score > best_score {
            best = Some(cut);
            best_score = score;
        }
    }
    best
}

// Linear in-place partition. Leaf sorting restores original ties by source offset.
fn partition(quads: &mut [Quad], belongs: impl Fn(&Quad) -> bool) -> usize {
    let mut end = 0;
    for i in 0..quads.len() {
        if belongs(&quads[i]) {
            quads.swap(i, end);
            end += 1;
        }
    }
    end
}

fn on_envelope(q: &Quad, bounds: [[f32; 3]; 2]) -> bool {
    q.face != OTHER && {
        let axis = usize::from(q.face / 2);
        let high = usize::from(q.face & 1 == 0);
        q.lo[axis] == bounds[high][axis]
    }
}

fn envelope(quads: &[Quad]) -> Option<[[f32; 3]; 2]> {
    let mut lo = quads[0].lo;
    let mut hi = quads[0].hi;
    for q in &quads[1..] {
        for axis in 0..3 {
            lo[axis] = lo[axis].min(q.lo[axis]);
            hi[axis] = hi[axis].max(q.hi[axis]);
        }
    }
    let bounds = [lo, hi];
    // A single orientation is already a sorted prefix. Peel multiple facing
    // directions together; a camera can't see their front faces on the same ray.
    let mut axes = 0u8;
    for q in quads {
        if on_envelope(q, bounds) {
            axes |= 1 << (q.face / 2);
            if axes.count_ones() >= 2 {
                return Some(bounds);
            }
        }
    }
    None
}

enum Node {
    Leaf(Range<usize>),
    Split { cut: Cut, children: [usize; 3] },
    Shell { inside: usize, surface: usize },
}

struct Run {
    page: usize,
    face: u8,
    first: u32,
    levels: Range<usize>,
}
struct Level {
    plane: f32,
    end: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct AlphaDraw {
    pub page: usize,
    pub first: u32,
    pub count: u32,
}

/// A section either borrows its ordered ranges or uses the renderer's single
/// scratch buffer for the current frustum. No clipped ranges survive a draw.
pub enum AlphaDraws<'a> {
    Ordered(Ref<'a, [AlphaDraw]>),
    Trimmed(&'a [AlphaDraw]),
}

impl std::ops::Deref for AlphaDraws<'_> {
    type Target = [AlphaDraw];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Ordered(draws) => draws,
            Self::Trimmed(draws) => draws,
        }
    }
}

#[derive(Default)]
pub struct AlphaPlan {
    replay: Option<Box<reuse::Replay>>,
    view_clip: Option<Box<clip::ViewClip>>,
    pub build_times: Option<[Duration; 2]>,
    nodes: Vec<Node>,
    runs: Vec<Run>,
    levels: Vec<Level>,
    cache: RefCell<DrawCache>,
}

#[derive(Default)]
struct DrawCache {
    eye: Option<[f32; 3]>,
    lo: [f32; 3],
    hi: [f32; 3],
    draws: Vec<AlphaDraw>,
    last_run_end: Option<u32>,
    contiguous: bool,
}
impl DrawCache {
    fn includes(&self, eye: [f32; 3]) -> bool {
        self.eye == Some(eye)
            || self.eye.is_some() && (0..3).all(|i| self.lo[i] < eye[i] && eye[i] < self.hi[i])
    }
    fn bound(&mut self, axis: usize, plane: f32, lower: bool) {
        if lower {
            self.lo[axis] = self.lo[axis].max(plane);
        } else {
            self.hi[axis] = self.hi[axis].min(plane);
        }
    }
}
impl AlphaPlan {
    pub fn build(pages: &[Vec<Vertex>], vertices: &mut Vec<Vertex>) -> Result<Self, String> {
        Self::build_in(pages, vertices, &mut Vec::new())
    }

    fn build_in(
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
        quads: &mut Vec<Quad>,
    ) -> Result<Self, String> {
        quads.clear();
        let mut used = pages.iter().enumerate().filter(|(_, v)| !v.is_empty());
        if let Some((page, input)) = used.next()
            && used.next().is_none()
            && let Some(plan) = Self::sheet(page, input, vertices)
        {
            return Ok(plan);
        }
        let mut end = vertices.len();
        for (page, input) in pages.iter().enumerate() {
            let (parts, tail) = input.as_chunks::<4>();
            end = end
                .checked_add(input.len())
                .ok_or("DX9 alpha vertex overflow")?;
            if !tail.is_empty() || !vertices.len().is_multiple_of(4) || end > u32::MAX as usize {
                return Err("DX9 alpha requires bounded complete quads".into());
            }
            quads.extend(
                parts
                    .iter()
                    .enumerate()
                    .map(|(i, q)| Quad::new(page, i * 4, q)),
            );
        }
        let mut plan = Self::default();
        if !quads.is_empty() {
            plan.build_node(quads, MAX_DEPTH, pages, vertices);
        }
        Ok(plan)
    }

    // Open water often consists entirely of one horizontal sheet, including its
    // reversed underwater faces. Stream it directly without building or sorting
    // a descriptor per quad. The signs are only needed for a two-sided sheet.
    fn sheet(page: usize, input: &[Vertex], vertices: &mut Vec<Vertex>) -> Option<Self> {
        let (quads, tail) = input.as_chunks::<4>();
        if !tail.is_empty()
            || !vertices.len().is_multiple_of(4)
            || vertices.len().checked_add(input.len())? > u32::MAX as usize
        {
            return None;
        }
        let first = Quad::new(page, 0, quads.first()?);
        if first.face == OTHER {
            return None;
        }
        let axis = usize::from(first.face / 2);
        let plane = first.lo[axis];
        let mut opposite = Vec::new();
        for (i, q) in quads.iter().enumerate() {
            let pos = q.map(|v| v.pos);
            if pos
                .iter()
                .any(|p| p[axis] != plane || !p.iter().all(|x| x.is_finite()))
            {
                return None;
            }
            let face = winding(pos, axis);
            if face == OTHER {
                return None;
            }
            if face != first.face {
                opposite.push(i);
            }
        }
        let mut plan = Self::default();
        let mut run = |first_vertex: u32, end: u32, face: u8| {
            let l = plan.levels.len();
            plan.levels.push(Level {
                plane: signed(face, first.lo),
                end,
            });
            plan.runs.push(Run {
                page,
                face,
                first: first_vertex,
                levels: l..l + 1,
            });
        };
        let start = vertices.len() as u32;
        if opposite.is_empty() {
            vertices.extend_from_slice(input);
            run(start, vertices.len() as u32, first.face);
        } else {
            let mut begin = 0;
            for &i in &opposite {
                vertices.extend_from_slice(&input[begin..i * 4]);
                begin = (i + 1) * 4;
            }
            vertices.extend_from_slice(&input[begin..]);
            let mid = vertices.len() as u32;
            run(start, mid, first.face);
            for i in opposite {
                vertices.extend_from_slice(&quads[i]);
            }
            run(mid, vertices.len() as u32, first.face ^ 1);
        }
        plan.nodes.push(Node::Leaf(0..plan.runs.len()));
        Some(plan)
    }

    fn build_node(
        &mut self,
        quads: &mut [Quad],
        depth: u8,
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
    ) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node::Leaf(0..0));
        if quads.is_empty() {
            return index;
        }
        // Outward-facing support planes of the AABB can only be the nearest
        // hit along a ray. Draw their contents first, then batch the faces of
        // the convex envelope by material, independent of the eye.
        if depth > 0
            && (quads.len() <= 16 || quads.iter().any(|q| q.page != quads[0].page))
            && let Some(bounds) = envelope(quads)
        {
            let inside_count = partition(quads, |q| !on_envelope(q, bounds));
            let (inside, surface) = quads.split_at_mut(inside_count);
            let inner = self.build_node(inside, depth - 1, pages, vertices);
            let shell = self.build_surface(surface, pages, vertices);
            self.nodes[index] = Node::Shell {
                inside: inner,
                surface: shell,
            };
        } else if depth > 0
            && let Some(cut) = choose_cut(quads)
        {
            let lower = partition(quads, |q| {
                q.hi[cut.axis] <= cut.plane && q.lo[cut.axis] < cut.plane
            });
            let (low, rest) = quads.split_at_mut(lower);
            let middle = partition(rest, |q| q.hi[cut.axis] == cut.plane);
            let (on, high) = rest.split_at_mut(middle);
            let children = [
                self.build_node(low, depth - 1, pages, vertices),
                self.build_node(on, 0, pages, vertices),
                self.build_node(high, depth - 1, pages, vertices),
            ];
            self.nodes[index] = Node::Split { cut, children };
        } else {
            // For parallel faces of one winding the far-to-near order is fixed for
            // every eye that sees them. Preserve authored order for coplanar ties.
            quads.sort_unstable_by(|a, b| {
                a.face
                    .cmp(&b.face)
                    .then_with(|| a.level().total_cmp(&b.level()))
                    .then(a.page.cmp(&b.page))
                    .then(a.first.cmp(&b.first))
            });
            // Custom atlases may alternate a different texture at every plane.
            // Bound page switches in a leaf even when this sacrifices inter-page order.
            let same_stream = |a: &Quad, b: &Quad| a.face == b.face && a.page == b.page;
            let stream_limit = 16.max(pages.len().saturating_mul(2));
            if quads.chunk_by(same_stream).nth(stream_limit).is_some() {
                quads.sort_unstable_by(|a, b| {
                    (a.page, a.face)
                        .cmp(&(b.page, b.face))
                        .then_with(|| a.level().total_cmp(&b.level()))
                        .then(a.first.cmp(&b.first))
                });
            }
            let start = self.runs.len();
            for group in quads.chunk_by(same_stream) {
                let first = vertices.len() as u32;
                let levels = self.levels.len();
                for layer in group.chunk_by(|a, b| a.level() == b.level()) {
                    for q in layer {
                        vertices.extend_from_slice(&pages[q.page][q.first..q.first + 4]);
                    }
                    self.levels.push(Level {
                        plane: layer[0].level(),
                        end: vertices.len() as u32,
                    });
                }
                self.runs.push(Run {
                    page: group[0].page,
                    face: group[0].face,
                    first,
                    levels: levels..self.levels.len(),
                });
            }
            self.nodes[index] = Node::Leaf(start..self.runs.len());
        }
        index
    }

    fn build_surface(
        &mut self,
        quads: &mut [Quad],
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
    ) -> usize {
        quads.sort_unstable_by_key(|q| (q.page, q.face, q.first));
        // For a handful of faces the HAL cull is cheaper than a draw for
        // each direction. Larger surfaces keep their plane rejection.
        for page in quads.chunk_by_mut(|a, b| a.page == b.page) {
            if page.len() <= 16 && page.iter().any(|q| q.face != page[0].face) {
                for q in page {
                    q.face = OTHER;
                }
            }
        }
        self.build_node(quads, 0, pages, vertices)
    }

    /// Index the exact TS1 output, before translation into the shared region VB.
    pub fn build_for_view(
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
    ) -> Result<Self, String> {
        Self::build_measured(pages, vertices, true, false)
    }

    pub fn build_measured(
        pages: &[Vec<Vertex>],
        vertices: &mut Vec<Vertex>,
        trim: bool,
        profile: bool,
    ) -> Result<Self, String> {
        let first = vertices.len();
        let start = profile.then(Instant::now);
        let mut plan = Self::build(pages, vertices)?;
        let packed = start.map(|_| Instant::now());
        if trim {
            plan.view_clip = clip::ViewClip::new(first as u32, &vertices[first..]);
        }
        if let (Some(start), Some(packed)) = (start, packed) {
            plan.build_times = Some([
                packed - start,
                if trim {
                    packed.elapsed()
                } else {
                    Duration::ZERO
                },
            ]);
        }
        Ok(plan)
    }

    pub fn draws_for_view<'a>(
        &'a self,
        eye: [f32; 3],
        scratch: &'a mut Vec<AlphaDraw>,
        outside: impl FnMut([glam::Vec3; 2]) -> bool,
    ) -> AlphaDraws<'a> {
        let ordered = self.draws(eye);
        if let Some(clip) = &self.view_clip {
            clip.trim(&ordered, scratch, outside);
            AlphaDraws::Trimmed(scratch)
        } else {
            AlphaDraws::Ordered(ordered)
        }
    }

    pub fn clip_bytes(&self) -> usize {
        self.view_clip.as_ref().map_or(0, |clip| clip.bytes())
    }

    pub fn sampled_draws<'a>(
        &'a self,
        eye: [f32; 3],
        scratch: &'a mut Vec<AlphaDraw>,
        outside: impl FnMut([glam::Vec3; 2]) -> bool,
        timing: &mut TsTiming,
    ) -> AlphaDraws<'a> {
        let start = Instant::now();
        let ordered = self.draws_with(eye, |cache| {
            let t = Instant::now();
            self.reorder(eye, cache);
            timing.order += t.elapsed();
            timing.orders += 1;
        });
        let result = if let Some(clip) = &self.view_clip {
            let t = Instant::now();
            clip.trim(&ordered, scratch, outside);
            timing.clip += t.elapsed();
            timing.clips += 1;
            AlphaDraws::Trimmed(scratch)
        } else {
            AlphaDraws::Ordered(ordered)
        };
        timing.prepare += start.elapsed();
        result
    }

    pub fn bytes(&self) -> usize {
        self.clip_bytes()
            + self.replay_bytes()
            + self.nodes.capacity() * size_of::<Node>()
            + self.runs.capacity() * size_of::<Run>()
            + self.levels.capacity() * size_of::<Level>()
            + self.cache.borrow().draws.capacity() * size_of::<AlphaDraw>()
    }

    pub fn draws(&self, eye: [f32; 3]) -> Ref<'_, [AlphaDraw]> {
        self.draws_with(eye, |cache| self.reorder(eye, cache))
    }

    fn draws_with(
        &self,
        eye: [f32; 3],
        rebuild: impl FnOnce(&mut DrawCache),
    ) -> Ref<'_, [AlphaDraw]> {
        {
            let mut cache = self.cache.borrow_mut();
            if !cache.includes(eye) {
                rebuild(&mut cache);
            }
        }
        Ref::map(self.cache.borrow(), |cache| cache.draws.as_slice())
    }

    fn reorder(&self, eye: [f32; 3], cache: &mut DrawCache) {
        cache.draws.clear();
        cache.last_run_end = None;
        cache.contiguous = false;
        cache.eye = Some(eye);
        cache.lo = [f32::NEG_INFINITY; 3];
        cache.hi = [f32::INFINITY; 3];
        if !self.nodes.is_empty() {
            self.visit(0, eye, cache);
        }
    }

    fn visit(&self, node: usize, eye: [f32; 3], out: &mut DrawCache) {
        match &self.nodes[node] {
            Node::Shell { inside, surface } => {
                self.visit(*inside, eye, out);
                self.visit(*surface, eye, out);
            }
            Node::Split {
                cut,
                children: [low, on, high],
            } => {
                out.bound(cut.axis, cut.plane, eye[cut.axis] >= cut.plane);
                let (far, near) = if eye[cut.axis] >= cut.plane {
                    (low, high)
                } else {
                    (high, low)
                };
                self.visit(*far, eye, out);
                self.visit(*on, eye, out);
                self.visit(*near, eye, out);
            }
            Node::Leaf(runs) => {
                for run in &self.runs[runs.clone()] {
                    let levels = &self.levels[run.levels.clone()];
                    let visible = if run.face == OTHER {
                        levels.len()
                    } else {
                        let threshold = signed(run.face, eye);
                        let n = levels.partition_point(|l| l.plane - MARGIN <= threshold);
                        let positive = run.face & 1 == 0;
                        let mut bound = |l: &Level, seen: bool| {
                            let plane = l.plane - MARGIN;
                            out.bound(
                                usize::from(run.face / 2),
                                if positive { plane } else { -plane },
                                seen == positive,
                            );
                        };
                        if n > 0 {
                            bound(&levels[n - 1], true);
                        }
                        if let Some(next) = levels.get(n) {
                            bound(next, false);
                        }
                        n
                    };
                    // Across consecutive source runs every skipped vertex is
                    // back-facing. Let the HAL discard very small holes when
                    // bridging them saves a call; a traversal jump breaks the proof.
                    out.contiguous &= out.last_run_end == Some(run.first);
                    out.last_run_end = Some(levels.last().unwrap().end);
                    if visible == 0 {
                        continue;
                    }
                    let end = levels[visible - 1].end;
                    if let Some(last) = out.draws.last_mut()
                        && last.page == run.page
                        && run
                            .first
                            .checked_sub(last.first + last.count)
                            .is_some_and(|gap| gap == 0 || out.contiguous && gap <= 32)
                    {
                        last.count = end - last.first;
                    } else {
                        out.draws.push(AlphaDraw {
                            page: run.page,
                            first: run.first,
                            count: end - run.first,
                        });
                    }
                    out.contiguous = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
