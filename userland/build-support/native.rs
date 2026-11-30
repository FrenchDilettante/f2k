// Shared by the build scripts of F2K's native programs (`include!`d): link the crate's binary as a
// native image, as Windows 2000's own native programs (smss.exe, autochk.exe) are linked: subsystem
// 1 for Windows 2000, the entry point NtProcessStartup (the runtime's, `native::entry!`), which the
// system starts with the PEB as its argument. The imports are ntdll's alone: the runtime
// (userland/native) and the programs link nothing else.

/// The program's entry point: NtProcessStartup, as the DDK's native programs name it.
const NATIVE_ENTRY: &str = "NtProcessStartup";

/// Link the crate's binary as a native program at `base` (smss.exe's own base, or the
/// executables' 0x00400000 for a test program).
fn build_native(base: u32) {
    // The build script itself, whose compile already follows this file (it is `include!`d).
    println!("cargo:rerun-if-changed=build.rs");
    for arg in [
        format!("/ENTRY:{NATIVE_ENTRY}"),
        // The native subsystem, for Windows 2000 (the target's own /SUBSYSTEM, a DLL's, comes
        // first: the last one given counts).
        "/SUBSYSTEM:NATIVE,5.0".to_string(),
        "/OSVERSION:5.0".to_string(),
        format!("/BASE:{base:#x}"),
        // No relocations: the image loads at its base.
        "/FIXED".to_string(),
        // File offsets equal RVAs, as in the system's own images.
        "/FILEALIGN:0x1000".to_string(),
        "/NXCOMPAT:NO".to_string(),
        "/SAFESEH:NO".to_string(),
        "/TSAWARE:NO".to_string(),
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
