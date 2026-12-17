//! shell32's user-mode code. The exports the programs F2K runs import are a mix: the
//! drag-and-drop and command-line exports notepad.exe and mspaint.exe call are written here
//! ([`dragdrop`], [`argv`]), over kernel32's, user32's and ntdll's exports ([`imports`], as Windows
//! 2000's shell32 imports them); the rest are stubs, whose generated bodies log the call and fail
//! ([`stub`]).
//!
//! An export written here is an `extern "system"` function named `f2k_export_<Name>`, which
//! the DLL's module-definition file exports under its name (build-support/stubs.rs finds them; the
//! export spec declares it `impl = { native = "<Name>" }`). The DLL (src/main.rs) links this
//! library; the host tests run its code against [`imports`]' stand-ins.

#![cfg_attr(not(test), no_std)]

pub mod argv;
pub mod dragdrop;
pub mod imports;
pub mod stub;

// The exports' descriptions (`spec`) and the stubbed exports' bodies, generated from exports.toml
// (tools/exportgen; see `stub`).
include!(concat!(env!("OUT_DIR"), "/exports.rs"));
