//! Modules: the system DLL the kernel maps into every process, ntdll, and the entry points the
//! kernel sends user code to.
//!
//! The kernel maps a process's image and ntdll, as Windows 2000's does; every other DLL, kernel32
//! included, is ntdll's to load from the volume (its process initialization, LdrInitializeThunk on
//! the first thread: `userland/ntdll/src/loader.rs`), which builds the PEB's module lists and snaps
//! the imports in user mode. ntdll is a real PE image built by the userland workspace (userland/),
//! embedded in the kernel and mapped into every process at its preferred base (Windows 2000's,
//! 0x77F80000; images are never relocated). A module's handle is its base.
//!
//! The kernel finds the entry points it sends user code to by name, once at boot
//! ([`SystemEntryPoints`]): ntdll's LdrInitializeThunk for every thread's start,
//! KiUserExceptionDispatcher for an exception and KiUserApcDispatcher for a user APC, read from
//! the embedded file's export directory (the DLL is linked with file offsets
//! equal to its RVAs, so the file is its mapped image, its zero tail aside, and the kernel reads
//! kernel-owned bytes a program cannot revoke); and kernel32's BaseProcessStartThunk for a main
//! thread, as a parent's CreateProcess starts one on Windows 2000, read once at boot from the
//! export directory of kernel32.dll on the boot volume, under the system root
//! ([`kernel32_volume_path`], [`process_start_in`]): kernel32 always maps at its preferred base,
//! never relocated, so the thunk is that base plus the export's RVA in every process. A program
//! that does not import kernel32 still starts there, with no kernel32 mapped: out of scope (every
//! program the corpus runs imports it).
//!
//! Names compare as the platform compares them: module names without regard to case (a name
//! without an extension is taken as `.dll`), export names exactly. A forwarder splits at its first
//! dot and may name its target by ordinal (`MODULE.#n`). The DLLs' ordinals are their export specs'
//! numbering, not Windows 2000's. The tests resolve in kernel32 too, as the userland build left it
//! (`target/userland/`): the built DLLs against their export specs and the corpus's imports.

use core::mem::offset_of;

use rtl::image::{ImageDosHeader, ImageNtHeaders32, ImageOptionalHeader32};

use crate::exec::pe::{
    same_module,
    split_forwarder,
    Export,
    Exports,
    ForwardTarget,
    Image,
    Unresolved,
};
use crate::sync::InitOnce;

/// ntdll's base and module handle.
pub const NTDLL_BASE: u32 = 0x77F8_0000;

/// The embedded ntdll.dll (see `kernel/build.rs`).
const NTDLL_FILE: &[u8] = include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/ntdll.dll"));

/// A system DLL: its file name, its base, and its file.
pub struct SystemDll {
    pub file_name: &'static str,
    pub base: u32,
    pub file: &'static [u8],
}

/// ntdll, the DLL every process maps.
pub static NTDLL: SystemDll = SystemDll {
    file_name: "ntdll.dll",
    base: NTDLL_BASE,
    file: NTDLL_FILE,
};

/// kernel32's base, as the tests read the built DLL (the kernel reads it from the file on the
/// volume).
#[cfg(test)]
pub const KERNEL32_BASE: u32 = 0x7C4E_0000;

/// kernel32, as the userland build left it: the tests check it against its spec and the corpus.
#[cfg(test)]
pub static KERNEL32: SystemDll = SystemDll {
    file_name: "kernel32.dll",
    base: KERNEL32_BASE,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/kernel32.dll")),
};

