//! Single-level, sparsely populated atlas. Its caller owns the virtual tiles,
//! so the driver needs no managed mirror of the whole page.
use super::*;
use std::cell::Ref;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;

pub fn stream_error_code(error: &(dyn std::error::Error + 'static)) -> u64 {
    error
        .downcast_ref::<windows::core::Error>()
        .map_or(0, |e| u64::from(e.code().0 as u32))
}

struct Surfaces {
    texture: Texture,
    target: IDirect3DSurface9,
    strip: IDirect3DSurface9,
    width: u32,
    height: u32,
}

type Handle = RefCell<Option<Surfaces>>;

#[derive(Default)]
pub struct StreamPage {
    surfaces: Rc<Handle>,
}

impl StreamPage {
    pub fn texture(&self) -> Option<Ref<'_, Texture>> {
        Ref::filter_map(self.surfaces.borrow(), |p| p.as_ref().map(|s| &s.texture)).ok()
    }

    pub fn staging_bytes(&self) -> usize {
        self.surfaces
            .borrow()
            .as_ref()
            .map_or(0, |s| (s.width * s.height * 4) as usize)
    }

    pub fn release(&self) {
        self.surfaces.borrow_mut().take();
    }
}

// Registrations belong to Inner so that a Reset from a replacement renderer
// also releases the suspended renderer's default-pool texture and level view.
#[derive(Default)]
pub(super) struct Registry(RefCell<Vec<Weak<Handle>>>);

impl Registry {
    pub(super) fn release_all(&self) -> Result<()> {
        let mut entries = self.0.borrow_mut();
        for entry in entries.iter().filter_map(Weak::upgrade) {
            entry.try_borrow_mut()?.take();
        }
        entries.clear();
        Ok(())
    }

    fn register(&self, page: &StreamPage) {
        let mut entries = self.0.borrow_mut();
        let handle = Rc::downgrade(&page.surfaces);
        entries.retain(|p| p.strong_count() != 0 && !p.ptr_eq(&handle));
        entries.push(handle);
    }
}

impl Device {
    /// Only published cells (including their gutters) may be sampled. After
    /// Reset, texture() returns None until the owner restores its occupied cells.
    /// Successful attempts add the creation, clear and staging intervals in order.
    pub fn allocate_stream_page(
        &mut self,
        page: &StreamPage,
        side: u32,
        width: u32,
        height: u32,
        times: Option<&mut [Duration; 3]>,
    ) -> Result<()> {
        if width == 0
            || height == 0
            || width > side
            || height > side
            || side > self.caps.max_texture
            || side > i32::MAX as u32
            || u64::from(width) * u64::from(height) > (512 << 10) / 4
            || page.texture().is_some()
        {
            return Err("D3D9 invalid atlas page or staging strip".into());
        }
        let mut raw = None;
        let mut strip = None;
        let mark = || times.as_ref().map(|_| Instant::now());
        let start = mark();
        let (created, cleared);
        // SAFETY: the owner thread creates matching, non-multisampled
        // A8R8G8B8 surfaces on this device with no shared handles.
        let (raw, base, target, strip) = unsafe {
            self.inner.device.CreateTexture(
                side,
                side,
                1,
                D3DUSAGE_RENDERTARGET as u32,
                D3DFMT_A8R8G8B8,
                D3DPOOL_DEFAULT,
                &mut raw,
                ptr::null_mut(),
            )?;
            let raw = raw.ok_or("D3D9 atlas texture missing")?;
            let base = raw.cast::<IDirect3DBaseTexture9>()?;
            let target = raw.GetSurfaceLevel(0)?;
            created = mark();
            // Preserve the transparent background even with wide filter footprints.
            // No CPU-side full-page upload and no switch of the active render target.
            self.inner.device.ColorFill(&target, ptr::null(), 0)?;
            cleared = mark();
            self.inner.device.CreateOffscreenPlainSurface(
                width,
                height,
                D3DFMT_A8R8G8B8,
                D3DPOOL_SYSTEMMEM,
                &mut strip,
                ptr::null_mut(),
            )?;
            (
                raw,
                base,
                target,
                strip.ok_or("D3D9 staging strip missing")?,
            )
        };
        let texture = Texture {
            mip_backup: None,
            raw,
            base,
            owner: self.inner.clone(),
            width: side,
            height: side,
            levels: 1,
            bytes: u64::from(side).pow(2) * 4,
        };
        self.inner.stream_pages.register(page);
        *page.surfaces.borrow_mut() = Some(Surfaces {
            texture,
            target,
            strip,
            width,
            height,
        });
        if let (Some([create, clear, stage]), Some(start), Some(created), Some(cleared)) =
            (times, start, created, cleared)
        {
            *create += created.duration_since(start);
            *clear += cleared.duration_since(created);
            *stage += cleared.elapsed();
        }
        Ok(())
    }

    /// Stage only the contiguous strip being replaced. Both surfaces are
    /// unlocked at UpdateSurface and its source never contains clean gaps.
    pub fn upload_strip(
        &mut self,
        page: &StreamPage,
        [x, y, width, height]: [u32; 4],
        rgba: &[u8],
    ) -> Result<()> {
        let surfaces = page.surfaces.borrow();
        let s = surfaces.as_ref().ok_or("D3D9 atlas page not resident")?;
        if !Rc::ptr_eq(&s.texture.owner, &self.inner)
            || width == 0
            || height == 0
            || width > s.width
            || height > s.height
            || x > s.texture.width - width
            || y > s.texture.height - height
            || rgba.len() != (width * height * 4) as usize
        {
            return Err("D3D9 atlas upload outside page or strip".into());
        }
        let rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let dest = POINT {
            x: x as i32,
            y: y as i32,
        };
        let row = width as usize * 4;
        let mut lock = D3DLOCKED_RECT::default();
        // SAFETY: matching format, same device, validated dimensions. No row
        // extends past the lock and the scratch surface is never published.
        unsafe {
            profile_call!(
                self.inner,
                LockTexture,
                s.strip.LockRect(&mut lock, &rect, 0)
            )?;
            if lock.pBits.is_null()
                || lock.Pitch < row as i32
                || u64::from(height - 1) * lock.Pitch as u64 + row as u64 > isize::MAX as u64
            {
                profile_call!(self.inner, UnlockTexture, s.strip.UnlockRect())?;
                return Err("D3D9 invalid atlas staging lock".into());
            }
            let copy = crate::texture_upload::row_copy(row);
            for (n, source) in rgba.chunks_exact(row).enumerate() {
                let target = lock.pBits.cast::<u8>().add(n * lock.Pitch as usize);
                copy(std::slice::from_raw_parts_mut(target, row), source);
            }
            profile_call!(self.inner, UnlockTexture, s.strip.UnlockRect())?;
            self.inner
                .device
                .UpdateSurface(&s.strip, &rect, &s.target, &dest)?;
        }
        self.uploads += rgba.len() as u64;
        profile_count!(self.inner, |c| c.upload_bytes[3] += rgba.len() as u64);
        Ok(())
    }
}
