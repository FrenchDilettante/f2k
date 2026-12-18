//! secur32.dll's build: its .def and its exports' descriptions from the export specs (see
//! build-support/stubs.rs), linked at its own base, with its entry point.
include!("../build-support/stubs.rs");

fn main() {
    // F2K's own base, not Windows 2000's: no capture pins secur32's (nothing loads it yet), so
    // it takes 0x76000000 — the round 64 KiB granule mid-gap in the DLL band (userenv's image
    // ends at 0x7500A000, msgina's starts at 0x77000000), clear of every image F2K links.
    // Images never relocate, so the base must stay clear of all of them.
    build_dll("secur32", 0x7600_0000, Some("DllMain"), &[]);
}
