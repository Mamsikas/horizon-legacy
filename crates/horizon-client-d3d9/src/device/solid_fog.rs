//! Temporary instrumentation scoped to the indexed solid and cutout draws.
//! Keep SWVP, the full 32-byte layout and the ordinary fixed-function fallback.
use super::*;
use crate::{FogProgram, solid_fog::Policy};

#[derive(Default, Clone, Copy)]
pub struct SolidFogStats {
    pub draws: u64,
    pub vertices: u64,
    pub span: u64,
    pub switches: u64,
    pub dual: u64,
    pub env: u64,
    pub off: u64,
    pub vs: u64,
    pub fallback: u64,
    pub xyz: u64,
}

#[derive(Default)]
pub(super) struct Trial {
    pub policy: Option<Policy>,
    pub stats: SolidFogStats,
    shader: Option<IDirect3DVertexShader9>,
    rejected: bool,
    pub bound: bool,
}

impl Trial {
    pub fn reset(&mut self) {
        self.policy = None;
        self.bound = false;
        self.stats = SolidFogStats::default();
    }

    pub fn program(&self, original: FogProgram) -> FogProgram {
        self.policy
            .map_or(original, |policy| policy.program(original))
    }

    pub fn position(&self, original: FogProgram, actual: Option<FogProgram>) -> bool {
        !self.bound
            && (actual.is_some_and(FogProgram::position)
                || (actual == Some(FogProgram::Unfogged)
                    && self.policy == Some(Policy::KeepPosition)
                    && original.position()))
    }
}

impl Device {
    pub fn begin_solid_fog_trial(&mut self, path: u8) -> Result<()> {
        let Some(policy) = Policy::from_id(path) else {
            return Ok(());
        };
        self.solid_fog.policy = Some(policy);
        self.cached_state = None;
        if self.fog_shader.is_none() {
            self.solid_fog.stats.fallback = 1;
            return Ok(());
        }
        // Probe once during the lead-in. HAL caps describe the GPU, not the
        // shader versions the D3D9 software vertex processor can execute.
        if self.caps.software_vertices
            && !self.solid_fog.rejected
            && self.solid_fog.shader.is_none()
        {
            // SAFETY: same terminated SDK VS2 program as the hardware terrain pipeline.
            match unsafe {
                self.inner
                    .device
                    .CreateVertexShader(crate::terrain::bytecode().as_ptr())
            } {
                Ok(shader) => self.solid_fog.shader = Some(shader),
                Err(error) if is_device_lost(&error) => return Err(error.into()),
                Err(_) => self.solid_fog.rejected = true,
            }
        }
        if !policy.vertex_shader() {
            return Ok(());
        }
        if self.solid_fog.rejected || self.solid_fog.shader.is_none() {
            self.solid_fog.stats.fallback = 1;
            return Ok(());
        }

        self.vertex_pipeline(VertexEncoding::Full)?;
        // The FVF declares POSITION0, COLOR0, TEXCOORD0 and TEXCOORD1.
        // The programmable path writes TEXCOORD2 directly.
        self.state_cache.stage(
            &self.inner,
            2,
            D3DTSS_TEXTURETRANSFORMFLAGS,
            D3DTTFF_DISABLE.0 as u32,
        )?;
        self.state_cache
            .stage(&self.inner, 2, D3DTSS_TEXCOORDINDEX, 2)?;
        // SAFETY: the shader belongs to this device and accepts the full FVF.
        match unsafe {
            profile_call!(
                self.inner,
                SetVertexShader,
                self.inner
                    .device
                    .SetVertexShader(self.solid_fog.shader.as_ref())
            )
        } {
            Ok(()) => {
                self.solid_fog.bound = true;
                self.vertex_constants_dirty = true;
            }
            Err(error) => self.reject_solid_shader(error)?,
        }
        Ok(())
    }

    fn restore_solid_ffp(&mut self) -> windows::core::Result<()> {
        // SAFETY: restore the same full declaration used before the trial.
        unsafe {
            profile_call!(
                self.inner,
                SetVertexShader,
                self.inner.device.SetVertexShader(None)
            )?;
            self.inner.device.SetFVF(FVF)?;
        }
        self.solid_fog.bound = false;
        self.cached_state = None;
        Ok(())
    }

