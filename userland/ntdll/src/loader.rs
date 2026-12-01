//! The loader, as Windows 2000's ntdll runs it: every module of the process but the image and
//! ntdll, from the process's first thread to its end, over the PEB's module lists
//! (`rtl::modules`).
//!
//! **The process's initialization** ([`initialize_process`], then [`attach_process`]: the first
//! thread's LdrInitializeThunk). The kernel maps the image and ntdll alone; here the lists are
//! built on the process heap — the image's entry (its FullDllName the process parameters'
//! ImagePathName, buffer and all, as LdrpInitializeProcess takes it), ntdll's (its path under the
//! system root, KUSER_SHARED_DATA's NtSystemRoot) — and every DLL the image imports is loaded from
//! the volume and snapped as LdrLoadDll loads one, kernel32 included, recursively. Every module the
//! process starts with is static (its load count 0xFFFF). Once the thread's TLS is made, every
//! DLL's entry point is called with DLL_PROCESS_ATTACH in initialization order (a DLL after the
//! DLLs it imports), lpReserved non-NULL (the initial context, as Windows 2000 passes it). A module
//! that cannot be found (STATUS_DLL_NOT_FOUND), an import its module does not export
//! (STATUS_ENTRYPOINT_NOT_FOUND by name, STATUS_ORDINAL_NOT_FOUND by ordinal) and an entry point
//! answering FALSE (STATUS_DLL_INIT_FAILED) each fail the initialization: a line on the debugger's
//! channel names it, and the process ends with the status (Windows 2000 raises a hard-error popup
//! first; F2K has none).
//!
//! **The loader's exports**, under the loader lock (the PEB's LoaderLock), as Windows 2000's:
//! LdrGetDllHandle, LdrLoadDll and LdrUnloadDll find a module by its name or handle and count its
//! references, LdrGetProcedureAddress finds an export, LdrDisableThreadCalloutsForDll turns a DLL's
//! thread notifications off. kernel32's GetModuleHandleA, LoadLibraryA, FreeLibrary,
//! GetProcAddress and DisableThreadLibraryCalls are over them. A module name with a path is made
//! absolute against the current directory and matched against the modules' full paths, as Windows
//! 2000 matches it (without opening the file to compare a module reached through another path).
//!
//! LdrLoadDll loads a module the lists do not hold: a known DLL's section, for a name without a
//! path that `\KnownDlls` holds (see [`known`]), or else it looks for the file where Windows 2000
//! looks (`rtl::modules::search_place`: the program's directory, the current directory, the system
//! directories under the system root, then PATH; a name with a path there alone), opens it
//! (NtOpenFile) and maps it as an image section (NtCreateSection, NtMapViewOfSection: the kernel
//! parses it and maps it at its preferred base, never relocating it, so a base already taken fails
//! the load with STATUS_CONFLICTING_ADDRESSES). Its entry joins the lists, on the process heap;
//! its imports are snapped against them, a module it imports referenced once more or loaded in
//! turn, each IAT made writable for the snap (NtProtectVirtualMemory) and given its protection
//! back; then it joins the initialization order. Every DLL the load brought in then has its entry
//! point called with DLL_PROCESS_ATTACH, lpReserved NULL, the DLLs it imports first; one answering
//! FALSE fails the load (STATUS_DLL_INIT_FAILED) and the DLL asked for is unloaded again (its own
//! DLL_PROCESS_DETACH included, as the documentation of DllMain describes it). A load that fails
//! leaves nothing behind. LdrUnloadDll's last reference to a loaded module calls its entry point
//! with DLL_PROCESS_DETACH (lpReserved NULL), unmaps it, drops its entry, and releases the modules
//! it imports (each one's last reference in turn); the modules the process starts with are never
//! unloaded.
//!
//! **Threads and the process's end.** Each later thread's initialization calls the DLLs' entry
//! points with DLL_THREAD_ATTACH (memory order), LdrShutdownThread with DLL_THREAD_DETACH (reverse
//! initialization order), both only the DLLs that had their DLL_PROCESS_ATTACH and have not turned
//! their thread notifications off; LdrShutdownProcess calls DLL_PROCESS_DETACH, lpReserved
//! non-NULL, in reverse initialization order. While no DLL is owed a call, none of them takes the
//! loader lock: a thread that ExitProcess terminates in the middle of its start must not leave the
//! lock held for the process's own shutdown.
//!
//! Every entry point is called through `f2k_call_dll_entry` (src/ldr.s), which gives the stack
//! pointer and the callee-saved registers back whatever the routine does with them.
//!
//! **The stack.** A process's first thread loads its DLLs within the two pages of stack it starts
//! with, as Windows 2000's loader does: the import loading recurses (a DLL's imports load before
//! its own load completes), so its frames keep no MAX_PATH-sized buffers. The paths a level works
//! on live in blocks on the process heap ([`HeapUnits`]), given back before the next level loads;
//! an import's name lives in a frame that ends before it (`snap::locate_import`); the failures'
//! reports build their lines in frames of their own.
//!
//! The pieces: the search for a module, in the lists or on the volume ([`search`]), the known DLLs
//! ([`known`]), and a module mapped, snapped and unloaded ([`snap`]); the process's and the
//! threads' notifications and the loader's exports here.

