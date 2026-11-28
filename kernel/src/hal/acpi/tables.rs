//! The walk from the root pointer to the tables: the XSDT (or the RSDT), then every table it lists,
//! each read whole, checksummed, and the ones the HAL needs parsed into kernel-owned copies.
//!
//! Physical memory is read through [`PhysicalMemory`]: on target the MMIO region, one mapping per
//! read, released when the read is over (`super::target`); in the host tests a fake over table
//! dumps. Nothing keeps a reference into table memory, so the ACPI reclaimable memory the tables
//! sit in may be handed back once the walk is done.
//!
//! The root table is the XSDT when the pointer names one whose checksum holds (its entries are
//! 64-bit), else the RSDT. Windows 2000's HAL read the RSDT only (Windows XP added the XSDT); F2K
//! prefers the XSDT, as the specification asks of an ACPI 2.0 OS, so that a table above 4 GiB is
//! at least seen and reported. Each listed table is checked by its header's length and its
//! checksum; a table that fails is reported and skipped, never read. The first good table of each
//! signature is the one used; later ones are checked, not parsed, and reported as duplicates. The
//! DSDT, which only the FADT names, is checked too; its AML is not read.

use rtl::array_vec::ArrayVec;

use super::fadt::Fadt;
use super::hpet::Hpet;
use super::madt::Madt;
use super::mcfg::Mcfg;
use super::rsdp::{self, RootPointer, Xsdt};
use super::sdt::{self, Header, Signature, Table, TableError, HEADER_LEN};

/// The longest table read: a longer one is refused (QEMU's are a few hundred bytes, a large
/// machine's SSDTs some tens of KiB).
pub const TABLE_LIMIT: usize = 1 << 20;
/// The tables a walk records: a root table listing more has the rest dropped (and counted).
pub const RECORD_LIMIT: usize = 48;

/// Physical memory as the walk reads it.
pub trait PhysicalMemory {
    /// Run `read` over the `len` bytes at physical `address` (fewer when the memory behind them
    /// ends sooner). An error when they cannot be reached at all.
    fn read<R>(
        &mut self,
        address: u64,
        len: usize,
        read: impl FnOnce(&[u8]) -> R,
    ) -> Result<R, TableError>;
}

/// Where the root pointer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerSource {
    /// The boot record (the loader's Multiboot 2 tag).
    Handoff,
    /// The BIOS search, at this physical address.
    BiosSearch(u64),
}

/// Which root table the walk used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    Xsdt,
    Rsdt,
}

/// A table the walk met, and what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TableRecord {
    pub address: u64,
    /// Its header; zeroed when even the header could not be read.
    pub header: Header,
    /// Why it was refused; none when it was good.
    pub error: Option<TableError>,
    /// A good table whose signature an earlier good one had: not used.
    pub duplicate: bool,
}

/// The root table the walk used, or why there was none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Root {
    pub kind: RootKind,
    pub address: u64,
    /// The XSDT's address and why it was not used, when the walk fell back to the RSDT.
    pub refused_xsdt: Option<(u64, TableError)>,
}

/// What the walk found: the pointer, the root table, every table's record, and the copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acpi {
    pub source: PointerSource,
    pub pointer: RootPointer,
    /// The root table used; none when neither could be read (its record says why).
    pub root: Option<Root>,
    /// The root tables tried and the tables listed, in the order met, then the DSDT.
    pub records: ArrayVec<TableRecord, RECORD_LIMIT>,
    /// Records past [`RECORD_LIMIT`].
    pub dropped: u32,
    pub madt: Option<Madt>,
    pub fadt: Option<Fadt>,
    pub hpet: Option<Hpet>,
    pub mcfg: Option<Mcfg>,
}

/// The entries a root table lists, and how many did not fit.
type RootList = (ArrayVec<u64, RECORD_LIMIT>, u32);