/// msvcrt, advapi32, user32, gdi32 and shell32, as the userland build left them, at Windows 2000's
/// bases for them: the tests check them against their specs and the corpus (ntdll loads them from
/// the volume).
#[cfg(test)]
pub static MSVCRT: SystemDll = SystemDll {
    file_name: "msvcrt.dll",
    base: 0x7800_0000,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/msvcrt.dll")),
};
#[cfg(test)]
pub static ADVAPI32: SystemDll = SystemDll {
    file_name: "advapi32.dll",
    base: 0x7C2D_0000,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/advapi32.dll")),
};
#[cfg(test)]
pub static USER32: SystemDll = SystemDll {
    file_name: "user32.dll",
    base: 0x77E1_0000,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/user32.dll")),
};
#[cfg(test)]
pub static GDI32: SystemDll = SystemDll {
    file_name: "gdi32.dll",
    base: 0x77F4_0000,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/gdi32.dll")),
};
#[cfg(test)]
pub static SHELL32: SystemDll = SystemDll {
    file_name: "shell32.dll",
    base: 0x782F_0000,
    file: include_bytes!(concat!(env!("F2K_SYSTEM_DLLS"), "/shell32.dll")),
};

/// A DLL file's SizeOfImage, at build time (the system regions reserve the image's extent): the
/// optional header's field, in the NT headers e_lfanew gives.
const fn size_of_image(file: &[u8]) -> u32 {
    const fn word(file: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([file[at], file[at + 1], file[at + 2], file[at + 3]])
    }
    let nt = word(file, offset_of!(ImageDosHeader, e_lfanew)) as usize;
    word(
        file,
        nt + offset_of!(ImageNtHeaders32, optional_header)
            + offset_of!(ImageOptionalHeader32, size_of_image),
    )
}

/// ntdll's image size.
pub const NTDLL_SIZE: u32 = size_of_image(NTDLL_FILE);

impl SystemDll {
    /// The DLL's parsed headers, a view of its file. The files are the build's own output, checked
    /// by the host tests.
    pub fn image(&self) -> Image<'static> {
        Image::parse(self.file)
            .unwrap_or_else(|reject| panic!("{} does not parse: {reject:?}", self.file_name))
    }

    /// The DLL's export directory, read from its file (its offsets are its RVAs): none for a file
    /// that does not parse, so a lookup fails rather than panics.
    fn exports(&self) -> Option<Exports> {
        Image::parse(self.file).ok()?.exports(self.file)
    }

    /// The export named `name`, as the DLL's export directory holds it.
    fn export(&self, name: &str) -> Option<Export<'static>> {
        self.exports()?.by_name(self.file, name)
    }

    /// The export with ordinal `ordinal` (biased by the directory's base), read as [`Self::export`]
    /// reads names.
    fn export_by_ordinal(&self, ordinal: u32) -> Option<Export<'static>> {
        self.exports()?.by_ordinal(self.file, ordinal)
    }
}

/// How many forwarders a resolution follows before it is refused (a cycle in the DLLs' build).
const FORWARD_DEPTH: u32 = 4;

/// The DLLs a resolution reaches: ntdll, and in the tests the other system DLLs too.
#[cfg(not(test))]
static SYSTEM_DLLS: [&SystemDll; 1] = [&NTDLL];
#[cfg(test)]
static SYSTEM_DLLS: [&SystemDll; 7] = [
    &NTDLL, &KERNEL32, &MSVCRT, &ADVAPI32, &USER32, &GDI32, &SHELL32,
];

/// The DLL `name` (as an import descriptor or a forwarder spells it) designates.
fn system_dll(name: &str) -> Option<&'static SystemDll> {
    SYSTEM_DLLS
        .iter()
        .copied()
        .find(|dll| same_module(name, dll.file_name))
}

/// The address of the entry point `name` that `dll` exports, its forwarders followed.
pub(crate) fn resolve_in(dll: &SystemDll, name: &str, depth: u32) -> Result<u32, Unresolved> {
    resolve_target(dll, ForwardTarget::Name(name), depth)
}