use core::fmt::Write;
use core::mem::size_of;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicUsize};

use rtl::edge::In;
use rtl::heap::HEAP_ZERO_MEMORY;
use rtl::modules::{
    self,
    flags,
    Descriptor,
    Entry,
    Import,
    LdrData,
    Memory,
    MemoryMut,
    Module,
    SearchPath,
    MAX_SEARCH_PATH,
    STATIC_LOAD_COUNT,
};
use rtl::path::{nt_path, MAX_PATH};
use rtl::pod::Pod;
use rtl::status::{
    STATUS_CONFLICTING_ADDRESSES,
    STATUS_DLL_INIT_FAILED,
    STATUS_DLL_NOT_FOUND,
    STATUS_ENTRYPOINT_NOT_FOUND,
    STATUS_IMAGE_NOT_AT_BASE,
    STATUS_INVALID_PARAMETER,
    STATUS_NO_MEMORY,
    STATUS_ORDINAL_NOT_FOUND,
    STATUS_SUCCESS,
};
use rtl::string::{AnsiString, UnicodeString};
use rtl::stub::Line;
use rtl::sys::{self, Native};

use crate::curdir;
use crate::params::{image_path, image_path_name};
use crate::service::{self, ObjectAttributes, CURRENT_PROCESS};

mod known;
mod search;
mod snap;

use search::{find, system_root};
use snap::{add_entry, dereference, load, load_unresolved, snap};

/// The process's own memory, read and written in place by address (a bad pointer faults the
/// caller, as on Windows 2000): the loader's lists and what they reach, and the images the process
/// has mapped. Only [`Mapped::new`] makes one, whose caller answers for the addresses; the loader's
/// own code gets it from the loader lock ([`locked`]). A copy vouches for what the original does
/// (a walk of the lists reads through one while the loader changes them through the other).
#[derive(Clone, Copy)]
pub(crate) struct Mapped {
    _vouched: (),
}

impl Mapped {
    /// The handle, for the addresses its caller vouches for.
    ///
    /// # Safety
    ///
    /// Every address read through the handle is in readable memory of the process's own, and
    /// every address written through it in writable memory that nothing else reads or writes
    /// meanwhile: the loader's lists and the entries, images and strings they reach, under the
    /// loader lock; an image the process has mapped, its headers and the structures they name; or
    /// a structure the caller vouches for the same way.
    pub(crate) unsafe fn new() -> Mapped {
        Mapped { _vouched: () }
    }
}

impl Memory for Mapped {
    fn byte(&self, at: u32) -> u8 {
        // SAFETY: a readable address of the process's own (`Mapped::new`'s contract).
        unsafe { (at as usize as *const u8).read_volatile() }
    }

    fn read<T: Pod>(&self, at: u32) -> T {
        // SAFETY: as above, for the `T`'s bytes; any bytes there make a `T` (plain data), read at
        // any alignment.
        unsafe { (at as usize as *const T).read_unaligned() }
    }
}

impl MemoryMut for Mapped {
    fn set_byte(&mut self, at: u32, value: u8) {
        // SAFETY: a writable address of the process's own that nothing else touches meanwhile
        // (`Mapped::new`'s contract): the lists' entries, their links and their strings, on the
        // process heap, and the images' import address tables.
        unsafe { (at as usize as *mut u8).write_volatile(value) }
    }

