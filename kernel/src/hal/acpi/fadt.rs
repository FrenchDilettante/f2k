//! The fixed ACPI description table (`FACP`): the fixed hardware's registers and the facts the
//! boot needs without AML.
//!
//! Kept: the SCI's interrupt, the ACPI PM timer (its block and width), the reset register, the
//! IA-PC boot architecture flags (whether an 8042 exists), the SMI command port and the value that
//! would switch the machine into ACPI mode (recorded only: nothing writes it before an AML
//! interpreter exists, since the firmware keeps the legacy hardware until then), the DSDT's and
//! the FACS's addresses.
//!
//! The table grew with each ACPI version, and a field is read only when the table's length reaches
//! it. As halmacpi does with ACPI 1.0's table, the PM timer comes from the 32-bit `PM_TMR_BLK` port
//! when no 64-bit `X_PM_TMR_BLK` is given; and ACPI 1.0's table has no IAPC_BOOT_ARCH, so a
//! machine whose table predates it is taken to have an 8042, as every PC/AT did.

use super::sdt::{GenericAddress, Table, TableError};

/// The table's signature.
pub const SIGNATURE: &[u8; 4] = b"FACP";
/// ACPI 1.0's table length: every table is at least this long.
pub const V1_LEN: usize = 116;

/// IAPC_BOOT_ARCH: the machine has legacy (ISA, LPC) devices.
pub const BOOT_ARCH_LEGACY_DEVICES: u16 = 1 << 0;
/// IAPC_BOOT_ARCH: the machine has an 8042 keyboard controller.
pub const BOOT_ARCH_8042: u16 = 1 << 1;
/// IAPC_BOOT_ARCH: no VGA at its legacy addresses.
pub const BOOT_ARCH_NO_VGA: u16 = 1 << 2;
/// IAPC_BOOT_ARCH: MSI must not be enabled.
pub const BOOT_ARCH_NO_MSI: u16 = 1 << 3;
/// IAPC_BOOT_ARCH: no CMOS RTC at its legacy ports.
pub const BOOT_ARCH_NO_CMOS_RTC: u16 = 1 << 5;

/// Flags: the PM timer counts 32 bits (24 otherwise).
pub const FLAG_TMR_VAL_EXT: u32 = 1 << 8;
/// Flags: the reset register is supported.
pub const FLAG_RESET_REG_SUP: u32 = 1 << 10;
/// Flags: a hardware-reduced machine: no fixed hardware, no PM timer, no SCI_EN.
pub const FLAG_HW_REDUCED_ACPI: u32 = 1 << 20;

/// The reset register and the value written to it to reset the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reset {
    pub register: GenericAddress,
    pub value: u8,
}

/// The table, copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fadt {
    pub revision: u8,
    pub length: u32,
    /// The SCI's interrupt: an ISA IRQ on a PC (its GSI after the MADT's overrides).
    pub sci_interrupt: u16,
    /// SMI_CMD: the port ACPI_ENABLE is written to for ACPI mode (0: the machine is in ACPI mode
    /// already, or is hardware-reduced). Recorded, never written here.
    pub smi_command: u32,
    pub acpi_enable: u8,
    /// The PM timer's block; none when the machine has none.
    pub pm_timer: Option<GenericAddress>,
    pub flags: u32,
    /// The reset register, when the flags say it is supported and the table holds it.
    pub reset: Option<Reset>,
    /// IAPC_BOOT_ARCH, from revision 2 on; none for an older table.
    pub boot_arch: Option<u16>,
    /// The DSDT's physical address (X_DSDT when given).
    pub dsdt: u64,
    /// The FACS's physical address (X_FIRMWARE_CTRL when given).
    pub facs: u64,
}

impl Fadt {
    /// The table's contents.
    pub fn parse(table: &Table) -> Result<Fadt, TableError> {
        let length = table.bytes().len();
        let short = TableError::TooShort;
        let flags: u32 = table.read(112).ok_or(short)?;
        let revision = table.header.revision;
        // A 64-bit field, when the table reaches past it and it is not null.
        let wide = |offset: usize| table.read::<u64>(offset).filter(|&address| address != 0);
        let wide_address = |offset: usize| {
            GenericAddress::read(table, offset).filter(|address| address.address != 0)
        };
        let pm_port: u32 = table.read(76).ok_or(short)?;
        let pm_timer = wide_address(208).or_else(|| {
            let bits = if flags & FLAG_TMR_VAL_EXT != 0 {
                32
            } else {
                24
            };
            (pm_port != 0 && table.read::<u8>(91) == Some(4))
                .then(|| GenericAddress::port(pm_port, bits))
        });
        let reset = if flags & FLAG_RESET_REG_SUP != 0 {
            GenericAddress::read(table, 116)
                .zip(table.read::<u8>(128))
                .map(|(register, value)| Reset { register, value })
        } else {
            None
        };
        Ok(Fadt {
            revision,
            length: length as u32,
            sci_interrupt: table.read(46).ok_or(short)?,
            smi_command: table.read(48).ok_or(short)?,
            acpi_enable: table.read(52).ok_or(short)?,
            pm_timer,
            flags,
            reset,
            boot_arch: (revision >= 2).then(|| table.read::<u16>(109)).flatten(),
            dsdt: wide(140).unwrap_or(u64::from(table.read::<u32>(40).ok_or(short)?)),
            facs: wide(132).unwrap_or(u64::from(table.read::<u32>(36).ok_or(short)?)),
        })
    }

