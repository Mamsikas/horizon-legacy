//! Geometry in camera-relative blocks. Cloud cells are 12 x 4 x 12.
//! The mask and its padded bit rows are independent of the view and lighting.
use super::{Frustum, dx};
use crate::clouds::{CLOUD_HEIGHT, Input, drift};
use glam::{Vec2, Vec3};

const TILE: i32 = 16;
const CELL: f32 = 12.0;
const THICKNESS: f32 = 4.0;

pub(super) struct View {
    cell: [i64; 2],
    // Position of the camera cell's lower corner, relative to the camera.
    shift: Vec2,
    bottom: f32,
    end: f32,
    alpha_per_block: f32,
    fast: bool,
    pub(super) plane_cull: bool,
    pub(super) wall_cull: bool,
    colors: [u32; 4],
}

impl View {
    pub(super) fn new(
        input: &Input<'_>,
        height: f32,
        fog_end: f32,
        frustum: &Frustum,
    ) -> Option<Self> {
        let &(w, h, ref bits) = input.texture;
        if w == 0
            || h == 0
            || (w as usize).checked_mul(h as usize)? > bits.len()
            || !input.camera.is_finite()
            || !height.is_finite()
            || !crate::clouds::has_color(input.color[3])
        {
            return None;
        }
        let height = if height == CLOUD_HEIGHT as f32 {
            CLOUD_HEIGHT
        } else {
            f64::from(height)
        };
        let bottom = (height - input.camera.y) as f32;
        let top = if input.fast {
            bottom
        } else {
            bottom + THICKNESS
        };
        let end = fog_end.min(input.range.clamp(2, 128) as f32 * 16.0);
        if end <= 0.0
            || bottom >= end
            || top <= -end
            || !frustum.intersects(Vec3::new(-end, bottom, -end), Vec3::new(end, top, end))
        {
            return None;
        }
        let ticks = drift(input.time, input.partial_tick, w);
        let pos = [
            input.camera.x + ticks * 0.030_000_001,
            input.camera.z + 3.96,
        ];
        let cell = pos.map(|p| (p / 12.0).floor() as i64);
        let shift = Vec2::from_array(std::array::from_fn(|i| {
            (cell[i] as f64 * 12.0 - pos[i]) as f32
        }));
        let colors = [1.0, 0.7, 0.8, 0.9].map(|shade| {
            let [r, g, b, a] = input.color;
            dx::argb([r * shade, g * shade, b * shade, a])
        });
        Some(Self {
            cell,
            shift,
            bottom,
            end,
            alpha_per_block: (colors[0] >> 24) as f32 / end,
            fast: input.fast,
            plane_cull: false,
            wall_cull: false,
            colors,
        })
    }

    fn inside(&self) -> bool {
        self.bottom <= 0.0 && self.bottom + THICKNESS >= 0.0
    }

    fn fade(&self, shade: usize, distance: f32) -> u32 {
        let color = self.colors[shade];
        let a = (self.end - distance).max(0.0) * self.alpha_per_block;
        color & 0xffffff | ((a + 0.5) as u32) << 24
    }
}

// Each 16x16 tile includes one cell on each side. A shift and an AND
// identify *only* the exposed edges, even across a tile or texture seam.
struct Tile {
    rows: [u32; 18],
    uniform: bool,
}

pub(super) struct Pattern {
    pub(super) size: u32,
    pub(super) wrap: bool,
    source: (u32, u32, usize),
    origin: [i64; 2],
    solid: [f32; 2],
    tiles: Vec<Tile>,
}

fn source(input: &Input<'_>) -> (u32, u32, usize) {
    let (w, h, bits) = input.texture;
    (*w, *h, bits.as_ptr() as usize)
}

impl Pattern {
    // Ordinary 256² masks wrap forever. For an arbitrary resource pack or
    // a clamp-only HAL keep a bounded 512² window. Recenter only if fewer
    // than 192 cells remain on a side (maximum 171-cell radius plus padding).
    // Crossing back over the same boundary cannot trigger a second upload.
    pub(super) fn matches(&self, input: &Input<'_>, view: &View) -> bool {
        // Like the shared renderer, pack reloads replace this cache.
        self.source == source(input)
            && (self.wrap || (0..2).all(|i| (192..320).contains(&(view.cell[i] - self.origin[i]))))
    }

