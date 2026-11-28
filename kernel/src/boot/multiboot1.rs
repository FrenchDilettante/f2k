//! The Multiboot 1 hand-off (QEMU's `-kernel`, GRUB), read into the boot record.
//!
//! The information structure EBX points at holds addresses: the command line, the module list and
//! each module's command line, the memory map's record stream. Every read is made through the
//! [`PhysicalWindow`] and cut at its end, and every value is read from bytes with explicit
//! little-endian reads: the records are packed, unaligned and variable-size, and the structure may
//! be cut short by the window, its missing fields then reading as absent.

use core::mem::offset_of;

use rtl::array_vec::ArrayVec;
use rtl::pod::Pod;

use super::handoff::{
    BootModule,
    BootRecord,
    Framebuffer,
    MemoryRun,
    PhysicalWindow,
    Protocol,
    MODULE_LIMIT,
    MODULE_LINE_LIMIT,
    RUN_LIMIT,
};

/// Multiboot information structure flags.
pub mod flags {
    /// `mem_lower` / `mem_upper` are valid.
    pub const MEM_INFO: u32 = 1 << 0;
    /// `cmdline` is valid.
    pub const CMDLINE: u32 = 1 << 2;
    /// `mods_count` / `mods_addr` are valid.
    pub const MODS: u32 = 1 << 3;
    /// `mmap_length` / `mmap_addr` are valid.
    pub const MMAP: u32 = 1 << 6;
    /// The framebuffer fields are valid.
    pub const FRAMEBUFFER: u32 = 1 << 12;
}

/// The memory-map lengths kept: a map buffer this long or longer is not taken as one (the
/// specification sets no bound; a loader's map is a few dozen records of 24 bytes).
pub const MAP_LENGTH_LIMIT: usize = 0x10_0000;

/// Smallest well-formed memory-map record payload: `size` (4 bytes, excluded from itself), base
/// (8), length (8), type (4).
const MIN_RECORD_PAYLOAD: u32 = 20;

/// The module record's size: `mod_start`, `mod_end`, `string`, reserved.
pub const MODULE_RECORD: usize = 16;

/// The Multiboot 1 information structure the loader points EBX at, as far as F2K reads it; the
/// offsets are part of the Multiboot 1 contract. The boot reads it as bytes, at these fields'
/// offsets.
#[repr(C)]
#[derive(Default)]
pub struct MultibootInfo {
    pub flags: u32,
    /// KiB of usable memory below 1 MiB.
    pub mem_lower: u32,
    /// KiB of usable memory above 1 MiB.
    pub mem_upper: u32,
    pub boot_device: u32,
    pub cmdline: u32,
    pub mods_count: u32,
    pub mods_addr: u32,
    pub syms: [u32; 4],
    /// Length in bytes of the memory-map record stream at `mmap_addr`.
    pub mmap_length: u32,
    /// Physical address of the memory-map record stream.
    pub mmap_addr: u32,
    pub drives: [u32; 2],
    pub config_table: u32,
    pub boot_loader_name: u32,
    pub apm_table: u32,
    pub vbe: [u32; 2],
    pub vbe_interface: [u16; 4],
    /// The framebuffer: address (u64), pitch, width, height (u32), bits per pixel and type (u8),
    /// then the colour information.
    pub framebuffer: [u8; 28],
}

/// The bytes of the information structure that could be read: a field they do not wholly hold
/// reads as absent, and so does one whose flag is clear.
#[derive(Clone, Copy)]
pub struct InfoBytes<'a>(pub &'a [u8]);

