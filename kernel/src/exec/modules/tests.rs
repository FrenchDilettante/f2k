//! The system DLLs as the userland build left them: ntdll as the kernel embeds it, kernel32 as
//! the volume carries it; their images, the resolution of their exports, the built DLLs against
//! the export specs (the natives, the forwarders), and the import surface of the corpus
//! binaries the kernel runs, resolved as ntdll's loader resolves it.

use rtl::modules::{self as ldr, Memory, MemoryMut};
use rtl::pod::Pod;

use super::*;
use crate::exec::pe::Section;

mod surface;

// `NATIVE_EXPORTS`: kernel32's native exports (its user-mode code), (export, argument bytes),
// as the spec declares them.
include!(concat!(env!("OUT_DIR"), "/kernel32_natives.rs"));

// `DLL_EXPORTS`: every export kernel32's table carries that it implements, from its export
// spec.
include!(concat!(env!("OUT_DIR"), "/kernel32_exports.rs"));

// `STUB_EXPORTS`: the exports kernel32's table carries whose generated bodies fail (programs
// load against them).
include!(concat!(env!("OUT_DIR"), "/kernel32_stubs.rs"));

/// The system DLLs: i386 DLL images at their bases, clear of each other and of kernel space,
/// with file offsets equal to RVAs (the export reads rely on it: the file is the mapped image,
/// its zero tail aside), and no entry point (the loader calls none for them), ntdll importing
/// nothing (the kernel maps it as it is).
#[test]
fn the_system_dlls_are_images_at_their_bases() {
    for dll in [&NTDLL, &KERNEL32] {
        let image = dll.image();
        assert!(image.is_dll(), "{}", dll.file_name);
        assert_eq!(image.image_base(), dll.base, "{}", dll.file_name);
        assert!(
            dll.base as u64 + image.size_of_image() as u64
                <= crate::mem::paging::KERNEL_BASE as u64
        );
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(dll.file, &mut mapped).unwrap();
        let shared = dll.file.len().min(mapped.len());
        assert!(
            mapped[..shared] == dll.file[..shared],
            "{}: the file is its mapped image",
            dll.file_name
        );
        assert_eq!(
            image.entry_va(),
            dll.base,
            "{}: no entry point",
            dll.file_name
        );
    }
    assert_eq!(NTDLL.image().size_of_image(), NTDLL_SIZE);
    assert!(NTDLL_BASE + NTDLL_SIZE <= KERNEL32_BASE);
    assert_eq!(imports_of(NTDLL.file), [], "ntdll imports nothing");
    assert!(
        imports_of(KERNEL32.file)
            .iter()
            .all(|(module, _)| module.eq_ignore_ascii_case("ntdll.dll")),
        "kernel32 imports ntdll alone"
    );
}

/// kernel32's path on the volume comes from the system root, and the start thunk read from its
/// file is the export's address as kernel32 maps in every process.
#[test]
fn the_start_thunk_is_found_in_kernel32s_file() {
    let mut path = [0u8; 64];
    let length = kernel32_volume_path(&mut path);
    assert_eq!(&path[..length], b"WINNT\\system32\\kernel32.dll");
    let mut staging = vec![0u8; 0x8_0000];
    let thunk = process_start_in(KERNEL32.file, &mut staging).unwrap();
    assert_eq!(Some(thunk), kernel32_export(START_THUNK));
    assert!((KERNEL32_BASE..KERNEL32_BASE + KERNEL32.image().size_of_image()).contains(&thunk));
    assert_eq!(
        process_start_in(KERNEL32.file, &mut staging[..0x1000]),
        Err(StartThunkError::TooLarge)
    );
    assert_eq!(
        process_start_in(NTDLL.file, &mut staging),
        Err(StartThunkError::NoExport),
        "ntdll exports no start thunk"
    );
    assert_eq!(
        process_start_in(b"MZ", &mut staging),
        Err(StartThunkError::NotAnImage)
    );
}

