//! The known DLLs, as Windows 2000's loader takes them (LdrpInitializeProcess,
//! LdrpCheckForKnownDll): smss maps each DLL its `KnownDLLs` key lists into an image section named
//! by its file name in `\KnownDlls`, beside `KnownDllPath`, a symbolic link to the directory they
//! come from (`C:\WINNT\system32`).
//!
//! - **The process's initialization** opens `\KnownDlls` (DIRECTORY_QUERY | DIRECTORY_TRAVERSE) and
//!   reads `KnownDllPath`'s target, both kept for the process's life (the directory's handle, the
//!   path on the process heap). Without the directory (a boot without smss) or its link, the
//!   process has no known DLLs and every module is searched for, as before.
//! - **A module the lists do not hold**, named without a path, is first looked for in `\KnownDlls`:
//!   a section of its formed name there (compared without regard to case) is mapped instead of any
//!   file the search would find, so a DLL of a known DLL's name in the program's directory loses to
//!   the system's; its full name is `KnownDllPath`'s target, a backslash and the name. A name with
//!   a path, and a name `\KnownDlls` does not hold, are searched for as before. A module already in
//!   the lists is found there first, whatever its file (the lists are looked at before
//!   `\KnownDlls`).

use core::sync::atomic::AtomicU32;

use rtl::nt::access::{SECTION_MAP_EXECUTE, SECTION_MAP_READ, SECTION_QUERY};
use rtl::nt::OBJ_CASE_INSENSITIVE;

use super::*;

/// The rights the loader asks: the directory's look-ups, the link's reading.
const DIRECTORY_QUERY: u32 = 0x0001;
const DIRECTORY_TRAVERSE: u32 = 0x0002;
const SYMBOLIC_LINK_QUERY: u32 = 0x0001;

/// `\KnownDlls`'s handle (zero: the process has no known DLLs), and `KnownDllPath`'s target: its
/// block on the process heap and its length in units. Set once, by the process's initialization,
/// under the loader lock, before any load looks at them.
static DIRECTORY: AtomicU32 = AtomicU32::new(0);
static PATH_AT: AtomicU32 = AtomicU32::new(0);
static PATH_LENGTH: AtomicU32 = AtomicU32::new(0);

/// The counted string over `units` (at most 32,767 of them, as every name here is), for a
/// service that only reads it.
fn counted(units: &[u16]) -> UnicodeString {
    let bytes = (2 * units.len()) as u16;
    UnicodeString {
        length: bytes,
        maximum_length: bytes,
        buffer: units.as_ptr().cast_mut(),
    }
}

/// The attributes naming `name` from the directory `root` (zero: from the namespace's root),
/// compared without regard to case.
fn named<'a>(root: u32, name: &'a UnicodeString) -> ObjectAttributes<'a> {
    ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: root,
        object_name: name,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: 0,
        security_quality_of_service: 0,
    }
}

/// `KnownDllPath`'s target in `\KnownDlls` (`directory`) into `out`: its length; none without
/// the link, or for an empty target.
fn known_dll_path(directory: u32, out: &mut [u16]) -> Option<usize> {
    let name = rtl::cstr::ascii_units::<12>("KnownDllPath");
    let link =
        service::open_symbolic_link_object(&named(directory, &counted(&name)), SYMBOLIC_LINK_QUERY)
            .ok()?;
    let mut target = UnicodeString {
        length: 0,
        maximum_length: (2 * out.len()) as u16,
        buffer: out.as_mut_ptr(),
    };
    let status = service::query_symbolic_link_object(link, &mut target);
    service::close(link);
    let length = usize::from(target.length) / 2;
    (status == STATUS_SUCCESS && length != 0 && length <= out.len()).then_some(length)
}

/// Open `\KnownDlls` and read `KnownDllPath` for the process's life (see the module doc), on the
/// process's first thread, before its image's imports load. Never inlined: the path's buffer
/// stays out of the loads' frames.
#[inline(never)]
pub(super) fn open_known_dlls(memory: &mut Mapped) {
    let name = rtl::cstr::ascii_units::<10>("\\KnownDlls");
    let Ok(directory) = service::open_directory_object(
        &named(0, &counted(&name)),
        DIRECTORY_QUERY | DIRECTORY_TRAVERSE,
    ) else {
        return;
    };
    let mut path = [0u16; MAX_PATH];
    let kept = known_dll_path(directory, &mut path).and_then(|length| {
        let at = sys::process_heap().alloc(&Native, 0, 2 * length)? as u32;
        // A fresh block of the path's units.
        for (index, &unit) in path[..length].iter().enumerate() {
            memory.write(at + 2 * index as u32, unit);
        }
        Some((at, length))
    });
    let Some((at, length)) = kept else {
        service::close(directory);
        return;
    };
    PATH_AT.store(at, Relaxed);
    PATH_LENGTH.store(length as u32, Relaxed);
    DIRECTORY.store(directory, Relaxed);
}

/// A known DLL's section, opened: its handle, and the module's full name (`length` units in its
/// block).
pub(super) struct KnownSection {
    pub(super) section: u32,
    length: usize,
    path: HeapUnits,
}

impl KnownSection {
    /// The module's full name: `KnownDllPath`'s target, a backslash, its name.
    pub(super) fn path(&self) -> &[u16] {
        &self.path[..self.length]
    }
}

/// The known DLL's section for the module `name` (formed: its default extension supplied), opened
/// to be mapped (LdrpCheckForKnownDll): none for a name with a path, a process without known DLLs,
/// or a name `\KnownDlls` does not hold. STATUS_NO_MEMORY when its full name finds no room. Never
/// inlined: its frame ends before the load goes on.
#[inline(never)]
pub(super) fn open_known(memory: &Mapped, name: &[u16]) -> Result<Option<KnownSection>, u32> {
    let directory = DIRECTORY.load(Relaxed);
    if directory == 0 || modules::has_path(name) {
        return Ok(None);
    }
    let access = SECTION_MAP_READ | SECTION_MAP_EXECUTE | SECTION_QUERY;
    let Ok(section) = service::open_section(&named(directory, &counted(name)), access) else {
        return Ok(None);
    };
    let (at, root) = (PATH_AT.load(Relaxed), PATH_LENGTH.load(Relaxed) as usize);
    let length = root + 1 + name.len();
    let Some(mut path) = HeapUnits::new(length + 1) else {
        service::close(section);
        return Err(STATUS_NO_MEMORY);
    };
    for (index, unit) in path[..root].iter_mut().enumerate() {
        *unit = memory.read(at + 2 * index as u32);
    }
    path[root] = u16::from(b'\\');
    path[root + 1..length].copy_from_slice(name);
    Ok(Some(KnownSection {
        section,
        length,
        path,
    }))
}