/// The shortest table of `signature` the parser takes.
fn min_len(signature: &Signature) -> usize {
    match signature {
        super::madt::SIGNATURE => super::madt::FIXED_LEN,
        super::fadt::SIGNATURE => super::fadt::V1_LEN,
        super::hpet::SIGNATURE => super::hpet::LEN,
        super::mcfg::SIGNATURE => super::mcfg::FIXED_LEN,
        _ => HEADER_LEN,
    }
}

/// The table at `address` checked, then `parse`d while it is mapped: its header read first for
/// its length, then the whole table. The parse's result stays small (the copies are written in
/// place): the walk runs on the boot stack.
fn read_table<M: PhysicalMemory, R>(
    memory: &mut M,
    address: u64,
    parse: impl FnOnce(&Table) -> Result<R, TableError>,
) -> (Header, Result<R, TableError>) {
    let header = match memory.read(address, HEADER_LEN, Header::parse) {
        Ok(Some(header)) => header,
        Ok(None) => return (Header::default(), Err(TableError::Truncated)),
        Err(error) => return (Header::default(), Err(error)),
    };
    let length = header.length as usize;
    if length > TABLE_LIMIT {
        return (header, Err(TableError::TooLong));
    }
    let min = min_len(&header.signature);
    let parsed = memory
        .read(address, length.max(HEADER_LEN), |bytes| {
            parse(&Table::new(bytes, min)?)
        })
        .and_then(|parsed| parsed);
    (header, parsed)
}

/// A root table's entries: the XSDT's 64-bit ones (`wide`) or the RSDT's.
fn root_list(table: &Table, wide: bool) -> RootList {
    let mut entries = ArrayVec::new();
    let mut dropped = 0;
    for entry in sdt::root_entries(table, wide) {
        if entries.try_push(entry).is_err() {
            dropped += 1;
        }
    }
    (entries, dropped)
}

/// Fill an empty `slot` with what `parse` makes; Ok(true), a duplicate left unparsed, when the
/// slot holds one already.
fn keep_first<T>(
    slot: &mut Option<T>,
    parse: impl FnOnce() -> Result<T, TableError>,
) -> Result<bool, TableError> {
    if slot.is_some() {
        return Ok(true);
    }
    *slot = Some(parse()?);
    Ok(false)
}

impl Acpi {
    /// Record a table; past the limit, count it.
    fn record(&mut self, record: TableRecord) {
        if self.records.try_push(record).is_err() {
            self.dropped += 1;
        }
    }

    /// Parse a good listed table into its copy, if it is the first of its signature: Ok(true) for
    /// a duplicate. The MADT, the large one, is filled where it is kept.
    fn keep(&mut self, table: &Table) -> Result<bool, TableError> {
        match &table.header.signature {
            super::madt::SIGNATURE => {
                if self.madt.is_some() {
                    return Ok(true);
                }
                let filled = self.madt.insert(Madt::default()).fill(table);
                if filled.is_err() {
                    self.madt = None;
                }
                filled.map(|()| false)
            }
            super::fadt::SIGNATURE => keep_first(&mut self.fadt, || Fadt::parse(table)),
            super::hpet::SIGNATURE => keep_first(&mut self.hpet, || Hpet::parse(table)),
            super::mcfg::SIGNATURE => keep_first(&mut self.mcfg, || Mcfg::parse(table)),
            _ => Ok(false),
        }
    }

    /// Read the listed table at `address`, check it and keep its copy, and record it.
    fn take(&mut self, memory: &mut impl PhysicalMemory, address: u64) {
        let (header, kept) = read_table(memory, address, |table| self.keep(table));
        let (error, duplicate) = match kept {
            Ok(duplicate) => (None, duplicate),
            Err(error) => (Some(error), false),
        };
        self.record(TableRecord {
            address,
            header,
            error,
            duplicate,
        });
    }

    /// The table of `signature` a record holds, good and used.
    pub fn table(&self, signature: &Signature) -> Option<&TableRecord> {
        self.records
            .iter()
            .find(|r| r.header.signature == *signature && r.error.is_none() && !r.duplicate)
    }
}

