//! The boot record: what the boot loader handed over, in one shape whatever its protocol.
//!
//! Windows 2000's kernel reads one structure from its loader, NTLDR's LOADER_PARAMETER_BLOCK,
//! whatever the firmware was. F2K's loaders speak Multiboot: version 1 (QEMU's `-kernel`, GRUB) or
//! version 2 (Limine, the disk boots under BIOS and UEFI alike). Each is read once, first thing in
//! the boot, into a [`BootRecord`] ([`super::multiboot1`], [`super::multiboot2`]): the memory runs,
//! the modules, the command line, the framebuffer, the ACPI RSDP and the firmware's kind. The rest
//! of the kernel reads the record (`mem::bootmem`, [`super::cmdline`]) and never the loader's
//! structures, which live in memory the frame database takes back.
//!
//! Everything is copied: the record keeps no pointer into loader memory. Physical addresses are
//! 64-bit, as Multiboot gives them: a run above 4 GiB is kept as the map says, and the frame
//! database decides what it can reach.

use core::ops::Range;

use rtl::array_vec::ArrayVec;

use crate::mem::phys::{Pfn, PhysAddr};

/// The magic a Multiboot 1 loader leaves in EAX.
pub const MULTIBOOT1_MAGIC: u32 = 0x2BAD_B002;
/// The magic a Multiboot 2 loader leaves in EAX.
pub const MULTIBOOT2_MAGIC: u32 = 0x36D7_6289;

/// A memory run's type for usable RAM (both protocols number them as the BIOS's E820 does).
pub const MEMORY_AVAILABLE: u32 = 1;
/// The memory runs kept: a map listing more is no map (a cut map could drop a reservation over a
/// frame an earlier run lists). Firmware maps are a few dozen runs; OVMF's about a hundred.
pub const RUN_LIMIT: usize = 256;
/// The modules kept: a loader's list is a few.
pub const MODULE_LIMIT: usize = 8;
/// The bytes of a module's command line kept: a longer one is cut here (a disk module's is its path
/// and its name).
pub const MODULE_LINE_LIMIT: usize = 256;
/// The name the disk image's module carries as a word of its command line: QEMU's `-initrd "<path>
/// f2k-disk"`, GRUB's `module <path> f2k-disk`, Limine's `module_string: f2k-disk`.
pub const DISK_MODULE: &[u8] = b"f2k-disk";
/// The name the driver image's module carries as a word of its command line (Limine's
/// `module_string: fastfat.sys`): the `fastfat.sys` image the boot loads through the `.sys`
/// loader.
pub const SYS_MODULE: &[u8] = b"fastfat.sys";

/// One run of the memory map: `len` bytes from `base`, of type `kind` ([`MEMORY_AVAILABLE`] or a
/// reservation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MemoryRun {
    pub base: u64,
    pub len: u64,
    pub kind: u32,
}

impl MemoryRun {
    /// The run's end, saturating at the top of the 64-bit space.
    pub fn end(&self) -> u64 {
        self.base.saturating_add(self.len)
    }
}

/// A module the boot loader loaded: its bytes, physical `[start, end)`, and its command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BootModule {
    pub start: u32,
    pub end: u32,
    pub line: ArrayVec<u8, MODULE_LINE_LIMIT>,
}

impl BootModule {
    /// The module's bytes, physical; none when it holds none.
    pub fn bytes(&self) -> Option<Range<PhysAddr>> {
        (self.start < self.end).then_some(PhysAddr::new(self.start)..PhysAddr::new(self.end))
    }

    /// The frames holding any byte of the module.
    pub fn frames(&self) -> Range<Pfn> {
        PhysAddr::new(self.start).pfn()..Pfn::new(self.end.div_ceil(4096))
    }

    /// Whether its command line holds `name` as a whitespace-separated word.
    pub fn is_named(&self, name: &[u8]) -> bool {
        self.line
            .split(u8::is_ascii_whitespace)
            .any(|word| word == name)
    }
}

/// Which Multiboot version handed the kernel over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Multiboot1,
    Multiboot2,
}

/// The firmware the machine booted through: a PC BIOS (or a loader that says nothing of it) or
/// UEFI, whose boot services are gone by the kernel's entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Firmware {
    Bios,
    Uefi,
}