impl InfoBytes<'_> {
    /// The flags; none set when the bytes do not hold them.
    pub fn flags(self) -> u32 {
        u32::read_from(self.0, 0).unwrap_or(0)
    }

    /// The field at `offset`, when `flag` says it is valid.
    fn flagged(self, flag: u32, offset: usize) -> Option<u32> {
        if self.flags() & flag == 0 {
            return None;
        }
        u32::read_from(self.0, offset)
    }

    /// `mem_upper`: KiB of usable memory from 1 MiB on.
    pub fn mem_upper(self) -> Option<u32> {
        self.flagged(flags::MEM_INFO, offset_of!(MultibootInfo, mem_upper))
    }

    /// `cmdline`: the command line's physical address.
    pub fn cmdline(self) -> Option<u32> {
        self.flagged(flags::CMDLINE, offset_of!(MultibootInfo, cmdline))
    }

    /// The module list's `(mods_addr, mods_count)`, as the structure states them.
    pub fn modules(self) -> Option<(u32, u32)> {
        let addr = self.flagged(flags::MODS, offset_of!(MultibootInfo, mods_addr))?;
        let count = self.flagged(flags::MODS, offset_of!(MultibootInfo, mods_count))?;
        Some((addr, count))
    }

    /// The memory map's `(mmap_addr, mmap_length)`, as the structure states them.
    pub fn mmap(self) -> Option<(u32, u32)> {
        let addr = self.flagged(flags::MMAP, offset_of!(MultibootInfo, mmap_addr))?;
        let len = self.flagged(flags::MMAP, offset_of!(MultibootInfo, mmap_length))?;
        Some((addr, len))
    }

    /// The framebuffer, when its flag is set and its fields are whole.
    pub fn framebuffer(self) -> Option<Framebuffer> {
        if self.flags() & flags::FRAMEBUFFER == 0 {
            return None;
        }
        Framebuffer::from_fields(self.0.get(offset_of!(MultibootInfo, framebuffer)..)?, 0)
    }
}

/// The records of a memory-map record stream: (base, length, type) per record, in record order.
/// Stops at the first malformed or truncated record rather than guessing.
pub fn records(map: &[u8]) -> impl Iterator<Item = MemoryRun> + '_ {
    let mut at = 0usize;
    core::iter::from_fn(move || {
        let size = u32::read_from(map, at)?;
        let end = at.checked_add(4 + size as usize)?;
        if size < MIN_RECORD_PAYLOAD || end > map.len() {
            return None;
        }
        let run = MemoryRun {
            base: u64::read_from(map, at + 4)?,
            len: u64::read_from(map, at + 12)?,
            kind: u32::read_from(map, at + 20)?,
        };
        at = end;
        Some(run)
    })
}

/// The memory map `info` offers, every value bounded before it is trusted: its flag set, at a
/// non-zero address, non-empty, shorter than [`MAP_LENGTH_LIMIT`], wholly inside the window, and
/// no more than [`RUN_LIMIT`] records. A map that crosses the window's end is refused whole rather
/// than cut: a reservation record past the cut could cover a frame an earlier available record
/// lists.
fn map(window: &impl PhysicalWindow, info: InfoBytes) -> Option<ArrayVec<MemoryRun, RUN_LIMIT>> {
    let (addr, len) = info.mmap()?;
    let len = len as usize;
    if addr == 0 || len == 0 || len >= MAP_LENGTH_LIMIT {
        return None;
    }
    window.read(addr, len, |bytes| {
        if bytes.len() != len {
            return None;
        }
        let mut runs = ArrayVec::new();
        for run in records(bytes) {
            runs.try_push(run).ok()?;
        }
        Some(runs)
    })
}

/// The modules `info` lists, each command line read through the window: the first
/// [`MODULE_LIMIT`] of them. A list or a command line past the window reads as none.
fn modules(window: &impl PhysicalWindow, info: InfoBytes) -> ArrayVec<BootModule, MODULE_LIMIT> {
    let mut modules = ArrayVec::new();
    let Some((addr, count)) = info.modules() else {
        return modules;
    };
    let len = (count as usize).min(MODULE_LIMIT) * MODULE_RECORD;
    window.read(addr, len, |list| {
        for record in list.as_chunks::<MODULE_RECORD>().0 {
            let field = |offset| u32::read_from(record, offset).unwrap_or(0);
            let line = window.read(field(8), MODULE_LINE_LIMIT, BootRecord::text);
            modules.push(BootModule {
                start: field(0),
                end: field(4),
                line,
            });
        }
    });
    modules
}