/// Exports resolve by exact name (gdi32's among them), kernel32's forwarder lands in ntdll,
/// unknown names and modules do not resolve, and the kernel's internal entry point exists (in
/// ntdll only: kernel32's surface carries Windows 2000's names alone).
#[test]
fn exports_resolve_through_the_module_table() {
    let kernel32_size = KERNEL32.image().size_of_image();
    let exit = resolve("KERNEL32.dll", "ExitProcess").unwrap();
    assert!((KERNEL32_BASE..KERNEL32_BASE + kernel32_size).contains(&exit));
    assert_eq!(resolve("kernel32", "ExitProcess"), Ok(exit));
    assert_eq!(kernel32_export("ExitProcess"), Some(exit));
    assert_eq!(
        resolve("KERNEL32.dll", "exitprocess"),
        Err(Unresolved::NoEntry)
    );
    assert_eq!(
        resolve("COMDLG32.dll", "GetOpenFileNameA"),
        Err(Unresolved::NoModule)
    );
    assert_eq!(
        resolve("SHELL32.dll", "ShellExecuteA"),
        Err(Unresolved::NoEntry),
        "a catalogued export is not exported"
    );
    let text_out = resolve("GDI32.dll", "TextOutA").unwrap();
    assert!((GDI32.base..GDI32.base + GDI32.image().size_of_image()).contains(&text_out));
    let unwind = resolve("KERNEL32.dll", "RtlUnwind").unwrap();
    assert_eq!(resolve("ntdll.dll", "RtlUnwind"), Ok(unwind));
    assert!(
        (NTDLL_BASE..NTDLL_BASE + NTDLL_SIZE).contains(&unwind),
        "the forwarder resolves in ntdll"
    );
    // The thread-exit trampoline is gone: every thread's start routine returns into kernel32's
    // start frame, which calls ExitThread.
    assert_eq!(
        resolve("ntdll", "F2kThreadExitTrampoline"),
        Err(Unresolved::NoEntry)
    );
    assert_eq!(
        Some(SystemEntryPoints::lookup(0).ldr_initialize_thunk),
        resolve("ntdll", "LdrInitializeThunk").ok(),
        "the lookup holds the export"
    );
}

/// The bytes at `address` in the system DLL holding it, as its file holds them.
fn bytes_at(address: u32) -> &'static [u8] {
    let dll = [&NTDLL, &KERNEL32]
        .into_iter()
        .find(|dll| address >= dll.base && ((address - dll.base) as usize) < dll.file.len())
        .unwrap_or_else(|| panic!("{address:#x} lies in no system DLL"));
    &dll.file[(address - dll.base) as usize..]
}

/// kernel32's surface is its own code: every native export, and the start thunks, has its own
/// code (no two share an address). A DLL built from another version of the specs fails
/// here.
#[test]
fn every_export_has_its_own_code() {
    let mut addresses = Vec::new();
    // The natives: kernel32's own code (the trivial ones, the exception filter and the pointer
    // probes its assembly, the TLS slots' reads and writes; the console, start-up, version
    // check, locale, clock, virtual-memory, mapping, synchronization, handle-information,
    // timer, sleep, APC, affinity, thread, thread-context, TLS-index, environment,
    // computer-name, file (the write side's, the locks and the overlapped results included),
    // current-directory, binary-type, process-creation, process, ToolHelp, pipe, module,
    // resource, profile, global-atom, DOS-device and debug-output calls and RaiseException its
    // Rust, the heap and Local/Global calls its own over ntdll's heap, GlobalCompact over its
    // RtlCompactHeap). The internal start thunks are not among them.
    assert!(!NATIVE_EXPORTS.is_empty());
    for &(name, _) in &NATIVE_EXPORTS {
        let address = kernel32_export(name).unwrap_or_else(|| panic!("kernel32 exports no {name}"));
        addresses.push(address);
    }
    for thunk in ["BaseProcessStartThunk", "BaseThreadStartThunk"] {
        addresses
            .push(kernel32_export(thunk).unwrap_or_else(|| panic!("kernel32 exports no {thunk}")));
    }
    // The stubs' generated bodies: each its own, handing its own export's description on.
    for &(name, _) in &STUB_EXPORTS {
        addresses
            .push(kernel32_export(name).unwrap_or_else(|| panic!("kernel32 exports no {name}")));
    }
    addresses.sort_unstable();
    addresses.dedup();
    assert_eq!(
        addresses.len(),
        NATIVE_EXPORTS.len() + 2 + STUB_EXPORTS.len(),
        "every export has its own code"
    );
}

