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
    ) -> Result<()> {
        let Some(view) = geometry::View::new(input, height, fog_end, frustum) else {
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
        pattern.emit(&view, frustum, &mut self.vertices);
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
            if !device.has_user_quad_indices() || !device.try_draw_user_quads(batch)? {
                device.draw_transient(batch)?;
            }
        }
        Ok(())
    }
}