    pub(super) fn new(input: &Input<'_>, view: &View, can_wrap: bool) -> (Self, Vec<u8>) {
        let &(w, h, ref bits) = input.texture;
        let wrap = can_wrap && 256 % w == 0 && 256 % h == 0;
        let size = if wrap { 256usize } else { 512 };
        let origin = if wrap {
            [0; 2]
        } else {
            view.cell.map(|c| c - 256)
        };
        let start = [0, 1].map(|i| origin[i].rem_euclid(i64::from([w, h][i])) as usize);
        let mut pixels = Vec::with_capacity(size * size * 4);
        let mut white = None;
        for z in 0..size {
            let row = (start[1] + z) % h as usize * w as usize;
            let mut x = start[0];
            for _ in 0..size {
                if bits[row + x] {
                    white.get_or_insert(pixels.len() / 4);
                    pixels.extend_from_slice(&[255; 4]);
                } else {
                    pixels.extend_from_slice(&[0; 4]);
                }
                x += 1;
                if x == w as usize {
                    x = 0;
                }
            }
        }
        let mut pattern = Self {
            size: size as u32,
            wrap,
            source: source(input),
            origin,
            solid: [0.0; 2],
            tiles: Vec::new(),
        };
        let Some(at) = white else {
            return (pattern, Vec::new());
        };
        pattern.solid = [at % size, at / size].map(|p| (p as f32 + 0.5) / size as f32);
        let mask = size - 1;
        let side = size / TILE as usize;
        pattern.tiles.reserve_exact(side * side);
        for z in (0..size).step_by(TILE as usize) {
            for x in (0..size).step_by(TILE as usize) {
                let rows = std::array::from_fn(|i| {
                    let row = ((z + i + mask) & mask) * size;
                    let mut bits = 0;
                    for j in 0..18 {
                        let column = (x + j + mask) & mask;
                        bits |= u32::from(pixels[4 * (row + column)] != 0) << j;
                    }
                    bits
                });
                let uniform = (rows[0] == 0 || rows[0] == (1 << 18) - 1)
                    && rows.iter().all(|&b| b == rows[0]);
                pattern.tiles.push(Tile { rows, uniform });
            }
        }
        (pattern, pixels)
    }

    fn camera_cell(&self, view: &View) -> [i32; 2] {
        std::array::from_fn(|i| {
            (view.cell[i] - self.origin[i]).rem_euclid(i64::from(self.size)) as i32
        })
    }

    pub(super) fn emit(&self, view: &View, frustum: &Frustum, out: &mut Vec<dx::Vertex>) -> usize {
        if self.tiles.is_empty() {
            return 0;
        }
        let start = out.len();
        let cell = self.camera_cell(view);
        // A ray from outside meets the near horizontal surface before any
        // wall. Depth writes then prevent accumulating multiple alpha layers.
        if view.fast || !view.inside() {
            self.plane(view, cell, frustum, out);
        }
        let plane_vertices = out.len() - start;
        if !view.fast {
            self.walls(view, cell, frustum, out);
        }
        plane_vertices
    }

    pub(super) fn emit_compact(
        &self,
        view: &View,
        frustum: &Frustum,
        sheet: &mut Vec<dx::Vertex>,
        walls: &mut Vec<dx::CloudWallVertex>,
    ) -> usize {
        if self.tiles.is_empty() {
            return 0;
        }
        let start = sheet.len();
        let cell = self.camera_cell(view);
        if view.fast || !view.inside() {
            self.plane(view, cell, frustum, sheet);
        }
        if !view.fast {
            self.walls(view, cell, frustum, walls);
        }
        sheet.len() - start
    }

    pub(super) fn wall_uv(&self) -> [f32; 2] {
        self.solid
    }