    fn write<T: Pod>(&mut self, at: u32, value: T) {
        // SAFETY: as above, for the `T`'s bytes, at any alignment.
        unsafe { (at as usize as *mut T).write_unaligned(value) }
    }
}

/// The process's PEB_LDR_DATA (zero until the process's initialization makes it).
fn ldr() -> u32 {
    sys::ldr() as u32
}

/// `body`, the loader lock held, over the process's memory: what the lists hold is the loader's
/// to read and change while it holds the lock.
fn locked<T>(body: impl FnOnce(&mut Mapped) -> T) -> T {
    crate::process::loader_lock().with(&Native, || {
        // SAFETY: under the loader lock, the loader reads and writes through the handle only the
        // lists, the entries, images and strings they reach (on the process heap, or mapped for
        // as long as their entries are listed), and the import address tables it makes writable
        // for a snap; and the images and names its exports' callers pass, as Windows 2000's
        // loader reads them in place.
        let mut memory = unsafe { Mapped::new() };
        body(&mut memory)
    })
}

/// UTF-16 units in a block on the process heap, zeroed, given back when dropped: the buffers the
/// loader would otherwise keep on the stack (see the module doc).
struct HeapUnits {
    at: core::ptr::NonNull<u16>,
    length: usize,
}

impl HeapUnits {
    /// A fresh block of `length` units; none without room.
    fn new(length: usize) -> Option<Self> {
        let at = sys::process_heap().alloc(&Native, HEAP_ZERO_MEMORY, 2 * length)?;
        Some(Self {
            at: core::ptr::NonNull::new(at as *mut u16)?,
            length,
        })
    }
}

impl core::ops::Deref for HeapUnits {
    type Target = [u16];

    fn deref(&self) -> &[u16] {
        // SAFETY: the block holds `length` zeroed units, aligned as the heap aligns every block,
        // ours alone until dropped.
        unsafe { core::slice::from_raw_parts(self.at.as_ptr(), self.length) }
    }
}

impl core::ops::DerefMut for HeapUnits {
    fn deref_mut(&mut self) -> &mut [u16] {
        // SAFETY: as above.
        unsafe { core::slice::from_raw_parts_mut(self.at.as_ptr(), self.length) }
    }
}

impl Drop for HeapUnits {
    fn drop(&mut self) {
        sys::process_heap().free(&Native, 0, self.at.as_ptr() as usize);
    }
}

/// A module name's room, formed: MAX_PATH and its default extension.
const NAME_ROOM: usize = MAX_PATH + 8;

/// The reasons an entry point is called with (DllMain's fdwReason).
const DLL_PROCESS_DETACH: u32 = 0;
const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_THREAD_ATTACH: u32 = 2;
const DLL_THREAD_DETACH: u32 = 3;

/// The lpReserved of the calls made as the process ends: any non-NULL value says so.
const PROCESS_ENDING: u32 = 1;

/// The loader's own state, in ntdll's data as on Windows 2000: how many of the process's DLLs are
/// owed calls (their entry point called with DLL_PROCESS_ATTACH, not yet with DLL_PROCESS_DETACH),
/// and whether the process's initialization is under way (its failures are reported on the
/// debugger's channel). Both change under the loader lock.
static ATTACHED: AtomicUsize = AtomicUsize::new(0);
static INITIALIZING: AtomicBool = AtomicBool::new(false);

/// How many DLLs are owed calls.
fn attached() -> usize {
    ATTACHED.load(Relaxed)
}

/// One DLL more (`true`) or fewer owed calls.
fn count_attached(more: bool) {
    let count = attached();
    ATTACHED.store(
        if more {
            count + 1
        } else {
            count.saturating_sub(1)
        },
        Relaxed,
    );
}

/// Whether the process's initialization is under way.
fn initializing() -> bool {
    INITIALIZING.load(Relaxed)
}

/// Mark the process's initialization under way, or over.
fn set_initializing(under_way: bool) {
    INITIALIZING.store(under_way, Relaxed);
}

// The routine that calls a DLL's entry point (src/ldr.s).
unsafe extern "C" {
    fn f2k_call_dll_entry(entry_point: u32, base: u32, reason: u32, reserved: u32) -> u32;
}

