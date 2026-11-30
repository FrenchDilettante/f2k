//! nativeparent.exe's build: a native program (see build-support/native.rs).
include!("../../../userland/build-support/native.rs");

fn main() {
    build_native(0x40_0000);
}
