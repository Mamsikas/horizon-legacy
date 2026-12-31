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
        // Normal Fast keeps the single sheet. Fancy keeps both visibility checks.
        let path = match path {
            u8::MAX if input.fast => 0,
            u8::MAX => 3,
            path => path,
        };
        view.plane_cull = path & 1 != 0;
        view.wall_cull = path & 2 != 0;
        let plane_vertices = pattern.emit(&view, frustum, &mut self.vertices);
        let submit = start.map(|start| {
            let now = std::time::Instant::now();
            if let Some(stats) = stats.as_deref_mut() {
                stats.cloud_plane_vertices = plane_vertices as u64;
                stats.cloud_wall_vertices = (self.vertices.len() - plane_vertices) as u64;
                stats.cloud_build_us = (now - start).as_micros() as u64;
            }
            now
        });
        if self.vertices.is_empty() {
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
        for batch in self.vertices.chunks(device.max_vertices()) {
            let up = device.has_user_quad_indices() && device.try_draw_user_quads(batch)?;
            if !up {
                device.draw_transient(batch)?;
            }
            if let Some(stats) = stats.as_deref_mut() {
                stats.cloud_up_draws += u64::from(up);
                stats.cloud_vb_draws += u64::from(!up);
            }
        }
        if let (Some(start), Some(stats)) = (submit, stats) {
            stats.cloud_submit_us = start.elapsed().as_micros() as u64;
        }
        Ok(())
    }
}
