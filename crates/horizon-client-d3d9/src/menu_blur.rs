//! Native menu background blur. All six passes stay on the HAL.
use super::*;
use crate::menu_blur_program::{self as program, MAX_TAPS};

const PASSES: usize = 6;
const BLUR_FVF: u32 = D3DFVF_XYZRHW | D3DFVF_TEX1;
const TARGET_BUDGET: u64 = 64 * 1024 * 1024;

struct Target {
    texture: IDirect3DBaseTexture9,
    surface: IDirect3DSurface9,
}

impl Target {
    fn new(device: &IDirect3DDevice9, size: [u32; 2], format: D3DFORMAT) -> Result<Self> {
        let mut texture = None;
        // SAFETY: bounded window dimensions, one non-multisampled level and a native RT format.
        unsafe {
            device.CreateTexture(
                size[0],
                size[1],
                1,
                D3DUSAGE_RENDERTARGET as u32,
                format,
                D3DPOOL_DEFAULT,
                &mut texture,
                ptr::null_mut(),
            )?;
            let texture = texture.ok_or("D3D9 menu blur target missing")?;
            Ok(Self {
                surface: texture.GetSurfaceLevel(0)?,
                texture: texture.cast()?,
            })
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    targets: Option<[Target; 2]>,
    shaders: [Option<IDirect3DPixelShader9>; MAX_TAPS],
    refused: bool,
    reported_unavailable: bool,
}

impl State {
    fn refuse(&mut self, reason: std::fmt::Arguments<'_>) {
        self.refused = true;
        self.targets = None;
        if !self.reported_unavailable {
            self.reported_unavailable = true;
            log::warn!("D3D9 menu blur unavailable ({reason})");
        }
    }

    fn prepare(
        &mut self,
        device: &IDirect3DDevice9,
        size: [u32; 2],
        format: D3DFORMAT,
        taps: usize,
    ) -> Result<()> {
        if self.targets.is_none() {
            self.targets = Some([
                Target::new(device, size, format)?,
                Target::new(device, size, format)?,
            ]);
        }
        for count in [MAX_TAPS.min(taps), (taps - 1) % MAX_TAPS + 1] {
            if self.shaders[count - 1].is_none() {
                let words = program::words(count);
                // SAFETY: a complete, END-terminated ps_2_0 program lives through the call.
                self.shaders[count - 1] =
                    Some(unsafe { device.CreatePixelShader(words.as_ptr())? });
            }
        }
        Ok(())
    }
}

impl Device {
    pub fn release_menu_blur(&self) {
        let mut blur = self.inner.menu_blur.borrow_mut();
        blur.targets = None;
        blur.refused = false;
    }

    pub fn blur_menu_background(&mut self, radius: f32) -> Result<()> {
        if !self.scene || !(1.0..=64.0).contains(&radius) {
            return Ok(());
        }
        let radius = radius.round_ties_even() as u32;
        let inner = self.inner.clone();
        let mut blur = inner.menu_blur.borrow_mut();
        if blur.refused {
            return Ok(());
        }
        let size = [self.present.BackBufferWidth, self.present.BackBufferHeight];
        let bytes = u64::from(size[0]) * u64::from(size[1]) * u64::from(self.caps.color_bits / 4);
        let filters = (D3DPTFILTERCAPS_MINFLINEAR | D3DPTFILTERCAPS_MAGFLINEAR) as u32;
        let available = self.caps.raw.PixelShaderVersion >= 0xffff0200
            && self.caps.raw.TextureFilterCaps & filters == filters
            && size
                .into_iter()
                .all(|n| n != 0 && n <= self.caps.max_texture)
            && bytes <= TARGET_BUDGET;
        if !available {
            blur.refuse(format_args!("shader, filter or target limits for {size:?}"));
            return Ok(());
        }
        if let Err(error) = blur.prepare(
            &inner.device,
            size,
            self.present.BackBufferFormat,
            radius as usize + 1,
        ) {
            return Self::menu_blur_failed(&mut blur, "preparing targets or shaders", error);
        }

        let targets = blur.targets.as_ref().unwrap();
        // SAFETY: the presentation chain stays on this device. The prefix of the HUD
        // was drawn into this backbuffer, after any resolution-scale resolve.
        let main = unsafe {
            inner
                .presentation
                .borrow()
                .as_ref()
                .ok_or("D3D9 menu blur has no presentation")?
                .chain
                .GetBackBuffer(0, D3DBACKBUFFER_TYPE_MONO)?
        };
        if let Err(error) = self.copy_menu_background(&main, &targets[0].surface) {
            return if self.scene {
                Self::menu_blur_failed(&mut blur, "copying the backdrop", error)
            } else {
                Err(error)
            };
        }
        self.shader_active = None;
        let passes = self.draw_menu_blur(&blur, size, radius);
        // Restore even after a failed pass. These RTs have the window's exact
        // size and sample count, so its depth surface was never detached.
        // SAFETY: on the owner thread with a live scene and matching target.
        let restored = unsafe {
            let d = &inner.device;
            let texture = d.SetTexture(0, None);
            let light = d.SetTexture(2, None);
            let shader = d.SetPixelShader(None);
            let fvf = d.SetFVF(FVF);
            let target = d.SetRenderTarget(0, &main);
            texture.and(light).and(shader).and(fvf).and(target)
        };
        self.state_cache = StateCache::default();
        self.cached_state = None;
        self.shader_active = None;
        self.fog_constants = None;
        self.screen_active = false;
        self.terrain_encoding = None;
        restored?;
        if let Err(error) = passes {
            return Self::menu_blur_failed(&mut blur, "drawing filter passes", error);
        }
        // Six passes end on the first target. Publish only a complete effect.
        if let Err(error) = self.copy_menu_background(&targets[0].surface, &main) {
            return if self.scene {
                Self::menu_blur_failed(&mut blur, "publishing the backdrop", error)
            } else {
                Err(error)
            };
        }
        Ok(())
    }

    fn menu_blur_failed(
        blur: &mut State,
        stage: &str,
        error: Box<dyn std::error::Error>,
    ) -> Result<()> {
        if is_device_lost(error.as_ref()) {
            return Err(error);
        }
        blur.refuse(format_args!("{stage}, {error}"));
        Ok(())
    }

    fn copy_menu_background(
        &mut self,
        src: &IDirect3DSurface9,
        dst: &IDirect3DSurface9,
    ) -> Result<()> {
        let d = &self.inner.device;
        // SAFETY: StretchRect requires distinct DEFAULT surfaces and a closed scene.
        self.scene = false;
        unsafe { d.EndScene()? };
        let copied = unsafe { d.StretchRect(src, ptr::null(), dst, ptr::null(), D3DTEXF_NONE) };
        unsafe { d.BeginScene()? };
        self.scene = true;
        copied?;
        Ok(())
    }

    fn draw_menu_blur(&mut self, blur: &State, size: [u32; 2], radius: u32) -> Result<()> {
        let targets = blur.targets.as_ref().unwrap();
        let device = self.inner.device.clone();
        let d = &device;
        let [width, height] = size.map(|n| n as f32);
        // D3D9's integer pixel centers need the half-pixel screen offset.
        let quad = [
            [-0.5, -0.5, 0.0, 1.0, 0.0, 0.0],
            [width - 0.5, -0.5, 0.0, 1.0, 1.0, 0.0],
            [-0.5, height - 0.5, 0.0, 1.0, 0.0, 1.0],
            [width - 0.5, height - 0.5, 0.0, 1.0, 1.0, 1.0],
        ];
        let steps = [[1.0 / width, 0.0], [0.0, 1.0 / height]];
        // Constants are uploaded as contiguous float4 registers per batch.
        let tap_count = radius as usize + 1;
        let mut horizontal = [[0.0f32; 4]; 65];
        let mut vertical = [[0.0f32; 4]; 65];
        for (i, (offset, weight)) in program::taps(radius).enumerate() {
            horizontal[i] = [offset * steps[0][0], 0.0, weight, 0.0];
            vertical[i] = [0.0, offset * steps[1][1], weight, 0.0];
        }
        // SAFETY: bounded PS2 constants and a local four-vertex XYZRHW strip;
        // source and destination never alias, with depth and scissor disabled.
        unsafe {
            profile_call!(self.inner, SetVertexShader, d.SetVertexShader(None))?;
            d.SetFVF(BLUR_FVF)?;
            for (state, value) in [
                (D3DRS_ZENABLE, 0),
                (D3DRS_ZWRITEENABLE, 0),
                (D3DRS_ALPHATESTENABLE, 0),
                (D3DRS_CULLMODE, D3DCULL_NONE.0 as u32),
                (D3DRS_SCISSORTESTENABLE, 0),
                (D3DRS_FOGENABLE, 0),
                (D3DRS_SRCBLEND, D3DBLEND_ONE.0 as u32),
                (D3DRS_DESTBLEND, D3DBLEND_ONE.0 as u32),
            ] {
                self.state_cache.render(&self.inner, state, value)?;
            }
            for (state, value) in [
                (D3DSAMP_MINFILTER, D3DTEXF_LINEAR.0 as u32),
                (D3DSAMP_MAGFILTER, D3DTEXF_LINEAR.0 as u32),
                (D3DSAMP_MIPFILTER, D3DTEXF_NONE.0 as u32),
                (D3DSAMP_ADDRESSU, D3DTADDRESS_CLAMP.0 as u32),
                (D3DSAMP_ADDRESSV, D3DTADDRESS_CLAMP.0 as u32),
            ] {
                self.state_cache.sampler(&self.inner, 0, state, value)?;
            }
            for pass in 0..PASSES {
                let source = pass % 2;
                profile_call!(self.inner, SetTexture, d.SetTexture(0, None))?;
                d.SetRenderTarget(0, &targets[1 - source].surface)?;
                profile_call!(
                    self.inner,
                    SetTexture,
                    d.SetTexture(0, &targets[source].texture)
                )?;
                self.binds += 1;
                let constants = if source == 0 { &horizontal } else { &vertical };
                for (i, batch) in constants[..tap_count].chunks(MAX_TAPS).enumerate() {
                    self.state_cache.render(
                        &self.inner,
                        D3DRS_ALPHABLENDENABLE,
                        u32::from(i != 0),
                    )?;
                    profile_call!(
                        self.inner,
                        SetPixelShader,
                        d.SetPixelShader(blur.shaders[batch.len() - 1].as_ref())
                    )?;
                    d.SetPixelShaderConstantF(0, batch.as_ptr().cast(), batch.len() as u32)?;
                    profile_call!(
                        self.inner,
                        DrawPrimitive,
                        d.DrawPrimitiveUP(
                            D3DPT_TRIANGLESTRIP,
                            2,
                            quad.as_ptr().cast(),
                            size_of::<[f32; 6]>() as u32
                        )
                    )?;
                    profile_count!(self.inner, |c| c.draw(false, 4, 2, 0, true));
                    self.record_draw();
                }
            }
        }
        Ok(())
    }
}