// The linker's symbol at ntdll's own base: its module handle.
unsafe extern "C" {
    #[link_name = "__ImageBase"]
    static IMAGE_BASE: u8;
}

/// The module's handle (its base).
fn base_of(memory: &Mapped, module: Module) -> u32 {
    module.base(memory)
}

/// A module's load count, raised (or lowered) to `change`'s answer.
fn change_load_count(memory: &mut Mapped, module: Module, change: fn(u16) -> u16) {
    let count = module.load_count(memory);
    module.set_load_count(memory, change(count));
}

/// A module's LDRP_* flags with `set` set and `clear` cleared.
fn change_flags(memory: &mut Mapped, module: Module, set: u32, clear: u32) {
    let flags = module.flags(memory);
    module.set_flags(memory, (flags & !clear) | set);
}

/// Call the entry point of `module` with `reason` and `reserved`: its answer (zero: FALSE).
fn call_entry(memory: &Mapped, module: Module, reason: u32, reserved: u32) -> u32 {
    let entry = module.entry(memory);
    // SAFETY: the module's own entry point, as its headers name it: a DllMain.
    unsafe { f2k_call_dll_entry(entry.entry_point, entry.dll_base, reason, reserved) }
}

/// A UTF-16 name as the debugger's channel shows it: its ASCII, anything else a `?`.
fn narrow<'a>(units: &[u16], out: &'a mut [u8; 96]) -> &'a str {
    let length = units.len().min(out.len());
    for (byte, &unit) in out.iter_mut().zip(&units[..length]) {
        *byte = if (0x20..0x7F).contains(&unit) {
            unit as u8
        } else {
            b'?'
        };
    }
    core::str::from_utf8(&out[..length]).unwrap_or("?")
}

/// Report a failure of the process's initialization on the debugger's channel (Windows 2000 shows
/// it in a hard-error popup): `body` writes what failed. Never inlined: its line stays out of the
/// loader's frames.
#[inline(never)]
fn report(body: impl FnOnce(&mut Line) -> core::fmt::Result) {
    if !initializing() {
        return;
    }
    let mut line = Line::new();
    let _ = line.write_str("LDR: the process cannot start: ");
    let _ = body(&mut line);
    let shown = line.terminated();
    // The NUL the line carries for a C caller is not text.
    crate::dbgprint::print(&shown[..shown.len() - 1]);
}

/// The most entries one pass of the entry-point calls takes.
const MAX_CALLS: usize = 64;

/// Call DLL_PROCESS_ATTACH, with `reserved`, on every DLL of the initialization order the loader
/// has not processed yet, in that order (each processed once, whatever its answer): the first one
/// answering FALSE. Each pass takes the pending entries first, so a load an entry point makes runs
/// its own DLLs' calls alone. Under the loader lock.
fn run_initializers(memory: &mut Mapped, reserved: u32) -> Result<(), Module> {
    loop {
        let mut pending = [Module(0); MAX_CALLS];
        let mut count = 0;
        // The order is walked through a copy of the handle while the flags are written through it.
        let lists = *memory;
        for module in modules::initialization_order(&lists, ldr(), false) {
            if module.flags(memory) & flags::ENTRY_PROCESSED != 0 {
                continue;
            }
            if count == MAX_CALLS {
                break;
            }
            change_flags(memory, module, flags::ENTRY_PROCESSED, 0);
            pending[count] = module;
            count += 1;
        }
        if count == 0 {
            return Ok(());
        }
        for &module in &pending[..count] {
            if module.entry_point(memory) == 0 {
                continue;
            }
            change_flags(memory, module, flags::PROCESS_ATTACH_CALLED, 0);
            count_attached(true);
            if call_entry(memory, module, DLL_PROCESS_ATTACH, reserved) == 0 {
                return Err(module);
            }
        }
    }
}

/// ntdll's entry: its path under the system root (built on the process heap), its base the
/// linker's symbol; none without room.
fn add_ntdll(memory: &mut Mapped) -> Option<Module> {
    let mut path = HeapUnits::new(MAX_PATH)?;
    let root = system_root();
    let file = b"\\system32\\ntdll.dll";
    path[..root.len()].copy_from_slice(root);
    rtl::cstr::ascii_into(&mut path[root.len()..], file);
    // The linker's symbol, by address only.
    let base = core::ptr::addr_of!(IMAGE_BASE) as u32;
    add_entry(memory, base, None, &path[..root.len() + file.len()])
}