/// The boot record from the information structure at `info`, read through `window`.
pub fn record(window: &impl PhysicalWindow, info: u32) -> BootRecord {
    let len = core::mem::size_of::<MultibootInfo>();
    window.read(info, len, |bytes| {
        let info = InfoBytes(bytes);
        let mut record = BootRecord::new(Protocol::Multiboot1);
        record.map = map(window, info);
        record.upper_kib = info.mem_upper();
        record.modules = modules(window, info);
        if let Some(line) = info.cmdline().filter(|&line| line != 0) {
            record.command_line = window.read(line, super::cmdline::MAX_LEN, BootRecord::text);
        }
        record.framebuffer = info.framebuffer();
        record
    })
}

#[cfg(test)]
impl MultibootInfo {
    /// The structure's bytes, as a loader lays them out: the host tests' loader memory.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let words = [
            self.flags,
            self.mem_lower,
            self.mem_upper,
            self.boot_device,
            self.cmdline,
            self.mods_count,
            self.mods_addr,
        ];
        let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        bytes.extend(self.syms.iter().flat_map(|word| word.to_le_bytes()));
        bytes.extend(self.mmap_length.to_le_bytes());
        bytes.extend(self.mmap_addr.to_le_bytes());
        bytes.resize(offset_of!(MultibootInfo, framebuffer), 0);
        bytes.extend(self.framebuffer);
        assert_eq!(bytes.len(), core::mem::size_of::<MultibootInfo>());
        bytes
    }
}

/// Loader memory for the host tests: one buffer, physical `[0, len)`, the window's extent.
#[cfg(test)]
pub(crate) struct TestMemory(pub Vec<u8>);

#[cfg(test)]
impl TestMemory {
    /// `size` bytes of memory with `bytes` placed at each `(address, bytes)`.
    pub(crate) fn new(size: usize, placed: &[(u32, &[u8])]) -> TestMemory {
        let mut memory = vec![0u8; size];
        for &(addr, bytes) in placed {
            memory[addr as usize..][..bytes.len()].copy_from_slice(bytes);
        }
        TestMemory(memory)
    }
}

#[cfg(test)]
impl PhysicalWindow for TestMemory {
    fn read<R>(&self, addr: u32, len: usize, read: impl FnOnce(&[u8]) -> R) -> R {
        let len = super::handoff::readable_len(addr, len, self.0.len() as u64);
        if len == 0 {
            return read(&[]);
        }
        read(&self.0[addr as usize..][..len])
    }
}

