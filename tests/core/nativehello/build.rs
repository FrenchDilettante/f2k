//! nativehello.exe's build: a native program, linked against ntdll alone, as Windows 2000's
//! native programs (smss.exe, autochk.exe) are: subsystem 1, the entry point NtProcessStartup.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for arg in [
        "/ENTRY:NtProcessStartup",
        // The native subsystem, for Windows 2000 (the target's own /SUBSYSTEM, a DLL's, comes
        // first: the last one given counts).
        "/SUBSYSTEM:NATIVE,5.0",
        "/OSVERSION:5.0",
        "/BASE:0x400000",
        // No relocations: the image loads at its base.
        "/FIXED",
        // File offsets equal RVAs, as in the system's own images.
        "/FILEALIGN:0x1000",
        "/NXCOMPAT:NO",
        "/SAFESEH:NO",
        "/TSAWARE:NO",
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
