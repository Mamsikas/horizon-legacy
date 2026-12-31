//! Optional fixed-function stream for the solid white texel of Fancy clouds.
use super::*;
use crate::CloudWallVertex;

impl Device {
    /// Draw a prefix of the wall quads, preserving the sheet's blend,
    /// alpha test and depth state. The caller uses the ordinary format for
    /// the remaining suffix if the HAL rejects the optional layout.
    pub fn draw_cloud_walls(
        &mut self,
        vertices: &[CloudWallVertex],
        limit: usize,
    ) -> Result<usize> {
        if vertices.is_empty() {
            return Ok(0);
        }
        if !vertices.len().is_multiple_of(4)
            || limit == 0
            || !limit.is_multiple_of(4)
            || limit > self.max_vertices()
        {
            return Err("D3D9 invalid cloud wall range".into());
        }
        if self.caps.raw.TextureOpCaps & D3DTEXOPCAPS_SELECTARG2 as u32 == 0 {
            return Ok(0);
        }
        self.vertex_pipeline(VertexEncoding::Full)?;
        // The caller just installed the unlit cloud state. Keep the texture
        // bound and select DIFFUSE for both channels instead of multiplying
        // it by the constant white texel. Restore both ops even on error.
        self.cached_state = None;
        let mut drawn = 0;
        let result = (|| -> Result<()> {
            self.cloud_stage(D3DTOP_SELECTARG2)?;
            // SAFETY: CloudWallVertex is repr(C), XYZ followed by D3DCOLOR.
            unsafe { self.inner.device.SetFVF(D3DFVF_XYZ | D3DFVF_DIFFUSE)? };
            for batch in vertices.chunks(limit) {
                if self.has_user_quad_indices() {
                    if !self.draw_user_quad_range(batch)? {
                        break;
                    }
                } else {
                    self.buffered_cloud_walls(batch)?;
                }
                drawn += batch.len();
            }
            Ok(())
        })();
        // SAFETY: vertex_pipeline selected fixed-function before the trial.
        // Restore the canonical layout before returning to any normal draw.
        let restore_fvf = unsafe { self.inner.device.SetFVF(FVF) };
        let restore_stage = self.cloud_stage(D3DTOP_MODULATE);
        if let Err(error) = result
            && !unsupported_draw(error.as_ref())
        {
            // Do not mask device loss with a subsequent restoration error.
            return Err(error);
        }
        restore_fvf?;
        restore_stage?;
        Ok(drawn)
    }

    fn cloud_stage(&mut self, op: D3DTEXTUREOP) -> Result<()> {
        for channel in [D3DTSS_COLOROP, D3DTSS_ALPHAOP] {
            self.state_cache
                .stage(&self.inner, 0, channel, op.0 as u32)?;
        }
        Ok(())
    }

    fn buffered_cloud_walls(&mut self, batch: &[CloudWallVertex]) -> Result<()> {
        self.shared_indices()?;
        let base = self.stage_vertex_slices(&[batch], batch.len())?;
        let buffer = self.transient.as_ref().ok_or("D3D9 missing wall stream")?;
        self.state_cache.bind_stream(
            &self.inner,
            buffer,
            size_of::<CloudWallVertex>() as u32,
            self.caps.software_vertices,
        )?;
        let count = batch.len() as u32;
        self.submit_transient_quads(base as i32, count)?;
        profile_count!(self.inner, |c| c.draw(true, count, count / 2, 0, false));
        self.record_draw();
        Ok(())
    }
}