/// The framebuffer's pixel layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelLayout {
    /// Indexed colour, a palette's.
    Indexed,
    /// Direct colour: each channel's `(position, size)` in bits.
    Rgb {
        red: (u8, u8),
        green: (u8, u8),
        blue: (u8, u8),
    },
    /// The VGA text page: `width` x `height` cells of two bytes.
    Text,
}

/// The display mode the boot loader left: under UEFI the GOP's, which the kernel can never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pub address: u64,
    pub pitch: u32,
    pub width: u32,
    pub height: u32,
    pub bits_per_pixel: u8,
    pub layout: PixelLayout,
}

impl Framebuffer {
    /// The framebuffer of the type, colour-information and geometry fields both protocols share:
    /// `fields` starts at its address (a u64), then pitch, width, height (u32), bits per pixel and
    /// type (u8), then, after `colour_at` more bytes, the colour information. None when cut short
    /// or of an unknown type.
    pub fn from_fields(fields: &[u8], colour_at: usize) -> Option<Framebuffer> {
        use rtl::pod::Pod;
        let colour = |index: usize| fields.get(22 + colour_at + index).copied();
        let layout = match *fields.get(21)? {
            0 => PixelLayout::Indexed,
            1 => PixelLayout::Rgb {
                red: (colour(0)?, colour(1)?),
                green: (colour(2)?, colour(3)?),
                blue: (colour(4)?, colour(5)?),
            },
            2 => PixelLayout::Text,
            _ => return None,
        };
        Some(Framebuffer {
            address: u64::read_from(fields, 0)?,
            pitch: u32::read_from(fields, 8)?,
            width: u32::read_from(fields, 12)?,
            height: u32::read_from(fields, 16)?,
            bits_per_pixel: *fields.get(20)?,
            layout,
        })
    }
}

/// The ACPI root pointer, as the firmware published it: 20 bytes (ACPI 1.0's RSDP) or 36 (2.0's,
/// with the XSDT's address).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsdp {
    bytes: [u8; 36],
    len: usize,
}

impl Rsdp {
    /// The pointer in `bytes`: its signature first, then 20 bytes (revision 0) or 36 (2 or later).
    /// None when it is not one.
    pub fn new(bytes: &[u8]) -> Option<Rsdp> {
        let len = if bytes.get(15).is_some_and(|&revision| revision >= 2) && bytes.len() >= 36 {
            36
        } else {
            20
        };
        let bytes = bytes.get(..len)?;
        if !bytes.starts_with(b"RSD PTR ") {
            return None;
        }
        let mut copy = [0; 36];
        copy[..len].copy_from_slice(bytes);
        Some(Rsdp { bytes: copy, len })
    }

    /// Its bytes: 20 or 36.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Its revision: 0 for ACPI 1.0, 2 from ACPI 2.0 on.
    pub fn revision(&self) -> u8 {
        self.bytes[15]
    }

    /// The RSDT's physical address.
    pub fn rsdt(&self) -> u32 {
        u32::from_le_bytes([
            self.bytes[16],
            self.bytes[17],
            self.bytes[18],
            self.bytes[19],
        ])
    }

    /// The XSDT's physical address, from revision 2 on.
    pub fn xsdt(&self) -> Option<u64> {
        (self.len == 36).then(|| {
            let mut word = [0; 8];
            word.copy_from_slice(&self.bytes[24..32]);
            u64::from_le_bytes(word)
        })
    }
}

/// The memory picture a boot takes: the map, or without one the size of memory from 1 MiB on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySource<'a> {
    /// The memory map's runs.
    Map(&'a [MemoryRun]),
    /// No usable map: `kib` KiB of memory from 1 MiB on (Multiboot's `mem_upper`).
    UpperMemory { kib: u32 },
}

/// What the boot loader handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootRecord {
    pub protocol: Protocol,
    pub firmware: Firmware,
    /// The memory map; none when the loader offered no sound one.
    pub map: Option<ArrayVec<MemoryRun, RUN_LIMIT>>,
    /// KiB of memory from 1 MiB on, when the loader said.
    pub upper_kib: Option<u32>,
    pub modules: ArrayVec<BootModule, MODULE_LIMIT>,
    /// The kernel command line, up to its NUL.
    pub command_line: ArrayVec<u8, { super::cmdline::MAX_LEN }>,
    pub framebuffer: Option<Framebuffer>,
    pub rsdp: Option<Rsdp>,
    /// The EFI system table's physical address, on a UEFI boot that names it.
    pub efi_system_table: Option<u64>,
}

