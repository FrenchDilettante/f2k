//! The Multiboot 2 hand-off (Limine's `protocol: multiboot2`), read into the boot record.
//!
//! The information is one run of tags, each 8-aligned: a type and a size, then its payload. Unlike
//! Multiboot 1 it carries its strings and tables inline, so the F2K loader's copy of it (made
//! inside the low 16 MiB before paging, `kernel/loader/src/multiboot2.rs`) is the whole of it. A
//! tag cut short, or one claiming more than the information holds, ends the walk: what came before
//! it counts.

use rtl::array_vec::ArrayVec;
use rtl::pod::Pod;

use super::handoff::{
    BootModule,
    BootRecord,
    Firmware,
    Framebuffer,
    MemoryRun,
    PhysicalWindow,
    Protocol,
    Rsdp,
    RUN_LIMIT,
};

/// The tag types the kernel reads.
mod tag {
    pub const END: u32 = 0;
    pub const CMDLINE: u32 = 1;
    pub const MODULE: u32 = 3;
    pub const BASIC_MEMINFO: u32 = 4;
    pub const MMAP: u32 = 6;
    pub const FRAMEBUFFER: u32 = 8;
    pub const EFI32: u32 = 11;
    pub const EFI64: u32 = 12;
    pub const ACPI_OLD: u32 = 14;
    pub const ACPI_NEW: u32 = 15;
    pub const EFI32_IMAGE_HANDLE: u32 = 19;
    pub const EFI64_IMAGE_HANDLE: u32 = 20;
}

/// The bytes before a tag's payload: its type and its size.
const TAG_HEADER: usize = 8;
/// The smallest memory-map entry: base (8), length (8), type (4).
const MIN_ENTRY: usize = 20;

/// The information's tags, `(type, payload)`, in order up to the end tag or the first tag that is
/// cut short or runs past the `total_size` the information starts with.
struct Tags<'a> {
    info: &'a [u8],
    at: usize,
}

impl<'a> Iterator for Tags<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<(u32, &'a [u8])> {
        let kind = u32::read_from(self.info, self.at)?;
        let size = u32::read_from(self.info, self.at + 4)? as usize;
        let payload = self
            .info
            .get(self.at + TAG_HEADER..self.at.checked_add(size)?)?;
        if kind == tag::END {
            return None;
        }
        self.at = self.at.checked_add(size.next_multiple_of(8))?;
        Some((kind, payload))
    }
}

/// The tags of `info`, cut at its `total_size`.
fn tags(info: &[u8]) -> Tags<'_> {
    let total = u32::read_from(info, 0).map_or(0, |total| total as usize);
    Tags {
        info: &info[..total.min(info.len())],
        at: 8,
    }
}

/// The memory map tag's runs: none when its entries are too small to hold one, or more than
/// [`RUN_LIMIT`] (a map cut short could drop a reservation).
fn memory_map(payload: &[u8]) -> Option<ArrayVec<MemoryRun, RUN_LIMIT>> {
    let entry_size = u32::read_from(payload, 0)? as usize;
    if entry_size < MIN_ENTRY {
        return None;
    }
    let mut runs = ArrayVec::new();
    for entry in payload.get(8..)?.chunks_exact(entry_size) {
        runs.try_push(MemoryRun {
            base: u64::read_from(entry, 0)?,
            len: u64::read_from(entry, 8)?,
            kind: u32::read_from(entry, 16)?,
        })
        .ok()?;
    }
    Some(runs)
}

