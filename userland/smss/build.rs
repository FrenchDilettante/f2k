//! smss.exe's build: a native program (see build-support/native.rs), at Windows 2000's smss.exe
//! base.
include!("../build-support/native.rs");

fn main() {
    build_native(0x4858_0000);
}