    /// Whether the PM timer counts 32 bits rather than 24.
    pub fn pm_timer_32_bit(&self) -> bool {
        self.flags & FLAG_TMR_VAL_EXT != 0
    }

    /// Whether the machine has an 8042: the IAPC_BOOT_ARCH bit, or yes for an ACPI 1.0 table.
    pub fn has_8042(&self) -> bool {
        self.boot_arch.is_none_or(|arch| arch & BOOT_ARCH_8042 != 0)
    }

    /// Whether the machine is hardware-reduced (no PM timer, no fixed events).
    pub fn hardware_reduced(&self) -> bool {
        self.flags & FLAG_HW_REDUCED_ACPI != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::acpi::sdt::tests::table;
    use crate::hal::acpi::sdt::AddressSpace;

    /// An ACPI 1.0 body (116 bytes with the header): SCI 9, SMI_CMD 0xB2, the PM timer at 0x608.
    fn v1_body() -> std::vec::Vec<u8> {
        let mut body = std::vec![0u8; V1_LEN - 36];
        let mut put = |offset: usize, bytes: &[u8]| {
            body[offset - 36..offset - 36 + bytes.len()].copy_from_slice(bytes)
        };
        put(36, &0x0FFE_1000u32.to_le_bytes());
        put(40, &0x0FFE_2000u32.to_le_bytes());
        put(46, &9u16.to_le_bytes());
        put(48, &0xB2u32.to_le_bytes());
        put(52, &[0xF1]);
        put(76, &0x608u32.to_le_bytes());
        put(91, &[4]);
        put(109, &0u16.to_le_bytes());
        body
    }

    /// ACPI 1.0's table: the port PM timer, 24 bits; no reset register; an 8042 assumed.
    #[test]
    fn an_acpi_1_table_reads_its_ports() {
        let bytes = table(SIGNATURE, 1, &v1_body());
        let fadt = Fadt::parse(&Table::new(&bytes, V1_LEN).unwrap()).unwrap();
        assert_eq!(
            (fadt.sci_interrupt, fadt.smi_command, fadt.acpi_enable),
            (9, 0xB2, 0xF1)
        );
        assert_eq!(fadt.pm_timer, Some(GenericAddress::port(0x608, 24)));
        assert!(!fadt.pm_timer_32_bit());
        assert_eq!((fadt.reset, fadt.boot_arch), (None, None));
        assert!(fadt.has_8042());
        assert_eq!((fadt.dsdt, fadt.facs), (0x0FFE_2000, 0x0FFE_1000));
    }

    /// A later table: the reset register, IAPC_BOOT_ARCH without an 8042, the 64-bit DSDT and PM
    /// timer preferred.
    #[test]
    fn a_later_table_reads_its_extended_fields() {
        let mut body = v1_body();
        body.resize(244 - 36, 0);
        let mut put = |offset: usize, bytes: &[u8]| {
            body[offset - 36..offset - 36 + bytes.len()].copy_from_slice(bytes)
        };
        put(109, &BOOT_ARCH_LEGACY_DEVICES.to_le_bytes());
        put(112, &(FLAG_RESET_REG_SUP | FLAG_TMR_VAL_EXT).to_le_bytes());
        put(116, &[1, 8, 0, 0]);
        put(120, &0xCF9u64.to_le_bytes());
        put(128, &[6]);
        put(140, &0x1_0000_2000u64.to_le_bytes());
        put(208, &[1, 32, 0, 3]);
        put(212, &0x1808u64.to_le_bytes());
        let bytes = table(SIGNATURE, 3, &body);
        let fadt = Fadt::parse(&Table::new(&bytes, V1_LEN).unwrap()).unwrap();
        let reset = fadt.reset.unwrap();
        assert_eq!(
            (reset.register.space, reset.register.address, reset.value),
            (AddressSpace::Io, 0xCF9, 6)
        );
        assert_eq!(fadt.boot_arch, Some(BOOT_ARCH_LEGACY_DEVICES));
        assert!(!fadt.has_8042());
        assert_eq!(fadt.dsdt, 0x1_0000_2000);
        assert_eq!(
            fadt.facs, 0x0FFE_1000,
            "X_FIRMWARE_CTRL null: the 32-bit one"
        );
        assert_eq!(fadt.pm_timer.unwrap().address, 0x1808);
        assert!(fadt.pm_timer_32_bit());
    }

    /// A table shorter than ACPI 1.0's is refused before it is read.
    #[test]
    fn a_short_table_is_refused() {
        let bytes = table(SIGNATURE, 1, &v1_body()[..60]);
        assert_eq!(
            Table::new(&bytes, V1_LEN).unwrap_err(),
            TableError::TooShort
        );
    }
}