/// The boot record of the information `info`'s bytes.
pub fn parse(info: &[u8]) -> BootRecord {
    let mut record = BootRecord::new(Protocol::Multiboot2);
    let (mut old_rsdp, mut new_rsdp) = (None, None);
    for (kind, payload) in tags(info) {
        match kind {
            tag::CMDLINE => record.command_line = BootRecord::text(payload),
            tag::MODULE => {
                let module = BootModule {
                    start: u32::read_from(payload, 0).unwrap_or(0),
                    end: u32::read_from(payload, 4).unwrap_or(0),
                    line: BootRecord::text(payload.get(8..).unwrap_or(&[])),
                };
                let _ = record.modules.try_push(module);
            }
            tag::BASIC_MEMINFO => record.upper_kib = u32::read_from(payload, 4),
            tag::MMAP => record.map = memory_map(payload),
            // The geometry, then a reserved word before the colour information.
            tag::FRAMEBUFFER => record.framebuffer = Framebuffer::from_fields(payload, 2),
            tag::EFI32 => {
                record.firmware = Firmware::Uefi;
                record.efi_system_table = u32::read_from(payload, 0).map(u64::from);
            }
            tag::EFI64 => {
                record.firmware = Firmware::Uefi;
                record.efi_system_table = u64::read_from(payload, 0);
            }
            tag::EFI32_IMAGE_HANDLE | tag::EFI64_IMAGE_HANDLE => record.firmware = Firmware::Uefi,
            tag::ACPI_OLD => old_rsdp = Rsdp::new(payload),
            tag::ACPI_NEW => new_rsdp = Rsdp::new(payload),
            _ => {}
        }
    }
    // ACPI 2.0's pointer when the firmware has one, as Windows takes the XSDT when there is one.
    record.rsdp = new_rsdp.or(old_rsdp);
    record
}

/// The boot record from the information at `info`, read through `window`: its `total_size`, then
/// that many bytes (cut at the window's end, the tags past it are not read).
pub fn record(window: &impl PhysicalWindow, info: u32) -> BootRecord {
    let total = window.read(info, 4, |bytes| u32::read_from(bytes, 0).unwrap_or(0));
    window.read(info, total as usize, parse)
}

#[cfg(test)]
mod tests {
    use super::super::handoff::{PixelLayout, MEMORY_AVAILABLE};
    use super::super::multiboot1::{self, flags, record_bytes, MultibootInfo, TestMemory};
    use super::*;

