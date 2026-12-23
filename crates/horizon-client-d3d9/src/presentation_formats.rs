//! Probe native display modes and matching depth without allocating surfaces.
use super::*;

pub(super) fn choose(
    d3d: &IDirect3D9,
    desktop: D3DFORMAT,
    color: crate::ColorDepth,
) -> Result<(D3DFORMAT, D3DFORMAT)> {
    let colors: &[D3DFORMAT] = match color {
        crate::ColorDepth::Bits16 => &[D3DFMT_R5G6B5, D3DFMT_X8R8G8B8, D3DFMT_A8R8G8B8],
        crate::ColorDepth::Bits32 => &[D3DFMT_X8R8G8B8, D3DFMT_A8R8G8B8],
    };
    // Keep D24 precision ahead of the color preference. RGB565 must not silently
    // introduce a D16 precision regression in distant terrain or entity overlays.
    for depth in [D3DFMT_D24X8, D3DFMT_D16] {
        for &backbuffer in colors {
            // SAFETY: read-only adapter capability probes; no user pointers escape.
            let supported = unsafe {
                d3d.CheckDeviceType(0, D3DDEVTYPE_HAL, desktop, backbuffer, BOOL(1))
                    .is_ok()
                    && d3d
                        .CheckDeviceFormat(
                            0,
                            D3DDEVTYPE_HAL,
                            desktop,
                            D3DUSAGE_DEPTHSTENCIL as u32,
                            D3DRTYPE_SURFACE,
                            depth,
                        )
                        .is_ok()
                    && d3d
                        .CheckDepthStencilMatch(0, D3DDEVTYPE_HAL, desktop, backbuffer, depth)
                        .is_ok()
            };
            if supported {
                return Ok((backbuffer, depth));
            }
        }
    }
    Err("D3D9 HAL: no compatible windowed color/depth pair".into())
}

/// Exclusive mode cannot rely on the desktop's windowed color conversion.
/// Enumerate the exact mode on the same adapter used to create the device.
pub(super) fn exclusive(
    d3d: &IDirect3D9,
    width: u32,
    height: u32,
    hz: u32,
    color: crate::ColorDepth,
) -> Result<(D3DFORMAT, D3DFORMAT, u32)> {
    if width == 0 || height == 0 || hz == 0 {
        return Err("D3D9 exclusive mode requires an explicit size and refresh rate".into());
    }
    let available = |format| {
        let wanted = D3DDISPLAYMODE {
            Width: width,
            Height: height,
            RefreshRate: hz,
            Format: format,
        };
        // SAFETY: read-only probes on adapter zero. The mode output is a
        // writable stack value, and the driver retains no pointers to it.
        unsafe {
            (0..d3d.GetAdapterModeCount(0, format)).any(|i| {
                let mut mode = D3DDISPLAYMODE::default();
                d3d.EnumAdapterModes(0, format, i, &mut mode).is_ok() && mode == wanted
            }) && d3d
                .CheckDeviceFormat(
                    0,
                    D3DDEVTYPE_HAL,
                    format,
                    0,
                    D3DRTYPE_TEXTURE,
                    D3DFMT_A8R8G8B8,
                )
                .is_ok()
        }
    };
    let rgb565 = color == crate::ColorDepth::Bits16 && available(D3DFMT_R5G6B5);
    let rgb888 = available(D3DFMT_X8R8G8B8);
    // As in windowed mode, preserve depth precision before trying D16.
    // A8R8G8B8 is a valid back buffer on an X8R8G8B8 display if the HAL
    // accepts the pair. It is not an enumerable display format itself.
    for depth in [D3DFMT_D24X8, D3DFMT_D16] {
        for (present, display, buffer) in [
            (rgb565, D3DFMT_R5G6B5, D3DFMT_R5G6B5),
            (rgb888, D3DFMT_X8R8G8B8, D3DFMT_X8R8G8B8),
            (rgb888, D3DFMT_X8R8G8B8, D3DFMT_A8R8G8B8),
        ] {
            // SAFETY: read-only capability probes for this fullscreen pair.
            if present
                && unsafe {
                    d3d.CheckDeviceType(0, D3DDEVTYPE_HAL, display, buffer, BOOL(0))
                        .is_ok()
                        && d3d
                            .CheckDeviceFormat(
                                0,
                                D3DDEVTYPE_HAL,
                                display,
                                D3DUSAGE_DEPTHSTENCIL as u32,
                                D3DRTYPE_SURFACE,
                                depth,
                            )
                            .is_ok()
                        && d3d
                            .CheckDepthStencilMatch(0, D3DDEVTYPE_HAL, display, buffer, depth)
                            .is_ok()
                }
            {
                return Ok((buffer, depth, hz));
            }
        }
    }
    Err(format!("D3D9 HAL: no compatible exclusive mode for {width}x{height} at {hz} Hz").into())
}
