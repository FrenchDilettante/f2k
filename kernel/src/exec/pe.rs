//! PE32 image parsing, export lookup and import resolution for the image loader.
//!
//! Pure logic over a byte slice, with no kernel state: [`Image::parse`] validates a PE32 image's
//! headers and section table — a program or a DLL, told apart by the file header's DLL flag — and
//! keeps a view of them: the NT headers, copied out, and the section table, left in the bytes and
//! read row by row on demand ([`Image::sections`]). [`Image::map_into`] builds the in-memory image
//! under the eager mapping rule (headers verbatim, then each section's raw bytes, zero-fill to the
//! section extent), [`Image::exports`] reads the export directory of a mapped image, and
//! [`Image::snap_imports`] resolves the import directory module by module through a
//! caller-supplied resolver, writing addresses into the IAT slots. The kernel snaps no import at
//! run time (ntdll's loader snaps every module's, in user mode): the import walk is the tests',
//! reading the corpus binaries' imports against the built DLLs. The structures are Windows' own
//! (`rtl::image`), each read whole from the bytes.
//!
//! Every image maps at its own preferred base (no relocation machinery exists): the base must be a
//! 64 KiB multiple and the image must fit below the kernel window.
//!
//! Failure discipline: questions of identity ("is this an image we load?") come back as
//! [`Reject`]s, a header that would read past its bytes or a section whose raw data lies past the
//! file's end among them ([`Reject::Truncated`]: any file a program names is parsed). Malformed
//! bytes past the parse (an export table reading out of the image) make a lookup find nothing: no
//! bytes read from the disk panic the kernel. The tests' import walk panics naming the violated
//! contract: a run-to-completion program must have at least one live import, so a snap that
//! resolves nothing is a contract violation, not a success.
//!
//! The pieces: the types and the bounds-checked reads here; the headers' parse and the section
//! table ([`headers`]); the identity rules a program or a kernel module must meet ([`identity`]);
//! the mapping ([`map`]); the export directory ([`exports`]); the tests' import walk
//! ([`imports`]).

mod exports;
mod headers;
mod identity;
#[cfg(test)]
mod imports;
mod map;
#[cfg(test)]
mod testing;

#[cfg(target_arch = "x86")]
pub use exports::exports_of_mapped;
pub use exports::{same_module, split_forwarder, Export, Exports, ForwardTarget};
use rtl::image::ImageNtHeaders32;
use rtl::pod::Pod;

/// The granularity a preferred base must be a multiple of (the format's 64 KiB rule).
const IMAGE_BASE_ALIGNMENT: u32 = 0x1_0000;

/// The end of user space: an image must end at or below it.
pub const USER_SPACE_END: u32 = crate::mem::paging::KERNEL_BASE;

/// The largest image this loader will map.
pub const MAX_IMAGE_SIZE: u32 = 0x0100_0000;

/// The section-count cap.
const MAX_SECTIONS: usize = 96;

/// Why an image is not loadable. Identity questions only: bytes that merely do not describe a
/// loadable PE32 image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// No DOS-header magic.
    NotDos,
    /// No PE signature at the NT-header offset.
    NotPe,
    /// Not an i386 image.
    WrongMachine,
    /// Not a PE32 (32-bit) optional header.
    NotPe32,
    /// More data directories than the format allows.
    TooManyDirectories,
    /// The optional header is too small to hold its directories.
    OptionalHeaderTooSmall,
    /// No sections.
    NoSections,
    /// More sections than the loader accepts.
    TooManySections,
    /// The section table does not fit inside the header region.
    TableOutsideHeaders,
    /// The header region does not fit inside the image.
    HeadersOutsideImage,
    /// The alignment bundle is violated.
    BadAlignment,
    /// SizeOfImage does not match the section layout.
    SizeOfImageMismatch,
    /// The preferred base is not a 64 KiB multiple (zero included).
    ImageBaseUnaligned,
    /// The image does not fit below the end of user space at its preferred base.
    ImageOutsideUserSpace,
    /// A program for a subsystem F2K has no server for (neither a Windows GUI, console or native
    /// image).
    WrongSubsystem,
    /// A program without an entry point (a DLL may have none).
    NoEntryPoint,
    /// A DLL where a program was asked for.
    NotAProgram,
    /// A program where a kernel module (a native image or a DLL) was asked for.
    NotADll,
    /// A kernel module whose extent at its preferred base runs past the address space.
    ImageOutsideKernelSpace,
    /// The entry point is not inside an executable section.
    EntryNotExecutable,
    /// Sections are not contiguous and ordered.
    SectionDiscontiguous,
    /// A section's raw data reaches past its mapped extent.
    RawBeyondExtent,
    /// A section occupies no address space.
    ZeroExtent,
    /// The image exceeds the loader's size cap.
    ImageTooLarge,
    /// A header, the section table or a section's raw data lies past the bytes (or the file).
    Truncated,
}

/// One section-table row, with the zero-raw-size fix applied (a section with no raw data has no
/// meaningful raw offset either).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    pub name: [u8; 8],
    pub virtual_size: u32,
    pub virtual_address: u32,
    pub raw_size: u32,
    pub raw_offset: u32,
    pub characteristics: u32,
}

/// The access a section's pages map with, from its characteristics; the access of a page several
/// sections share is their union (`|=`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Protection {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl core::ops::BitOrAssign for Protection {
    fn bitor_assign(&mut self, other: Protection) {
        self.read |= other.read;
        self.write |= other.write;
        self.execute |= other.execute;
    }
}

/// A parsed PE32 image: a view of its headers, borrowing the bytes it was parsed from. The NT
/// headers are copied out (a few hundred bytes); the section table stays in the bytes, its rows
/// read on demand, so an image fits a system service's small gate stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image<'a> {
    nt: ImageNtHeaders32,
    /// The section table: the file header's count of whole rows, inside the header region (the
    /// parse checked both).
    table: &'a [u8],
}

/// Why an import did not resolve: the resolver has no module by that name, or the module has no
/// such entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresolved {
    NoModule,
    NoEntry,
}

/// The bytes `[off, off + len)` of `bytes`, if they lie inside it.
fn span(bytes: &[u8], off: usize, len: usize) -> Option<&[u8]> {
    bytes.get(off..off.checked_add(len)?)
}

/// The header `T` at `off` in `bytes`: one that does not lie inside them is a truncated image.
fn read_struct<T: Pod>(bytes: &[u8], off: usize) -> Result<T, Reject> {
    T::read_from(bytes, off).ok_or(Reject::Truncated)
}

/// The NUL-terminated string at `off`, if there is one: None when `off` lies past the end, no NUL
/// follows before it, or the bytes are not UTF-8.
pub(crate) fn get_cstr(bytes: &[u8], off: usize) -> Option<&str> {
    let tail = bytes.get(off..)?;
    let end = tail.iter().position(|&b| b == 0)?;
    core::str::from_utf8(&tail[..end]).ok()
}

/// Whether `[off, off + len)` lies inside `bytes`: a header range that does not is a truncated
/// image.
fn fits(bytes: &[u8], off: usize, len: usize) -> Result<(), Reject> {
    span(bytes, off, len).map(|_| ()).ok_or(Reject::Truncated)
}

/// `v` rounded up to a multiple of `align` (which must be nonzero), in 64 bits: a section's sizes
/// come from the file and may be anything, and their rounding must not wrap.
fn round_up(v: u32, align: u32) -> u64 {
    u64::from(v).next_multiple_of(u64::from(align))
}