    /// A tag of `kind` with `payload`.
    fn tag(kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut bytes = kind.to_le_bytes().to_vec();
        bytes.extend((TAG_HEADER as u32 + payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    /// The information of `tags`, each padded to 8 bytes, with the end tag.
    fn info(tags: &[Vec<u8>]) -> Vec<u8> {
        let mut info = vec![0; 8];
        for tag in tags {
            info.extend(tag);
            info.resize(info.len().next_multiple_of(8), 0);
        }
        info.extend(tag(0, &[]));
        let total = info.len() as u32;
        info[..4].copy_from_slice(&total.to_le_bytes());
        info
    }

    /// The memory map tag of `runs`, 24-byte entries.
    fn mmap(runs: &[(u64, u64, u32)]) -> Vec<u8> {
        let mut payload = [24u32, 0]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        for &(base, len, kind) in runs {
            payload.extend(base.to_le_bytes());
            payload.extend(len.to_le_bytes());
            payload.extend([kind, 0].iter().flat_map(|word| word.to_le_bytes()));
        }
        tag(tag::MMAP, &payload)
    }

    /// A framebuffer's fields from its address on: 1024x768x32 RGB at 0xFD000000.
    fn framebuffer_fields(reserved: usize) -> Vec<u8> {
        let mut fields = 0xFD00_0000u64.to_le_bytes().to_vec();
        fields.extend(
            [4096u32, 1024, 768]
                .iter()
                .flat_map(|word| word.to_le_bytes()),
        );
        fields.extend([32, 1]);
        fields.extend(vec![0; reserved]);
        fields.extend([16, 8, 8, 8, 0, 8]);
        fields
    }

    /// An RSDP of `revision`, 36 bytes.
    fn rsdp(revision: u8) -> Vec<u8> {
        let mut bytes = b"RSD PTR \x55BOCHS ".to_vec();
        bytes.push(revision);
        bytes.extend(0x0FF7_E000u32.to_le_bytes());
        bytes.extend(36u32.to_le_bytes());
        bytes.extend(0x0FF7_D0E8u64.to_le_bytes());
        bytes.extend([0; 4]);
        bytes
    }

    const RUNS: [(u64, u64, u32); 4] = [
        (0, 0x9_FC00, MEMORY_AVAILABLE),
        (0x10_0000, 0x70_0000, MEMORY_AVAILABLE),
        (0x80_0000, 0x10_0000, 4),
        (0x1_0000_0000, 0x4000_0000, MEMORY_AVAILABLE),
    ];

    /// One machine's hand-off told both ways: Multiboot 1's structure with its pointers, Multiboot
    /// 2's tags. The records are the same but for the protocol; the RSDP and the firmware's kind
    /// are Multiboot 2's alone.
    #[test]
    fn both_protocols_make_the_same_record() {
        let map: Vec<u8> = RUNS
            .iter()
            .flat_map(|&(base, len, kind)| record_bytes(base, len, kind))
            .collect();
        let modules: Vec<u8> = [0x200_0000u32, 0x600_0000, 0x3000, 0]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let mut framebuffer = [0; 28];
        framebuffer.copy_from_slice(&framebuffer_fields(0));
        let structure = MultibootInfo {
            flags: flags::MEM_INFO
                | flags::CMDLINE
                | flags::MODS
                | flags::MMAP
                | flags::FRAMEBUFFER,
            mem_upper: 0x3_FC00,
            cmdline: 0x2000,
            mods_count: 1,
            mods_addr: 0x2800,
            mmap_addr: 0x1000,
            mmap_length: map.len() as u32,
            framebuffer,
            ..MultibootInfo::default()
        };
        let memory = TestMemory::new(
            0x4000,
            &[
                (0x100, &structure.to_bytes()),
                (0x1000, &map),
                (0x2000, b"sos -- hello.exe\0"),
                (0x2800, &modules),
                (0x3000, b"f2k-disk\0"),
            ],
        );
        let one = multiboot1::record(&memory, 0x100);

        let module = [
            &0x200_0000u32.to_le_bytes()[..],
            &0x600_0000u32.to_le_bytes(),
            b"f2k-disk\0",
        ]
        .concat();
        let two = parse(&info(&[
            tag(tag::CMDLINE, b"sos -- hello.exe\0"),
            tag(2, b"Limine\0"),
            tag(tag::MODULE, &module),
            tag(
                tag::BASIC_MEMINFO,
                &[640u32, 0x3_FC00]
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect::<Vec<_>>(),
            ),
            mmap(&RUNS),
            tag(tag::FRAMEBUFFER, &framebuffer_fields(2)),
        ]));
        assert_eq!(two.protocol, Protocol::Multiboot2);
        assert_eq!(
            BootRecord {
                protocol: Protocol::Multiboot2,
                ..one
            },
            two
        );
        assert_eq!(one.command_line, b"sos -- hello.exe"[..]);
        assert_eq!(
            one.disk_module().map(|module| (module.start, module.end)),
            Some((0x200_0000, 0x600_0000))
        );
        assert_eq!(one.map.unwrap().len(), 4);
        assert_eq!(
            one.framebuffer
                .map(|fb| (fb.width, fb.height, fb.bits_per_pixel, fb.pitch, fb.layout)),
            Some((
                1024,
                768,
                32,
                4096,
                PixelLayout::Rgb {
                    red: (16, 8),
                    green: (8, 8),
                    blue: (0, 8)
                }
            ))
        );
        assert_eq!(
            (one.firmware, one.rsdp, one.efi_system_table),
            (Firmware::Bios, None, None)
        );
    }

    /// The EFI tags make the firmware UEFI, the system table's address kept; the new RSDP wins over
    /// the old.
    #[test]
    fn the_efi_tags_name_the_firmware() {
        let record = parse(&info(&[
            tag(tag::ACPI_OLD, &rsdp(0)[..20]),
            tag(tag::ACPI_NEW, &rsdp(2)),
            tag(tag::EFI64, &0x0F_E1_4000u64.to_le_bytes()),
            tag(tag::EFI64_IMAGE_HANDLE, &0x0E_00_0000u64.to_le_bytes()),
        ]));
        assert_eq!(record.firmware, Firmware::Uefi);
        assert_eq!(record.efi_system_table, Some(0x0F_E1_4000));
        let rsdp = record.rsdp.unwrap();
        assert_eq!((rsdp.revision(), rsdp.xsdt()), (2, Some(0x0FF7_D0E8)));
        let old = parse(&info(&[tag(tag::ACPI_OLD, &rsdp_v0())]));
        assert_eq!(
            (old.firmware, old.rsdp.map(|rsdp| rsdp.revision())),
            (Firmware::Bios, Some(0))
        );
        let efi32 = parse(&info(&[tag(tag::EFI32, &0x7F00_0000u32.to_le_bytes())]));
        assert_eq!(
            (efi32.firmware, efi32.efi_system_table),
            (Firmware::Uefi, Some(0x7F00_0000))
        );
    }

    fn rsdp_v0() -> Vec<u8> {
        rsdp(0)[..20].to_vec()
    }

    /// A tag cut short, one claiming more than the information holds, or a total size past the
    /// bytes, ends the walk with what came before; a memory map of short entries is no map, one of
    /// longer entries is read entry by entry, and the text tags stop at their NUL.
    #[test]
    fn malformed_tags_end_the_walk() {
        let whole = info(&[
            tag(tag::CMDLINE, b"a\0"),
            mmap(&RUNS),
            tag(tag::ACPI_NEW, &rsdp(2)),
        ]);
        assert_eq!(tags(&whole).count(), 3);
        // The memory map's size word claiming past the end: only the command line.
        let mut long = whole.clone();
        long[28..32].copy_from_slice(&0x1000u32.to_le_bytes());
        let record = parse(&long);
        assert_eq!(
            (record.command_line.len(), record.map, record.rsdp),
            (1, None, None)
        );
        // A size below the header's.
        let mut short = whole.clone();
        short[12..16].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(tags(&short).count(), 0);
        // The total size past the bytes: the bytes there are, cut.
        assert_eq!(tags(&whole[..whole.len() - 16]).count(), 2);
        assert_eq!(tags(&[]).count(), 0);
        assert_eq!(tags(&[0xFF; 7]).count(), 0);
        // Entries too small; entries of 32 bytes.
        let mut small = tag(
            tag::MMAP,
            &[16u32, 0, 0, 0, 0, 0]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        assert_eq!(parse(&info(&[small.clone()])).map, None);
        small.truncate(4);
        assert_eq!(parse(&info(&[small])).map, None);
        let mut wide = [32u32, 0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>();
        for (base, len, kind) in RUNS {
            wide.extend(base.to_le_bytes());
            wide.extend(len.to_le_bytes());
            wide.extend(kind.to_le_bytes());
            wide.extend([0xEE; 12]);
        }
        let record = parse(&info(&[tag(tag::MMAP, &wide)]));
        assert_eq!(
            record
                .map
                .unwrap()
                .iter()
                .map(|run| (run.base, run.len, run.kind))
                .collect::<Vec<_>>(),
            RUNS
        );
    }

    /// More runs than the record keeps: no map; more modules than it keeps: the first ones.
    #[test]
    fn the_record_keeps_its_limits() {
        let many: Vec<(u64, u64, u32)> = (0..=RUN_LIMIT as u64)
            .map(|index| (index << 12, 0x1000, 1))
            .collect();
        assert_eq!(parse(&info(&[mmap(&many)])).map, None);
        assert_eq!(
            parse(&info(&[mmap(&many[1..])])).map.unwrap().len(),
            RUN_LIMIT
        );
        let module = |start: u32| {
            tag(
                tag::MODULE,
                &[&start.to_le_bytes()[..], &(start + 1).to_le_bytes(), b"m\0"].concat(),
            )
        };
        let modules: Vec<Vec<u8>> = (0..12).map(module).collect();
        let record = parse(&info(&modules));
        assert_eq!(record.modules.len(), super::super::handoff::MODULE_LIMIT);
        assert_eq!(record.modules[0].start, 0);
    }

    /// Read through a window: the total size first, then the tags; a structure past the window's
    /// end reads cut there.
    #[test]
    fn the_information_is_read_through_the_window() {
        let bytes = info(&[tag(tag::CMDLINE, b"sos\0"), mmap(&RUNS)]);
        let memory = TestMemory::new(0x1000, &[(0x800, &bytes)]);
        let record = record(&memory, 0x800);
        assert_eq!(record.command_line, b"sos"[..]);
        assert_eq!(record.map.unwrap().len(), RUNS.len());
        let cut = TestMemory::new(0x800 + 24, &[(0x800, &bytes[..24])]);
        let record = super::record(&cut, 0x800);
        assert_eq!(
            (record.command_line, record.map),
            (BootRecord::text(b"sos"), None)
        );
    }
}
