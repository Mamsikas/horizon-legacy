//! DX9 0.1 control, from e976bb861b.
//! Compiled only for the single-executable regression benchmark.
use super::*;

impl Renderer {
    pub(in crate::renderer::legacy) fn reference_draw_glints(
        &mut self,
        batches: &[frame::Batch],
        tint: u32,
        _stage: bool,
    ) -> Result<()> {
        if batches.is_empty() {
            return Ok(());
        }
        self.hud.atlas.prepare(&mut self.device)?;
        let textures = self.hud.atlas.textures();
        #[cfg(feature = "legacy-d3d9-dev")]
        let mut stream = None;
        #[cfg(feature = "legacy-d3d9-dev")]
        if _stage && batches.len() > 1 {
            match stage_glint_batches(&mut self.device, batches, &textures) {
                Ok(Some((staged, draws))) => {
                    self.device.profile_glint_locks_saved(draws - 1);
                    stream = Some(staged);
                }
                Ok(None) => {}
                Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
                Err(error) => {
                    if !self.entity_stage_warned {
                        log::warn!(
                            "D3D9 glint staging failed ({error}); keeping per-batch uploads"
                        );
                        self.entity_stage_warned = true;
                    }
                }
            }
        }
        #[cfg(feature = "legacy-d3d9-dev")]
        let mut first = 0;
        for b in batches {
            let Some(mask) = &textures[b.page] else {
                continue;
            };
            self.device
                .state(b.state, mask, Some(self.glint.texture(b.state.glint, tint)))?;
            #[cfg(feature = "legacy-d3d9-dev")]
            if let Some(stream) = &stream {
                if !b.vertices.is_empty() {
                    let end = first + b.vertices.len() as u32;
                    self.device.draw_staged_quads(stream, first..end)?;
                    first = end;
                }
                continue;
            }
            self.device.draw_transient(&b.vertices)?;
        }
        Ok(())
    }
}

#[cfg(feature = "legacy-d3d9-dev")]
fn stage_glint_batches(
    device: &mut dx::Device,
    batches: &[frame::Batch],
    masks: &[Option<dx::Texture>],
) -> Result<Option<(dx::StagedQuads, usize)>> {
    let mut slices = smallvec::SmallVec::<[&[dx::Vertex]; 8]>::new();
    let mut remaining = device.max_vertices();
    for b in batches {
        if masks[b.page].is_none() || b.vertices.is_empty() {
            continue;
        }
        if b.vertices.len() > remaining || slices.try_reserve(1).is_err() {
            return Ok(None);
        }
        remaining -= b.vertices.len();
        slices.push(b.vertices.as_slice());
    }
    if slices.len() < 2 {
        return Ok(None);
    }
    Ok(Some((device.stage_quad_slices(&slices)?, slices.len())))
}
