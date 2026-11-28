//! The multiple APIC description table (`APIC`): the local APICs' address and one entry per
//! processor, the I/O APICs and the global system interrupts (GSIs) each serves, the ISA
//! interrupts that do not arrive on the GSI of their own number (the overrides), and the NMI
//! wiring.
//!
//! This is the table halmacpi reads to find the processors (DetectAcpiMP counts the enabled local
//! APIC entries) and to route the ISA lines through the I/O APICs. The entries are copied into
//! fixed arrays; a table listing more than they hold keeps the first and counts the rest.

use rtl::array_vec::ArrayVec;

use super::sdt::{Table, TableError, HEADER_LEN};

/// The table's signature.
pub const SIGNATURE: &[u8; 4] = b"APIC";
/// The fixed part: the header, the local APIC address and the flags.
pub const FIXED_LEN: usize = HEADER_LEN + 8;

/// Processor entries kept (enabled or not, xAPIC or x2APIC): twice the 32 processors Windows 2000
/// runs on. The copy lives on the boot stack while it is made, so the arrays stay small.
pub const PROCESSOR_LIMIT: usize = 64;
/// I/O APIC entries kept.
pub const IO_APIC_LIMIT: usize = 16;
/// Interrupt source overrides kept.
pub const OVERRIDE_LIMIT: usize = 32;
/// NMI source entries kept.
pub const NMI_SOURCE_LIMIT: usize = 16;
/// Local APIC NMI entries kept.
pub const LOCAL_NMI_LIMIT: usize = 64;

/// An interrupt input's polarity (the MPS INTI flags' low two bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Polarity {
    /// As the bus's specification says: active high for ISA.
    #[default]
    Bus,
    High,
    Low,
    Reserved,
}

/// An interrupt input's trigger mode (the MPS INTI flags' bits 2-3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Trigger {
    /// As the bus's specification says: edge for ISA.
    #[default]
    Bus,
    Edge,
    Level,
    Reserved,
}

/// The MPS INTI flags' polarity and trigger.
pub fn inti_flags(flags: u16) -> (Polarity, Trigger) {
    let polarity = match flags & 3 {
        0 => Polarity::Bus,
        1 => Polarity::High,
        2 => Polarity::Reserved,
        _ => Polarity::Low,
    };
    let trigger = match (flags >> 2) & 3 {
        0 => Trigger::Bus,
        1 => Trigger::Edge,
        2 => Trigger::Reserved,
        _ => Trigger::Level,
    };
    (polarity, trigger)
}

/// A processor's local APIC (type 0, or type 9 for an x2APIC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LocalApic {
    /// The processor's ACPI UID (the processor id of a type-0 entry).
    pub uid: u32,
    pub apic_id: u32,
    pub enabled: bool,
    /// Not enabled now, but may be brought online (ACPI 6.3); halmacpi counts only enabled ones.
    pub online_capable: bool,
    /// A type-9 entry: an x2APIC id, possibly above 255.
    pub x2apic: bool,
}

/// An I/O APIC (type 1): its registers' address and the first GSI it serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct IoApic {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

/// An interrupt source override (type 2): bus `bus`'s interrupt `source` arrives on `gsi`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Override {
    /// 0 for ISA, the only bus ACPI defines.
    pub bus: u8,
    pub source: u8,
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

/// A GSI wired to NMI (type 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct NmiSource {
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

/// Which processors a local APIC NMI entry names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Processors {
    /// UID 0xFF (0xFFFFFFFF in an x2APIC entry): every processor.
    #[default]
    All,
    Uid(u32),
}

/// A local APIC's LINT pin wired to NMI (type 4, or type 10 for x2APICs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LocalNmi {
    pub processors: Processors,
    pub lint: u8,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

/// The table, copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Madt {
    /// The local APICs' physical address: the fixed part's 32-bit one, or a type-5 entry's 64-bit
    /// override.
    pub local_apic_address: u64,
    /// PCAT_COMPAT: the machine also has the 8259 pair, to be masked when the I/O APICs take over.
    pub pcat_compat: bool,
    pub processors: ArrayVec<LocalApic, PROCESSOR_LIMIT>,
    pub io_apics: ArrayVec<IoApic, IO_APIC_LIMIT>,
    pub overrides: ArrayVec<Override, OVERRIDE_LIMIT>,
    pub nmi_sources: ArrayVec<NmiSource, NMI_SOURCE_LIMIT>,
    pub local_nmis: ArrayVec<LocalNmi, LOCAL_NMI_LIMIT>,
    /// Entries of a known type that did not fit their array.
    pub dropped: u32,
    /// Entries of a type this kernel does not read (passed over by their length).
    pub other: u32,
}

/// Where an ISA interrupt arrives: its GSI, polarity and trigger, after the overrides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsaRoute {
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

