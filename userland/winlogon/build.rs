//! winlogon.exe's build: a native program (see build-support/native.rs), at its own base.
include!("../build-support/native.rs");

fn main() {
    build_native(0x4B00_0000);
}
