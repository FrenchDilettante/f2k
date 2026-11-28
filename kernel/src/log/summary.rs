//! The hardware summary the log file starts each boot with (see [`super::file`]): a few lines
//! read again from live state once the volume is up — the processor, the memory, the boot disk,
//! the display — for a machine whose earlier lines, before the disk, went nowhere lasting. No
//! device-by-device listing: that stays on the debug port (the PCI scan, the device tree).

use core::arch::x86::{__cpuid, CpuidResult};

use crate::block::BlockDevice;

/// The summary's lines, file-class: queued with the boot's header, before any later line.
pub fn write() {
    cpu();
    memory();
    disk();
    display();
}

/// `cpuid` at `leaf`.
fn cpuid(leaf: u32) -> CpuidResult {
    #[allow(unused_unsafe)]
    // SAFETY: `cpuid` reads no memory and has no effect beyond its registers: every processor F2K
    // boots has it (the floating-point unit's check reads it first).
    unsafe {
        __cpuid(leaf)
    }
}

/// The processor's name (its brand string, or its vendor's when it has none), its family, model
/// and stepping, and how many processors the boot started.
fn cpu() {
    let base = cpuid(0);
    let mut vendor = [0u8; 12];
    for (at, word) in [base.ebx, base.edx, base.ecx].into_iter().enumerate() {
        vendor[at * 4..at * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let signature = if base.eax >= 1 { cpuid(1).eax } else { 0 };
    let family = (signature >> 8) & 0xF;
    let (family, model) = match family {
        0xF => (
            family + ((signature >> 20) & 0xFF),
            (signature >> 4) & 0xF | (signature >> 12) & 0xF0,
        ),
        6 => (family, (signature >> 4) & 0xF | (signature >> 12) & 0xF0),
        _ => (family, (signature >> 4) & 0xF),
    };
    let mut brand = [0u8; 48];
    if cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for (part, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
            let words = cpuid(leaf);
            for (at, word) in [words.eax, words.ebx, words.ecx, words.edx]
                .into_iter()
                .enumerate()
            {
                let start = part * 16 + at * 4;
                brand[start..start + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
    }
    let name = match text(&brand) {
        "" => text(&vendor),
        name => name,
    };
    crate::klog!(
        File,
        "cpu",
        "cpu: {name} (family {family}, model {model}, stepping {}), {} processor(s)",
        signature & 0xF,
        crate::processors::count()
    );
}

/// The text in `bytes` up to its first NUL, without its blanks.
fn text(bytes: &[u8]) -> &str {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("?").trim()
}

/// The physical memory the frame database covers.
fn memory() {
    let pages = crate::mem::bootmem::physical_pages();
    crate::klog!(
        File,
        "memory",
        "memory: {} MiB ({pages} pages)",
        pages / 256
    );
}

/// The disk the boot volume is on, and the volume's partition.
fn disk() {
    use crate::block::registry::{registry, Role};
    let Some((disk, partition)) = registry().iter().find_map(|(_, entry)| match entry.role {
        Role::Partition { disk, .. } => Some((disk, entry.device())),
        Role::Disk => None,
    }) else {
        return;
    };
    let Some(disk) = registry().get(disk).map(|entry| entry.device()) else {
        return;
    };
    let ram = crate::block::ramdisk::block_device()
        .is_some_and(|ram| core::ptr::addr_eq(ram as *const dyn BlockDevice, disk));
    let name = if ram {
        "the RAM disk"
    } else {
        "the IDE primary master"
    };
    let mib = |device: &dyn BlockDevice| device.info().sectors / 2048;
    crate::klog!(
        File,
        "disk",
        "disk: boot volume FAT32, {} MiB, on {name} ({} MiB)",
        mib(partition),
        mib(disk)
    );
}

/// The screen: the VGA text mode the boot runs in, or a graphics mode once one is set (its own
/// line gives the resolution).
fn display() {
    use crate::hal::{Hal, PLATFORM};
    if PLATFORM.graphics_mode_set() {
        crate::klog!(
            File,
            "display",
            "display: VBE graphics mode, 32 bits per pixel"
        );
    } else {
        crate::klog!(
            File,
            "display",
            "display: VGA text mode, {}x{}, 16 colours",
            crate::hw::vga::COLUMNS,
            crate::hw::vga::ROWS
        );
    }
}
