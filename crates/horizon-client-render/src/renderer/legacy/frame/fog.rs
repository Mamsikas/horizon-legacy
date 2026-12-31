//! Choose an equivalent pixel shader for each complete live draw, without
//! splitting materials or carrying any visibility decision across frames.
use super::{Batch, Blend, dx};
use dx::FogProgram;
use glam::Vec3A;

fn program(fog: dx::Fog, vertices: &[dx::Vertex]) -> FogProgram {
    let mut lo = Vec3A::splat(f32::INFINITY);
    let mut hi = Vec3A::splat(f32::NEG_INFINITY);
    for vertex in vertices {
        let pos = Vec3A::from_array(vertex.pos);
        if !pos.is_finite() {
            return FogProgram::Dual;
        }
        lo = lo.min(pos);
        hi = hi.max(pos);
    }
    fog.program([lo.to_array(), hi.to_array()])
}

pub(super) fn specialize<'a>(
    batches: impl Iterator<Item = &'a mut Batch>,
    supported: impl Fn(FogProgram) -> Option<FogProgram>,
) -> (u64, u64) {
    let mut checked = 0;
    let mut simplified = 0;
    for batch in batches {
        let state = &mut batch.state;
        let Some(fog) = state.fog else { continue };
        if state.fog_program != FogProgram::Dual
            || !state.lightmap
            || !state.depth_test
            || !state.alpha_test
            || state.shadow_bias
            || state.hurt_overlay.is_some()
            || state.glint != 0
            || !matches!(state.blend, Blend::Alpha | Blend::Opaque)
            || batch.beam_v.is_some()
            || batch.vertices.is_empty()
        {
            continue;
        }
        checked += 1;
        let requested = program(fog, &batch.vertices);
        if requested != FogProgram::Dual && supported(requested) == Some(requested) {
            state.fog_program = requested;
            simplified += 1;
        }
    }
    (checked, simplified)
}
