//! The walk's report: one line per finding, for COM1 (`acpi:` lines, the Debug class) and the
//! host tests, which compare QEMU's tables' report line for line.

use core::fmt::{self, Arguments, Display};

use super::madt::{Polarity, Processors, Trigger};
use super::rsdp::{RsdpError, Xsdt};
use super::sdt::{field_text, TableError};
use super::tables::{Acpi, PointerSource, RootKind, TableRecord};

/// Why the walk did not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// No pointer: the loader passed none, and (on BIOS) the search found none.
    NoPointer { searched: bool },
    /// The pointer found was refused.
    BadPointer(PointerSource, RsdpError),
}

impl Display for Polarity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Polarity::Bus => "bus",
            Polarity::High => "high",
            Polarity::Low => "low",
            Polarity::Reserved => "reserved",
        })
    }
}

impl Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Trigger::Bus => "bus",
            Trigger::Edge => "edge",
            Trigger::Level => "level",
            Trigger::Reserved => "reserved",
        })
    }
}

impl Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.describe())
    }
}

/// A physical address, flagged when it lies above 4 GiB (no PAE: it cannot be mapped yet).
struct Phys(u64);

impl Display for Phys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)?;
        if self.0 > u64::from(u32::MAX) {
            f.write_str(" (above 4 GiB)")?;
        }
        Ok(())
    }
}

/// One table's line.
fn table_line(record: &TableRecord, line: &mut impl FnMut(Arguments)) {
    let header = &record.header;
    let at = Phys(record.address);
    if header.length == 0 {
        let error = record.error.unwrap_or(TableError::Truncated);
        return line(format_args!("table at {at}: {error}, skipped"));
    }
    let signature = field_text(&header.signature);
    let what = match (record.error, record.duplicate) {
        (Some(error), _) => {
            return line(format_args!(
                "table {signature} at {at}, {} bytes: {error}, skipped",
                header.length
            ))
        }
        (None, true) => "ok, a duplicate, not used",
        (None, false) => "ok",
    };
    line(format_args!(
        "table {signature} at {at}, {} bytes, revision {}, oem \"{}\" \"{}\": {what}",
        header.length,
        header.revision,
        field_text(&header.oem_id),
        field_text(&header.oem_table_id),
    ));
}

/// The MADT's lines.
fn madt_lines(acpi: &Acpi, line: &mut impl FnMut(Arguments)) {
    let Some(madt) = &acpi.madt else {
        return line(format_args!("madt none"));
    };
    let pair = if madt.pcat_compat {
        "8259 pair present"
    } else {
        "no 8259 pair"
    };
    line(format_args!(
        "madt: local apic at {}, {pair}",
        Phys(madt.local_apic_address)
    ));
    for p in madt.processors.iter() {
        let kind = if p.x2apic { "x2apic" } else { "apic" };
        let state = match (p.enabled, p.online_capable) {
            (true, _) => "enabled",
            (false, true) => "online capable",
            (false, false) => "disabled",
        };
        line(format_args!(
            "madt: processor uid {} {kind} id {} {state}",
            p.uid, p.apic_id
        ));
    }
    for io in madt.io_apics.iter() {
        line(format_args!(
            "madt: io apic id {} at {:#x}, gsi base {}",
            io.id, io.address, io.gsi_base
        ));
    }
    for o in madt.overrides.iter() {
        line(format_args!(
            "madt: override bus {} irq {} -> gsi {}, polarity {}, trigger {}",
            o.bus, o.source, o.gsi, o.polarity, o.trigger
        ));
    }
    for n in madt.nmi_sources.iter() {
        line(format_args!(
            "madt: nmi source gsi {}, polarity {}, trigger {}",
            n.gsi, n.polarity, n.trigger
        ));
    }
    for n in madt.local_nmis.iter() {
        let lint = n.lint;
        let (polarity, trigger) = (n.polarity, n.trigger);
        match n.processors {
            Processors::All => line(format_args!(
                "madt: local apic nmi processors all lint {lint}, polarity {polarity}, trigger {trigger}"
            )),
            Processors::Uid(uid) => line(format_args!(
                "madt: local apic nmi processor uid {uid} lint {lint}, polarity {polarity}, trigger {trigger}"
            )),
        }
    }
    line(format_args!(
        "madt: {} processors ({} enabled), {} io apics, {} overrides, {} nmi sources, {} local apic nmis, {} other entries, {} dropped",
        madt.processors.len(),
        madt.enabled_processors(),
        madt.io_apics.len(),
        madt.overrides.len(),
        madt.nmi_sources.len(),
        madt.local_nmis.len(),
        madt.other,
        madt.dropped
    ));
}