/// The process's initialization, on its first thread once the process heap and the locks are made
/// (see the module doc): the lists built, the image's imports loaded and snapped, every module
/// static. The failure's status.
pub(crate) fn initialize_process() -> Result<(), u32> {
    set_initializing(true);
    locked(|memory| {
        let heap = sys::process_heap();
        let lists = heap
            .alloc(&Native, 0, size_of::<LdrData>())
            .ok_or(STATUS_NO_MEMORY)? as u32;
        // A fresh block of the PEB_LDR_DATA's size.
        memory.write(lists, modules::empty_lists(lists));
        sys::set_ldr(lists as usize);

        // The image: its full path the process parameters' own string, its entry processed (it is
        // not initialized as a DLL is), in no initialization order.
        let base = sys::image_base() as u32;
        let at = heap
            .alloc(&Native, 0, size_of::<Entry>())
            .ok_or(STATUS_NO_MEMORY)? as u32;
        let path = image_path_name();
        // A fresh block of the entry's size.
        memory.write(
            at,
            modules::loaded_entry(
                at,
                &modules::loaded(memory, base, None),
                path.buffer as u32,
                image_path(),
                u32::from(path.maximum_length),
            ),
        );
        let image = Module(at);
        image.clear_initialization_links(memory);
        change_flags(memory, image, flags::ENTRY_PROCESSED, 0);
        modules::insert(memory, lists, image);

        // ntdll: at the system directory, first in the initialization order, its entry processed
        // (it has no entry point).
        let ntdll = add_ntdll(memory).ok_or(STATUS_NO_MEMORY)?;
        change_flags(memory, ntdll, flags::ENTRY_PROCESSED, 0);
        modules::insert_initialized(memory, lists, ntdll);

        // The known DLLs smss mapped, when it did (see `known`).
        known::open_known_dlls(memory);

        // The image's imports, then every module the process starts with made static.
        snap(memory, base).map_err(|(status, _)| status)?;
        // The order is walked through a copy of the handle while the counts are written through it.
        let walk = *memory;
        for module in modules::load_order(&walk, lists) {
            module.set_load_count(memory, STATIC_LOAD_COUNT);
        }
        Ok(())
    })
}

/// The process's DLLs' DLL_PROCESS_ATTACH, on its first thread once its TLS is made, lpReserved
/// `context` (the thread's initial context): STATUS_DLL_INIT_FAILED when an entry point answers
/// FALSE (reported, see [`report`]). The process's initialization is over either way.
pub(crate) fn attach_process(context: u32) -> Result<(), u32> {
    let answer = locked(|memory| {
        run_initializers(memory, context).map_err(|module| {
            let mut name = [0u16; 96];
            let length =
                modules::string_units(memory, &module.entry(memory).base_dll_name, &mut name);
            let mut shown = [0u8; 96];
            report(|line| {
                write!(
                    line,
                    "{}'s initialization failed (its entry point answered FALSE)",
                    narrow(&name[..length], &mut shown)
                )
            });
            STATUS_DLL_INIT_FAILED
        })
    });
    set_initializing(false);
    answer
}

/// End the process whose initialization failed with `status` (Windows 2000's hard-error popup
/// aside).
pub(crate) fn fail_process(status: u32) -> ! {
    service::terminate_process(CURRENT_PROCESS, status);
    // NtTerminateProcess of the caller does not return.
    loop {
        core::hint::spin_loop();
    }
}

/// The most DLLs one notification of the threads or of the process's end reaches.
const MAX_NOTIFIED: usize = 128;