/// The entry points the kernel sends user code to keep their protocols: ntdll's exception
/// dispatcher calls its body with the two pointers the kernel left on top (it never returns: a
/// `ud2` follows), its APC dispatcher calls the routine the kernel left on top, then resumes
/// the context above it, and its LdrInitializeThunk runs its body over the context, then
/// resumes the same; kernel32's start thunks clear EBP and push their registers (the main
/// thread's entry point; a child's parameter, then its start address) under a zero return
/// address, then jump to their bodies. The exception-filter natives address the top-level
/// filter in kernel32's own data.
#[test]
fn the_entry_points_keep_their_protocols() {
    let entry = SystemEntryPoints::lookup(0);
    let dispatcher = bytes_at(entry.exception_dispatcher);
    assert_eq!(dispatcher[0], 0xE8, "KiUserExceptionDispatcher: a call");
    assert_eq!(
        &dispatcher[5..7],
        &[0x0F, 0x0B],
        "KiUserExceptionDispatcher: then ud2"
    );
    assert_eq!(
        Some(entry.exception_dispatcher),
        resolve("ntdll.dll", "KiUserExceptionDispatcher").ok()
    );
    // The APC dispatcher keeps the context's address (past the four-word call frame) in EDI,
    // pops and calls the routine, then NtContinue(context, TRUE); a failed one's status
    // is raised.
    let apc = bytes_at(entry.apc_dispatcher);
    assert_eq!(
        &apc[..10],
        &[0x8D, 0x7C, 0x24, 0x10, 0x58, 0xFF, 0xD0, 0x6A, 0x01, 0x57],
        "KiUserApcDispatcher"
    );
    assert_eq!(apc[10], 0xE8, "KiUserApcDispatcher: NtContinue's call");
    assert_eq!(apc[15], 0x50, "KiUserApcDispatcher: then the status pushed");
    assert_eq!(crate::user::apc::CALL_WORDS * 4, 0x10);
    // LdrInitializeThunk keeps the context's address (past the same call frame) in EDI across
    // its body's call, which takes it, then NtContinue(context, TRUE).
    let ldr = bytes_at(entry.ldr_initialize_thunk);
    assert_eq!(
        &ldr[..5],
        &[0x8D, 0x7C, 0x24, 0x10, 0x57],
        "LdrInitializeThunk"
    );
    assert_eq!(ldr[5], 0xE8, "LdrInitializeThunk: its body's call");
    assert_eq!(
        &ldr[10..16],
        &[0x83, 0xC4, 0x04, 0x6A, 0x01, 0x57],
        "LdrInitializeThunk: NtContinue(context, TRUE)"
    );
    assert_eq!(ldr[16], 0xE8, "LdrInitializeThunk: NtContinue's call");
    assert_eq!(
        Some(entry.ldr_initialize_thunk),
        resolve("ntdll.dll", "LdrInitializeThunk").ok()
    );
    let thunk = bytes_at(kernel32_export("BaseProcessStartThunk").unwrap());
    assert_eq!(
        &thunk[..5],
        &[0x31, 0xED, 0x50, 0x6A, 0x00],
        "BaseProcessStartThunk"
    );
    assert!(
        matches!(thunk[5], 0xE9 | 0xEB),
        "BaseProcessStartThunk: a jump"
    );
    let thunk = bytes_at(kernel32_export("BaseThreadStartThunk").unwrap());
    assert_eq!(
        &thunk[..6],
        &[0x31, 0xED, 0x53, 0x50, 0x6A, 0x00],
        "BaseThreadStartThunk"
    );
    assert!(
        matches!(thunk[6], 0xE9 | 0xEB),
        "BaseThreadStartThunk: a jump"
    );
    // The filter: one dword of kernel32's writable data, addressed by both natives.
    let image = KERNEL32.image();
    let in_data = |window: &[u8]| {
        let address = u32::from_le_bytes(window.try_into().unwrap());
        address
            .checked_sub(KERNEL32_BASE)
            .and_then(|rva| section_holding(&image, rva))
            .is_some_and(|section| section.protection().write)
    };
    let set = bytes_at(kernel32_export("SetUnhandledExceptionFilter").unwrap());
    let filter = set[..16]
        .windows(4)
        .find(|window| in_data(window))
        .expect("SetUnhandledExceptionFilter: the filter's address");
    let unhandled = bytes_at(kernel32_export("UnhandledExceptionFilter").unwrap());
    assert!(
        unhandled[..16].windows(4).any(|window| window == filter),
        "UnhandledExceptionFilter: the same filter"
    );
}

