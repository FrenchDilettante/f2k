//! The root system description pointer: where the ACPI tables start.
//!
//! The boot record carries the pointer the loader found (Multiboot 2's ACPI tags, the 2.0 one
//! preferred; on UEFI the firmware's configuration table is the only place it is). A BIOS boot
//! whose loader passed none (QEMU's Multiboot 1 `-kernel`) finds it as the ACPI specification says
//! and as NTDETECT did for Windows 2000's HAL: on a 16-byte boundary in the first KiB of the
//! extended BIOS data area (its segment at physical 0x40E), then in the BIOS area `[0xE0000,
//! 0x100000)`.
//!
//! The pointer is checked before it is trusted: its signature, the ACPI 1.0 checksum over its
//! first 20 bytes and, from revision 2, the extended checksum over all 36. A pointer whose extended
//! checksum fails keeps its RSDT and loses its XSDT.

use rtl::pod::Pod;

use super::tables::PhysicalMemory;

/// ACPI 1.0's pointer length, the span its checksum covers.
pub const V1_LEN: usize = 20;
/// The 2.0 pointer's length, the span its extended checksum covers.
pub const V2_LEN: usize = 36;
/// The pointer's signature.
pub const SIGNATURE: &[u8; 8] = b"RSD PTR ";

/// The physical address of the word holding the extended BIOS data area's segment.
pub const EBDA_SEGMENT: u64 = 0x40E;
/// How much of the extended BIOS data area is searched.
pub const EBDA_SEARCH: usize = 1024;
/// The BIOS area searched after the EBDA.
pub const BIOS_AREA: core::ops::Range<u64> = 0xE_0000..0x10_0000;

/// What the pointer says of the XSDT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Xsdt {
    /// An ACPI 1.0 pointer, or a null XSDT address: no XSDT.
    None,
    /// The XSDT's physical address, the extended checksum good.
    At(u64),
    /// A 2.0 pointer whose extended checksum fails: its XSDT is not trusted.
    BadChecksum,
}

/// A checked root pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootPointer {
    pub revision: u8,
    pub oem_id: [u8; 6],
    pub rsdt: u32,
    pub xsdt: Xsdt,
}

/// Why a pointer was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RsdpError {
    /// No signature, or fewer than 20 bytes.
    NotAPointer,
    /// The ACPI 1.0 checksum fails.
    Checksum,
}

/// The pointer at the start of `bytes` (20 of them for revision 0, 36 from 2 on), checked.
pub fn parse(bytes: &[u8]) -> Result<RootPointer, RsdpError> {
    let v1 = bytes.get(..V1_LEN).ok_or(RsdpError::NotAPointer)?;
    if !v1.starts_with(SIGNATURE) {
        return Err(RsdpError::NotAPointer);
    }
    if !super::sdt::sums_to_zero(v1) {
        return Err(RsdpError::Checksum);
    }
    let revision = v1[15];
    let xsdt = match bytes.get(..V2_LEN) {
        _ if revision < 2 => Xsdt::None,
        Some(v2) if super::sdt::sums_to_zero(v2) => match u64::read_from(v2, 24) {
            Some(0) | None => Xsdt::None,
            Some(address) => Xsdt::At(address),
        },
        _ => Xsdt::BadChecksum,
    };
    Ok(RootPointer {
        revision,
        oem_id: <[u8; 6]>::read_from(v1, 9).ok_or(RsdpError::NotAPointer)?,
        rsdt: u32::read_from(v1, 16).ok_or(RsdpError::NotAPointer)?,
        xsdt,
    })
}

/// The offset of the first good pointer in `area` (which starts 16-byte aligned), on a 16-byte
/// boundary, with its bytes.
pub fn search(area: &[u8]) -> Option<(usize, [u8; V2_LEN])> {
    (0..area.len()).step_by(16).find_map(|offset| {
        let rest = &area[offset..];
        parse(rest).ok()?;
        let mut copy = [0; V2_LEN];
        let kept = rest.len().min(V2_LEN);
        copy[..kept].copy_from_slice(&rest[..kept]);
        Some((offset, copy))
    })
}

