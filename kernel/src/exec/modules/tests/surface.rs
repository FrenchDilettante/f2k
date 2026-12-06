//! The corpus binaries' import surface: what kernel32 exports against what the corpus imports,
//! resolved as ntdll's loader resolves it, and the binaries that load the other system DLLs.

use super::*;

/// The corpus binaries (the smokes in the root directory, the sectioned fixtures in \CORPUS):
/// the import surface kernel32 exports.
const CORPUS: [(&str, &[u8]); 14] = [
    (
        "bare",
        include_bytes!("../../../../../tests/core/bare/bare.exe"),
    ),
    (
        "console",
        include_bytes!("../../../../../tests/kernel32/console/console.exe"),
    ),
    (
        "dllmain",
        include_bytes!("../../../../../tests/kernel32/dllmain/dllmain.exe"),
    ),
    (
        "files",
        include_bytes!("../../../../../tests/kernel32/files/files.exe"),
    ),
    (
        "fswrite",
        include_bytes!("../../../../../tests/kernel32/fswrite/fswrite.exe"),
    ),
    (
        "fscache",
        include_bytes!("../../../../../tests/kernel32/fscache/fscache.exe"),
    ),
    (
        "memory",
        include_bytes!("../../../../../tests/kernel32/memory/memory.exe"),
    ),
    (
        "runtime",
        include_bytes!("../../../../../tests/kernel32/runtime/runtime.exe"),
    ),
    (
        "sched",
        include_bytes!("../../../../../tests/kernel32/sched/sched.exe"),
    ),
    (
        "sync",
        include_bytes!("../../../../../tests/kernel32/sync/sync.exe"),
    ),
    (
        "threads",
        include_bytes!("../../../../../tests/kernel32/threads/threads.exe"),
    ),
    (
        "exit0",
        include_bytes!("../../../../../tests/core/exit0/exit0.exe"),
    ),
    (
        "ret0",
        include_bytes!("../../../../../tests/core/ret0/ret0.exe"),
    ),
    (
        "hello",
        include_bytes!("../../../../../tests/core/hello/hello.exe"),
    ),
];

/// The exports kernel32 implements ahead of the corpus binary that imports them: a fixture
/// declared before its real-machine build (awaited). Once its program is checked in, it joins
/// [`CORPUS`] ([`LOADED_CORPUS`] when it imports other system DLLs too) and these leave: the
/// sminfo fixture's QueryDosDevice (the smss plan's).
const AWAITED: [&str; 2] = ["QueryDosDeviceA", "QueryDosDeviceW"];

/// The exports a corpus binary reaches through GetProcAddress rather than its import table: the
/// toolhelp fixture's W walk, the locale fixture's IsValidLanguageGroup, the runtime fixture's
/// VerSetConditionMask and VerifyVersionInfo and the threads fixture's OpenThread (MSVC 6's
/// headers and kernel32.lib predate them, which Windows 2000's kernel32 added), and the
/// sections that load where kernel32 lacks their exports: the runtime fixture's
/// OutputDebugString, the dll fixture's LoadLibraryEx, the memory fixture's GlobalFlags, the
/// threads fixture's GetThreadTimes and the fswrite fixture's LockFile, UnlockFile and
/// GetOverlappedResult; and the newcon fixture's CreateConsoleScreenBuffer,
/// SetConsoleActiveScreenBuffer, AllocConsole, FreeConsole and GetConsoleWindow, which its
/// programs load without.
const BY_NAME: [&str; 21] = [
    "Process32FirstW",
    "Process32NextW",
    "IsValidLanguageGroup",
    "VerSetConditionMask",
    "VerifyVersionInfoW",
    "VerifyVersionInfoA",
    "OpenThread",
    "OutputDebugStringA",
    "OutputDebugStringW",
    "LoadLibraryExA",
    "LoadLibraryExW",
    "GlobalFlags",
    "GetThreadTimes",
    "LockFile",
    "UnlockFile",
    "GetOverlappedResult",
    "CreateConsoleScreenBuffer",
    "SetConsoleActiveScreenBuffer",
    "AllocConsole",
    "FreeConsole",
    "GetConsoleWindow",
];

