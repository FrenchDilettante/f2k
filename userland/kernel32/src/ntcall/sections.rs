//! Sections and their views, and an image section's information.

use core::mem::size_of;

use rtl::nt::access::SECTION_ALL_ACCESS;
use rtl::pod::Pod;

use super::seam::{checked, created, pointer, written, Created, NtStatus};
use crate::nt::{self, ObjectAttributes};

/// SECTION_IMAGE_INFORMATION, NT 5.0's (0x30 bytes): an image section's entry point, stack sizes,
/// subsystem and characteristics (NtQuerySection's SectionImageInformation). Its addresses are
/// another process's, 32-bit on any host.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SectionImageInformation {
    pub transfer_address: u32,
    pub zero_bits: u32,
    pub maximum_stack_size: u32,
    pub committed_stack_size: u32,
    pub subsystem_type: u32,
    pub subsystem_version: u32,
    pub gp_value: u32,
    pub image_characteristics: u16,
    pub dll_characteristics: u16,
    pub machine: u16,
    pub image_contains_code: u8,
    pub spare: u8,
    pub loader_flags: u32,
    pub reserved: [u32; 2],
}

const _: () = assert!(size_of::<SectionImageInformation>() == 0x30);

// SAFETY: integers, laid out without padding (the assertion above).
unsafe impl Pod for SectionImageInformation {}

/// NtCreateSection: a section of the file (zero: of the paging file) of the maximum size (none:
/// the file's), with the protection and allocation attributes given, or the named one the
/// attributes bind.
pub fn create_section(
    access: u32,
    attributes: Option<&ObjectAttributes>,
    maximum: Option<&i64>,
    protect: u32,
    allocation: u32,
    file: u32,
) -> Result<Created, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes and the maximum
    // size (live references, or null for none).
    created(|handle| unsafe {
        nt::NtCreateSection(
            handle,
            access,
            pointer(attributes),
            pointer(maximum),
            protect,
            allocation,
            file,
        )
    })
}

/// An image section's protection and allocation attributes.
const PAGE_EXECUTE: u32 = 0x10;
const SEC_IMAGE: u32 = 0x0100_0000;

/// NtCreateSection of an image (SEC_IMAGE, PAGE_EXECUTE) over an open file: the section's handle.
pub fn create_image_section(file: u32) -> Result<u32, NtStatus> {
    create_section(
        SECTION_ALL_ACCESS,
        None,
        None,
        PAGE_EXECUTE,
        SEC_IMAGE,
        file,
    )
    .map(|section| section.handle)
}

/// NtOpenSection: a handle with `access` to the section the attributes name.
pub fn open_section(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes.
    written(|handle| unsafe { nt::NtOpenSection(handle, access, attributes) })
}

/// A view NtMapViewOfSection maps: `size` bytes (zero: to the section's end) from `offset`, at
/// `base` (zero: anywhere), with the inherit disposition, the allocation type and the protection.
pub struct View {
    pub base: usize,
    pub size: usize,
    pub offset: i64,
    pub inherit: u32,
    pub allocation: u32,
    pub protect: u32,
}

/// NtMapViewOfSection: the view of the section mapped into the process; its base.
pub fn map_view_of_section(section: u32, process: u32, view: View) -> Result<usize, NtStatus> {
    let (mut base, mut size, mut offset) = (view.base, view.size, view.offset);
    // SAFETY: ntdll's export: it reads and writes the locals above. The view is new memory: it
    // overlays nothing of the process's (the service refuses an address already in use).
    checked(unsafe {
        nt::NtMapViewOfSection(
            section,
            process,
            &raw mut base,
            0,
            0,
            &raw mut offset,
            &raw mut size,
            view.inherit,
            view.allocation,
            view.protect,
        )
    })?;
    Ok(base)
}

/// A view of a section kernel32 maps for itself, read-write, into the calling process: its bytes,
/// unmapped when dropped. Other views may map the same pages (shared memory, as a file mapping's),
/// which kernel32 reads and writes through one view at a time.
pub struct MappedView {
    base: usize,
    size: usize,
}

impl MappedView {
    /// NtMapViewOfSection: the whole section mapped read-write anywhere in the calling process
    /// (ViewShare), as kernel32 maps a section it reads and writes itself (a ToolHelp snapshot).
    pub fn map(section: u32) -> Result<MappedView, NtStatus> {
        const PAGE_READWRITE: u32 = 0x04;
        const VIEW_SHARE: u32 = 1;
        let (mut base, mut size, mut offset) = (0usize, 0usize, 0i64);
        // SAFETY: ntdll's export: it reads and writes the locals above. The view is new memory:
        // it overlays nothing of the process's.
        checked(unsafe {
            nt::NtMapViewOfSection(
                section,
                crate::base::CURRENT_PROCESS,
                &raw mut base,
                0,
                0,
                &raw mut offset,
                &raw mut size,
                VIEW_SHARE,
                0,
                PAGE_READWRITE,
            )
        })?;
        Ok(MappedView { base, size })
    }
}

impl core::ops::Deref for MappedView {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: the view's `size` bytes are mapped read-write from its mapping to its drop, and
        // reached through this value alone in kernel32 (see `MappedView`).
        unsafe { core::slice::from_raw_parts(self.base as *const u8, self.size) }
    }
}

impl core::ops::DerefMut for MappedView {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `deref`, borrowed mutably through the view.
        unsafe { core::slice::from_raw_parts_mut(self.base as *mut u8, self.size) }
    }
}

impl Drop for MappedView {
    fn drop(&mut self) {
        let _ = unmap_view_of_section(crate::base::CURRENT_PROCESS, self.base);
    }
}

/// NtUnmapViewOfSection: the view of the process holding `base` unmapped (kernel32 maps no view
/// for itself beyond a [`MappedView`]'s life: a view is its caller's, unmapped when the caller
/// asks).
pub fn unmap_view_of_section(process: u32, base: usize) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over plain values; nothing kernel32 itself uses lies in a caller's
    // view.
    checked(unsafe { nt::NtUnmapViewOfSection(process, base) })
}

/// SectionImageInformation, NtQuerySection's class 1.
const SECTION_IMAGE_INFORMATION: u32 = 1;

/// NtQuerySection: an image section's SECTION_IMAGE_INFORMATION.
pub fn query_image(section: u32) -> Result<SectionImageInformation, NtStatus> {
    let mut information = SectionImageInformation::default();
    let bytes = information.as_bytes_mut();
    // SAFETY: ntdll's export, into the structure's bytes.
    checked(unsafe {
        nt::NtQuerySection(
            section,
            SECTION_IMAGE_INFORMATION,
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information)
}