/// The address of `target` (a name or an ordinal) in `dll`, its forwarders followed (each one
/// split at its first dot).
fn resolve_target(dll: &SystemDll, target: ForwardTarget, depth: u32) -> Result<u32, Unresolved> {
    let export = match target {
        ForwardTarget::Name(name) => dll.export(name),
        ForwardTarget::Ordinal(ordinal) => dll.export_by_ordinal(ordinal),
    };
    match export.ok_or(Unresolved::NoEntry)? {
        Export::Address(rva) => Ok(dll.base + rva),
        Export::Forwarder(forwarder) => {
            let (module, target) = split_forwarder(forwarder).ok_or(Unresolved::NoEntry)?;
            if depth >= FORWARD_DEPTH {
                return Err(Unresolved::NoEntry);
            }
            resolve_target(
                system_dll(module).ok_or(Unresolved::NoModule)?,
                target,
                depth + 1,
            )
        }
    }
}

/// The address `name` in `module` resolves to, as an import descriptor or a forwarder spells the
/// module.
#[cfg(test)]
pub fn resolve(module: &str, name: &str) -> Result<u32, Unresolved> {
    resolve_in(system_dll(module).ok_or(Unresolved::NoModule)?, name, 0)
}

/// The module name kernel32's imports resolve against; the PE import descriptor must name it
/// (ASCII-case-insensitively).
#[cfg(test)]
pub const KERNEL32_NAME: &str = "KERNEL32.dll";

/// Resolve a kernel32 export name to its code's address in kernel32.dll (a forwarder followed into
/// ntdll). Exact match: export names are case-sensitive.
#[cfg(test)]
pub fn kernel32_export(name: &str) -> Option<u32> {
    resolve(KERNEL32_NAME, name).ok()
}

/// kernel32.dll's path on the boot volume, root-relative: `<system root>\system32\kernel32.dll`,
/// the system root's drive (`C:\`) dropped, into `out`: its length.
pub fn kernel32_volume_path(out: &mut [u8; 64]) -> usize {
    let root = &crate::user::shared::NT_SYSTEM_ROOT[3..];
    let file = b"\\system32\\kernel32.dll";
    out[..root.len()].copy_from_slice(root);
    out[root.len()..root.len() + file.len()].copy_from_slice(file);
    root.len() + file.len()
}

/// Why kernel32's start thunk could not be found in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartThunkError {
    /// The file is no image the loader parses.
    NotAnImage,
    /// The image does not fit the staging it is mapped into.
    TooLarge,
    /// It exports no BaseProcessStartThunk (or forwards it).
    NoExport,
}

/// The address of BaseProcessStartThunk in the kernel32 image `file`, as every process maps it: the
/// image's preferred base plus the export's RVA, read from its export directory with the image
/// mapped into `staging`.
pub fn process_start_in(file: &[u8], staging: &mut [u8]) -> Result<u32, StartThunkError> {
    let image = Image::parse(file).map_err(|_| StartThunkError::NotAnImage)?;
    let mapped = staging
        .get_mut(..image.size_of_image() as usize)
        .ok_or(StartThunkError::TooLarge)?;
    mapped.fill(0);
    image
        .map_into(file, mapped)
        .map_err(|_| StartThunkError::NotAnImage)?;
    match image
        .exports(mapped)
        .and_then(|exports| exports.by_name(mapped, START_THUNK))
    {
        Some(Export::Address(rva)) => Ok(image.image_base() + rva),
        _ => Err(StartThunkError::NoExport),
    }
}

/// kernel32's start thunk for a main thread, by its export name.
const START_THUNK: &str = "BaseProcessStartThunk";

/// The entry points the kernel sends user code to (Windows 2000's PspLookupKernelUserEntryPoints
/// finds ntdll's at boot): ntdll's LdrInitializeThunk, KiUserApcDispatcher and
/// KiUserExceptionDispatcher, and kernel32's BaseProcessStartThunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemEntryPoints {
    /// kernel32's BaseProcessStartThunk, where every image's main thread starts.
    pub process_start: u32,
    /// ntdll's LdrInitializeThunk, a fresh thread's first user-mode work.
    pub ldr_initialize_thunk: u32,
    /// ntdll's KiUserApcDispatcher, where a user APC's delivery enters user mode.
    pub apc_dispatcher: u32,
    /// ntdll's KiUserExceptionDispatcher, where an exception's dispatch enters user mode.
    pub exception_dispatcher: u32,
    /// ntdll's KiUserCallbackDispatcher, where a user-mode callback enters user mode.
    pub callback_dispatcher: u32,
}