/// The exports kernel32 implements for the system DLLs rather than for a corpus binary:
/// msvcrt's _kbhit and _getch read the console's key events through the A forms (Windows
/// 2000's msvcrt imports them), the W forms their twins; gdi32 finds the Fonts directory under
/// GetSystemWindowsDirectoryW's (Windows 2000's gdi32 imports it); user32's LB_DIR lists the
/// drives through GetLogicalDrives (Windows 2000's user32 imports it).
const FOR_SYSTEM_DLLS: [&str; 6] = [
    "PeekConsoleInputA",
    "PeekConsoleInputW",
    "ReadConsoleInputA",
    "ReadConsoleInputW",
    "GetSystemWindowsDirectoryW",
    "GetLogicalDrives",
];

/// The exports kernel32 implements for a studied program outside the corpus (tests/compat,
/// run by hand, never by a test): calc.exe's GlobalCompact.
const FOR_STUDIED_PROGRAMS: [&str; 1] = ["GlobalCompact"];

/// The corpus's own companion DLLs that a corpus binary imports (dllmain's): built beside it on
/// the real machine and loaded from \CORPUS, not system DLLs, so the checks of kernel32's
/// surface leave their imports aside.
const COMPANIONS: [&str; 2] = ["f2kbase.dll", "f2kmid.dll"];

/// Whether `module` is one of the corpus's companion DLLs.
fn companion(module: &str) -> bool {
    COMPANIONS
        .iter()
        .any(|dll| dll.eq_ignore_ascii_case(module))
}

/// kernel32 implements exactly what the corpus binaries import: every import of every corpus
/// binary resolves, and every export it implements is imported by some corpus binary, the
/// binaries loading the other system DLLs ([`LOADED_CORPUS`]) included (its stubs are for
/// programs outside the corpus; the awaited fixtures' exports wait for theirs, a few are
/// reached by name, a few serve the system DLLs, and a few a studied program outside the
/// corpus). The export names are unique.
#[test]
fn the_surface_is_the_corpus_import_surface() {
    let names: Vec<&str> = DLL_EXPORTS.iter().map(|&(name, _)| name).collect();
    assert!(!names.is_empty(), "the corpus's import surface");
    for (i, name) in names.iter().enumerate() {
        assert!(!names[i + 1..].contains(name), "{name} listed twice");
        assert!(
            kernel32_export(name).is_some(),
            "kernel32.dll does not export {name}"
        );
    }
    let mut imported: Vec<String> = Vec::new();
    for (fixture, file) in CORPUS {
        for (module, name) in imports_of(file) {
            if companion(&module) {
                continue;
            }
            assert!(
                module.eq_ignore_ascii_case(KERNEL32_NAME),
                "{fixture} imports {module}"
            );
            assert!(
                kernel32_export(&name).is_some(),
                "{fixture} imports {name}, which is not exported"
            );
            imported.push(name);
        }
    }
    for (_, file) in LOADED_CORPUS {
        imported.extend(
            imports_of(file)
                .into_iter()
                .filter(|(module, _)| module.eq_ignore_ascii_case(KERNEL32_NAME))
                .map(|(_, name)| name),
        );
    }
    for name in names {
        assert!(
            imported.iter().any(|import| import == name)
                || AWAITED.contains(&name)
                || BY_NAME.contains(&name)
                || FOR_SYSTEM_DLLS.contains(&name)
                || FOR_STUDIED_PROGRAMS.contains(&name),
            "{name} is exported but no corpus binary imports it"
        );
    }
    for name in FOR_STUDIED_PROGRAMS {
        assert!(
            !imported.iter().any(|import| import == name),
            "{name} has a corpus binary importing it: it leaves FOR_STUDIED_PROGRAMS"
        );
    }
    for name in AWAITED {
        assert!(
            !imported.iter().any(|import| import == name),
            "{name} has its corpus binary: it leaves AWAITED"
        );
    }
}

