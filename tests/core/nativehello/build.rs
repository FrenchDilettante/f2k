//! nativehello.exe's build: a native program, linked against ntdll alone, as Windows 2000's
//! native programs (smss.exe, autochk.exe) are (see build-support/native.rs).
include!("../../../userland/build-support/native.rs");

fn main() {
    build_native(0x40_0000);
}
