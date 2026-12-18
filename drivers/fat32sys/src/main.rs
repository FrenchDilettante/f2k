//! The fastfat.sys image's binary: the link the build script turns into the PE32 kernel module
//! fastfat.sys (linked by scripts/driver.x86, relocations kept). All the driver's code lives in
//! the library crate; this binary carries the entry point the loader calls and the panic
//! handler (defined exactly once, in the final binary).

#![no_std]
#![no_main]

use core::panic::PanicInfo;

/// A driver's panic reports on COM1, then halts: the load and the mount run single-threaded in
/// the boot (a recorded seam), so there is nothing to unwind to — but a panicking image must not
/// silent-hang the boot. The boot wiring's fail-safe covers RETURNED failures (they leave the
/// bootstrap reader serving); a panic is not a returned failure, so it says so on the debug port
/// first, on the same line the boot's steps report on, and then halts.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    #[cfg(target_arch = "x86")]
    {
        use core::fmt::Write;
        let mut com1 = Com1;
        let _ = write!(com1, "F2K: fastfat.sys panic: {}", info.message());
        if let Some(location) = info.location() {
            let _ = write!(com1, " ({}:{})", location.file(), location.line());
        }
        let _ = com1.write_str("\n");
    }
    loop {}
}

/// COM1 (0x3F8) written polled, as the kernel's own debug port writes it (kernel's hw::serial):
/// wait for the transmit holding register to empty, then write the byte. The kernel programmed
/// the line at boot, and the port holds no state between writers, so the image's report reaches
/// the same COM1 log the kernel's lines do.
#[cfg(target_arch = "x86")]
struct Com1;

#[cfg(target_arch = "x86")]
impl Com1 {
    /// The data register, and the line-status register with its transmit-empty bit.
    const DATA: u16 = 0x3F8;
    const LINE_STATUS: u16 = 0x3F8 + 5;
    const TRANSMIT_EMPTY: u8 = 0x20;

    fn write_byte(&mut self, byte: u8) {
        loop {
            let status: u8;
            // SAFETY: a port read of COM1's line-status register; the kernel programmed the UART
            // at boot, and a read has no side effects on it.
            unsafe {
                core::arch::asm!("in al, dx", in("dx") Self::LINE_STATUS, out("al") status, options(nomem, nostack, preserves_flags))
            };
            if status & Self::TRANSMIT_EMPTY != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        // SAFETY: a port write of the byte to COM1's data register, once the transmitter is empty.
        unsafe {
            core::arch::asm!("out dx, al", in("dx") Self::DATA, in("al") byte, options(nomem, nostack, preserves_flags))
        };
    }
}

#[cfg(target_arch = "x86")]
impl core::fmt::Write for Com1 {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for byte in s.bytes() {
            self.write_byte(byte);
        }
        Ok(())
    }
}

/// DriverEntry(DriverObject, RegistryPath): the image's entry point (AddressOfEntryPoint and its
/// one export), called by the `.sys` loader with the driver object it made for the image.
#[no_mangle]
pub extern "stdcall" fn f2k_export_DriverEntry(driver: u32, registry_path: u32) -> i32 {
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
