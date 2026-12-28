//! One startup sample for the active HAL. DXGI reports capacity, not a
//! residency budget. Keep unknown distinct from a driver reporting zero.
use std::fmt;

type Pci = [u32; 4]; // Vendor, device, subsystem and revision.
type Luid = (i32, u32);

#[derive(Clone, Copy, Debug, Default)]
pub struct AdapterMemory {
    source: Option<&'static str>,
    video: Option<usize>,
    reserved: Option<usize>,
    shared: Option<usize>,
}

impl AdapterMemory {
    /// Conservative input to the Walk pool experiment. Shared RAM and
    /// reserved system memory must never count as dedicated video memory.
    pub fn index_growth_basis(self, headroom: Option<[u64; 3]>) -> u64 {
        let (Some(video), Some([physical, commit, address])) = (self.video, headroom) else {
            return 0;
        };
        (video as u64).min(physical).min(commit).min(address)
    }
}

impl fmt::Display for AdapterMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "vram_source={}", self.source.unwrap_or("unknown"))?;
        for (name, size) in [
            ("dedicated_video_bytes", self.video),
            ("dedicated_system_bytes", self.reserved),
            ("shared_system_bytes", self.shared),
        ] {
            write!(f, " {name}=")?;
            match size {
                Some(bytes) => write!(f, "{bytes}")?,
                None => f.write_str("unknown")?,
            }
        }
        Ok(())
    }
}

struct Candidate {
    pci: Pci,
    luid: Luid,
    bytes: [usize; 3],
}

// D3D9 and DXGI do not guarantee the same enumeration order. Never
// substitute a different adapter on LUID mismatch or sum several cards.
fn select(pci: Pci, luid: Option<Luid>, adapters: &[Candidate]) -> Option<AdapterMemory> {
    if pci[0] == 0 || pci[1] == 0 {
        return None;
    }
    let mut matches = adapters.iter().filter(|a| match luid {
        Some(id) => a.luid == id && a.pci[..2] == pci[..2],
        None => a.pci == pci,
    });
    let found = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    // SIZE_T may saturate on 32-bit Windows.
    let [video, reserved, shared] = found.bytes.map(|n| (n != usize::MAX).then_some(n));
    Some(AdapterMemory {
        source: Some(if luid.is_some() {
            "dxgi_luid"
        } else {
            "dxgi_pci"
        }),
        video,
        reserved,
        shared,
    })
}

#[cfg(windows)]
pub(crate) use win::query;

#[cfg(windows)]
mod win {
    use super::*;
    use libloading::os::windows::Library;
    use std::{
        ffi::{OsString, c_void},
        os::windows::ffi::OsStringExt,
        path::PathBuf,
    };
    use windows::{
        Win32::{
            Foundation::LUID,
            Graphics::{Direct3D9::*, Dxgi::*},
            System::SystemInformation::GetSystemDirectoryW,
        },
        core::{GUID, HRESULT, Interface, Type},
    };

    pub(crate) fn query(d3d: &IDirect3D9, id: &D3DADAPTER_IDENTIFIER9) -> AdapterMemory {
        probe(d3d, id).unwrap_or_default()
    }

    fn pci(id: &D3DADAPTER_IDENTIFIER9) -> Pci {
        [id.VendorId, id.DeviceId, id.SubSysId, id.Revision]
    }

    // Only create an enumeration interface. The existing classic device,
    // its resource pools and its reset semantics are unchanged.
    fn adapter_luid(d3d: &IDirect3D9, id: &D3DADAPTER_IDENTIFIER9) -> Result<Option<Luid>, ()> {
        type Create = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
        let Ok(lib) = Library::open_already_loaded("d3d9.dll") else {
            return Ok(None);
        };
        // SAFETY: Direct3DCreate9Ex's SDK ABI, writable outputs, live COM
        // interfaces. Drop the Ex reference before releasing the module.
        unsafe {
            let Ok(create) = lib.get::<Create>(b"Direct3DCreate9Ex\0") else {
                return Ok(None);
            };
            let mut raw = std::ptr::null_mut();
            if create(D3D_SDK_VERSION, &mut raw).is_err() {
                return Ok(None);
            }
            let ex: IDirect3D9Ex = Type::from_abi(raw).map_err(|_| ())?;
            let mut check = D3DADAPTER_IDENTIFIER9::default();
            ex.GetAdapterIdentifier(0, 0, &mut check).map_err(|_| ())?;
            if pci(&check) != pci(id) || ex.GetAdapterMonitor(0) != d3d.GetAdapterMonitor(0) {
                return Err(());
            }
            let mut luid = LUID::default();
            ex.GetAdapterLUID(0, &mut luid).map_err(|_| ())?;
            Ok(Some((luid.HighPart, luid.LowPart)))
        }
    }