    // The texture, not the tessellation, defines every cell boundary. Rings
    // sample the smooth spherical alpha ramp. Their spacing is quadratic
    // to resolve its curvature near the eye even at short cloud distances.
    fn plane(&self, view: &View, [x, z]: [i32; 2], frustum: &Frustum, out: &mut Vec<dx::Vertex>) {
        const RAYS: usize = 48;
        const RINGS: usize = 10;
        static DIRECTIONS: std::sync::LazyLock<[Vec2; RAYS]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|i| {
                Vec2::from_angle(std::f32::consts::TAU * i as f32 / RAYS as f32)
            })
        });
        let (y, shade) = if view.fast {
            (view.bottom, 0)
        } else if view.bottom > 0.0 {
            (view.bottom, 1)
        } else {
            (view.bottom + THICKNESS, 0)
        };
        let radius = (view.end * view.end - y * y).max(0.0).sqrt();
        let base = Vec2::new(x as f32, z as f32) * CELL - view.shift;
        let scale = 1.0 / (self.size as f32 * CELL);
        let point = |p: Vec2, color| dx::Vertex {
            pos: [p.x, y, p.y],
            color,
            uv: ((base + p) * scale).to_array(),
            light: [0.0; 2],
        };
        let mut prev = [point(Vec2::ZERO, view.fade(shade, y.abs())); RAYS];
        out.reserve(RAYS * RINGS * 4);
        for i in 1..=RINGS {
            let r = radius * (i as f32 / RINGS as f32).powi(2);
            let color = view.fade(shade, (y * y + r * r).sqrt());
            let next = std::array::from_fn(|j| point(DIRECTIONS[j] * r, color));
            // Within each octant X and Z vary monotonically with angle.
            // Cull wedges before software VP has to transform the whole disc.
            for first in (0..RAYS).step_by(RAYS / 8) {
                let last = first + RAYS / 8;
                let a = Vec3::from_array(prev[first].pos);
                let b = Vec3::from_array(prev[last % RAYS].pos);
                let c = Vec3::from_array(next[first].pos);
                let d = Vec3::from_array(next[last % RAYS].pos);
                if !frustum.intersects(a.min(b).min(c).min(d), a.max(b).max(c).max(d)) {
                    continue;
                }
                for j in first..last {
                    let k = (j + 1) % RAYS;
                    if view.plane_cull
                        && !self.sheet_visible(frustum, [&prev[j], &next[j], &next[k], &prev[k]])
                    {
                        continue;
                    }
                    out.extend_from_slice(&[prev[j], next[j], next[k], prev[k]]);
                }
            }
            prev = next;
        }
    }

    // Each ring segment is already two triangles. Preserve their original
    // order, UVs and fade. Tighten the octant test only for surviving spans.
    fn sheet_visible(&self, frustum: &Frustum, quad: [&dx::Vertex; 4]) -> bool {
        let points = quad.map(|v| Vec3::from_array(v.pos));
        let lo = points[0].min(points[1]).min(points[2].min(points[3]));
        let hi = points[0].max(points[1]).max(points[2].max(points[3]));
        let pad = Vec3::splat(0.125);
        if !frustum.intersects(lo - pad, hi + pad) {
            return false;
        }

        // Small spans near the eye can cover a lot of pixels. Reject only
        // if one padded tile proves the entire UV rectangle transparent.
        // Affine UVs stay inside these extrema after clipping. Include an
        // extra texel on every side for interpolation and point sampling.
        let uv = quad.map(|v| Vec2::from_array(v.uv));
        let first = (uv[0].min(uv[1]).min(uv[2].min(uv[3])) * self.size as f32).floor();
        let last = (uv[0].max(uv[1]).max(uv[2].max(uv[3])) * self.size as f32).floor();
        if !first.cmpge(Vec2::splat(-512.)).all() || !last.cmple(Vec2::splat(1024.)).all() {
            return true;
        }
        let a = first.as_ivec2();
        let b = last.as_ivec2();
        if !self.wrap && (a.min_element() <= 0 || b.max_element() >= self.size as i32 - 1) {
            return true;
        }
        let x = a.x.rem_euclid(TILE);
        let z = a.y.rem_euclid(TILE);
        let end_x = x + (b.x - a.x) + 3;
        let end_z = z + (b.y - a.y) + 3;
        if end_x > TILE + 2 || end_z > TILE + 2 {
            return true;
        }
        let tile = self.tile(a.x.div_euclid(TILE), a.y.div_euclid(TILE));
        let mask = (1u32 << end_x) - (1u32 << x);
        tile.rows[z as usize..end_z as usize]
            .iter()
            .any(|&row| row & mask != 0)
    }

    fn tile(&self, x: i32, z: i32) -> &Tile {
        let n = self.size as i32 / TILE;
        &self.tiles[(z.rem_euclid(n) * n + x.rem_euclid(n)) as usize]
    }

    fn filled(&self, x: i32, z: i32) -> bool {
        let tile = self.tile(x.div_euclid(TILE), z.div_euclid(TILE));
        tile.rows[z.rem_euclid(TILE) as usize + 1] & (2 << x.rem_euclid(TILE)) != 0
    }

    fn walls<V: WallVertex>(
        &self,
        view: &View,
        [cx, cz]: [i32; 2],
        frustum: &Frustum,
        out: &mut Vec<V>,
    ) {
        let mut draw = Batch {
            planes: frustum.clip_planes(),
            // Keep the close 3x3 neighbourhood intact across near clipping.
            crossing: 0,
            view,
            uv: self.solid,
            out,
        };
        // Keep exit faces slightly outside the slab too. At 0.01 blocks
        // from entry the near plane can already clip the front surface.
        let near_layer = view.bottom <= 1.0 && view.bottom + THICKNESS >= -1.0;
        if near_layer {
            // A near clip can cut into an adjacent cell. Keep the inward
            // surfaces of the same 3x3 neighbourhood as CloudRenderer.
            for dz in [0, 1, -1] {
                for dx in [0, 1, -1] {
                    let (x, z) = (cx + dx, cz + dz);
                    if !self.filled(x, z) {
                        continue;
                    }
                    let p = view.shift + Vec2::new(dx as f32, dz as f32) * CELL;
                    if dx != 0 && !self.filled(x - dx, z) {
                        draw.wall(
                            p + Vec2::X * if dx < 0 { CELL } else { 0.0 },
                            Vec2::Y * CELL,
                            3,
                        );
                    }
                    if dz != 0 && !self.filled(x, z - dz) {
                        draw.wall(
                            p + Vec2::Y * if dz < 0 { CELL } else { 0.0 },
                            Vec2::X * CELL,
                            2,
                        );
                    }
                    draw.interior(p, dx, dz);
                }
            }
        }

        // Along every ray both X and Z are monotone away from the eye.
        // Visit tiles, then rows, then edges in that order. A Z wall at
        // row entry always precedes any X wall inside the row. No sort or
        // second depth pass, including where two banks overlap on screen.
        let r = (view.end / CELL).ceil() as i32;
        let tiles = |c: i32| outward((c - r).div_euclid(TILE), c / TILE, (c + r).div_euclid(TILE));
        for tz in tiles(cz) {
            for tx in tiles(cx) {
                let tile = self.tile(tx, tz);
                if tile.uniform {
                    continue;
                }
                let (x0, z0) = (tx * TILE - cx, tz * TILE - cz);
                let p = view.shift + Vec2::new(x0 as f32, z0 as f32) * CELL;
                let q = p + Vec2::splat(TILE as f32 * CELL);
                if Vec2::ZERO.clamp(p, q).length_squared() >= view.end * view.end {
                    continue;
                }
                let lo = Vec3::new(p.x, view.bottom, p.y);
                let hi = Vec3::new(q.x, view.bottom + THICKNESS, q.y);
                if view.wall_cull {
                    let Some(mask) = crossing_planes(draw.planes, lo, hi) else {
                        continue;
                    };
                    draw.crossing = mask;
                } else if !frustum.intersects(lo, hi) {
                    continue;
                }
                for row in outward(0, (-z0).clamp(0, TILE - 1), TILE - 1) {
                    let dz = z0 + row;
                    let i = row as usize + 1;
                    let bits = tile.rows[i];
                    let mut filled = (bits >> 1) & 0xffff;
                    if near_layer && dz.abs() <= 1 {
                        // Already drawn above. Leave neighbours intact for edge tests.
                        let left = (-1 - x0).clamp(0, TILE);
                        let right = (2 - x0).clamp(0, TILE);
                        filled &= !((1 << right) - (1 << left));
                    }
                    if filled == 0 {
                        continue;
                    }
                    let z = p.y + row as f32 * CELL;
                    if dz != 0 {
                        let near = if dz > 0 { i - 1 } else { i + 1 };
                        let mut edges = filled & !(tile.rows[near] >> 1);
                        let front = if dz > 0 { z } else { z + CELL };
                        // Merge coplanar runs. Limit their extent near the eye
                        // so the vertex alpha ramp still follows the radius.
                        let limit = (dz.unsigned_abs() / 3).clamp(1, TILE as u32);
                        while edges != 0 {
                            let x = edges.trailing_zeros();
                            let len = (edges >> x).trailing_ones().min(limit);
                            edges &= !(((1 << len) - 1) << x);
                            draw.wall(
                                Vec2::new(p.x + x as f32 * CELL, front),
                                Vec2::X * (len as f32 * CELL),
                                2,
                            );
                        }
                    }
                    let mut east = filled & !bits & (0xffff << (1 - x0).clamp(0, TILE));
                    while east != 0 {
                        let x = east.trailing_zeros();
                        east &= east - 1;
                        draw.wall(Vec2::new(p.x + x as f32 * CELL, z), Vec2::Y * CELL, 3);
                    }
                    let mut west = filled & !(bits >> 2) & ((1 << (-x0).clamp(0, TILE)) - 1);
                    while west != 0 {
                        let x = 31 - west.leading_zeros();
                        west ^= 1 << x;
                        draw.wall(Vec2::new(p.x + (x + 1) as f32 * CELL, z), Vec2::Y * CELL, 3);
                    }
                }
            }
        }
    }
}

