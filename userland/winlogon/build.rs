//! winlogon.exe's build: a Win32 GUI-subsystem program (subsystem 2, as Windows 2000's winlogon.exe
//! is), whose entry point is the program's own `f2k_start` (src/main.rs) — the cdecl entry
//! kernel32's start thunk calls, as build-support/exe.rs links a console program's — at its own
//! base, mapped with the shipped DLLs through its import table (src/dlls.rs). The subsystem alone
//! differs from build-support/exe.rs's console marking, so the arguments are written here.

/// The program's entry point (src/main.rs): a cdecl function, as MSVC's `mainCRTStartup` is, that
/// never returns.
const ENTRY: &str = "f2k_start";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for arg in [
        format!("/ENTRY:{ENTRY}"),
        // A GUI program for Windows 2000, as MSVC 6 marks one (the target's own /SUBSYSTEM and
        // /OSVERSION, a DLL's, come first: the last one given counts).
        "/SUBSYSTEM:WINDOWS,4.0".to_string(),
        "/OSVERSION:4.0".to_string(),
        // The logon subsystem's own base, away from the executables' 0x00400000 and the DLLs'.
        format!("/BASE:{:#x}", 0x4B00_0000u32),
        // No relocations: the image loads at its base.
        "/FIXED".to_string(),
        // File offsets equal RVAs, as in the DLLs and in MSVC 6's images.
        "/FILEALIGN:0x1000".to_string(),
        // Windows 2000-era characteristics (rustc's own /NXCOMPAT precedes these).
        "/NXCOMPAT:NO".to_string(),
        "/SAFESEH:NO".to_string(),
        // Not marked Terminal Server aware, as MSVC 6 leaves a program.
        "/TSAWARE:NO".to_string(),
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