/// A process's memory as ntdll's process initialization leaves it, modelled: the DLLs mapped at
/// their bases, and a heap region holding the lists it builds.
struct Process {
    regions: Vec<(u32, Vec<u8>)>,
}

impl Memory for Process {
    fn byte(&self, at: u32) -> u8 {
        for (base, bytes) in &self.regions {
            if at >= *base && ((at - base) as usize) < bytes.len() {
                return bytes[(at - base) as usize];
            }
        }
        panic!("{at:#010x} is not mapped");
    }
}

impl MemoryMut for Process {
    fn set_byte(&mut self, at: u32, value: u8) {
        for (base, bytes) in &mut self.regions {
            if at >= *base && ((at - *base) as usize) < bytes.len() {
                bytes[(at - *base) as usize] = value;
                return;
            }
        }
        panic!("{at:#010x} is not mapped");
    }
}

/// Where the modelled heap holds the lists.
const HEAP: u32 = 0x0010_0000;

/// ntdll's and kernel32's images mapped, and their entries in the lists, as ntdll's process
/// initialization builds them (`rtl::modules`): ntdll, then kernel32 once its imports are
/// snapped.
fn process() -> Process {
    let mut regions: Vec<(u32, Vec<u8>)> = [&NTDLL, &KERNEL32]
        .into_iter()
        .map(|dll| {
            let image = dll.image();
            let mut mapped = vec![0u8; image.size_of_image() as usize];
            image.map_into(dll.file, &mut mapped).unwrap();
            (dll.base, mapped)
        })
        .collect();
    regions.push((HEAP, ldr::empty_lists(HEAP).as_bytes().to_vec()));
    regions[2].1.resize(0x1000, 0);
    let mut process = Process { regions };
    for (index, (dll, path)) in [
        (&NTDLL, "C:\\WINNT\\system32\\ntdll.dll"),
        (&KERNEL32, "C:\\WINNT\\system32\\KERNEL32.dll"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = HEAP + 0x100 + 0x200 * index as u32;
        let units: Vec<u16> = path.encode_utf16().collect();
        let buffer = at + 0x100;
        let module = ldr::loaded(&process, dll.base, None);
        let entry = ldr::loaded_entry(at, &module, buffer, &units, 2 * units.len() as u32 + 2);
        process.write(at, entry);
        for (index, &unit) in units.iter().enumerate() {
            process.write(buffer + 2 * index as u32, unit);
        }
        ldr::insert(&mut process, HEAP, ldr::Module(at));
        ldr::insert_initialized(&mut process, HEAP, ldr::Module(at));
    }
    process
}

/// The corpus's imports resolve in user mode, through ntdll's own lookups over the lists, where
/// the DLLs' export directories say: every import of every corpus binary names an export the
/// built kernel32 carries, kernel32's forwarders landing in ntdll. ret0 imports 35 entry points
/// and hello 40 (ret0's and the console-stdio group).
#[test]
fn the_corpus_resolves_in_user_mode() {
    let process = process();
    let names = |name: &str| -> u32 {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut formed = [0u16; 32];
        let length = ldr::module_name(&units, &mut formed).unwrap();
        ldr::by_name(&process, HEAP, &formed[..length])
            .unwrap()
            .base(&process)
    };
    assert_eq!(names("KERNEL32.dll"), KERNEL32_BASE);
    assert_eq!(names("ntdll"), NTDLL_BASE);
    for (fixture, file) in CORPUS {
        let imports = imports_of(file);
        for (module, name) in imports.iter().filter(|(module, _)| !companion(module)) {
            assert_eq!(
                ldr::procedure_address(&process, HEAP, names(module), name.as_bytes()),
                resolve(module, name).map_err(|_| 0),
                "{fixture}: {module}!{name}"
            );
        }
        match fixture {
            "ret0" => assert_eq!(imports.len(), 35),
            "hello" => assert_eq!(imports.len(), 40),
            _ => {}
        }
    }
    let initialized: Vec<u32> = ldr::initialization_order(&process, HEAP, false)
        .map(|module| module.base(&process))
        .collect();
    assert_eq!(initialized, [NTDLL_BASE, KERNEL32_BASE]);
}

/// The module name matches the corpus's import descriptors.

/// Corpus binaries that import msvcrt, advapi32, user32 or gdi32: among them the GUI fixtures
/// whose blocks are all still pending, which load against user32's and gdi32's stubs.
const LOADED_CORPUS: [(&str, &[u8]); 58] = [
    (
        "hellomd",
        include_bytes!("../../../../../tests/crt/hellomd/hellomd.exe"),
    ),
    (
        "crt",
        include_bytes!("../../../../../tests/crt/crt/crt.exe"),
    ),
    (
        "seh",
        include_bytes!("../../../../../tests/crt/seh/seh.exe"),
    ),
    ("fd", include_bytes!("../../../../../tests/crt/fd/fd.exe")),
    (
        "wide",
        include_bytes!("../../../../../tests/crt/wide/wide.exe"),
    ),
    (
        "strings",
        include_bytes!("../../../../../tests/crt/strings/strings.exe"),
    ),
    (
        "process",
        include_bytes!("../../../../../tests/crt/process/process.exe"),
    ),
    (
        "registry",
        include_bytes!("../../../../../tests/advapi32/registry/registry.exe"),
    ),
    (
        "winsta",
        include_bytes!("../../../../../tests/user32/winsta/winsta.exe"),
    ),
    (
        "spawn",
        include_bytes!("../../../../../tests/kernel32/spawn/spawn.exe"),
    ),
    (
        "pipe",
        include_bytes!("../../../../../tests/kernel32/pipe/pipe.exe"),
    ),
    (
        "pipekid",
        include_bytes!("../../../../../tests/kernel32/pipe/pipekid.exe"),
    ),
    (
        "screen",
        include_bytes!("../../../../../tests/kernel32/screen/screen.exe"),
    ),
    (
        "ctrl",
        include_bytes!("../../../../../tests/kernel32/ctrl/ctrl.exe"),
    ),
    (
        "ctrlkid",
        include_bytes!("../../../../../tests/kernel32/ctrl/ctrlkid.exe"),
    ),
    (
        "lstr",
        include_bytes!("../../../../../tests/kernel32/lstr/lstr.exe"),
    ),
    (
        "utility",
        include_bytes!("../../../../../tests/kernel32/utility/utility.exe"),
    ),
    (
        "toolhelp",
        include_bytes!("../../../../../tests/kernel32/toolhelp/toolhelp.exe"),
    ),
    (
        "resource",
        include_bytes!("../../../../../tests/kernel32/resource/resource.exe"),
    ),
    (
        "profile",
        include_bytes!("../../../../../tests/kernel32/profile/profile.exe"),
    ),
    (
        "thkid",
        include_bytes!("../../../../../tests/kernel32/toolhelp/thkid.exe"),
    ),
    (
        "token",
        include_bytes!("../../../../../tests/advapi32/token/token.exe"),
    ),
    (
        "shutparm",
        include_bytes!("../../../../../tests/kernel32/shutparm/shutparm.exe"),
    ),
    (
        "shutkid",
        include_bytes!("../../../../../tests/kernel32/shutparm/shutkid.exe"),
    ),
    (
        "hellogui",
        include_bytes!("../../../../../tests/user32/hellogui/hellogui.exe"),
    ),
    (
        "dialog",
        include_bytes!("../../../../../tests/user32/dialog/dialog.exe"),
    ),
    (
        "controls",
        include_bytes!("../../../../../tests/user32/controls/controls.exe"),
    ),
    (
        "wndlong",
        include_bytes!("../../../../../tests/user32/wndlong/wndlong.exe"),
    ),
    (
        "wintext",
        include_bytes!("../../../../../tests/user32/wintext/wintext.exe"),
    ),
    (
        "focus",
        include_bytes!("../../../../../tests/user32/focus/focus.exe"),
    ),
    (
        "coords",
        include_bytes!("../../../../../tests/user32/coords/coords.exe"),
    ),
    (
        "menus",
        include_bytes!("../../../../../tests/user32/menus/menus.exe"),
    ),
    (
        "accel",
        include_bytes!("../../../../../tests/user32/accel/accel.exe"),
    ),
    (
        "keyinput",
        include_bytes!("../../../../../tests/user32/keyinput/keyinput.exe"),
    ),
    (
        "mousein",
        include_bytes!("../../../../../tests/user32/mousein/mousein.exe"),
    ),
    (
        "clipbrd",
        include_bytes!("../../../../../tests/user32/clipbrd/clipbrd.exe"),
    ),
    (
        "ttfont",
        include_bytes!("../../../../../tests/gdi32/ttfont/ttfont.exe"),
    ),
    (
        "threx",
        include_bytes!("../../../../../tests/kernel32/threx/threx.exe"),
    ),
    (
        "wsprintf",
        include_bytes!("../../../../../tests/user32/wsprintf/wsprintf.exe"),
    ),
    (
        "rects",
        include_bytes!("../../../../../tests/user32/rects/rects.exe"),
    ),
    (
        "chars",
        include_bytes!("../../../../../tests/user32/chars/chars.exe"),
    ),
    (
        "props",
        include_bytes!("../../../../../tests/user32/props/props.exe"),
    ),
    (
        "wintree",
        include_bytes!("../../../../../tests/user32/wintree/wintree.exe"),
    ),
    (
        "guiclass",
        include_bytes!("../../../../../tests/user32/guiclass/guiclass.exe"),
    ),
    (
        "guigeo",
        include_bytes!("../../../../../tests/user32/guigeo/guigeo.exe"),
    ),
    (
        "guimsg",
        include_bytes!("../../../../../tests/user32/guimsg/guimsg.exe"),
    ),
    (
        "scroll",
        include_bytes!("../../../../../tests/user32/scroll/scroll.exe"),
    ),
    (
        "caret",
        include_bytes!("../../../../../tests/user32/caret/caret.exe"),
    ),
    (
        "editctl",
        include_bytes!("../../../../../tests/user32/editctl/editctl.exe"),
    ),
    (
        "bitmaps",
        include_bytes!("../../../../../tests/gdi32/bitmaps/bitmaps.exe"),
    ),
    (
        "mapmode",
        include_bytes!("../../../../../tests/gdi32/mapmode/mapmode.exe"),
    ),
    (
        "shapes",
        include_bytes!("../../../../../tests/gdi32/shapes/shapes.exe"),
    ),
    (
        "regions",
        include_bytes!("../../../../../tests/gdi32/regions/regions.exe"),
    ),
    (
        "locale",
        include_bytes!("../../../../../tests/kernel32/locale/locale.exe"),
    ),
    (
        "atom",
        include_bytes!("../../../../../tests/kernel32/atom/atom.exe"),
    ),
    (
        "cxxeh",
        include_bytes!("../../../../../tests/crt/cxxeh/cxxeh.exe"),
    ),
    (
        "wmain",
        include_bytes!("../../../../../tests/crt/wmain/wmain.exe"),
    ),
    (
        "drvload",
        include_bytes!("../../../../../tests/ntoskrnl/drvload/drvload.exe"),
    ),
];

/// Every import of those binaries resolves in the system DLL it names: each loads, and runs
/// until it calls a stub.
#[test]
fn the_loaded_corpus_resolves() {
    for (fixture, file) in LOADED_CORPUS {
        for (module, name) in imports_of(file) {
            assert!(
                resolve(&module, &name).is_ok(),
                "{fixture} imports {module}!{name}, which no system DLL exports"
            );
        }
    }
}