impl Madt {
    /// The table's contents.
    pub fn parse(table: &Table) -> Result<Madt, TableError> {
        let mut madt = Madt::default();
        madt.fill(table)?;
        Ok(madt)
    }

    /// The table's contents into this empty copy, in place (the walk keeps the copy where it was
    /// made: it runs on the boot stack). A structure that runs past the table or is shorter than
    /// its type refuses the whole table.
    pub fn fill(&mut self, table: &Table) -> Result<(), TableError> {
        let madt = self;
        madt.local_apic_address =
            u64::from(table.read::<u32>(HEADER_LEN).ok_or(TableError::TooShort)?);
        madt.pcat_compat = table
            .read::<u32>(HEADER_LEN + 4)
            .ok_or(TableError::TooShort)?
            & 1
            != 0;
        let bytes = table.bytes();
        let mut offset = FIXED_LEN;
        while offset < bytes.len() {
            let entry = bytes.get(offset..offset + 2).ok_or(TableError::Malformed)?;
            let length = usize::from(entry[1]);
            let entry = bytes
                .get(offset..offset + length)
                .filter(|_| length >= 2)
                .ok_or(TableError::Malformed)?;
            madt.entry(entry).ok_or(TableError::Malformed)?;
            offset += length;
        }
        Ok(())
    }

    /// One entry (its type and length bytes first) into the arrays; none when it is shorter than
    /// its type.
    fn entry(&mut self, entry: &[u8]) -> Option<()> {
        use rtl::pod::Pod;
        let u16_at = |offset| u16::read_from(entry, offset);
        let u32_at = |offset| u32::read_from(entry, offset);
        let kept = match entry[0] {
            0 => {
                let flags = u32_at(4)?;
                self.processors
                    .try_push(LocalApic {
                        uid: u32::from(*entry.get(2)?),
                        apic_id: u32::from(*entry.get(3)?),
                        enabled: flags & 1 != 0,
                        online_capable: flags & 2 != 0,
                        x2apic: false,
                    })
                    .is_ok()
            }
            1 => self
                .io_apics
                .try_push(IoApic {
                    id: *entry.get(2)?,
                    address: u32_at(4)?,
                    gsi_base: u32_at(8)?,
                })
                .is_ok(),
            2 => {
                let (polarity, trigger) = inti_flags(u16_at(8)?);
                self.overrides
                    .try_push(Override {
                        bus: *entry.get(2)?,
                        source: *entry.get(3)?,
                        gsi: u32_at(4)?,
                        polarity,
                        trigger,
                    })
                    .is_ok()
            }
            3 => {
                let (polarity, trigger) = inti_flags(u16_at(2)?);
                let gsi = u32_at(4)?;
                self.nmi_sources
                    .try_push(NmiSource {
                        gsi,
                        polarity,
                        trigger,
                    })
                    .is_ok()
            }
            4 => {
                let (polarity, trigger) = inti_flags(u16_at(3)?);
                let processors = match *entry.get(2)? {
                    0xFF => Processors::All,
                    uid => Processors::Uid(u32::from(uid)),
                };
                let lint = *entry.get(5)?;
                self.local_nmis
                    .try_push(LocalNmi {
                        processors,
                        lint,
                        polarity,
                        trigger,
                    })
                    .is_ok()
            }
            5 => {
                self.local_apic_address = u64::read_from(entry, 4)?;
                true
            }
            9 => {
                let flags = u32_at(8)?;
                self.processors
                    .try_push(LocalApic {
                        uid: u32_at(12)?,
                        apic_id: u32_at(4)?,
                        enabled: flags & 1 != 0,
                        online_capable: flags & 2 != 0,
                        x2apic: true,
                    })
                    .is_ok()
            }
            10 => {
                let (polarity, trigger) = inti_flags(u16_at(2)?);
                let processors = match u32_at(4)? {
                    u32::MAX => Processors::All,
                    uid => Processors::Uid(uid),
                };
                let lint = *entry.get(8)?;
                self.local_nmis
                    .try_push(LocalNmi {
                        processors,
                        lint,
                        polarity,
                        trigger,
                    })
                    .is_ok()
            }
            _ => {
                self.other += 1;
                true
            }
        };
        if !kept {
            self.dropped += 1;
        }
        Some(())
    }

    /// The enabled processors: the ones halmacpi starts.
    pub fn enabled_processors(&self) -> usize {
        self.processors.iter().filter(|p| p.enabled).count()
    }

