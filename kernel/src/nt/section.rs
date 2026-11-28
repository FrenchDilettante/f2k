//! The section services: NtCreateSection, NtOpenSection, NtMapViewOfSection,
//! NtUnmapViewOfSection and NtQuerySection. kernel32's CreateFileMappingA, OpenFileMappingA,
//! MapViewOfFile and UnmapViewOfFile are Win32 code over these, as on Windows 2000, and its
//! CreateProcess asks NtQuerySection for an image's entry point and stack sizes.
//!
//! A section is of a file opened for reading, or of the paging file (no file handle). A paging
//! file's section owns its frames (`mem::vm::SectionFrames`), zeroed as views first need them; a
//! file's data section is a section of its file's one data segment (`ob::Segment`, NT's data
//! control area: see [`data`]), whose frames are the file's pages, read as views first need them
//! and following the file's later writes. Every view maps the frames, so a write through one view
//! shows in all of them, of every section of the file; a PAGE_WRITECOPY view maps them
//! copy-on-write, its writes its own. A view is a reservation of its own in the process's address
//! space (MEM_MAPPED), on the 64 KiB allocation granularity. A section is an object (see
//! [`crate::ob`]), named in `\BaseNamedObjects` through the shared create and open (`nt::sync`): it
//! lives while a handle or a view references it. A file's segment holds the file object it was
//! made from, so the file stays open — and cannot be truncated or deleted — while it is mapped.
//!
//! A view's protection needs the section handle's access, as Windows 2000 checks it when it
//! references the handle (SECTION_MAP_WRITE for a read-write view, SECTION_MAP_READ for the others:
//! STATUS_ACCESS_DENIED), and a read-write view needs a section made read-write
//! (STATUS_SECTION_PROTECTION). The view keeps the most it may become ([`view_maximum`]): a later
//! protection change gives its pages nothing more, so a view through a read-only handle, or of a
//! read-only section, never writes the section's frames, and a copy-on-write view's writes stay its
//! own. A view's allocation protection is its own, as a query reports it.
//!
//! The pieces: a section's creation and handles ([`create`]), image sections ([`image`]), data
//! sections' segments ([`data`]), views ([`view`]) and their pages ([`pages`]), and NtQuerySection
//! ([`query`]).

use crate::status::*;

mod create;
mod data;
mod image;
mod pages;
mod query;
mod view;

#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use create::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use data::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use image::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use pages::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use query::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use view::*;

/// The page protections a section and a view take.
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_WRITECOPY: u32 = 0x08;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;

/// NtCreateSection's allocation attributes.
const SEC_FILE: u32 = 0x0080_0000;
const SEC_IMAGE: u32 = 0x0100_0000;
const SEC_RESERVE: u32 = 0x0400_0000;
const SEC_COMMIT: u32 = 0x0800_0000;
const SEC_NOCACHE: u32 = 0x1000_0000;

/// NtMapViewOfSection's inherit dispositions, and the allocation types it takes: top-down (a data
/// view without a base takes the highest free range) and SEC_NO_CHANGE (the view's protection
/// fixed; not enforced).
const VIEW_SHARE: u32 = 1;
const VIEW_UNMAP: u32 = 2;
const MEM_TOP_DOWN: u32 = 0x10_0000;
const SEC_NO_CHANGE: u32 = 0x40_0000;

// The section access rights a view's protection needs, and the generic rights' mapping onto them.
use rtl::nt::access::{
    GENERIC_ALL,
    GENERIC_EXECUTE,
    GENERIC_READ,
    GENERIC_WRITE,
    MAXIMUM_ALLOWED,
    SECTION_MAP_EXECUTE,
    SECTION_MAP_READ,
    SECTION_MAP_WRITE,
    SECTION_QUERY,
};

/// The allocation granularity: views start on it, and view offsets are multiples of it.
const GRANULARITY: u32 = crate::mem::vm::GRANULARITY;

/// The section access a handle's granted access amounts to, its generic rights mapped as the
/// section type maps them.
fn section_access(access: u32) -> u32 {
    let mut granted = access & 0x00FF_FFFF;
    if access & (GENERIC_ALL | MAXIMUM_ALLOWED) != 0 {
        granted |= crate::ob::SECTION_ALL_ACCESS;
    }
    if access & GENERIC_READ != 0 {
        granted |= SECTION_QUERY | SECTION_MAP_READ;
    }
    if access & GENERIC_WRITE != 0 {
        granted |= SECTION_MAP_WRITE;
    }
    if access & GENERIC_EXECUTE != 0 {
        granted |= SECTION_MAP_EXECUTE;
    }
    granted
}

#[cfg(not(target_arch = "x86"))]
pub use host::*;

/// The host builds' section services (see `nt::unserved`): they run against the target's object
/// manager and address space.
#[cfg(not(target_arch = "x86"))]
mod host {
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};

    /// A section is gone: the host has no frames to give back.
    pub fn release_frames(_frames: crate::mem::vm::SectionFrames, _parked: Option<u32>) {}

    /// A segment's caching: the host has no frames to park.
    pub fn park_segment(_segment: crate::ob::SegmentId) {}

    unserved! {
        create_section(UserPtr<u32>, u32, UserAddr, UserPtr<u64>, u32, u32, Handle);
        open_section(UserPtr<u32>, u32, UserAddr);
        map_view_of_section(Handle, Handle, UserPtr<u32>, u32, u32, UserPtr<u64>, UserPtr<u32>, u32, u32, u32);
        unmap_view_of_section(Handle, UserAddr);
        query_section(Handle, u32, UserAddr, u32, UserPtr<u32>);
    }
}

/// A failed rule's Win32 error, as kernel32 hands it on (the tests' expectations).
#[cfg(test)]
fn error<T: core::fmt::Debug>(result: Result<T, NtStatus>) -> u32 {
    rtl::status::dos_error(result.expect_err("the call fails").0)
}

/// The exit0 program's image, for the image tests.
#[cfg(test)]
const EXIT0: &[u8] = include_bytes!("../../../tests/core/exit0/exit0.exe");