fn outward(lo: i32, center: i32, hi: i32) -> impl Iterator<Item = i32> {
    (center..=hi).chain((lo..center).rev())
}

// Keep the existing tile rejection. At the opposite corner, identify only
// the planes which could still reject a wall inside this tile.
fn crossing_planes(planes: &[glam::Vec4; 6], lo: Vec3, hi: Vec3) -> Option<u32> {
    let mut mask = 0;
    for (i, plane) in planes.iter().enumerate() {
        let n = plane.truncate();
        let sign = n.cmpge(Vec3::ZERO);
        let far = Vec3::select(sign, hi, lo);
        if n.dot(far) + plane.w < 0.0 {
            return None;
        }
        let near = Vec3::select(sign, lo, hi);
        mask |= u32::from(n.dot(near) + plane.w < 0.0) << i;
    }
    Some(mask)
}

// Every wall samples the same opaque white texel. Clip position and
// colour once and let the output format supply any constant attributes.
trait WallVertex: Copy {
    fn encode(v: dx::CloudWallVertex, uv: [f32; 2]) -> Self;
}

impl WallVertex for dx::CloudWallVertex {
    fn encode(v: Self, _: [f32; 2]) -> Self {
        v
    }
}

impl WallVertex for dx::Vertex {
    fn encode(v: dx::CloudWallVertex, uv: [f32; 2]) -> Self {
        Self {
            pos: v.pos,
            color: v.color,
            uv,
            light: [0.0; 2],
        }
    }
}