impl BootRecord {
    /// An empty record from a `protocol` loader: no memory, no modules, a BIOS machine.
    pub fn new(protocol: Protocol) -> BootRecord {
        BootRecord {
            protocol,
            firmware: Firmware::Bios,
            map: None,
            upper_kib: None,
            modules: ArrayVec::new(),
            command_line: ArrayVec::new(),
            framebuffer: None,
            rsdp: None,
            efi_system_table: None,
        }
    }

    /// The memory picture: the map when there is one with a run in it, the upper-memory size when
    /// it is not zero, otherwise none.
    pub fn memory_source(&self) -> Option<MemorySource<'_>> {
        match (&self.map, self.upper_kib) {
            (Some(map), _) if !map.is_empty() => Some(MemorySource::Map(map)),
            (_, Some(kib)) if kib != 0 => Some(MemorySource::UpperMemory { kib }),
            _ => None,
        }
    }

    /// The disk image's module: the first named [`DISK_MODULE`].
    pub fn disk_module(&self) -> Option<&BootModule> {
        self.modules
            .iter()
            .find(|module| module.is_named(DISK_MODULE))
    }

    /// The driver image's module: the first named [`SYS_MODULE`].
    pub fn sys_module(&self) -> Option<&BootModule> {
        self.modules
            .iter()
            .find(|module| module.is_named(SYS_MODULE))
    }

    /// The text `bytes` hold up to their NUL (all of them without one), its first `N` bytes kept.
    pub fn text<const N: usize>(bytes: &[u8]) -> ArrayVec<u8, N> {
        let text =
            core::ffi::CStr::from_bytes_until_nul(bytes).map_or(bytes, core::ffi::CStr::to_bytes);
        let mut kept = ArrayVec::new();
        let _ = kept.try_extend_from_slice(&text[..text.len().min(N)]);
        kept
    }
}

/// Physical memory as the boot reads the loader's structures: each read cut at the window it can
/// reach, and over before the bytes can be kept.
pub trait PhysicalWindow {
    /// Run `read` on `[addr, addr + len)`, cut at the window's end (empty past it).
    fn read<R>(&self, addr: u32, len: usize, read: impl FnOnce(&[u8]) -> R) -> R;
}

/// How many bytes of `[addr, addr + len)` lie inside the window `[0, window_end)`, counted from
/// `addr`: `len` cut at the window's end, none when `addr` lies outside it. Every read of loader
/// memory is this long and no longer.
pub fn readable_len(addr: u32, len: usize, window_end: u64) -> usize {
    let room = window_end.saturating_sub(u64::from(addr));
    (len as u64).min(room) as usize
}

/// The record, set once by [`capture`].
#[cfg(target_arch = "x86")]
static RECORD: crate::sync::InitOnce<BootRecord> = crate::sync::InitOnce::new();

/// The boot identity window: loader memory read at its own address, as long as the low identity
/// mapping lasts ([`crate::mem::bootmem::with_identity_bytes`]).
#[cfg(target_arch = "x86")]
struct IdentityWindow;

#[cfg(target_arch = "x86")]
impl PhysicalWindow for IdentityWindow {
    fn read<R>(&self, addr: u32, len: usize, read: impl FnOnce(&[u8]) -> R) -> R {
        crate::mem::bootmem::with_identity_bytes(addr, len, read)
    }
}

/// Read the boot loader's hand-off, EAX `magic` and EBX `info` as the boot loader (through the F2K
/// loader) left them, into the record, and report it on COM1. False when `magic` is neither
/// protocol's: nothing is read.
#[cfg(target_arch = "x86")]
pub fn capture(magic: u32, info: u32) -> bool {
    let record = match magic {
        MULTIBOOT1_MAGIC => super::multiboot1::record(&IdentityWindow, info),
        MULTIBOOT2_MAGIC => super::multiboot2::record(&IdentityWindow, info),
        _ => return false,
    };
    RECORD.set(record);
    report(RECORD.get());
    true
}

/// The record.
///
/// # Panics
///
/// Called before [`capture`].
#[cfg(target_arch = "x86")]
pub fn record() -> &'static BootRecord {
    RECORD.get()
}

