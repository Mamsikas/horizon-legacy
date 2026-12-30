//! A separate bounded XYZRHW stream: CPU-projected GUI needs no software T&L.
use super::*;
use crate::{FoilScreenVertex, ScreenVertex};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Layout {
    #[default]
    Plain,
    Foil,
}

impl Layout {
    fn fvf(self) -> u32 {
        D3DFVF_XYZRHW
            | D3DFVF_DIFFUSE
            | match self {
                Self::Plain => D3DFVF_TEX1,
                Self::Foil => D3DFVF_TEX2,
            }
    }

    fn stride(self) -> usize {
        match self {
            Self::Plain => size_of::<ScreenVertex>(),
            Self::Foil => size_of::<FoilScreenVertex>(),
        }
    }
}

#[derive(Default)]
pub(super) struct Stream {
    raw: Option<IDirect3DVertexBuffer9>,
    capacity: usize,
    ring: Ring,
    layout: Layout,
    pub(super) serial: u64,
}
pub struct ScreenTriangles {
    owner: Rc<Inner>,
    serial: u64,
    first: u32,
    count: u32,
}
impl Device {
    pub fn stage_screen(&mut self, vertices: &[ScreenVertex]) -> Result<ScreenTriangles> {
        self.stage_projected(bytemuck::cast_slice(vertices), Layout::Plain)
    }
    pub fn stage_foil_screen(&mut self, vertices: &[FoilScreenVertex]) -> Result<ScreenTriangles> {
        self.stage_projected(bytemuck::cast_slice(vertices), Layout::Foil)
    }
    fn stage_projected(&mut self, bytes: &[u8], layout: Layout) -> Result<ScreenTriangles> {
        let stride = layout.stride();
        if layout == Layout::Foil && self.caps.raw.MaxStreamStride < stride as u32 {
            return Err("D3D9 foil screen stride exceeds HAL limit".into());
        }
        debug_assert_eq!(bytes.len() % stride, 0);
        let count = bytes.len() / stride;
        if count == 0 || count % 3 != 0 || count > self.max_vertices() {
            return Err("D3D9 screen upload exceeds complete triangle/caps limits".into());
        }
        let capacity = self.max_vertices() * stride;
        if self.screen.capacity < capacity {
            // Keep the original buffer until the first TEX2 upload succeeds in
            // allocating a larger, mixed-format buffer. Pass FVF 0 for mixed
            // storage and select the actual format explicitly at draw time.
            let fvf = if layout == Layout::Plain {
                layout.fvf()
            } else {
                0
            };
            let mut raw = None;
            // SAFETY: max_vertices caps the allocation at 65,532 vertices.
            // These vertices are already transformed, so DEFAULT is GPU input;
            // SOFTWAREPROCESSING is deliberately absent, even on a SWVP HAL.
            unsafe {
                profile_call!(
                    self.inner,
                    CreateVertexBuffer,
                    self.inner.device.CreateVertexBuffer(
                        capacity as u32,
                        (D3DUSAGE_DYNAMIC | D3DUSAGE_WRITEONLY) as u32,
                        fvf,
                        D3DPOOL_DEFAULT,
                        &mut raw,
                        ptr::null_mut(),
                    )
                )?;
            }
            self.screen.raw = raw;
            self.screen.capacity = capacity;
            self.screen.ring.reset();
        }
        // A previous byte offset need not be a whole vertex at the new
        // stride. DISCARD on a switch, keeping the original index limit.
        if self.screen.layout != layout {
            self.screen.layout = layout;
            self.screen.ring.reset();
        }
        // A failed lock or unlock invalidates old tokens. Publish the new
        // cursor only on success so a retry always starts with DISCARD.
        self.screen.serial = 0;
        let mut ring = std::mem::take(&mut self.screen.ring);
        let (offset, discard) = ring
            .reserve(bytes.len(), capacity)
            .ok_or("D3D9 screen stream overflow")?;
        if discard {
            self.state_cache.stream.invalidate();
        }
        let serial = self
            .inner
            .stream_sequence
            .get()
            .checked_add(1)
            .ok_or("D3D9 upload sequence exhausted")?;
        let buffer = self
            .screen
            .raw
            .as_ref()
            .ok_or("D3D9 missing screen buffer")?;
        // SAFETY: bounded lock/copy; NOOVERWRITE appends and DISCARD renames
        // on wrap. No locked memory or raw COM resource escapes this function.
        unsafe {
            let mut memory = ptr::null_mut();
            profile_call!(
                self.inner,
                LockVertex,
                buffer.Lock(
                    offset as u32,
                    bytes.len() as u32,
                    &mut memory,
                    if discard {
                        D3DLOCK_DISCARD
                    } else {
                        D3DLOCK_NOOVERWRITE
                    } as u32,
                )
            )?;
            if memory.is_null() {
                profile_call!(self.inner, UnlockVertex, buffer.Unlock())?;
                return Err("D3D9 empty screen lock".into());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), memory.cast::<u8>(), bytes.len());
            profile_call!(self.inner, UnlockVertex, buffer.Unlock())?;
        }
        self.inner.stream_sequence.set(serial);
        self.screen.ring = ring;
        self.screen.serial = serial;
        self.uploads += bytes.len() as u64;
        self.stream_uploads += bytes.len() as u64;
        self.stream_locks += 1;
        profile_count!(self.inner, |c| c.upload_bytes[1] += bytes.len() as u64);
        Ok(ScreenTriangles {
            owner: self.inner.clone(),
            serial,
            first: (offset / stride) as u32,
            count: count as u32,
        })
    }
    pub fn draw_screen(
        &mut self,
        vertices: &ScreenTriangles,
        range: std::ops::Range<u32>,
    ) -> Result<()> {
        if !Rc::ptr_eq(&vertices.owner, &self.inner)
            || vertices.serial != self.screen.serial
            || range.start > range.end
            || range.end > vertices.count
            || range.start % 3 != 0
            || range.end % 3 != 0
        {
            return Err("D3D9 stale or invalid screen triangle range".into());
        }
        if range.is_empty() {
            return Ok(());
        }
        let buffer = self
            .screen
            .raw
            .as_ref()
            .ok_or("D3D9 missing screen stream")?;
        // SAFETY: ownership/generation/range were checked; world draws restore
        // their FVF/shader through vertex_pipeline before using their streams.
        unsafe {
            if self.screen_active != Some(self.screen.layout) {
                profile_call!(
                    self.inner,
                    SetVertexShader,
                    self.inner.device.SetVertexShader(None)
                )?;
                self.inner.device.SetFVF(self.screen.layout.fvf())?;
                self.terrain_encoding = None;
                self.screen_active = Some(self.screen.layout);
            }
            self.state_cache.bind_stream(
                &self.inner,
                buffer,
                self.screen.layout.stride() as u32,
                self.caps.software_vertices,
            )?;
            profile_call!(
                self.inner,
                DrawPrimitive,
                self.inner.device.DrawPrimitive(
                    D3DPT_TRIANGLELIST,
                    vertices.first + range.start,
                    range.len() as u32 / 3,
                )
            )?;
        }
        profile_count!(self.inner, |c| c.draw(
            false,
            range.len() as u32,
            range.len() as u32 / 3,
            0,
            true
        ));
        self.record_draw();
        Ok(())
    }
    pub fn draw_screen_triangles(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        let limit = self.max_vertices() / 3 * 3;
        for chunk in vertices.chunks(limit) {
            let staged = self.stage_screen(chunk)?;
            self.draw_screen(&staged, 0..chunk.len() as u32)?;
        }
        Ok(())
    }
}