    fn probe(d3d: &IDirect3D9, id: &D3DADAPTER_IDENTIFIER9) -> Option<AdapterMemory> {
        type Create = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
        let mut path = [0u16; 260];
        // SAFETY: the wrapper passes the length of this writable buffer.
        let len = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
        if len == 0 || len >= path.len() {
            return None;
        }
        let system = PathBuf::from(OsString::from_wide(&path[..len]));
        let luid = adapter_luid(d3d, id).ok()?;
        let mut adapters = Vec::new();
        // SAFETY: load the OS implementation by absolute path. The export
        // has the DXGI 1.1 ABI and receives the matching IID and out pointer.
        // All DXGI objects are released before unloading the library.
        unsafe {
            let lib = Library::new(system.join("dxgi.dll")).ok()?;
            let create = lib.get::<Create>(b"CreateDXGIFactory1\0").ok()?;
            let mut raw = std::ptr::null_mut();
            create(&IDXGIFactory1::IID, &mut raw).ok().ok()?;
            let factory: IDXGIFactory1 = Type::from_abi(raw).ok()?;
            for index in 0.. {
                let adapter = match factory.EnumAdapters1(index) {
                    Ok(adapter) => adapter,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => return None,
                };
                let desc = adapter.GetDesc1().ok()?;
                let skip = DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0;
                if desc.Flags & skip as u32 == 0 {
                    adapters.push(Candidate {
                        pci: [desc.VendorId, desc.DeviceId, desc.SubSysId, desc.Revision],
                        luid: (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart),
                        bytes: [
                            desc.DedicatedVideoMemory,
                            desc.DedicatedSystemMemory,
                            desc.SharedSystemMemory,
                        ],
                    });
                }
            }
        }
        select(pci(id), luid, &adapters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PCI: Pci = [0x10de, 0x0a75, 12, 1];

    fn card(luid: Luid, video: usize) -> Candidate {
        Candidate {
            pci: PCI,
            luid,
            bytes: [video, 0, 3 << 30],
        }
    }

    #[test]
    fn selects_the_hal_even_with_identical_pci_ids() {
        let pair = [card((1, 2), 256 << 20), card((2, 2), 512 << 20)];
        assert!(select(PCI, None, &pair).is_none());
        assert!(select(PCI, Some((3, 2)), &pair[..1]).is_none());
        assert!(select([1, 2, 3, 4], Some((1, 2)), &pair).is_none());
        let m = select(PCI, Some((2, 2)), &pair).unwrap();
        assert_eq!(m.video, Some(512 << 20));
        assert_eq!(m.index_growth_basis(Some([1 << 30; 3])), 512 << 20);
        for i in 0..3 {
            let mut ram = [1 << 30; 3];
            ram[i] = 200 << 20;
            assert_eq!(m.index_growth_basis(Some(ram)), 200 << 20);
        }
        assert_eq!(m.index_growth_basis(None), 0);
        assert_eq!(m.shared, Some(3 << 30));
        assert_eq!(m.source, Some("dxgi_luid"));
    }

    #[test]
    fn fallback_requires_a_unique_full_pci_match_and_preserves_zero() {
        let card = Candidate {
            pci: PCI,
            luid: (0, 1),
            bytes: [0, 64 << 20, usize::MAX],
        };
        assert!(
            select(
                [PCI[0], PCI[1], 5, PCI[3]],
                None,
                std::slice::from_ref(&card)
            )
            .is_none()
        );
        let m = select(PCI, None, &[card]).unwrap();
        assert_eq!(m.index_growth_basis(Some([1 << 30; 3])), 0);
        assert_eq!(
            AdapterMemory::default().index_growth_basis(Some([1 << 30; 3])),
            0
        );
        assert_eq!(
            m.to_string(),
            "vram_source=dxgi_pci dedicated_video_bytes=0 dedicated_system_bytes=67108864 shared_system_bytes=unknown"
        );
        assert!(
            AdapterMemory::default()
                .to_string()
                .contains("dedicated_video_bytes=unknown")
        );
    }
}