/// One memory-map record: size, base, length, type.
#[cfg(test)]
pub(crate) fn record_bytes(base: u64, len: u64, kind: u32) -> Vec<u8> {
    let mut bytes = 20u32.to_le_bytes().to_vec();
    bytes.extend(base.to_le_bytes());
    bytes.extend(len.to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::super::handoff::{MemorySource, MEMORY_AVAILABLE};
    use super::*;

    /// The host tests' window.
    const WINDOW: usize = 0x4000;

    /// An information structure offering a map of `len` bytes at `addr` and a `mem_upper` hint of
    /// `kib` KiB.
    fn info_with_map(addr: u32, len: u32, kib: u32) -> Vec<u8> {
        MultibootInfo {
            flags: flags::MMAP | flags::MEM_INFO,
            mem_upper: kib,
            mmap_addr: addr,
            mmap_length: len,
            ..MultibootInfo::default()
        }
        .to_bytes()
    }

    /// The record of `memory` with the structure at `at`.
    fn record_in(placed: &[(u32, &[u8])], at: u32) -> BootRecord {
        record(&TestMemory::new(WINDOW, placed), at)
    }

    fn run(base: u64, len: u64, kind: u32) -> MemoryRun {
        MemoryRun { base, len, kind }
    }

    /// The structure's fields sit at the Multiboot 1 specification's offsets.
    #[test]
    fn the_fields_sit_at_the_specifications_offsets() {
        assert_eq!(offset_of!(MultibootInfo, cmdline), 16);
        assert_eq!(offset_of!(MultibootInfo, mods_addr), 24);
        assert_eq!(offset_of!(MultibootInfo, mmap_length), 44);
        assert_eq!(offset_of!(MultibootInfo, mmap_addr), 48);
        assert_eq!(offset_of!(MultibootInfo, vbe_interface), 80);
        assert_eq!(offset_of!(MultibootInfo, framebuffer), 88);
        assert_eq!(core::mem::size_of::<MultibootInfo>(), 116);
    }

    /// A map that fits the window is followed, its records the runs, reservations and all.
    #[test]
    fn a_sound_map_is_followed() {
        let map = [
            record_bytes(0, 0x9_FC00, MEMORY_AVAILABLE),
            record_bytes(0x9_FC00, 0x400, 2),
            record_bytes(0x1_0000_0000, 0x4000_0000, MEMORY_AVAILABLE),
        ]
        .concat();
        let info = info_with_map(0x200, map.len() as u32, 4096);
        let record = record_in(&[(0x100, &info), (0x200, &map)], 0x100);
        assert_eq!(
            record.map.unwrap(),
            [
                run(0, 0x9_FC00, 1),
                run(0x9_FC00, 0x400, 2),
                run(0x1_0000_0000, 0x4000_0000, 1)
            ]
        );
        assert_eq!(record.upper_kib, Some(4096));
    }

    /// A record whose size runs past the buffer, or whose payload is below the minimum, ends the
    /// walk: the records before it count.
    #[test]
    fn a_bad_record_stops_the_walk() {
        let mut map = record_bytes(0x10_0000, 0x1000, MEMORY_AVAILABLE);
        map.extend(60u32.to_le_bytes()); // claims 60 bytes, holds 20
        map.extend(&record_bytes(0x20_0000, 0x1000, MEMORY_AVAILABLE)[4..]);
        assert_eq!(records(&map).count(), 1);
        let mut map = record_bytes(0x10_0000, 0x1000, MEMORY_AVAILABLE);
        map.extend(16u32.to_le_bytes());
        map.extend(&record_bytes(0x20_0000, 0x1000, MEMORY_AVAILABLE)[4..]);
        map.extend(record_bytes(0x30_0000, 0x1000, MEMORY_AVAILABLE));
        assert_eq!(records(&map).count(), 1);
        assert_eq!(
            records(&record_bytes(0x10_0000, 0x2000, 1)[..10]).count(),
            0
        );
        assert_eq!(records(&[]).count(), 0);
    }

    /// A map outside the window, crossing its end, empty, at 0, oversized or longer than the runs
    /// kept is no map: the `mem_upper` fallback applies.
    #[test]
    fn an_unsound_map_takes_the_fallback() {
        let map = record_bytes(0x10_0000, 0x1000, MEMORY_AVAILABLE);
        let long: Vec<u8> = (0..=RUN_LIMIT as u64)
            .flat_map(|index| record_bytes(index << 12, 0x1000, 1))
            .collect();
        for (addr, len) in [
            (WINDOW as u32, map.len() as u32),
            (0x8000_0000, map.len() as u32),
            (WINDOW as u32 - 8, map.len() as u32),
            (0x200, u32::MAX),
            (u32::MAX - 3, map.len() as u32),
            (0x200, MAP_LENGTH_LIMIT as u32),
            (0, 24),
            (0x200, 0),
            (0x800, long.len() as u32),
        ] {
            let info = info_with_map(addr, len, 1024);
            let record = record_in(&[(0x100, &info), (0x200, &map), (0x800, &long)], 0x100);
            assert_eq!(record.map, None, "map at {addr:#x} (+{len:#x})");
            assert_eq!(
                record.memory_source(),
                Some(MemorySource::UpperMemory { kib: 1024 })
            );
        }
    }

    /// A structure the window cuts short: the fields it holds count, the rest read as absent; one
    /// outside it reads as nothing.
    #[test]
    fn fields_past_the_window_read_as_absent() {
        let info = info_with_map(0x200, 24, 1024);
        let at = (WINDOW - 12) as u32; // flags, mem_lower and mem_upper fit
        let record = record_in(&[(at, &info[..12])], at);
        assert_eq!(record.upper_kib, Some(1024));
        assert_eq!(record.map, None);
        assert_eq!(
            record_in(&[], WINDOW as u32),
            BootRecord::new(Protocol::Multiboot1)
        );
        assert_eq!(
            record_in(&[], u32::MAX),
            BootRecord::new(Protocol::Multiboot1)
        );
        let unflagged = MultibootInfo {
            mem_upper: 4096,
            ..MultibootInfo::default()
        };
        assert_eq!(
            record_in(&[(0x100, &unflagged.to_bytes())], 0x100).upper_kib,
            None
        );
    }

    /// The modules, each with its command line, the list read record by record and only when
    /// flagged; a line past the window is empty. More than the record keeps: the first ones.
    #[test]
    fn the_modules_are_read_with_their_lines() {
        let list: Vec<u8> = [
            [0x40_0000u32, 0x80_0000, 0x1000, 0],
            [0x90_0000, 0x90_0000, 0x7FFF_0000, 0],
        ]
        .iter()
        .flatten()
        .flat_map(|field| field.to_le_bytes())
        .collect();
        let mut info = MultibootInfo {
            mods_count: 2,
            mods_addr: 0x800,
            ..MultibootInfo::default()
        };
        let placed = |info: &MultibootInfo| {
            record_in(
                &[
                    (0x100, &info.to_bytes()),
                    (0x800, &list),
                    (0x1000, b"disk.img f2k-disk\0"),
                ],
                0x100,
            )
        };
        assert!(placed(&info).modules.is_empty(), "unflagged");
        info.flags = flags::MODS;
        let modules = placed(&info).modules;
        assert_eq!(modules.len(), 2);
        assert_eq!((modules[0].start, modules[0].end), (0x40_0000, 0x80_0000));
        assert_eq!(modules[0].line, b"disk.img f2k-disk"[..]);
        assert!(modules[1].line.is_empty() && modules[1].bytes().is_none());
        info.mods_count = 100;
        assert_eq!(placed(&info).modules.len(), MODULE_LIMIT);
    }

    /// The command line is read up to its NUL, or the window's end; unflagged, at 0 or outside the
    /// window, it is empty.
    #[test]
    fn the_command_line_is_read_up_to_its_nul_or_the_window() {
        let info = |flagged: bool, cmdline: u32| {
            MultibootInfo {
                flags: if flagged { flags::CMDLINE } else { 0 },
                cmdline,
                ..MultibootInfo::default()
            }
            .to_bytes()
        };
        let line = |info: Vec<u8>| {
            record_in(&[(0x100, &info), (0x1000, b"kernel -- A.EXE\0x")], 0x100).command_line
        };
        assert_eq!(line(info(true, 0x1000)), b"kernel -- A.EXE"[..]);
        assert_eq!(line(info(true, 0x1004)), b"el -- A.EXE"[..]);
        assert!(line(info(false, 0x1000)).is_empty());
        assert!(line(info(true, 0)).is_empty());
        assert!(line(info(true, WINDOW as u32)).is_empty());
        let cut = record_in(
            &[
                (0x100, &info(true, WINDOW as u32 - 3)),
                (WINDOW as u32 - 3, b"abc"),
            ],
            0x100,
        );
        assert_eq!(cut.command_line, b"abc"[..]);
    }
}
