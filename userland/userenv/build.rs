//! userenv.dll's build: its .def and its exports' descriptions from the export specs (see
//! build-support/stubs.rs), linked at its own base, with its entry point.
include!("../build-support/stubs.rs");

fn main() {
    build_dll("userenv", 0x7500_0000, Some("DllMain"), &[]);
}
