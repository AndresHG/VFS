//! Whether this computer has a graphics card the more precise model can use (VFS-69 R2), asked
//! only when «Avanzado» opens. The trial after the download is what proves it (R4).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Graphics {
    Usable,
    /// None, or only an emulated one.
    Missing,
    /// The graphics worker is not made for this system.
    Unsupported,
}

/// Every Mac with Apple silicon has one.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn detect() -> Graphics {
    Graphics::Usable
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub fn detect() -> Graphics {
    match windows_card::any() {
        Some(true) => Graphics::Usable,
        _ => Graphics::Missing,
    }
}

#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64")
)))]
pub fn detect() -> Graphics {
    Graphics::Unsupported
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows_card {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Dxgi::{IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    use windows_core::{Interface, GUID, HRESULT};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    type CreateFactory = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
    type CreateDevice =
        unsafe extern "system" fn(*mut c_void, i32, *const GUID, *mut *mut c_void) -> HRESULT;

    /// `D3D_FEATURE_LEVEL_11_0`, the least the graphics runtime works with.
    const LEVEL_11_0: i32 = 0xb000;
    /// `IID_ID3D12Device`.
    const DEVICE: GUID = GUID::from_u128(0x189819f1_1db6_4b57_be54_1821339b85f7);

    /// A system function, loaded here so that starting the app does not load its library (R8).
    fn system(
        library: &str,
        name: &std::ffi::CStr,
    ) -> Option<unsafe extern "system" fn() -> isize> {
        let library: Vec<u16> = library.encode_utf16().chain([0]).collect();
        // SAFETY: both names end in a zero and outlive the calls. The library stays loaded.
        unsafe {
            let module = LoadLibraryExW(
                library.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, name.as_ptr().cast())
        }
    }

    /// Whether a card that is not emulated can run Direct3D 12.
    pub fn any() -> Option<bool> {
        let factory = system("dxgi.dll", c"CreateDXGIFactory1")?;
        let device = system("d3d12.dll", c"D3D12CreateDevice")?;
        // SAFETY: the signatures are the documented ones of the two functions; the factory is
        // owned by the wrapper, and with no place for a device none is created.
        unsafe {
            let factory: CreateFactory = std::mem::transmute(factory);
            let device: CreateDevice = std::mem::transmute(device);
            let mut raw = std::ptr::null_mut();
            factory(&IDXGIFactory1::IID, &mut raw).ok().ok()?;
            let factory = IDXGIFactory1::from_raw(raw);
            let mut cards = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
            Some(cards.any(|card| {
                card.GetDesc1()
                    .is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
                    && device(card.as_raw(), LEVEL_11_0, &DEVICE, std::ptr::null_mut()).is_ok()
            }))
        }
    }
}
