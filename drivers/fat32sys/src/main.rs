//! The fat32.sys image's binary: the link the build script turns into the PE32 kernel module
//! fat32.sys (linked by scripts/driver.x86, relocations kept). All the driver's code lives in
//! the library crate; this binary carries the entry point the loader calls and the panic
//! handler (defined exactly once, in the final binary).

#![no_std]
#![no_main]

use core::panic::PanicInfo;

/// A driver's panic halts: the load and the mount run single-threaded in the boot (a recorded
/// seam), so there is nothing to unwind to.
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}

/// DriverEntry(DriverObject, RegistryPath): the image's entry point (AddressOfEntryPoint and its
/// one export), called by the `.sys` loader with the driver object it made for the image.
#[no_mangle]
pub extern "system" fn f2k_export_DriverEntry(driver: u32, registry_path: u32) -> i32 {
    fat32sys::entry::driver_entry_image(driver, registry_path)
}

// Anchors keeping the image's four sections present in the link (scripts/driver.x86 keeps them
// all): where the driver's code alone would leave one empty, the export generator's link reader
// would refuse the link for a missing section.
#[used]
#[allow(dead_code)]
#[link_section = ".rodata"]
static RODATA_ANCHOR: u8 = 0x5A;
#[used]
#[allow(dead_code)]
#[link_section = ".data"]
static mut DATA_ANCHOR: u8 = 0xA5;
#[used]
#[allow(dead_code)]
#[link_section = ".bss"]
static mut BSS_ANCHOR: u8 = 0;