/// Whether the record is captured yet.
#[cfg(target_arch = "x86")]
pub fn captured() -> bool {
    RECORD.is_set()
}

/// The hand-off on COM1: the protocol and the firmware, the framebuffer, the RSDP; on a UEFI boot,
/// the memory map too (the firmware's reservations the kernel image has to miss), and the kernel
/// image's place when the loader could not put it at its base.
#[cfg(target_arch = "x86")]
fn report(record: &BootRecord) {
    let firmware = match record.firmware {
        Firmware::Bios => "bios",
        Firmware::Uefi => "uefi",
    };
    let protocol = match record.protocol {
        Protocol::Multiboot1 => 1,
        Protocol::Multiboot2 => 2,
    };
    crate::klog!(
        Debug,
        "boot",
        "hand-off: multiboot {protocol}, firmware {firmware}"
    );
    match record.framebuffer {
        Some(fb) if fb.layout == PixelLayout::Text => crate::klog!(
            Debug,
            "boot",
            "hand-off: framebuffer text {}x{} at {:#x}",
            fb.width,
            fb.height,
            fb.address
        ),
        Some(fb) => crate::klog!(
            Debug,
            "boot",
            "hand-off: framebuffer {}x{}x{} at {:#x}, pitch {}",
            fb.width,
            fb.height,
            fb.bits_per_pixel,
            fb.address,
            fb.pitch
        ),
        None => crate::klog!(Debug, "boot", "hand-off: framebuffer none"),
    }
    match record.rsdp {
        Some(rsdp) => crate::klog!(
            Debug,
            "boot",
            "hand-off: acpi rsdp revision {} ({} bytes), rsdt {:#x}, xsdt {:#x}",
            rsdp.revision(),
            rsdp.bytes().len(),
            rsdp.rsdt(),
            rsdp.xsdt().unwrap_or(0)
        ),
        None => crate::klog!(Debug, "boot", "hand-off: acpi rsdp none"),
    }
    if record.firmware == Firmware::Uefi {
        for run in record.map.iter().flat_map(|map| map.iter()) {
            crate::klog!(
                Debug,
                "boot",
                "hand-off: memory {:#012x}-{:#012x} type {}",
                run.base,
                run.end().saturating_sub(1),
                run.kind
            );
        }
    }
    let base = crate::mem::layout::ntoskrnl_base();
    if base != crate::mem::layout::NTOSKRNL_BASE {
        crate::klog!(
            Debug,
            "boot",
            "hand-off: ntoskrnl.exe at {base:#010x}, its base {:#010x} not free",
            crate::mem::layout::NTOSKRNL_BASE
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The module is named by a word of its command line: QEMU's path and name, Limine's name
    /// alone; a word that merely holds the name does not count.
    #[test]
    fn a_module_is_named_by_a_word_of_its_command_line() {
        let named = |line: &[u8]| {
            BootModule {
                line: BootRecord::text(line),
                ..BootModule::default()
            }
            .is_named(DISK_MODULE)
        };
        assert!(named(b"/tmp/disk.img f2k-disk\0"));
        assert!(named(b"f2k-disk"));
        assert!(named(b"f2k-disk\0garbage"));
        assert!(named(b"  f2k-disk\tother"));
        assert!(!named(b"/tmp/f2k-disk.img\0"));
        assert!(!named(b"/tmp/disk.img\0 f2k-disk"));
        assert!(!named(b""));
    }

    /// A module's bytes and frames: every frame holding any of its bytes; an empty one holds none.
    #[test]
    fn a_module_holds_its_frames() {
        let module = BootModule {
            start: 0x40_0800,
            end: 0x50_0001,
            ..BootModule::default()
        };
        assert_eq!(module.frames(), Pfn::new(0x400)..Pfn::new(0x501));
        assert_eq!(
            module.bytes(),
            Some(PhysAddr::new(0x40_0800)..PhysAddr::new(0x50_0001))
        );
        assert_eq!(BootModule::default().bytes(), None);
    }

    /// The record finds its modules by name: the disk image's and the driver image's, each the
    /// first module named so; a module named neither is neither.
    #[test]
    fn the_record_finds_its_modules_by_name() {
        let module = |line: &[u8]| BootModule {
            line: BootRecord::text(line),
            ..BootModule::default()
        };
        let mut record = BootRecord::new(Protocol::Multiboot2);
        record.modules.push(module(b"disk.img f2k-disk"));
        record.modules.push(module(b"fastfat.sys"));
        assert_eq!(
            record.disk_module().map(|m| m.line.as_slice()),
            Some(&b"disk.img f2k-disk"[..])
        );
        assert_eq!(
            record.sys_module().map(|m| m.line.as_slice()),
            Some(&b"fastfat.sys"[..])
        );
        // A record without the driver image's module finds none.
        let mut record = BootRecord::new(Protocol::Multiboot1);
        record.modules.push(module(b"disk.img f2k-disk"));
        assert!(record.sys_module().is_none());
        assert!(record.disk_module().is_some());
    }

    /// The memory picture: a map with runs, else a non-zero upper-memory size, else none.
    #[test]
    fn the_memory_source_prefers_the_map() {
        let mut record = BootRecord::new(Protocol::Multiboot1);
        assert_eq!(record.memory_source(), None);
        record.upper_kib = Some(0);
        assert_eq!(record.memory_source(), None);
        record.upper_kib = Some(1024);
        assert_eq!(
            record.memory_source(),
            Some(MemorySource::UpperMemory { kib: 1024 })
        );
        record.map = Some(ArrayVec::new());
        assert_eq!(
            record.memory_source(),
            Some(MemorySource::UpperMemory { kib: 1024 })
        );
        let run = MemoryRun {
            base: 0,
            len: 0x1000,
            kind: MEMORY_AVAILABLE,
        };
        record.map.as_mut().unwrap().push(run);
        assert_eq!(record.memory_source(), Some(MemorySource::Map(&[run])));
    }

    /// The RSDP: 20 bytes at revision 0, 36 from 2 on with the XSDT; no signature, no pointer.
    #[test]
    fn the_rsdp_keeps_its_revisions_bytes() {
        let mut v1 = b"RSD PTR ".to_vec();
        v1.extend([0x55, b'B', b'O', b'C', b'H', b'S', b' ', 0]);
        v1.extend(0x0FF7_E000u32.to_le_bytes());
        let rsdp = Rsdp::new(&v1).unwrap();
        assert_eq!(
            (rsdp.revision(), rsdp.rsdt(), rsdp.xsdt()),
            (0, 0x0FF7_E000, None)
        );
        assert_eq!(rsdp.bytes().len(), 20);
        let mut v2 = v1.clone();
        v2[15] = 2;
        v2.extend(36u32.to_le_bytes());
        v2.extend(0x0FF7_D0E8u64.to_le_bytes());
        v2.extend([0; 4]);
        let rsdp = Rsdp::new(&v2).unwrap();
        assert_eq!((rsdp.revision(), rsdp.xsdt()), (2, Some(0x0FF7_D0E8)));
        assert_eq!(rsdp.bytes(), &v2[..]);
        // Revision 2 cut to 20 bytes keeps the 20.
        assert_eq!(Rsdp::new(&v2[..20]).unwrap().xsdt(), None);
        assert_eq!(Rsdp::new(&v1[..19]), None);
        v1[0] = b'X';
        assert_eq!(Rsdp::new(&v1), None);
    }

    /// Text is kept up to its NUL and the limit.
    #[test]
    fn text_stops_at_its_nul_and_the_limit() {
        assert_eq!(
            BootRecord::text::<16>(b"kernel -- A.EXE\0garbage"),
            b"kernel -- A.EXE"[..]
        );
        assert_eq!(BootRecord::text::<4>(b"abcdef"), b"abcd"[..]);
        assert_eq!(BootRecord::text::<4>(b""), b""[..]);
    }

    /// Reads are cut at the window's end and never wrap.
    #[test]
    fn reads_are_cut_at_the_window() {
        assert_eq!(readable_len(0x100, 0x20, 0x4000), 0x20);
        assert_eq!(readable_len(0x3FF0, 0x20, 0x4000), 0x10);
        assert_eq!(readable_len(0x4000, 0x20, 0x4000), 0);
        assert_eq!(readable_len(u32::MAX, usize::MAX, 0x4000), 0);
        assert_eq!(readable_len(0, usize::MAX, 0x4000), 0x4000);
    }
}