impl SystemEntryPoints {
    /// The entry points, kernel32's start thunk found at `process_start` and ntdll's read from its
    /// export directory. Each of ntdll's parses the export directory, which takes most of a clock
    /// tick in the unoptimized kernel; ntdll is embedded and mapped at its fixed base, so the
    /// addresses hold for the whole boot.
    pub fn lookup(process_start: u32) -> Self {
        let ntdll =
            |name| resolve_in(&NTDLL, name, 0).unwrap_or_else(|_| panic!("ntdll exports {name}"));
        SystemEntryPoints {
            process_start,
            ldr_initialize_thunk: ntdll("LdrInitializeThunk"),
            apc_dispatcher: ntdll("KiUserApcDispatcher"),
            exception_dispatcher: ntdll("KiUserExceptionDispatcher"),
            callback_dispatcher: ntdll("KiUserCallbackDispatcher"),
        }
    }
}

/// The entry points, once looked up at boot ([`lookup_entry_points`]).
static ENTRY_POINTS: InitOnce<SystemEntryPoints> = InitOnce::new();

/// Look up the entry points, once, before the first process: kernel32's BaseProcessStartThunk is
/// `process_start` (the boot's reading of kernel32.dll, `exec::loader::locate_process_start`), and
/// ntdll's are read from its export directory.
///
/// The fault-test boots never call it: their stubs run from a raw code page, with no ntdll mapped
/// and no kernel32 to start through, so nothing they run reaches an entry point.
#[cfg_attr(
    any(
        feature = "fault-test-badargs",
        feature = "fault-test-segments",
        feature = "fault-test-threadexit",
        feature = "fault-test-exitio",
        feature = "fault-test-ntclose"
    ),
    allow(dead_code)
)]
pub fn lookup_entry_points(process_start: u32) {
    ENTRY_POINTS.set(SystemEntryPoints::lookup(process_start));
}

/// kernel32's BaseProcessStartThunk (userland/kernel32/src/start.s), where every image's main
/// thread starts (EAX its entry point; see `user::main_thread_start`). An F2K-internal export:
/// Windows 2000's kernel32 exports none of its start thunks, its CreateProcess finding them in its
/// own code — F2K's kernel creates the process, and finds it by name, at boot.
pub fn process_start_thunk() -> u32 {
    ENTRY_POINTS.get().process_start
}

/// ntdll's LdrInitializeThunk: a fresh thread's first user-mode work, delivered over its initial
/// context like a user APC (see `user::apc::deliver_initialization`).
pub fn ldr_initialize_thunk() -> u32 {
    ENTRY_POINTS.get().ldr_initialize_thunk
}

/// ntdll's KiUserApcDispatcher: a user APC's delivery enters user mode there (see
/// [`crate::user::apc`]).
pub fn apc_dispatcher() -> u32 {
    ENTRY_POINTS.get().apc_dispatcher
}

/// ntdll's KiUserExceptionDispatcher: an exception's dispatch enters user mode there (see
/// [`crate::user::seh`]).
pub fn exception_dispatcher() -> u32 {
    ENTRY_POINTS.get().exception_dispatcher
}

/// ntdll's KiUserCallbackDispatcher: a user-mode callback enters user mode there (see
/// [`crate::user::callback`]).
#[cfg_attr(not(feature = "callback-smoke"), allow(dead_code))]
pub fn callback_dispatcher() -> u32 {
    ENTRY_POINTS.get().callback_dispatcher
}

#[cfg(test)]
mod tests;
