//! The section calls a native program makes, wrapped safely, as smss maps the known DLLs: an image
//! section of a file made, named in a directory (NtCreateSection with SEC_IMAGE), and a view of a
//! section in the program's own address space (NtMapViewOfSection, NtUnmapViewOfSection), read a
//! byte at a time by address ([`View::byte`]) and unmapped when dropped; and a DLL loaded, or a
//! loaded one's handle found, by the loader (LdrLoadDll, LdrGetDllHandle), as a test of the known
//! DLLs loads one.

use core::marker::PhantomData;

use crate::object::ObjectAttributes;
use crate::sys::{checked, Handle, Status, UnicodeString};

/// SECTION_ALL_ACCESS: every right on the section, as smss makes the known DLLs' sections.
pub const SECTION_ALL_ACCESS: u32 = 0x000F_001F;

/// The page protections: the image section's (its pages then take their own sections'), and a
/// view's.
const PAGE_READONLY: u32 = 0x02;
const PAGE_EXECUTE: u32 = 0x10;
/// SEC_IMAGE: the file is mapped as the image it holds.
const SEC_IMAGE: u32 = 0x0100_0000;
/// ViewUnmap: the view is not inherited by the program's children.
const VIEW_UNMAP: u32 = 2;
/// STATUS_IMAGE_NOT_AT_BASE: an image's view mapped away from its preferred base (a success).
pub const STATUS_IMAGE_NOT_AT_BASE: Status = 0x4000_0003;

/// NtCurrentProcess.
const CURRENT_PROCESS: u32 = 0xFFFF_FFFF;

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn NtCreateSection(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
        maximum: *const u64,
        protection: u32,
        allocation: u32,
        file: u32,
    ) -> Status;
    fn NtMapViewOfSection(
        section: u32,
        process: u32,
        base: *mut u32,
        zero_bits: u32,
        commit: u32,
        offset: *mut u64,
        size: *mut u32,
        inherit: u32,
        allocation: u32,
        protection: u32,
    ) -> Status;
    fn NtUnmapViewOfSection(process: u32, base: u32) -> Status;
    fn LdrLoadDll(
        path: *const u16,
        characteristics: *const u32,
        name: *const UnicodeString,
        handle: *mut u32,
    ) -> Status;
    fn LdrGetDllHandle(
        path: *const u16,
        characteristics: *const u32,
        name: *const UnicodeString,
        handle: *mut u32,
    ) -> Status;
}

/// IMAGE_FILE_EXECUTABLE_IMAGE, LdrLoadDll's characteristic for a DLL loaded without resolving it
/// (kernel32's DONT_RESOLVE_DLL_REFERENCES): mapped and listed, its imports not snapped, its entry
/// point never called.
const UNRESOLVED: u32 = 0x0002;

/// LdrLoadDll: the module `name` names (a name, or a path), loaded or referenced once more, without
/// resolving it when `unresolved`: its handle (its base).
pub fn load_dll(name: &[u16], unresolved: bool) -> Result<u32, Status> {
    let name = UnicodeString::of(name)?;
    let characteristics = if unresolved { UNRESOLVED } else { 0 };
    let mut handle = 0;
    // SAFETY: the name and the characteristics borrowed for the call, the handle's slot on this
    // frame; no search path (the loader's own).
    checked(unsafe {
        LdrLoadDll(
            core::ptr::null(),
            &raw const characteristics,
            &raw const name,
            &raw mut handle,
        )
    })?;
    Ok(handle)
}

/// LdrGetDllHandle: the handle of the loaded module `name` names (a name, or a full path).
pub fn dll_handle(name: &[u16]) -> Result<u32, Status> {
    let name = UnicodeString::of(name)?;
    let mut handle = 0;
    // SAFETY: as load_dll's, without characteristics.
    checked(unsafe {
        LdrGetDllHandle(
            core::ptr::null(),
            core::ptr::null(),
            &raw const name,
            &raw mut handle,
        )
    })?;
    Ok(handle)
}

/// NtCreateSection: an image section (SEC_IMAGE) of the file `file` names (opened to read and
/// execute), named `name` in the directory `root`, with `attributes` (OBJ_CASE_INSENSITIVE,
/// OBJ_PERMANENT), all of a section's rights.
pub fn create_image_section(
    root: &Handle,
    name: &[u16],
    attributes: u32,
    file: &Handle,
) -> Result<Handle, Status> {
    let name = UnicodeString::of(name)?;
    let attributes = ObjectAttributes::new(Some(root), &name, attributes);
    let mut raw = 0;
    // SAFETY: the handle's slot on this frame, the attributes and their name borrowed for the call;
    // no maximum size (the image's).
    checked(unsafe {
        NtCreateSection(
            &raw mut raw,
            SECTION_ALL_ACCESS,
            &raw const attributes,
            core::ptr::null(),
            PAGE_EXECUTE,
            SEC_IMAGE,
            file.raw(),
        )
    })?;
    Ok(Handle::owned(raw))
}

/// A read-only view of a section in the program's own address space, unmapped when dropped.
pub struct View {
    base: u32,
    size: u32,
    /// Not sent to another thread: the view is read in place.
    owned: PhantomData<*const u8>,
}

impl View {
    /// NtMapViewOfSection: the whole of the section `section` names, wherever the system places
    /// it (an image's view at its preferred base when free, elsewhere when not), read-only.
    pub fn map(section: &Handle) -> Result<View, Status> {
        let (mut base, mut size) = (0u32, 0u32);
        // SAFETY: the base and size on this frame, which the call reads and writes; no offset. A
        // new view takes free addresses only: nothing of the program's is overwritten.
        let status = unsafe {
            NtMapViewOfSection(
                section.raw(),
                CURRENT_PROCESS,
                &raw mut base,
                0,
                0,
                core::ptr::null_mut(),
                &raw mut size,
                VIEW_UNMAP,
                0,
                PAGE_READONLY,
            )
        };
        if status != STATUS_IMAGE_NOT_AT_BASE {
            checked(status)?;
        }
        Ok(View {
            base,
            size,
            owned: PhantomData,
        })
    }

    /// The view's base address.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// The byte at the address `at`: zero outside the view.
    pub fn byte(&self, at: u32) -> u8 {
        if at.wrapping_sub(self.base) >= self.size {
            return 0;
        }
        // SAFETY: an address inside the view, mapped readable while `self` lives (it unmaps when
        // dropped); read by value, no reference kept.
        unsafe { (at as usize as *const u8).read_volatile() }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the view this value mapped, unmapped once; nothing refers into it (it is read a
        // byte at a time, by value).
        unsafe { NtUnmapViewOfSection(CURRENT_PROCESS, self.base) };
    }
}