#[test]
fn module_name_is_kernel32() {
    assert_eq!(KERNEL32_NAME, "KERNEL32.dll");
}

/// A lookup by ordinal lands where the lookup by name does: kernel32's ExitProcess by the
/// ordinal its name table gives it, and an ordinal outside the directory's range is no
/// entry.
#[test]
fn ordinals_resolve_through_the_export_directory() {
    let dll = &KERNEL32;
    let exports = dll.exports().unwrap();
    let ordinal = (0..exports.num_functions)
        .map(|slot| exports.ordinal_base + slot)
        .find(|&ordinal| {
            exports.by_ordinal(dll.file, ordinal) == exports.by_name(dll.file, "ExitProcess")
        })
        .expect("ExitProcess has an ordinal");
    assert_eq!(
        resolve_target(dll, ForwardTarget::Ordinal(ordinal), 0),
        resolve("KERNEL32.dll", "ExitProcess")
    );
    let past = exports.ordinal_base + exports.num_functions;
    assert_eq!(
        resolve_target(dll, ForwardTarget::Ordinal(past), 0),
        Err(Unresolved::NoEntry)
    );
    assert_eq!(
        resolve_target(
            dll,
            ForwardTarget::Ordinal(exports.ordinal_base.wrapping_sub(1)),
            0
        ),
        Err(Unresolved::NoEntry)
    );
}

// The other system DLLs' tables from their specs, each in its own module (the names are the
// same): `DLL_EXPORTS`, every export it implements (its variables included); `STUB_EXPORTS`,
// its stubs; `DATA_EXPORTS`, its variables.
mod msvcrt {
    include!(concat!(env!("OUT_DIR"), "/msvcrt_exports.rs"));
    include!(concat!(env!("OUT_DIR"), "/msvcrt_stubs.rs"));
    include!(concat!(env!("OUT_DIR"), "/msvcrt_data.rs"));
}
mod advapi32 {
    include!(concat!(env!("OUT_DIR"), "/advapi32_exports.rs"));
    include!(concat!(env!("OUT_DIR"), "/advapi32_stubs.rs"));
    include!(concat!(env!("OUT_DIR"), "/advapi32_data.rs"));
}
mod user32 {
    include!(concat!(env!("OUT_DIR"), "/user32_exports.rs"));
    include!(concat!(env!("OUT_DIR"), "/user32_stubs.rs"));
    include!(concat!(env!("OUT_DIR"), "/user32_data.rs"));
}
mod gdi32 {
    include!(concat!(env!("OUT_DIR"), "/gdi32_exports.rs"));
    include!(concat!(env!("OUT_DIR"), "/gdi32_stubs.rs"));
    include!(concat!(env!("OUT_DIR"), "/gdi32_data.rs"));
}
mod shell32 {
    include!(concat!(env!("OUT_DIR"), "/shell32_exports.rs"));
    include!(concat!(env!("OUT_DIR"), "/shell32_stubs.rs"));
    include!(concat!(env!("OUT_DIR"), "/shell32_data.rs"));
}

