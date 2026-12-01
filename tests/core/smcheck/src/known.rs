//! smcheck's `knowndll` (a boot without smss): ntdll's loader taking a known DLL's section before
//! any file, as smss's `\KnownDlls` makes it serve every process (smss.md SM3). The parent plays
//! smss: it makes `\KnownDlls` (temporary: it lives while the parent holds it), its `KnownDllPath`
//! link to `C:\WINNT\system32`, and two image sections there, `gdi32.dll` of shell32.dll's file (a
//! known DLL named like a file in the program's own directory, system32) and `smknown.dll` of
//! advapi32.dll's (a name no file has). Then it runs itself as children, each a new process whose
//! loader opens `\KnownDlls` at its start, and reports each child's loads (LdrLoadDll without
//! resolving: mapped and listed, nothing run), each as its status and handle (its base):
//!
//! - `knownchild name`: `GDI32` (no extension, another case) and `smknown.dll` load the sections
//!   (shell32's and advapi32's bases), and `smknown.dll`'s full name is `KnownDllPath`'s target and
//!   its name (LdrGetDllHandle by that path finds it);
//! - `knownchild path`: `C:\WINNT\system32\gdi32.dll` by its path loads the file (gdi32's base),
//!   and `C:\WINNT\system32\smknown.dll` finds no file (STATUS_DLL_NOT_FOUND);
//! - `knownchild name` again once the parent has let `\KnownDlls` go: the file (gdi32's base) and
//!   STATUS_DLL_NOT_FOUND.

use native::file::open_file;
use native::object::{create_directory, create_link};
use native::section::{create_image_section, dll_handle, load_dll};
use native::{create_process, debug, Handle, Startup, Status, Wait, OBJ_CASE_INSENSITIVE};

use crate::wide;

/// The system directory, as `KnownDllPath` names it.
const SYSTEM: &str = "C:\\WINNT\\system32";
/// The known DLLs' sections the parent makes: each one's name and the file it maps.
const SECTIONS: [(&str, &str); 2] = [
    ("gdi32.dll", "shell32.dll"),
    ("smknown.dll", "advapi32.dll"),
];
/// What each child loads, by its argument.
const NAME_LOADS: [&str; 2] = ["GDI32", "smknown.dll"];
const PATH_LOADS: [&str; 2] = [
    "C:\\WINNT\\system32\\gdi32.dll",
    "C:\\WINNT\\system32\\smknown.dll",
];
/// The full name `smknown.dll` takes from `KnownDllPath`.
const KNOWN_FULL_NAME: &str = "C:\\WINNT\\system32\\smknown.dll";
/// How long a child may take, in milliseconds.
const TIMEOUT: u32 = 10_000;

/// FILE_READ_DATA | FILE_EXECUTE: a file an image section maps.
const FILE_READ_EXECUTE: u32 = 0x0021;

/// The parent's part (see the module notes).
pub fn parent(startup: &Startup) {
    match make_known_dlls() {
        Ok(held) => {
            run_child(startup, "name");
            run_child(startup, "path");
            drop(held);
        }
        Err(status) => {
            debug!("smcheck: \\KnownDlls not made ({:#010x})\n", status);
            return;
        }
    }
    debug!("smcheck: \\KnownDlls let go\n");
    run_child(startup, "name");
}

/// `\KnownDlls`, its link and its sections, temporary: the handles that hold them.
fn make_known_dlls() -> Result<[Handle; 4], Status> {
    let directory = create_directory(
        None,
        wide::<16>("\\KnownDlls").units(),
        OBJ_CASE_INSENSITIVE,
    )?
    .handle;
    let link = create_link(
        Some(&directory),
        wide::<16>("KnownDllPath").units(),
        wide::<32>(SYSTEM).units(),
        OBJ_CASE_INSENSITIVE,
    )?
    .handle;
    let section = |(name, file): (&str, &str)| {
        let mut path = wide::<64>("\\??\\");
        let _ = path.push_str(SYSTEM);
        let _ = path.push_str("\\");
        let _ = path.push_str(file);
        let file = open_file(path.units(), FILE_READ_EXECUTE)?;
        create_image_section(
            &directory,
            wide::<16>(name).units(),
            OBJ_CASE_INSENSITIVE,
            &file,
        )
    };
    let gdi32 = section(SECTIONS[0])?;
    let known = section(SECTIONS[1])?;
    Ok([directory, link, gdi32, known])
}

/// This program again as `knownchild <what>`, waited for.
fn run_child(startup: &Startup, what: &str) {
    let mut image = wide::<300>("\\??\\");
    let _ = image.push_units(startup.image_path());
    let mut command_line = wide::<64>("smcheck.exe knownchild ");
    let _ = command_line.push_str(what);
    let ran = create_process(image.units(), command_line.units()).and_then(|process| {
        process.resume()?;
        match process.wait(Some(TIMEOUT))? {
            Wait::Signaled => process.exit_status(),
            Wait::TimedOut => Err(native::STATUS_TIMEOUT),
        }
    });
    if let Err(status) = ran {
        debug!("smcheck: knownchild {} failed ({:#010x})\n", what, status);
    }
}

/// A load's report: its status, and its handle on a success.
fn report(call: &str, name: &str, result: Result<u32, Status>) {
    match result {
        Ok(handle) => debug!("smcheck: {}({}): handle {:#010x}\n", call, name, handle),
        Err(status) => debug!("smcheck: {}({}): {:#010x}\n", call, name, status),
    }
}

/// A child's part: `name`'s or `path`'s loads (see the module notes).
pub fn child(command_line: &[u16]) {
    let by_path = command_line.ends_with(wide::<5>(" path").units());
    let loads = if by_path { PATH_LOADS } else { NAME_LOADS };
    for name in loads {
        report("LdrLoadDll", name, load_dll(wide::<64>(name).units(), true));
    }
    if !by_path {
        let found = dll_handle(wide::<64>(KNOWN_FULL_NAME).units());
        report("LdrGetDllHandle", KNOWN_FULL_NAME, found);
    }
}