/// Walk the tables from the root pointer `bytes` (20 or 36 of them), found by `source`. None when
/// the pointer itself is refused.
pub fn walk<M: PhysicalMemory>(
    memory: &mut M,
    source: PointerSource,
    bytes: &[u8],
) -> Result<Acpi, rsdp::RsdpError> {
    let pointer = rsdp::parse(bytes)?;
    let mut acpi = Acpi {
        source,
        pointer,
        root: None,
        records: ArrayVec::new(),
        dropped: 0,
        madt: None,
        fadt: None,
        hpet: None,
        mcfg: None,
    };
    let mut refused_xsdt = None;
    let xsdt = match pointer.xsdt {
        Xsdt::At(address) => Some((RootKind::Xsdt, address)),
        _ => None,
    };
    let rsdt = (RootKind::Rsdt, u64::from(pointer.rsdt));
    for (kind, address) in xsdt.into_iter().chain([rsdt]) {
        let wide = kind == RootKind::Xsdt;
        let (header, parsed) = read_table(memory, address, |table| Ok(root_list(table, wide)));
        let error = parsed.as_ref().err().copied();
        acpi.record(TableRecord {
            address,
            header,
            error,
            duplicate: false,
        });
        match parsed {
            Ok((entries, dropped)) => {
                acpi.root = Some(Root {
                    kind,
                    address,
                    refused_xsdt,
                });
                acpi.dropped += dropped;
                for entry in entries.iter().copied() {
                    acpi.take(memory, entry);
                }
                break;
            }
            _ if wide => refused_xsdt = error.map(|error| (address, error)),
            _ => {}
        }
    }
    if let Some(dsdt) = acpi.fadt.map(|fadt| fadt.dsdt).filter(|&dsdt| dsdt != 0) {
        acpi.take(memory, dsdt);
    }
    Ok(acpi)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::vec::Vec;

    use super::*;
    use crate::hal::acpi::rsdp::tests::pointer;
    use crate::hal::acpi::sdt::tests::{fix_checksum, table};

    /// Physical memory as byte runs placed at addresses: a read inside a run gets its bytes (cut at
    /// the run's end), a read anywhere else is unreachable.
    #[derive(Default)]
    pub struct FakeMemory {
        runs: BTreeMap<u64, Vec<u8>>,
        pub reads: usize,
    }

    impl FakeMemory {
        /// Place `bytes` at `address`, replacing a run placed there before.
        pub fn place(&mut self, address: u64, bytes: &[u8]) {
            self.runs.insert(address, bytes.to_vec());
        }
    }

    impl PhysicalMemory for FakeMemory {
        fn read<R>(
            &mut self,
            address: u64,
            len: usize,
            read: impl FnOnce(&[u8]) -> R,
        ) -> Result<R, TableError> {
            self.reads += 1;
            let (base, run) = self
                .runs
                .range(..=address)
                .next_back()
                .filter(|(base, run)| address - **base < run.len() as u64)
                .ok_or(TableError::Unreachable)?;
            let start = (address - base) as usize;
            let end = run.len().min(start.saturating_add(len));
            Ok(read(&run[start..end]))
        }
    }

    /// A firmware's tables as `src/hal/acpi/testdata/<name>/` holds them: `<SIG>@<address>.dat` per
    /// table, the pointer as `RSDP@<address>.dat` (found by the BIOS search) or `RSDP.dat` (handed
    /// over), and `report.txt`, the boot's `acpi:` lines.
    pub struct Dump {
        pub tables: Vec<([u8; 4], u64, Vec<u8>)>,
        pub rsdp: Vec<u8>,
        pub rsdp_address: Option<u64>,
        pub report: std::string::String,
    }

    /// The test data's directory.
    fn testdata() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/hal/acpi/testdata")
    }

    /// The dump in `src/hal/acpi/testdata/<name>/`.
    pub fn dump(name: &str) -> Dump {
        let dir = testdata().join(name);
        let mut dump = Dump {
            tables: Vec::new(),
            rsdp: Vec::new(),
            rsdp_address: None,
            report: std::fs::read_to_string(dir.join("report.txt")).unwrap(),
        };
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
            if path.extension().is_none_or(|extension| extension != "dat") {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let (signature, address) = stem.split_once('@').unwrap_or((&stem, ""));
            let address = u64::from_str_radix(address, 16).ok();
            if signature == "RSDP" {
                (dump.rsdp, dump.rsdp_address) = (bytes, address);
            } else {
                let signature = signature.as_bytes().try_into().unwrap();
                dump.tables.push((signature, address.unwrap(), bytes));
            }
        }
        dump
    }

    impl Dump {
        /// Physical memory holding the dump: its tables at their addresses, a BIOS data area
        /// naming no EBDA, and the BIOS area with the pointer in it when the BIOS search found it.
        pub fn memory(&self) -> FakeMemory {
            let mut memory = FakeMemory::default();
            memory.place(0, &[0; 0x1000]);
            let mut area = std::vec![0u8; (rsdp::BIOS_AREA.end - rsdp::BIOS_AREA.start) as usize];
            if let Some(at) = self.rsdp_address {
                let offset = (at - rsdp::BIOS_AREA.start) as usize;
                area[offset..offset + self.rsdp.len()].copy_from_slice(&self.rsdp);
            }
            memory.place(rsdp::BIOS_AREA.start, &area);
            for (_, address, bytes) in &self.tables {
                memory.place(*address, bytes);
            }
            memory
        }

        /// The table of `signature`: its address and a copy of its bytes.
        pub fn table(&self, signature: &[u8; 4]) -> (u64, Vec<u8>) {
            let (_, address, bytes) = self.tables.iter().find(|t| &t.0 == signature).unwrap();
            (*address, bytes.clone())
        }
    }

    /// The target machine's tables, as `acpidump -b` writes them (`apic.dat`, `facp.dat`…) in
    /// `src/hal/acpi/testdata/target-machine/` (see its README): each one is good, and each the HAL
    /// reads parses. Until the owner adds them the directory holds none and the test checks
    /// nothing.
    #[test]
    fn the_target_machines_tables_parse() {
        let dir = testdata().join("target-machine");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "dat") {
                continue;
            }
            let mut memory = FakeMemory::default();
            memory.place(0x1000, &std::fs::read(&path).unwrap());
            let mut acpi = walk(
                &mut FakeMemory::default(),
                PointerSource::Handoff,
                &pointer(0, 0, 0),
            )
            .unwrap();
            let (header, kept) = read_table(&mut memory, 0x1000, |table| acpi.keep(table));
            assert_eq!(kept, Ok(false), "{}", path.display());
            assert_ne!(header.length, 0, "{}", path.display());
        }
    }

    fn root(signature: &[u8; 4], entries: &[u64], wide: bool) -> Vec<u8> {
        let mut body = Vec::new();
        for &entry in entries {
            if wide {
                body.extend(entry.to_le_bytes());
            } else {
                body.extend((entry as u32).to_le_bytes());
            }
        }
        table(signature, 1, &body)
    }

    fn hpet() -> Vec<u8> {
        let mut body = 0x8086_A201u32.to_le_bytes().to_vec();
        body.extend([0; 4]);
        body.extend(0xFED0_0000u64.to_le_bytes());
        body.extend([0; 4]);
        table(b"HPET", 1, &body)
    }

    /// The XSDT is preferred; every listed table is checked; a bad one is recorded and skipped; a
    /// duplicate leaves the first in use; an entry above 4 GiB that cannot be reached is recorded.
    #[test]
    fn the_walk_checks_every_table() {
        let mut memory = FakeMemory::default();
        let mut bad = table(b"SSDT", 1, &[1, 2, 3]);
        bad[36] ^= 0xFF;
        let mut second = hpet();
        second[52] = 1; // HPET number 1
        fix_checksum(&mut second);
        memory.place(
            0x1000,
            &root(b"XSDT", &[0x2000, 0x3000, 0x4000, 0x1_0000_0000], true),
        );
        memory.place(0x1800, &root(b"RSDT", &[0x2000], false));
        memory.place(0x2000, &hpet());
        memory.place(0x3000, &bad);
        memory.place(0x4000, &second);
        let acpi = walk(
            &mut memory,
            PointerSource::Handoff,
            &pointer(2, 0x1800, 0x1000),
        )
        .unwrap();
        let root = acpi.root.unwrap();
        assert_eq!(
            (root.kind, root.address, root.refused_xsdt),
            (RootKind::Xsdt, 0x1000, None)
        );
        let records: Vec<_> = acpi
            .records
            .iter()
            .map(|r| (r.address, r.header.signature, r.error, r.duplicate))
            .collect();
        assert_eq!(
            records,
            [
                (0x1000, *b"XSDT", None, false),
                (0x2000, *b"HPET", None, false),
                (0x3000, *b"SSDT", Some(TableError::Checksum), false),
                (0x4000, *b"HPET", None, true),
                (0x1_0000_0000, [0; 4], Some(TableError::Unreachable), false),
            ]
        );
        assert_eq!(
            acpi.hpet.unwrap().number,
            0,
            "the first HPET is the one used"
        );
        assert_eq!(acpi.table(b"HPET").unwrap().address, 0x2000);
        assert!(acpi.madt.is_none() && acpi.fadt.is_none());
    }

    /// An XSDT whose checksum fails, or a 2.0 pointer whose extended checksum fails, falls back to
    /// the RSDT.
    #[test]
    fn a_bad_xsdt_falls_back_to_the_rsdt() {
        let mut memory = FakeMemory::default();
        let mut xsdt = root(b"XSDT", &[0x2000], true);
        xsdt[40] ^= 1;
        memory.place(0x1000, &xsdt);
        memory.place(0x1800, &root(b"RSDT", &[0x2000], false));
        memory.place(0x2000, &hpet());
        let acpi = walk(
            &mut memory,
            PointerSource::Handoff,
            &pointer(2, 0x1800, 0x1000),
        )
        .unwrap();
        let root = acpi.root.unwrap();
        assert_eq!(root.kind, RootKind::Rsdt);
        assert_eq!(root.refused_xsdt, Some((0x1000, TableError::Checksum)));
        assert!(acpi.hpet.is_some());

        let mut bad_pointer = pointer(2, 0x1800, 0x1000);
        bad_pointer[33] ^= 1;
        let acpi = walk(&mut memory, PointerSource::Handoff, &bad_pointer).unwrap();
        assert_eq!(acpi.pointer.xsdt, Xsdt::BadChecksum);
        assert_eq!(acpi.root.unwrap().kind, RootKind::Rsdt);
    }

    /// A root table cut short (its memory ends before its length) is refused; with no root table
    /// the walk finds nothing but says so; a table longer than the limit is never read whole.
    #[test]
    fn truncated_and_oversized_tables_are_refused() {
        let mut memory = FakeMemory::default();
        let rsdt = root(b"RSDT", &[0x2000, 0x3000], false);
        memory.place(0x1800, &rsdt[..rsdt.len() - 2]);
        let acpi = walk(
            &mut memory,
            PointerSource::BiosSearch(0xF5A40),
            &pointer(0, 0x1800, 0),
        )
        .unwrap();
        assert_eq!(acpi.root, None);
        assert_eq!(acpi.records[0].error, Some(TableError::Truncated));

        let mut long = table(b"SSDT", 1, &[]);
        long[4..8].copy_from_slice(&((TABLE_LIMIT + 1) as u32).to_le_bytes());
        memory.place(0x1800, &root(b"RSDT", &[0x2000], false));
        memory.place(0x2000, &long);
        memory.reads = 0;
        let acpi = walk(&mut memory, PointerSource::Handoff, &pointer(0, 0x1800, 0)).unwrap();
        assert_eq!(acpi.records[1].error, Some(TableError::TooLong));
        assert_eq!(
            memory.reads, 3,
            "the root's header and body, the long table's header"
        );
        assert_eq!(
            walk(&mut memory, PointerSource::Handoff, &[0; 20]).unwrap_err(),
            rsdp::RsdpError::NotAPointer
        );
    }
}
