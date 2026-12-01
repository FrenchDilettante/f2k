//! The search for a module's file, as Windows 2000's loader looks for one (see the loader's module
//! doc): a module the lists hold found by its name or its path, and a file found where Windows 2000
//! looks — the program's directory, the current directory, the system directories under the
//! system root (KUSER_SHARED_DATA's NtSystemRoot), then PATH — and opened to be mapped, the file
//! opened to read and execute, shared for reading and deleting, synchronously, never a directory.

use rtl::file::{
    FILE_NON_DIRECTORY_FILE,
    FILE_SHARE_DELETE,
    FILE_SHARE_READ,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
use rtl::nt::access::{FILE_EXECUTE, FILE_READ_DATA, SYNCHRONIZE};
use rtl::nt::OBJ_CASE_INSENSITIVE;

use super::*;

/// KUSER_SHARED_DATA, as far as its NtSystemRoot (`C:\WINNT`, NUL-terminated): the one place every
/// system path comes from.
#[repr(C)]
struct SharedData {
    tick_count_low: u32,
    tick_count_multiplier: u32,
    /// InterruptTime, SystemTime and TimeZoneBias: KSYSTEM_TIMEs (LowPart, High1Time, High2Time).
    times: [[u32; 3]; 3],
    image_number_low: u16,
    image_number_high: u16,
    nt_system_root: [u16; MAX_PATH],
}

/// Where every process maps KUSER_SHARED_DATA, read-only.
const SHARED_DATA: usize = 0x7FFE_0000;

/// KUSER_SHARED_DATA.
fn shared_data() -> &'static SharedData {
    // SAFETY: the shared data page, mapped read-only into every process for its whole life.
    unsafe { &*(SHARED_DATA as *const SharedData) }
}

/// The environment variable the search's last places come from.
const PATH: [u16; 4] = [b'P' as u16, b'A' as u16, b'T' as u16, b'H' as u16];

/// The longest PATH the search reads, in units (a longer one is cut there).
const PATH_ROOM: usize = 512;

/// The entry of the module `name` names (see `rtl::modules::by_name`; a name with a path made
/// absolute first, RtlGetFullPathName_U's way). Under the loader lock.
pub(super) fn find(memory: &Mapped, name: &[u16]) -> Option<Module> {
    // The name with its default extension, terminated (the zeroes past it).
    let mut formed = [0u16; NAME_ROOM];
    let length = modules::module_name(name, &mut formed[..NAME_ROOM - 1])?;
    if !modules::has_path(&formed[..length]) {
        return modules::by_name(memory, ldr(), &formed[..length]);
    }
    find_by_path(memory, &formed[..length + 1])
}

/// The entry of the module whose formed name `formed` (terminated) has a path: the name made
/// absolute (RtlGetFullPathName_U) on the process heap (no room there: none found), matched
/// against the modules' full paths. Never inlined: its frame ends before a load goes on.
#[inline(never)]
fn find_by_path(memory: &Mapped, formed: &[u16]) -> Option<Module> {
    let mut full = HeapUnits::new(MAX_PATH + 1)?;
    // SAFETY: the formed name is terminated; the buffer holds its length in units.
    let bytes = unsafe {
        curdir::rtl_get_full_path_name_u(
            formed.as_ptr(),
            2 * full.len() as u32,
            full.as_mut_ptr(),
            core::ptr::null_mut(),
        )
    } as usize;
    if bytes == 0 || bytes >= 2 * full.len() {
        return None; // no full path, or none that fits: no module has it
    }
    modules::by_name(memory, ldr(), &full[..bytes / 2])
}

/// Open the file at the full DOS path `full` to map it: its handle, or the open's status. Never
/// inlined, as [`find_file`].
#[inline(never)]
fn open_file(full: &[u16]) -> Result<u32, u32> {
    let mut name = [0u16; NAME_ROOM];
    let length = nt_path(full, &mut name).map_err(|_| STATUS_DLL_NOT_FOUND)?;
    let string = UnicodeString {
        length: (2 * length) as u16,
        maximum_length: (2 * length) as u16,
        buffer: name.as_mut_ptr(),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: &string,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: 0,
        security_quality_of_service: 0,
    };
    service::open_file(
        &attributes,
        FILE_READ_DATA | FILE_EXECUTE | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
    )
}

/// The system root (KUSER_SHARED_DATA's NtSystemRoot), in place, at most MAX_PATH less one units.
pub(super) fn system_root() -> &'static [u16] {
    let root = &shared_data().nt_system_root[..MAX_PATH - 1];
    &root[..root
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(root.len())]
}

/// Where a search's buffers (see [`find_file`]) sit in its block: the current directory's copy,
/// PATH's value, then each place's full path.
const SEARCH_CURRENT: usize = MAX_PATH + 1;
const SEARCH_PATH: usize = PATH_ROOM;
const SEARCH_FULL: usize = MAX_SEARCH_PATH + 1;

/// A module's file, found and opened: its handle, and the full path it was found at (`length`
/// units, terminated, in the search's block).
pub(super) struct Found {
    pub(super) file: u32,
    length: usize,
    buffers: HeapUnits,
}

impl Found {
    /// The full path the file was found at.
    pub(super) fn path(&self) -> &[u16] {
        let at = SEARCH_CURRENT + SEARCH_PATH;
        &self.buffers[at..at + self.length]
    }
}

/// Find the file of the module `name` (formed: its default extension supplied) where Windows 2000
/// looks (see the module doc), and open it, the search's buffers in one block on the process heap
/// (no room there: STATUS_NO_MEMORY). Never inlined, as [`open_file`]: the search's frames end
/// before the load goes on.
#[inline(never)]
fn find_file(name: &[u16]) -> Result<Found, u32> {
    let mut buffers =
        HeapUnits::new(SEARCH_CURRENT + SEARCH_PATH + SEARCH_FULL).ok_or(STATUS_NO_MEMORY)?;
    let (current, rest) = buffers.split_at_mut(SEARCH_CURRENT);
    let (path, full) = rest.split_at_mut(SEARCH_PATH);
    let (current_length, _) = curdir::current_directory(current);
    let path_length = crate::env::process_variable(&PATH, path);
    let search = SearchPath {
        image: image_path(),
        current: &current[..current_length],
        system_root: system_root(),
        path: &path[..path_length],
    };
    let opened = (0..modules::search_places(name, &search)).find_map(|index| {
        let length = modules::search_place(name, &search, index, full)?;
        open_file(&full[..length]).ok().map(|file| (file, length))
    });
    let (file, length) = opened.ok_or(STATUS_DLL_NOT_FOUND)?;
    Ok(Found {
        file,
        length,
        buffers,
    })
}

/// [`find_file`], a module not found reported (see [`report`]).
pub(super) fn open_module(name: &[u16]) -> Result<Found, u32> {
    find_file(name).inspect_err(|&status| {
        if status == STATUS_DLL_NOT_FOUND {
            report_not_found(name);
        }
    })
}

/// Report a module that was not found (see [`report`]).
#[inline(never)]
fn report_not_found(name: &[u16]) {
    let mut shown = [0u8; 96];
    report(|line| write!(line, "{} was not found", narrow(name, &mut shown)));
}