    /// Where ISA interrupt `irq` arrives: an override's GSI and modes, or the GSI of its own
    /// number, edge-triggered and active high (ISA's conforming modes).
    pub fn isa_route(&self, irq: u8) -> IsaRoute {
        self.overrides
            .iter()
            .find(|o| o.bus == 0 && o.source == irq)
            .map_or(
                IsaRoute {
                    gsi: u32::from(irq),
                    polarity: Polarity::Bus,
                    trigger: Trigger::Bus,
                },
                |o| IsaRoute {
                    gsi: o.gsi,
                    polarity: o.polarity,
                    trigger: o.trigger,
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hal::acpi::sdt::tests::table;

    /// A MADT around `entries` (each a whole structure, type and length first).
    fn madt(entries: &[&[u8]]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(0xFEE0_0000u32.to_le_bytes());
        body.extend(1u32.to_le_bytes());
        for entry in entries {
            body.extend(*entry);
        }
        table(SIGNATURE, 3, &body)
    }

    fn parse(bytes: &[u8]) -> Result<Madt, TableError> {
        Madt::parse(&Table::new(bytes, FIXED_LEN).unwrap())
    }

    /// Every entry type the kernel reads, and one it does not.
    #[test]
    fn every_entry_type_is_read() {
        let bytes = madt(&[
            &[0, 8, 0, 0, 1, 0, 0, 0],
            &[0, 8, 1, 3, 2, 0, 0, 0],
            &[1, 12, 2, 0, 0, 0, 0xC0, 0xFE, 0, 0, 0, 0],
            &[2, 10, 0, 0, 2, 0, 0, 0, 0, 0],
            &[2, 10, 0, 9, 9, 0, 0, 0, 0x0D, 0],
            &[3, 8, 1, 0, 23, 0, 0, 0],
            &[4, 6, 0xFF, 5, 0, 1],
            &[5, 12, 0, 0, 0, 0, 0xE0, 0xFE, 1, 0, 0, 0],
            &[9, 16, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0],
            &[10, 12, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0],
            &[0x7F, 3, 0],
        ]);
        let madt = parse(&bytes).unwrap();
        assert!(madt.pcat_compat);
        assert_eq!(
            madt.local_apic_address, 0x1_FEE0_0000,
            "the type-5 override"
        );
        assert_eq!(madt.processors.len(), 3);
        assert_eq!(madt.enabled_processors(), 2);
        assert_eq!(
            madt.processors[1],
            LocalApic {
                uid: 1,
                apic_id: 3,
                enabled: false,
                online_capable: true,
                x2apic: false
            }
        );
        assert_eq!(
            madt.processors[2],
            LocalApic {
                uid: 7,
                apic_id: 0x100,
                enabled: true,
                online_capable: false,
                x2apic: true
            }
        );
        assert_eq!(
            madt.io_apics[..],
            [IoApic {
                id: 2,
                address: 0xFEC0_0000,
                gsi_base: 0
            }]
        );
        assert_eq!(
            madt.isa_route(0),
            IsaRoute {
                gsi: 2,
                polarity: Polarity::Bus,
                trigger: Trigger::Bus
            }
        );
        assert_eq!(
            madt.isa_route(9),
            IsaRoute {
                gsi: 9,
                polarity: Polarity::High,
                trigger: Trigger::Level
            }
        );
        assert_eq!(madt.isa_route(1).gsi, 1, "no override: its own number");
        assert_eq!(
            madt.nmi_sources[..],
            [NmiSource {
                gsi: 23,
                polarity: Polarity::High,
                trigger: Trigger::Bus
            }]
        );
        assert_eq!(madt.local_nmis.len(), 2);
        assert_eq!(madt.local_nmis[0].processors, Processors::All);
        assert_eq!(
            (madt.local_nmis[0].lint, madt.local_nmis[0].polarity),
            (1, Polarity::High)
        );
        assert_eq!(madt.local_nmis[1].processors, Processors::All);
        assert_eq!((madt.other, madt.dropped), (1, 0));
    }

    /// An entry that runs past the table, or is shorter than its type, refuses the table; so does
    /// a zero length (which would loop).
    #[test]
    fn a_malformed_entry_refuses_the_table() {
        let past = madt(&[&[1, 12, 2, 0, 0, 0, 0xC0, 0xFE]]);
        assert_eq!(parse(&past), Err(TableError::Malformed));
        let short = madt(&[&[1, 6, 2, 0, 0, 0]]);
        assert_eq!(parse(&short), Err(TableError::Malformed));
        let zero = madt(&[&[0x7F, 0, 0, 0]]);
        assert_eq!(parse(&zero), Err(TableError::Malformed));
        let lone_byte = madt(&[&[0]]);
        assert_eq!(parse(&lone_byte), Err(TableError::Malformed));
    }

    /// More entries than an array holds: the first kept, the rest counted.
    #[test]
    fn overflowing_entries_are_counted() {
        let entry = [1u8, 12, 0, 0, 0, 0, 0xC0, 0xFE, 0, 0, 0, 0];
        let entries: Vec<&[u8]> = (0..IO_APIC_LIMIT + 2).map(|_| &entry[..]).collect();
        let madt = parse(&madt(&entries)).unwrap();
        assert_eq!((madt.io_apics.len(), madt.dropped), (IO_APIC_LIMIT, 2));
    }
}