struct Batch<'a, V> {
    planes: &'a [glam::Vec4; 6],
    crossing: u32,
    view: &'a View,
    uv: [f32; 2],
    out: &'a mut Vec<V>,
}

impl<V: WallVertex> Batch<'_, V> {
    fn quad(&mut self, points: [Vec3; 4], shade: usize) {
        let distances = points.map(Vec3::length);
        if distances.iter().all(|&d| d >= self.view.end) {
            return;
        }
        let vertex = |i: usize| dx::CloudWallVertex {
            pos: points[i].to_array(),
            color: self.view.fade(shade, distances[i]),
        };
        if distances.iter().any(|&d| d > self.view.end) {
            self.clip(std::array::from_fn(vertex), distances);
        } else {
            let quad: [V; 4] = std::array::from_fn(|i| V::encode(vertex(i), self.uv));
            self.out.extend_from_slice(&quad);
        }
    }

    // The cloud shader clamps *after* interpolating distance. Clamping only
    // at the corners extends partially faded walls past the fog end. Clip
    // the two triangles on the perimeter, keeping the shared quad stream.
    fn clip(&mut self, quad: [dx::CloudWallVertex; 4], distances: [f32; 4]) {
        let end = self.view.end;
        for triangle in [[0, 1, 2], [0, 2, 3]] {
            let mut result = [quad[0]; 4];
            let mut n = 0;
            let mut last = triangle[2];
            for i in triangle {
                let (a, b) = (distances[last], distances[i]);
                if (a < end) != (b < end) {
                    let p = Vec3::from_array(quad[last].pos);
                    let q = Vec3::from_array(quad[i].pos);
                    result[n].pos = p.lerp(q, (end - a) / (b - a)).to_array();
                    result[n].color &= 0xffffff;
                    n += 1;
                }
                if b < end {
                    result[n] = quad[i];
                    n += 1;
                }
                last = i;
            }
            if n == 3 {
                result[3] = result[2];
            }
            if n >= 3 {
                self.out
                    .extend_from_slice(&result.map(|v| V::encode(v, self.uv)));
            }
        }
    }

    fn wall(&mut self, p: Vec2, span: Vec2, shade: usize) {
        let a = Vec3::new(p.x, self.view.bottom, p.y);
        let b = a + Vec3::new(span.x, 0.0, span.y);
        let up = Vec3::Y * THICKNESS;
        // The spans always point towards +X or +Z. Test the entire merged
        // wall before fog clipping, retaining a margin for transform rounding.
        let mut mask = self.crossing;
        while mask != 0 {
            let plane = self.planes[mask.trailing_zeros() as usize];
            mask &= mask - 1;
            let n = plane.truncate();
            let far = Vec3::select(n.cmpge(Vec3::ZERO), b + up, a);
            if n.dot(far) + plane.w < -1.0 / 32.0 {
                return;
            }
        }
        // Match the face diagonal used to interpolate the corner distances.
        if (shade == 3 && p.x > 0.0) || (shade == 2 && p.y < 0.0) {
            self.quad([b, a, a + up, b + up], shade);
        } else {
            self.quad([a, b, b + up, a + up], shade);
        }
    }

    fn interior(&mut self, p: Vec2, dx: i32, dz: i32) {
        for (y, shade) in [(self.view.bottom, 1), (self.view.bottom + THICKNESS, 0)] {
            if (shade == 1 && y > 0.0) || (shade == 0 && y < 0.0) {
                continue;
            }
            let base = Vec3::new(p.x, y, p.y);
            let x = Vec3::X * CELL;
            let z = Vec3::Z * CELL;
            if shade == 0 {
                self.quad([base + x, base + x + z, base + z, base], shade);
            } else {
                self.quad([base, base + z, base + x + z, base + x], shade);
            }
        }
        let x = Vec2::X * CELL;
        let z = Vec2::Y * CELL;
        if dx <= 0 {
            self.wall(p, z, 3);
        }
        if dx >= 0 {
            self.wall(p + x, z, 3);
        }
        if dz <= 0 {
            self.wall(p, x, 2);
        }
        if dz >= 0 {
            self.wall(p + z, x, 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(texture: &(u32, u32, Vec<bool>)) -> Input<'_> {
        Input {
            texture,
            uv: [0.5; 2],
            camera: glam::DVec3::new(6.0, CLOUD_HEIGHT - 10.0, 6.0 - 3.96),
            time: 0,
            partial_tick: 0.0,
            range: 128,
            fast: false,
            color: [1.0, 1.0, 1.0, 0.8],
        }
    }

    fn sky() -> Frustum {
        Frustum::boxed(Vec3::splat(-3000.0), Vec3::splat(3000.0))
    }

    fn view(input: &Input<'_>) -> View {
        View::new(input, CLOUD_HEIGHT as f32, 2048.0, &sky()).unwrap()
    }

    #[test]
    fn sheet_culling_keeps_visible_texels_and_their_wrapped_neighbours() {
        let mut texture = (256, 256, vec![false; 256 * 256]);
        texture.2[0] = true;
        let i = input(&texture);
        let (p, _) = Pattern::new(&i, &view(&i), true);
        let vertex = |u: f32| dx::Vertex {
            pos: [0.0, 10.0, 0.0],
            uv: [u / 256.0, 0.5 / 256.0],
            color: u32::MAX,
            light: [0.0; 2],
        };
        for u in [-0.5, 0.5, 1.5, 255.5, 256.5] {
            assert!(p.sheet_visible(&sky(), [&vertex(u); 4]));
        }
        let gap = vertex(4.5);
        assert!(!p.sheet_visible(&sky(), [&gap; 4]));
        let edge = vertex(-2.5);
        assert!(p.sheet_visible(&sky(), [&edge, &gap, &gap, &edge]));
        let below = Frustum::boxed(Vec3::splat(-500.0), Vec3::ZERO);
        assert!(!p.sheet_visible(&below, [&vertex(0.5); 4]));
    }

    #[test]
    fn no_clouds_for_empty_mask_invisible_slab_or_zero_alpha() {
        let texture = (1, 1, vec![false]);
        let mut i = input(&texture);
        let (p, texels) = Pattern::new(&i, &view(&i), true);
        let mut out = Vec::new();
        p.emit(&view(&i), &sky(), &mut out);
        assert!(texels.is_empty() && out.is_empty());
        assert!(View::new(&i, 192.33, 8.0, &sky()).is_none());
        let below = Frustum::boxed(Vec3::splat(-500.0), Vec3::ZERO);
        assert!(View::new(&i, 192.33, 512.0, &below).is_none());
        i.color[3] = 0.0;
        assert!(View::new(&i, 192.33, 512.0, &sky()).is_none());
    }

    #[test]
    fn sheet_uses_the_right_height_shade_and_fade_on_both_sides() {
        let texture = (1, 1, vec![true]);
        let mut i = input(&texture);
        let (p, _) = Pattern::new(&i, &view(&i), true);
        for (fast, eye, y, rgb) in [
            (true, -10.0, 10.0, 0xffffff),
            (true, 14.0, -14.0, 0xffffff),
            (false, -10.0, 10.0, 0xb2b2b2),
            (false, 14.0, -10.0, 0xffffff),
        ] {
            i.fast = fast;
            i.camera.y = CLOUD_HEIGHT + eye;
            i.range = 2;
            let v = view(&i);
            assert!(p.matches(&i, &v));
            assert_eq!(v.end, 32.0);
            let mut out = Vec::new();
            p.emit(&v, &sky(), &mut out);
            assert!(!out.is_empty() && out.len() <= 1920);
            assert!(
                out.iter()
                    .all(|q| q.pos[1] == y && q.color & 0xffffff == rgb)
            );
            assert_eq!(
                out[0].color >> 24,
                (204.0 * (1.0 - y.abs() / 32.0)).round() as u32
            );
            assert!(out.iter().any(|q| q.color >> 24 == 0));
        }
    }

    #[test]
    fn mask_uvs_follow_drift_and_negative_world_coordinates_across_seams() {
        for (w, h, wrap) in [(256, 256, true), (5, 7, false), (32, 16, false)] {
            let texture = (w, h, (0..w * h).map(|k| k % 7 < 3).collect());
            let mut i = input(&texture);
            i.camera.x = -25_000_005.5;
            i.camera.z = -9999.0;
            i.time = -5;
            i.partial_tick = 0.25;
            i.fast = true;
            let v = view(&i);
            let (p, rgba) = Pattern::new(&i, &v, wrap || w == 5);
            assert_eq!(p.wrap, wrap);
            let [x, z] = p.camera_cell(&v);
            let mut out = Vec::new();
            p.emit(&v, &sky(), &mut out);
            for q in out.iter().step_by(11) {
                let [u, t] = q.uv.map(|a| (a * p.size as f32).floor() as i32);
                let col = u.rem_euclid(p.size as i32);
                let row = t.rem_euclid(p.size as i32);
                let tx = (v.cell[0] + i64::from(u - x)).rem_euclid(i64::from(w));
                let tz = (v.cell[1] + i64::from(t - z)).rem_euclid(i64::from(h));
                let filled = texture.2[(tz * i64::from(w) + tx) as usize];
                assert_eq!(p.filled(u, t), filled);
                assert_eq!(
                    rgba[(row * p.size as i32 + col) as usize * 4 + 3] != 0,
                    filled
                );
            }
            i.time += 1;
            let next = view(&i);
            assert!(p.matches(&i, &next));
            assert!((next.shift.x - v.shift.x + 0.03).abs() < 0.00001);
            i.camera.x += 1000.0;
            assert_eq!(p.matches(&i, &view(&i)), wrap);
        }
    }

    #[test]
    fn fancy_keeps_exit_faces_across_the_near_plane() {
        let texture = (1, 1, vec![true]);
        let mut i = input(&texture);
        let (p, _) = Pattern::new(&i, &view(&i), true);
        for delta in [-0.01, 2.0, 4.01] {
            i.camera.y = CLOUD_HEIGHT + delta;
            let v = view(&i);
            let mut out = Vec::new();
            p.emit(&v, &sky(), &mut out);
            for y in [v.bottom, v.bottom + THICKNESS] {
                assert!(out.chunks_exact(4).any(|q| q.iter().all(|a| a.pos[1] == y)));
            }
            assert!(
                out.iter()
                    .any(|q| q.pos[0].abs() == 6.0 && q.color & 0xffffff == 0xe5e5e5)
            );
        }
    }

    #[test]
    fn fancy_rejects_only_whole_walls_outside_a_boundary_tile() {
        let mut texture = (256, 256, vec![false; 256 * 256]);
        for x in [1, 4, 7] {
            texture.2[x] = true;
        }
        // A merged wall at z = 114 spans the viewport with both ends outside.
        texture.2[10 * 256..10 * 256 + 3].fill(true);
        let i = input(&texture);
        let mut v = view(&i);
        let (p, _) = Pattern::new(&i, &v, true);
        let cell = p.camera_cell(&v);
        let f = Frustum::boxed(Vec3::new(5., 0., -6.), Vec3::new(41.99, 20., 6.));
        let mut out = Vec::<dx::Vertex>::new();
        p.walls(&v, cell, &f, &mut out);
        assert_eq!(out.len(), 16);
        v.wall_cull = true;
        out.clear();
        p.walls(&v, cell, &f, &mut out);
        // Keep x = 42 within rounding tolerance but drop x = 78.
        assert_eq!(out.len(), 8);
        assert_eq!([out[0].pos[0], out[4].pos[0]], [6., 42.]);

        let f = Frustum::boxed(Vec3::new(1., 0., 110.), Vec3::new(5., 20., 120.));
        out.clear();
        p.walls(&v, cell, &f, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!([out[0].pos[0], out[1].pos[0]], [-6., 30.]);
    }

    #[test]
    fn compact_walls_keep_clipping_colour_and_order_inside_and_outside() {
        let texture = (8, 8, (0..64).map(|k| k % 3 != 1).collect());
        let mut i = input(&texture);
        let (p, texels) = Pattern::new(&i, &view(&i), true);
        let [u, v] = p.wall_uv().map(|x| (x * p.size as f32) as usize);
        let offset = (v * p.size as usize + u) * 4;
        assert_eq!(texels[offset..offset + 4], [255; 4]);
        for delta in [-10.0, 2.0, 14.0] {
            i.camera.y = CLOUD_HEIGHT + delta;
            let mut v = View::new(&i, CLOUD_HEIGHT as f32, 44.0, &sky()).unwrap();
            v.plane_cull = true;
            v.wall_cull = true;
            let (mut full, mut sheet, mut walls) = (Vec::new(), Vec::new(), Vec::new());
            let n = p.emit(&v, &sky(), &mut full);
            assert_eq!(p.emit_compact(&v, &sky(), &mut sheet, &mut walls), n);
            assert_eq!(n == 0, v.inside());
            assert_eq!(sheet.len(), n);
            assert_eq!(walls.len(), full.len() - n);
            assert!(walls.iter().any(|w| w.color >> 24 == 0));
            for (a, b) in full[n..].iter().zip(walls) {
                assert_eq!(a.pos, b.pos);
                assert_eq!(a.color, b.color);
                assert_eq!(a.uv, p.wall_uv());
                assert_eq!(a.light, [0.0; 2]);
            }
        }
    }

    #[test]
    fn exposed_walls_only_and_no_alpha_past_short_distance() {
        // Camera looks across two adjacent occupied cells and a gap.
        let mut texture = (256, 256, vec![false; 256 * 256]);
        for x in [1, 2, 4, 5] {
            texture.2[x] = true;
        }
        let mut i = input(&texture);
        let (p, _) = Pattern::new(&i, &view(&i), true);
        i.range = 4;
        let mut out = Vec::new();
        p.emit(&view(&i), &sky(), &mut out);
        let walls: Vec<_> = out
            .chunks_exact(4)
            .filter(|q| q[0].color & 0xffffff == 0xe5e5e5)
            .map(|q| q[0].pos[0] as i32)
            .collect();
        assert_eq!(walls, [6, 42]);
        let v = View::new(&i, 192.33, 44.0, &sky()).unwrap();
        out.clear();
        p.emit(&v, &sky(), &mut out);
        assert!(
            out.iter()
                .all(|q| Vec3::from_array(q.pos).length() <= 44.001)
        );
        assert!(out.iter().any(|q| q.pos[0] == 42.0 && q.color >> 24 == 0));
    }
}