/// A system DLL ntdll loads on a program's demand, with its spec's tables: the exports it
/// implements, its stubs, its variables.
struct Loaded {
    dll: &'static SystemDll,
    exports: &'static [(&'static str, u32)],
    stubs: &'static [(&'static str, u32)],
    data: &'static [&'static str],
}

/// msvcrt, advapi32, user32, gdi32 and shell32.
fn loaded_dlls() -> [Loaded; 5] {
    [
        Loaded {
            dll: &MSVCRT,
            exports: &msvcrt::DLL_EXPORTS,
            stubs: &msvcrt::STUB_EXPORTS,
            data: &msvcrt::DATA_EXPORTS,
        },
        Loaded {
            dll: &ADVAPI32,
            exports: &advapi32::DLL_EXPORTS,
            stubs: &advapi32::STUB_EXPORTS,
            data: &advapi32::DATA_EXPORTS,
        },
        Loaded {
            dll: &USER32,
            exports: &user32::DLL_EXPORTS,
            stubs: &user32::STUB_EXPORTS,
            data: &user32::DATA_EXPORTS,
        },
        Loaded {
            dll: &GDI32,
            exports: &gdi32::DLL_EXPORTS,
            stubs: &gdi32::STUB_EXPORTS,
            data: &gdi32::DATA_EXPORTS,
        },
        Loaded {
            dll: &SHELL32,
            exports: &shell32::DLL_EXPORTS,
            stubs: &shell32::STUB_EXPORTS,
            data: &shell32::DATA_EXPORTS,
        },
    ]
}

/// The section of `image` holding `rva`.
fn section_holding(image: &Image<'_>, rva: u32) -> Option<Section> {
    image
        .sections()
        .find(|s| (s.virtual_address..s.virtual_address + image.extent(s)).contains(&rva))
}

/// msvcrt, advapi32, user32, gdi32 and shell32: i386 DLL images at Windows 2000's bases for
/// them (images are never relocated), clear of each other, of ntdll and kernel32, and of
/// kernel space; each has an entry point in its code, which ntdll's loader calls, and every
/// import it has resolves: its module is one of the system DLLs the loader serves, and that
/// DLL exports the name. Which module an import comes from is Windows 2000's own import
/// table's to say, and scripts/compat.py holds each import against it.
#[test]
fn the_loaded_dlls_are_images_at_their_bases() {
    let mut extents: Vec<(u32, u32)> = SYSTEM_DLLS
        .into_iter()
        .map(|dll| (dll.base, dll.base + dll.image().size_of_image()))
        .collect();
    extents.sort_unstable();
    for pair in extents.windows(2) {
        assert!(pair[0].1 <= pair[1].0, "{pair:x?} overlap");
    }
    assert!(extents
        .iter()
        .all(|&(_, end)| end <= crate::mem::paging::KERNEL_BASE));
    for Loaded { dll, .. } in loaded_dlls() {
        let image = dll.image();
        assert!(image.is_dll(), "{}", dll.file_name);
        assert_eq!(image.image_base(), dll.base, "{}", dll.file_name);
        let entry = image.entry_va() - dll.base;
        let code = section_holding(&image, entry)
            .unwrap_or_else(|| panic!("{}: the entry point lies in no section", dll.file_name));
        assert!(entry != 0 && code.protection().execute, "{}", dll.file_name);
        for (module, name) in imports_of(dll.file) {
            assert!(
                resolve(&module, &name).is_ok(),
                "{} imports {module}!{name}, which no system DLL serves",
                dll.file_name
            );
        }
    }
}