    fn reject_solid_shader(&mut self, error: windows::core::Error) -> windows::core::Result<()> {
        if is_device_lost(&error) {
            return Err(error);
        }
        self.solid_fog.stats.fallback = 1;
        self.solid_fog.rejected = true;
        self.restore_solid_ffp()
    }

    pub(super) fn upload_solid_transform(
        &mut self,
        world: &[f32; 16],
        view: &[f32; 16],
        projection: &[f32; 16],
    ) -> windows::core::Result<()> {
        let mut constants = crate::terrain::constants(world, view, projection);
        constants[7] = VertexEncoding::Full.scales();
        // SAFETY: eight contiguous float4 registers. c8 is local to the shader.
        let result = unsafe {
            self.inner
                .device
                .SetVertexShaderConstantF(0, constants.as_ptr().cast(), 8)
        };
        if let Err(error) = result {
            return self.reject_solid_shader(error);
        }
        self.vertex_constants_dirty = false;
        Ok(())
    }

    pub fn end_solid_fog_trial(&mut self) -> Result<SolidFogStats> {
        if self.solid_fog.bound {
            self.restore_solid_ffp()?;
        }
        self.cached_state = None;
        self.solid_fog.policy = None;
        Ok(self.solid_fog.stats)
    }

    // SAFETY: caller validates the ranges against the bound stream and index buffer.
    #[inline]
    pub(super) unsafe fn indexed_triangles(
        &mut self,
        base: i32,
        first: u32,
        vertices: u32,
        index: u32,
        triangles: u32,
    ) -> windows::core::Result<()> {
        let draw = |inner: &Inner| {
            // SAFETY: stream and index bindings stay fixed even on the fallback path.
            unsafe {
                profile_call!(
                    inner,
                    DrawIndexedPrimitive,
                    inner.device.DrawIndexedPrimitive(
                        D3DPT_TRIANGLELIST,
                        base,
                        first,
                        vertices,
                        index,
                        triangles
                    )
                )
            }
        };
        if let Err(error) = draw(&self.inner) {
            const NOT_AVAILABLE: HRESULT = HRESULT(0x8876086au32 as i32);
            if !self.solid_fog.bound || !matches!(error.code(), D3DERR_INVALIDCALL | NOT_AVAILABLE)
            {
                return Err(error);
            }
            // Some drivers only validate the shader/declaration pair on draw.
            // Retry only the refused range. FFP matrices have stayed up to date.
            self.reject_solid_shader(error)?;
            if self
                .shader_active
                .and_then(PixelProgram::fog)
                .is_some_and(FogProgram::position)
            {
                self.state_cache.stage(
                    &self.inner,
                    2,
                    D3DTSS_TEXCOORDINDEX,
                    D3DTSS_TCI_CAMERASPACEPOSITION | 2,
                )?;
                self.state_cache.stage(
                    &self.inner,
                    2,
                    D3DTSS_TEXTURETRANSFORMFLAGS,
                    D3DTTFF_COUNT3.0 as u32,
                )?;
            }
            draw(&self.inner)?;
        }
        if self.solid_fog.policy.is_some() {
            let mode = self.shader_active.and_then(PixelProgram::fog);
            let counts = &mut self.solid_fog.stats;
            counts.draws += 1;
            // All solid primitives are indexed quads. NumVertices can span holes.
            counts.vertices += u64::from(triangles) * 2;
            counts.span += u64::from(vertices);
            counts.vs += u64::from(self.solid_fog.bound);
            counts.dual += u64::from(mode == Some(FogProgram::Dual));
            counts.env += u64::from(mode == Some(FogProgram::Environment));
            counts.off += u64::from(mode == Some(FogProgram::Unfogged));
            counts.xyz += u64::from(
                self.terrain_encoding.is_none()
                    && self.state_cache.stage[2][D3DTSS_TEXCOORDINDEX.0 as usize]
                        == Some(D3DTSS_TCI_CAMERASPACEPOSITION | 2),
            );
        }
        Ok(())
    }
}
