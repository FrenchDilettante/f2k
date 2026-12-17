//! msgina.dll: the GINA stub — the logon subsystem loads this DLL and drives it over the Wlx*
//! interface (the twelve exports it resolves by name, all implemented in src/lib.rs).
//!
//! The library (src/lib.rs) is the home of msgina's user-mode code; this binary links it into the
//! DLL beside its entry point, which ntdll's loader calls with each DLL_PROCESS_ and DLL_THREAD_
//! reason.

#![no_std]
#![no_main]

extern crate rtl;
// The user-mode exports' bodies (src/lib.rs): the .def exports them from the library.
extern crate msgina as _;

/// The DLL's entry point: every reason succeeds (DLL_PROCESS_ATTACH answers TRUE).
#[unsafe(no_mangle)]
extern "system" fn DllMain(_instance: usize, _reason: u32, _reserved: usize) -> u32 {
    1
}