/// Each DLL's table carries every export its spec implements or stubs, each function its own
/// code (no two at one address), every one inside the image.
#[test]
fn the_loaded_dlls_export_their_specs() {
    for Loaded {
        dll,
        exports,
        stubs,
        data,
    } in loaded_dlls()
    {
        let size = dll.image().size_of_image();
        let mut addresses = Vec::new();
        for &(name, _) in exports.iter().chain(stubs) {
            let address = resolve_in(dll, name, 0)
                .unwrap_or_else(|_| panic!("{} does not export {name}", dll.file_name));
            assert!((dll.base..dll.base + size).contains(&address), "{name}");
            addresses.push(address);
        }
        addresses.sort_unstable();
        addresses.dedup();
        assert_eq!(
            addresses.len(),
            exports.len() + stubs.len(),
            "{}",
            dll.file_name
        );
        assert!(data
            .iter()
            .all(|name| exports.iter().any(|&(e, _)| e == *name)));
    }
    assert_eq!(
        msvcrt::DATA_EXPORTS,
        [
            "_fmode",
            "_adjust_fdiv",
            "__argc",
            "__argv",
            "_acmdln",
            "_wcmdln",
            "_iob"
        ]
    );
    assert!(
        advapi32::DATA_EXPORTS.is_empty()
            && user32::DATA_EXPORTS.is_empty()
            && gdi32::DATA_EXPORTS.is_empty()
            && shell32::DATA_EXPORTS.is_empty()
    );
    // shell32 implements the drag-and-drop and command-line exports notepad.exe and mspaint.exe
    // import; the dialog and the She* helper stay stubs.
    assert_eq!(
        shell32::DLL_EXPORTS,
        [
            ("DragAcceptFiles", 8),
            ("DragFinish", 4),
            ("DragQueryFileA", 16),
            ("DragQueryFileW", 16),
            ("DragQueryPoint", 8),
            ("CommandLineToArgvW", 8),
        ]
    );
    assert_eq!(
        shell32::STUB_EXPORTS,
        [
            ("ShellAboutW", 16),
            ("SheChangeDirExW", 4),
            ("SheFullPathW", 12),
            ("SheGetCurDrive", 0),
        ]
    );
}

/// The variables are writable data: each lies in a writable section that holds no code,
/// mapped copy-on-write (each process writes its own copy, as an image's writable pages are
/// mapped), zero until the C runtime gives it its value; `_iob`'s 20 FILEs (32 bytes each) fit
/// in its section.
#[test]
fn variables_are_writable_data() {
    for Loaded { dll, data, .. } in loaded_dlls() {
        let image = dll.image();
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(dll.file, &mut mapped).unwrap();
        for name in data {
            let rva = resolve_in(dll, name, 0).unwrap() - dll.base;
            let section =
                section_holding(&image, rva).unwrap_or_else(|| panic!("{name} lies in no section"));
            let access = section.protection();
            assert!(access.read && access.write && !access.execute, "{name}");
            assert_eq!(
                crate::exec::loader::page_protect(&image, rva & !0xFFF),
                crate::mem::vm::PAGE_WRITECOPY,
                "{name}"
            );
            let size = if *name == "_iob" { 20 * 32 } else { 4 };
            let end = section.virtual_address + image.extent(&section);
            assert!(rva + size <= end, "{name} fits its section");
            assert!(
                mapped[rva as usize..(rva + size) as usize]
                    .iter()
                    .all(|&b| b == 0),
                "{name} starts zeroed"
            );
        }
    }
}

/// A binary's imports, as (module, name), read through the PE parser's import walk.
fn imports_of(file: &[u8]) -> Vec<(String, String)> {
    let image = Image::parse(file).expect("the binary parses");
    let mut mapped = vec![0u8; image.size_of_image() as usize];
    image.map_into(file, &mut mapped).unwrap();
    let mut imports = Vec::new();
    image.snap_imports(file, &mut mapped, |module, name| {
        imports.push((module.to_string(), name.to_string()));
        Ok(0)
    });
    imports
}