/// Call `reason` (lpReserved `reserved`) on the DLLs of `order` that had their DLL_PROCESS_ATTACH,
/// and, for a thread's notifications (`threads`), have not turned them off. They are taken first,
/// then called, under the loader lock; with none owed a call, the lock is not taken.
fn notify(order: Order, reason: u32, reserved: u32, threads: bool) {
    if attached() == 0 || ldr() == 0 {
        return;
    }
    locked(|memory| {
        let mut owed = [Module(0); MAX_NOTIFIED];
        let mut count = 0;
        let mut take = |module: Module| {
            let flags = module.flags(memory);
            if flags & flags::PROCESS_ATTACH_CALLED != 0
                && !(threads && flags & flags::DONT_CALL_FOR_THREADS != 0)
                && count < MAX_NOTIFIED
            {
                owed[count] = module;
                count += 1;
            }
        };
        let ldr = ldr();
        match order {
            Order::Memory => modules::memory_order(memory, ldr).for_each(&mut take),
            Order::Unwinding => {
                modules::initialization_order(memory, ldr, true).for_each(&mut take)
            }
        }
        for &module in &owed[..count] {
            if reason == DLL_PROCESS_DETACH {
                change_flags(memory, module, 0, flags::PROCESS_ATTACH_CALLED);
                count_attached(false);
            }
            call_entry(memory, module, reason, reserved);
        }
    });
}

/// The orders the notifications take: memory order (a thread's attach), and reverse
/// initialization order (a thread's detach, the process's end).
enum Order {
    Memory,
    Unwinding,
}

/// A later thread's DLL_THREAD_ATTACH, on the thread, before its start routine (see the module
/// doc).
pub(crate) fn attach_thread() {
    notify(Order::Memory, DLL_THREAD_ATTACH, 0, true);
}

/// LdrShutdownThread's DLL_THREAD_DETACH, on the thread ending (see the module doc).
pub(crate) fn detach_thread() {
    notify(Order::Unwinding, DLL_THREAD_DETACH, 0, true);
}

/// LdrShutdownProcess's DLL_PROCESS_DETACH, lpReserved non-NULL (see the module doc).
pub(crate) fn detach_process() {
    notify(Order::Unwinding, DLL_PROCESS_DETACH, PROCESS_ENDING, false);
}

/// LdrGetDllHandle: the handle of the module `name` names, into `handle` (zero when none does,
/// STATUS_DLL_NOT_FOUND). The search path and the characteristics are not consulted.
///
/// # Safety
///
/// `name` is a UNICODE_STRING whose buffer holds its length; `handle` points at a dword.
#[unsafe(export_name = "f2k_export_LdrGetDllHandle")]
pub unsafe extern "system" fn ldr_get_dll_handle(
    _path: *const u16,
    _characteristics: *const u32,
    name: *const UnicodeString,
    handle: *mut u32,
) -> u32 {
    // SAFETY: the caller's string (the function's contract).
    let name = unsafe { crate::strings::caller_units(name) };
    let found = locked(|memory| find(memory, name).map(|module| base_of(memory, module)));
    // SAFETY: the caller's handle.
    unsafe { handle.write(found.unwrap_or(0)) };
    found.map_or(STATUS_DLL_NOT_FOUND, |_| STATUS_SUCCESS)
}

/// The characteristic LdrLoadDll is handed to load a module unresolved
/// (IMAGE_FILE_EXECUTABLE_IMAGE: kernel32's DONT_RESOLVE_DLL_REFERENCES).
const IMAGE_FILE_EXECUTABLE_IMAGE: u32 = 0x0002;

/// LdrLoadDll: the module `name` names — one the lists hold, its load count raised (a static
/// module's stays), or one loaded from the volume, the DLLs the load brought in attached (see the
/// module doc; STATUS_DLL_NOT_FOUND where no file is found, STATUS_DLL_INIT_FAILED where an entry
/// point answers FALSE) — its handle into `handle` (zero on a failure). With the
/// IMAGE_FILE_EXECUTABLE_IMAGE characteristic, a module loaded from the volume is not resolved
/// (see [`load_unresolved`]). The search path the caller passes is not consulted: the default
/// search is ntdll's own (Windows 2000's kernel32 computes the same one and passes it).
///
/// # Safety
///
/// As [`ldr_get_dll_handle`]; `characteristics` is null or points at a dword.
#[unsafe(export_name = "f2k_export_LdrLoadDll")]
pub unsafe extern "system" fn ldr_load_dll(
    _path: *const u16,
    characteristics: *const u32,
    name: *const UnicodeString,
    handle: *mut u32,
) -> u32 {
    // SAFETY: the caller's string (the function's contract).
    let name = unsafe { crate::strings::caller_units(name) };
    // SAFETY: the caller's characteristics, when given (the function's contract).
    let characteristics = unsafe { In::optional(characteristics) }.map_or(0, |at| at.read());
    let found = locked(|memory| {
        if let Some(module) = find(memory, name) {
            change_load_count(memory, module, modules::referenced);
            return Ok(base_of(memory, module));
        }
        let mut formed = [0u16; NAME_ROOM];
        let length =
            modules::module_name(name, &mut formed[..NAME_ROOM - 1]).ok_or(STATUS_DLL_NOT_FOUND)?;
        if characteristics & IMAGE_FILE_EXECUTABLE_IMAGE != 0 {
            let module = load_unresolved(memory, &formed[..length])?;
            return Ok(base_of(memory, module));
        }
        let module = load(memory, &formed[..length])?;
        if run_initializers(memory, 0).is_err() {
            // The DLL asked for goes again, with what it brought in.
            dereference(memory, module);
            return Err(STATUS_DLL_INIT_FAILED);
        }
        Ok(base_of(memory, module))
    });
    // SAFETY: the caller's handle.
    unsafe { handle.write(*found.as_ref().unwrap_or(&0)) };
    found.map_or_else(|status| status, |_| STATUS_SUCCESS)
}

