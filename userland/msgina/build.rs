//! msgina.dll's build: its .def and its exports' descriptions from the export specs (see
//! build-support/stubs.rs), linked at its own base, with its entry point.
include!("../build-support/stubs.rs");

fn main() {
    build_dll("msgina", 0x7700_0000, Some("DllMain"), &[]);
}
