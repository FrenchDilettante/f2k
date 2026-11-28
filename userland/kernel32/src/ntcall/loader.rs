//! The loader: modules found, loaded and unloaded, their exports and their headers.

use super::seam::{checked, pointer, written, NtStatus};
use crate::nt::{self, UnicodeString};

/// LdrGetDllHandle: the handle of the loaded module the name names.
pub fn get_dll_handle(name: &UnicodeString) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the counted name (its buffer holds its length), into the local
    // handle; no path, no characteristics.
    written(|handle| unsafe {
        nt::LdrGetDllHandle(core::ptr::null(), core::ptr::null(), name, handle)
    })
}

/// LdrLoadDll: the module the name names, loaded (or its count raised); its handle.
pub fn load_dll(name: &UnicodeString) -> Result<u32, NtStatus> {
    load_dll_with(name, None)
}

/// LdrLoadDll with the characteristics given (IMAGE_FILE_EXECUTABLE_IMAGE: a module loaded from
/// the volume is not resolved); its handle.
pub fn load_dll_with(name: &UnicodeString, characteristics: Option<u32>) -> Result<u32, NtStatus> {
    let mut handle = 0;
    let characteristics = characteristics
        .as_ref()
        .map_or(core::ptr::null(), |value| value);
    // SAFETY: ntdll's export, over the counted name (its buffer holds its length) and the local
    // characteristics or null, into the local handle; no path.
    checked(unsafe { nt::LdrLoadDll(core::ptr::null(), characteristics, name, &raw mut handle) })?;
    Ok(handle)
}

/// LdrUnloadDll: one reference to the module fewer.
pub fn unload_dll(module: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export; a handle naming no module is refused, not followed.
    checked(unsafe { nt::LdrUnloadDll(module) })
}

/// LdrDisableThreadCalloutsForDll: the DLL's thread notifications turned off.
pub fn disable_thread_callouts(module: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export; a handle naming no module is refused, not followed.
    checked(unsafe { nt::LdrDisableThreadCalloutsForDll(module) })
}

/// LdrGetProcedureAddress: the address of the module's export named by the counted name, or by
/// its ordinal for no name; the address, or the lookup's status.
pub fn get_procedure_address(
    module: u32,
    name: Option<&nt::AnsiString>,
    ordinal: u32,
) -> (NtStatus, u32) {
    let mut address = 0;
    // SAFETY: ntdll's export, over the counted name (its buffer holds its length) or null, into
    // the local address.
    let status =
        unsafe { nt::LdrGetProcedureAddress(module, pointer(name), ordinal, &raw mut address) };
    (status, address)
}

/// RtlImageNtHeader: the NT headers of an image mapped in the calling process at `base` (its own
/// image, whose headers stay mapped for its life), copied out; none when ntdll finds none.
pub fn image_nt_header(base: usize) -> Option<rtl::image::ImageNtHeaders32> {
    // SAFETY: ntdll's export, over the base of a mapped image; it reads only the image's headers.
    let headers = unsafe { nt::RtlImageNtHeader(base) };
    // SAFETY: the headers ntdll found, inside the mapped image, read unaligned.
    (!headers.is_null()).then(|| unsafe { headers.read_unaligned() })
}