/// The FADT's lines.
fn fadt_lines(acpi: &Acpi, line: &mut impl FnMut(Arguments)) {
    let Some(fadt) = &acpi.fadt else {
        return line(format_args!("fadt none"));
    };
    line(format_args!(
        "fadt: revision {}, {} bytes, sci irq {}, smi command {:#x}, acpi enable {:#x} (not written)",
        fadt.revision, fadt.length, fadt.sci_interrupt, fadt.smi_command, fadt.acpi_enable
    ));
    match fadt.pm_timer {
        Some(timer) => line(format_args!(
            "fadt: pm timer {timer}, {}-bit",
            if fadt.pm_timer_32_bit() { 32 } else { 24 }
        )),
        None => line(format_args!("fadt: pm timer none")),
    }
    match fadt.reset {
        Some(reset) => line(format_args!(
            "fadt: reset register {}, value {:#x}",
            reset.register, reset.value
        )),
        None => line(format_args!("fadt: reset register none")),
    }
    let has = if fadt.has_8042() { "yes" } else { "no" };
    match fadt.boot_arch {
        Some(arch) => line(format_args!("fadt: boot arch {arch:#x}, 8042 {has}")),
        None => line(format_args!(
            "fadt: boot arch none (acpi 1.0 table), 8042 {has}"
        )),
    }
    line(format_args!(
        "fadt: flags {:#x}{}, dsdt {}, facs {}",
        fadt.flags,
        if fadt.hardware_reduced() {
            " (hardware reduced)"
        } else {
            ""
        },
        Phys(fadt.dsdt),
        Phys(fadt.facs)
    ));
}

/// Report the walk, a line at a time, through `line` (the text after the `acpi: ` tag's words).
pub fn report(walk: &Result<Acpi, Missing>, mut line: impl FnMut(Arguments)) {
    let acpi = match walk {
        Ok(acpi) => acpi,
        Err(Missing::NoPointer { searched: true }) => {
            return line(format_args!("rsdp none (the bios search found none)"))
        }
        Err(Missing::NoPointer { searched: false }) => {
            return line(format_args!("rsdp none (the loader passed none)"))
        }
        Err(Missing::BadPointer(_, error)) => {
            return line(format_args!("rsdp refused ({error:?}): no acpi tables"))
        }
    };
    let pointer = &acpi.pointer;
    let oem = field_text(&pointer.oem_id);
    match acpi.source {
        PointerSource::Handoff => line(format_args!(
            "rsdp revision {} oem \"{oem}\" from the hand-off",
            pointer.revision
        )),
        PointerSource::BiosSearch(at) => line(format_args!(
            "rsdp revision {} oem \"{oem}\" from the bios search at {at:#x}",
            pointer.revision
        )),
    }
    if pointer.xsdt == Xsdt::BadChecksum {
        line(format_args!(
            "rsdp extended checksum bad: its xsdt not used"
        ));
    }
    if let Some((at, error)) = acpi.root.and_then(|root| root.refused_xsdt) {
        line(format_args!(
            "xsdt at {} refused ({error}): the rsdt used",
            Phys(at)
        ));
    }
    match acpi.root {
        Some(root) => {
            let name = match root.kind {
                RootKind::Xsdt => "xsdt",
                RootKind::Rsdt => "rsdt",
            };
            line(format_args!("root table {name} at {}", Phys(root.address)));
        }
        None => line(format_args!("root table none: no table read")),
    }
    for record in acpi.records.iter() {
        table_line(record, &mut line);
    }
    if acpi.dropped != 0 {
        line(format_args!("{} more tables not recorded", acpi.dropped));
    }
    madt_lines(acpi, &mut line);
    fadt_lines(acpi, &mut line);
    match &acpi.hpet {
        Some(hpet) => line(format_args!(
            "hpet: number {} at {}, {} comparators, {}-bit counter, legacy replacement {}, vendor {:#06x}, minimum tick {}",
            hpet.number,
            hpet.base,
            hpet.comparators(),
            if hpet.counter_64_bit() { 64 } else { 32 },
            if hpet.legacy_replacement() { "yes" } else { "no" },
            hpet.vendor(),
            hpet.minimum_tick
        )),
        None => line(format_args!("hpet none")),
    }
    match &acpi.mcfg {
        Some(mcfg) => {
            for s in mcfg.segments.iter() {
                line(format_args!(
                    "mcfg: segment {} buses {}-{} at {}",
                    s.segment,
                    s.start_bus,
                    s.end_bus,
                    Phys(s.base)
                ));
            }
            if mcfg.dropped != 0 {
                line(format_args!(
                    "mcfg: {} more segments not kept",
                    mcfg.dropped
                ));
            }
        }
        None => line(format_args!("mcfg none")),
    }
}

#[cfg(test)]
mod tests {
    use std::string::{String, ToString};
    use std::vec::Vec;