/// LdrUnloadDll: the module whose handle is `module` has one reference fewer, a loaded module's
/// last unloading it (see the module doc); a module the process started with stays, its count
/// with it. STATUS_DLL_NOT_FOUND for a handle naming no module.
#[unsafe(export_name = "f2k_export_LdrUnloadDll")]
pub extern "system" fn ldr_unload_dll(module: u32) -> u32 {
    locked(|memory| match modules::by_base(memory, ldr(), module) {
        Some(module) if module.load_count(memory) == STATIC_LOAD_COUNT => STATUS_SUCCESS,
        Some(module) => {
            dereference(memory, module);
            STATUS_SUCCESS
        }
        None => STATUS_DLL_NOT_FOUND,
    })
}

/// LdrDisableThreadCalloutsForDll: the DLL whose handle is `module` gets no DLL_THREAD_ATTACH and
/// DLL_THREAD_DETACH from now on (LDRP_DONT_CALL_FOR_THREADS). A handle naming no module changes
/// nothing and succeeds (the dllmain capture: DisableThreadLibraryCalls answers TRUE for one, the
/// last error untouched).
#[unsafe(export_name = "f2k_export_LdrDisableThreadCalloutsForDll")]
pub extern "system" fn ldr_disable_thread_callouts_for_dll(module: u32) -> u32 {
    locked(|memory| match modules::by_base(memory, ldr(), module) {
        Some(module) => {
            change_flags(memory, module, flags::DONT_CALL_FOR_THREADS, 0);
            STATUS_SUCCESS
        }
        None => STATUS_SUCCESS,
    })
}

/// LdrGetProcedureAddress: the address of the export `name` (or, with no name, of the ordinal
/// `ordinal`) of the module whose handle is `module`, forwarders followed, into `address` (see
/// `rtl::modules::procedure_address` and `procedure_by_ordinal` for the statuses). No name and
/// ordinal 0 is STATUS_INVALID_PARAMETER, before any lookup (Windows 2000's: GetProcAddress of a
/// null name is ERROR_INVALID_PARAMETER).
///
/// # Safety
///
/// `name` is null or an ANSI_STRING whose buffer holds its length; `address` points at a dword.
#[unsafe(export_name = "f2k_export_LdrGetProcedureAddress")]
pub unsafe extern "system" fn ldr_get_procedure_address(
    module: u32,
    name: *const AnsiString,
    ordinal: u32,
    address: *mut u32,
) -> u32 {
    // SAFETY: the caller's string, when given.
    let name = unsafe { name.as_ref() }.map(|name| {
        if name.length == 0 {
            &[][..]
        } else {
            // SAFETY: as above.
            unsafe { core::slice::from_raw_parts(name.buffer, usize::from(name.length)) }
        }
    });
    if name.is_none() && ordinal == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let found = locked(|memory| match name {
        Some(name) => modules::procedure_address(memory, ldr(), module, name),
        None => modules::procedure_by_ordinal(memory, ldr(), module, ordinal),
    });
    match found {
        Ok(found) => {
            // SAFETY: the caller's address.
            unsafe { address.write(found) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}