/// The BIOS's pointer, searched for in `memory`: the EBDA's first KiB (when the BDA names a
/// segment), then the BIOS area. Its physical address and bytes; none when neither holds one.
pub fn find<M: PhysicalMemory>(memory: &mut M) -> Option<(u64, [u8; V2_LEN])> {
    let segment = memory
        .read(EBDA_SEGMENT, 2, |word| u16::read_from(word, 0))
        .ok()
        .flatten()
        .unwrap_or(0);
    let ebda = u64::from(segment) << 4;
    // A null segment names no EBDA: the BIOS area alone.
    let ebda = (ebda != 0).then_some((ebda, EBDA_SEARCH));
    let bios = (BIOS_AREA.start, (BIOS_AREA.end - BIOS_AREA.start) as usize);
    ebda.into_iter().chain([bios]).find_map(|(base, len)| {
        let (offset, bytes) = memory.read(base, len, search).ok()??;
        Some((base + offset as u64, bytes))
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hal::acpi::tables::tests::FakeMemory;

    /// A pointer of `revision` naming `rsdt` and (from 2) `xsdt`, its checksums set.
    pub fn pointer(revision: u8, rsdt: u32, xsdt: u64) -> Vec<u8> {
        let mut bytes = Vec::from(&SIGNATURE[..]);
        bytes.push(0);
        bytes.extend(b"F2KOEM");
        bytes.push(revision);
        bytes.extend(rsdt.to_le_bytes());
        bytes[8] = checksum(&bytes);
        if revision >= 2 {
            bytes.extend((V2_LEN as u32).to_le_bytes());
            bytes.extend(xsdt.to_le_bytes());
            bytes.extend([0; 4]);
            bytes[32] = checksum(&bytes);
        }
        bytes
    }

    fn checksum(bytes: &[u8]) -> u8 {
        bytes
            .iter()
            .fold(0u8, |sum, &b| sum.wrapping_add(b))
            .wrapping_neg()
    }

    /// Both checksums are checked; a bad extended one costs the XSDT, a bad first one the pointer.
    #[test]
    fn a_pointer_is_checked() {
        let v1 = pointer(0, 0x0FFE_0000, 0);
        let checked = parse(&v1).unwrap();
        assert_eq!((checked.revision, checked.rsdt), (0, 0x0FFE_0000));
        assert_eq!((checked.xsdt, &checked.oem_id), (Xsdt::None, b"F2KOEM"));
        let v2 = pointer(2, 0x0FFE_0000, 0x1_0000_0000);
        assert_eq!(parse(&v2).unwrap().xsdt, Xsdt::At(0x1_0000_0000));
        assert_eq!(parse(&v2[..20]).unwrap().xsdt, Xsdt::BadChecksum);
        let mut bad = v2.clone();
        bad[30] ^= 1;
        assert_eq!(parse(&bad).unwrap().xsdt, Xsdt::BadChecksum);
        bad[17] ^= 1;
        assert_eq!(parse(&bad), Err(RsdpError::Checksum));
        assert_eq!(parse(&v1[..19]), Err(RsdpError::NotAPointer));
        assert_eq!(parse(&pointer(2, 1, 0)).unwrap().xsdt, Xsdt::None);
    }

    /// The search finds the EBDA's pointer first, then the BIOS area's, on 16-byte boundaries
    /// only, and passes over a signature whose checksum fails.
    #[test]
    fn the_bios_search_runs_ebda_then_bios_area() {
        let mut memory = FakeMemory::default();
        let mut low = std::vec![0u8; 0x1000];
        low[0x40E..0x410].copy_from_slice(&0x9FC0u16.to_le_bytes());
        memory.place(0, &low);
        let mut area = std::vec![0u8; 0x2_0000];
        let mut bad = pointer(0, 0xBAD, 0);
        bad[8] ^= 1;
        area[0x100..0x114].copy_from_slice(&bad);
        area[0x208..0x21C].copy_from_slice(&pointer(0, 0xBAD, 0)); // not on a boundary
        area[0x5A40..0x5A54].copy_from_slice(&pointer(0, 0x0FFE_0000, 0));
        memory.place(0xE_0000, &area);
        memory.place(0x9_FC00, &[0u8; 0x400]);
        let (address, bytes) = find(&mut memory).unwrap();
        assert_eq!(address, 0xE_5A40);
        assert_eq!(parse(&bytes).unwrap().rsdt, 0x0FFE_0000);

        let mut ebda = std::vec![0u8; 0x400];
        ebda[0x30..0x30 + 36].copy_from_slice(&pointer(2, 0x0FFF_0000, 0x0FFF_1000));
        memory.place(0x9_FC00, &ebda);
        let (address, bytes) = find(&mut memory).unwrap();
        assert_eq!(address, 0x9_FC30);
        assert_eq!(parse(&bytes).unwrap().xsdt, Xsdt::At(0x0FFF_1000));

        let mut empty = FakeMemory::default();
        empty.place(0, &[0u8; 0x1000]);
        empty.place(0xE_0000, &[0u8; 0x2_0000]);
        assert_eq!(find(&mut empty), None);
    }
}