    use super::*;
    use crate::hal::acpi::rsdp;
    use crate::hal::acpi::sdt::tests::fix_checksum;
    use crate::hal::acpi::tables::tests::{dump, Dump, FakeMemory};
    use crate::hal::acpi::tables::walk;

    /// The walk over a dump, reported: the pointer from the BIOS search when the dump names its
    /// address, else from the hand-off.
    fn run(dump: &Dump, memory: &mut FakeMemory) -> (Result<Acpi, Missing>, Vec<String>) {
        let result = match dump.rsdp_address {
            Some(_) => {
                let (at, bytes) = rsdp::find(memory).expect("the search finds the dump's pointer");
                assert_eq!(Some(at), dump.rsdp_address);
                walk(memory, PointerSource::BiosSearch(at), &bytes)
            }
            None => walk(memory, PointerSource::Handoff, &dump.rsdp),
        }
        .map_err(|error| Missing::BadPointer(PointerSource::Handoff, error));
        let mut lines = Vec::new();
        report(&result, |line| lines.push(line.to_string()));
        (result, lines)
    }

    /// QEMU's tables under both firmwares, and q35's, report as the boots did on COM1
    /// (`report.txt`, the boots' `acpi:` lines): one processor, one I/O APIC, IRQ 0 on GSI 2, the
    /// PM timer, the HPET, and MCFG on q35 alone.
    #[test]
    fn qemus_tables_report_as_on_target() {
        for name in ["qemu-pc-seabios", "qemu-pc-ovmf", "qemu-q35-seabios"] {
            let dump = dump(name);
            let (result, lines) = run(&dump, &mut dump.memory());
            let expected: Vec<&str> = dump.report.lines().collect();
            assert_eq!(lines, expected, "{name}");
            let acpi = result.unwrap();
            let madt = acpi.madt.as_ref().unwrap();
            assert_eq!(
                (madt.enabled_processors(), madt.io_apics.len()),
                (1, 1),
                "{name}"
            );
            assert_eq!(madt.isa_route(0).gsi, 2, "{name}");
            assert!(acpi.fadt.unwrap().pm_timer.is_some(), "{name}");
            assert!(acpi.hpet.is_some(), "{name}");
            assert_eq!(acpi.mcfg.is_some(), name.contains("q35"), "{name}");
        }
    }

    /// A real table whose checksum fails is reported and skipped (its copy absent); one cut short
    /// is reported truncated; an XSDT entry above 4 GiB is reported unreachable.
    #[test]
    fn bad_real_tables_are_skipped() {
        let seabios = dump("qemu-pc-seabios");
        let mut memory = seabios.memory();
        let (at, mut apic) = seabios.table(b"APIC");
        apic[50] ^= 0x40;
        memory.place(at, &apic);
        let (at, facp) = seabios.table(b"FACP");
        memory.place(at, &facp[..100]);
        let (result, lines) = run(&seabios, &mut memory);
        let acpi = result.unwrap();
        assert!(acpi.madt.is_none() && acpi.fadt.is_none());
        for line in [
            "table APIC at 0x3fe224b, 120 bytes: bad checksum, skipped",
            "table FACP at 0x3fe21d7, 116 bytes: truncated, skipped",
            "madt none",
            "fadt none",
        ] {
            assert!(lines.iter().any(|l| l == line), "{line} in {lines:#?}");
        }
        assert!(
            !lines.iter().any(|l| l.contains("DSDT")),
            "no FADT, no DSDT"
        );

        let ovmf = dump("qemu-pc-ovmf");
        let mut memory = ovmf.memory();
        let (at, mut xsdt) = ovmf.table(b"XSDT");
        xsdt.extend(0x1_0000_0000u64.to_le_bytes());
        let length = xsdt.len() as u32;
        xsdt[4..8].copy_from_slice(&length.to_le_bytes());
        fix_checksum(&mut xsdt);
        memory.place(at, &xsdt);
        let (result, lines) = run(&ovmf, &mut memory);
        assert!(result.unwrap().madt.is_some());
        let line = "table at 0x100000000 (above 4 GiB): unreachable, skipped";
        assert!(lines.iter().any(|l| l == line), "{lines:#?}");
    }

    /// Without a usable pointer the report says why in one line.
    #[test]
    fn a_missing_pointer_is_one_line() {
        for (missing, expected) in [
            (
                Missing::NoPointer { searched: true },
                "rsdp none (the bios search found none)",
            ),
            (
                Missing::NoPointer { searched: false },
                "rsdp none (the loader passed none)",
            ),
            (
                Missing::BadPointer(PointerSource::Handoff, RsdpError::Checksum),
                "rsdp refused (Checksum): no acpi tables",
            ),
        ] {
            let mut lines = Vec::new();
            report(&Err(missing), |line| lines.push(line.to_string()));
            assert_eq!(lines, [expected]);
        }
    }
}
