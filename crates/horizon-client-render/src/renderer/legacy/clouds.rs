//! DX9 cloud layer. The same point mask covers the horizontal sheet and
//! supplies one solid texel for the walls, so both fit in a single batch.
use super::{Frustum, Result, dx};
use crate::clouds::Input;

mod geometry;

#[derive(Default)]
pub(super) struct Cache {
    pattern: Option<geometry::Pattern>,
    texture: Option<dx::Texture>,
    vertices: Vec<dx::Vertex>,
    walls: Vec<dx::CloudWallVertex>,
}

impl Cache {
    pub(super) fn texture_bytes(&self) -> u64 {
        self.texture.as_ref().map_or(0, |t| t.bytes)
    }

    pub(super) fn draw(
        &mut self,
        device: &mut dx::Device,
        input: &Input<'_>,
        height: f32,
        fog_end: f32,
        frustum: &Frustum,
        path: u8,
        mut stats: Option<&mut super::EffectStats>,
    ) -> Result<()> {
        let start = stats.as_ref().map(|_| std::time::Instant::now());
        if let Some(stats) = stats.as_deref_mut() {
            stats.cloud_fast = u64::from(input.fast);
        }
        let Some(mut view) = geometry::View::new(input, height, fog_end, frustum) else {
            return Ok(());
        };
        if self
            .pattern
            .as_ref()
            .is_none_or(|p| !p.matches(input, &view))
        {
            let wrap = device
                .repeat_v_limit(256, 256)
                .is_some_and(|limit| limit >= 2);
            let (pattern, pixels) = geometry::Pattern::new(input, &view, wrap);
            self.texture = if pixels.is_empty() {
                None
            } else {
                Some(device.texture(pattern.size, pattern.size, 1, &pixels)?)
            };
            self.pattern = Some(pattern);
        }
        let (Some(pattern), Some(texture)) = (&self.pattern, &self.texture) else {
            return Ok(());
        };
        self.vertices.clear();
        self.walls.clear();
        // Outside a comparison only Fancy earned both extra checks.
        let path = match path {
            u8::MAX if input.fast => 0,
            u8::MAX => 3,
            path => path,
        };
        view.plane_cull = path & 1 != 0;
        view.wall_cull = path & 2 != 0;
        let split = path & 4 != 0;
        let compact = split && path & 16 != 0;
        let plane_vertices = if compact {
            pattern.emit_compact(&view, frustum, &mut self.vertices, &mut self.walls)
        } else {
            pattern.emit(&view, frustum, &mut self.vertices)
        };
        let submit = start.map(|start| {
            let now = std::time::Instant::now();
            if let Some(stats) = stats.as_deref_mut() {
                stats.cloud_plane_vertices = plane_vertices as u64;
                stats.cloud_wall_vertices =
                    (self.vertices.len() - plane_vertices + self.walls.len()) as u64;
                stats.cloud_build_us = (now - start).as_micros() as u64;
            }
            now
        });
        if self.vertices.is_empty() && self.walls.is_empty() {
            return Ok(());
        }
        // Discard holes before writing reverse Z. No terrain lightmap, RGB
        // fog, texture filtering or additive sky blending on this layer.
        device.state(
            dx::DrawState {
                blend: dx::Blend::Alpha,
                alpha_ref: 0,
                cull: false,
                lightmap: false,
                mipmaps: false,
                wrap: pattern.wrap,
                ..Default::default()
            },
            texture,
            None,
        )?;
        let max = device.max_vertices();
        if !split {
            draw_quads(device, &self.vertices, max, stats.as_deref_mut())?;
        } else {
            draw_quads(
                device,
                &self.vertices[..plane_vertices],
                max,
                stats.as_deref_mut(),
            )?;
            let walls_start = submit.map(|_| std::time::Instant::now());
            let limit = if path & 8 != 0 { max.min(2048) } else { max };
            if compact && !self.walls.is_empty() {
                let up = device.has_user_quad_indices();
                let drawn = device.draw_cloud_walls(&self.walls, limit)?;
                if let Some(stats) = stats.as_deref_mut() {
                    stats.cloud_color_vertices = drawn as u64;
                    stats.cloud_color_fallbacks = u64::from(drawn < self.walls.len());
                    count_draws(stats, up, drawn.div_ceil(limit) as u64);
                }
                // Never replay a successful prefix of the blended pass.
                if drawn < self.walls.len() {
                    let uv = pattern.wall_uv();
                    self.vertices
                        .extend(self.walls[drawn..].iter().map(|v| dx::Vertex {
                            pos: v.pos,
                            color: v.color,
                            uv,
                            light: [0.; 2],
                        }));
                }
            }
            draw_quads(
                device,
                &self.vertices[plane_vertices..],
                limit,
                stats.as_deref_mut(),
            )?;
            if let (Some(start), Some(wall), Some(stats)) =
                (submit, walls_start, stats.as_deref_mut())
            {
                // Attribute shared state setup to the first draw.
                stats.cloud_plane_submit_us = (wall - start).as_micros() as u64;
                stats.cloud_wall_submit_us = wall.elapsed().as_micros() as u64;
            }
        }
        if let (Some(start), Some(stats)) = (submit, stats) {
            stats.cloud_submit_us = start.elapsed().as_micros() as u64;
        }
        Ok(())
    }
}

fn count_draws(stats: &mut super::EffectStats, up: bool, draws: u64) {
    if up {
        stats.cloud_up_draws += draws;
    } else {
        stats.cloud_vb_draws += draws;
    }
}

fn draw_quads(
    device: &mut dx::Device,
    vertices: &[dx::Vertex],
    limit: usize,
    mut stats: Option<&mut super::EffectStats>,
) -> Result<()> {
    for batch in vertices.chunks(limit) {
        let up = device.has_user_quad_indices() && device.try_draw_user_quads(batch)?;
        if !up {
            device.draw_transient(batch)?;
        }
        if let Some(stats) = stats.as_deref_mut() {
            count_draws(stats, up, 1);
        }
    }
    Ok(())
}
