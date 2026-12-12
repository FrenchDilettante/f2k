//! MapGenericMask: the generic rights in an access mask replaced by the specific ones a
//! GENERIC_MAPPING carries, as Windows 2000's advapi32 runs it. Each generic bit set in the mask
//! turns into its mapped specific rights, the mask's other bits travel unchanged, and the mapped
//! mask is written back where the caller gave it. A null mask or mapping faults the caller where
//! the call reaches it, as on the platform.

use rtl::edge::{In, Out};
use rtl::nt::access::{GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, GENERIC_WRITE};

/// The generic rights' bits in an access mask.
const GENERIC_BITS: u32 = GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL;

/// A GENERIC_MAPPING: the specific rights each generic right maps to.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenericMapping {
    pub generic_read: u32,
    pub generic_write: u32,
    pub generic_execute: u32,
    pub generic_all: u32,
}

/// The mapped mask of `mask` under `mapping`: its generic bits replaced by the mapped specific
/// rights, its other bits unchanged.
fn mapped(mask: u32, mapping: &GenericMapping) -> u32 {
    let mut out = mask & !GENERIC_BITS;
    if mask & GENERIC_READ != 0 {
        out |= mapping.generic_read;
    }
    if mask & GENERIC_WRITE != 0 {
        out |= mapping.generic_write;
    }
    if mask & GENERIC_EXECUTE != 0 {
        out |= mapping.generic_execute;
    }
    if mask & GENERIC_ALL != 0 {
        out |= mapping.generic_all;
    }
    out
}

/// MapGenericMask: the generic rights in the mask at `mask` replaced by `mapping`'s specific
/// ones, written back to the mask.
///
/// # Safety
///
/// `mask` is the address (at any alignment) of a dword the call reads and writes, `mapping` of a
/// GENERIC_MAPPING it reads; a null one faults the caller when the call reaches it, as on the
/// platform.
#[unsafe(export_name = "f2k_export_MapGenericMask")]
pub unsafe extern "system" fn map_generic_mask(mask: *mut u32, mapping: *const GenericMapping) {
    // SAFETY: the caller's mask and mapping, each; a null address faults the caller when reached.
    let mut mask = unsafe { Out::new(mask) };
    // SAFETY: the caller's mapping; a null address faults the caller when the call reads it.
    let mapping = unsafe { In::new(mapping) };
    let bits = mask.get();
    let mapping = mapping.read();
    mask.set(mapped(bits, &mapping));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture mapping: a distinct specific mask per generic right.
    fn fixture_mapping() -> GenericMapping {
        GenericMapping {
            generic_read: 0x0001_0001,
            generic_write: 0x0002_0002,
            generic_execute: 0x0004_0004,
            generic_all: 0x0008_0008,
        }
    }

    /// MapGenericMask of `mask` under `mapping`, the mask written back.
    fn map(mask: u32, mapping: &GenericMapping) -> u32 {
        let mut place = mask;
        // SAFETY: the tests' own mask and mapping.
        unsafe { map_generic_mask(&mut place, mapping) };
        place
    }

    #[test]
    fn each_generic_right_maps_to_its_specific_mask() {
        let mapping = fixture_mapping();
        assert_eq!(map(GENERIC_READ, &mapping), 0x0001_0001);
        assert_eq!(map(GENERIC_WRITE, &mapping), 0x0002_0002);
        assert_eq!(map(GENERIC_EXECUTE, &mapping), 0x0004_0004);
        assert_eq!(map(GENERIC_ALL, &mapping), 0x0008_0008);
        assert_eq!(
            map(
                GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL,
                &mapping
            ),
            0x000F_000F,
            "all four combined"
        );
    }

    #[test]
    fn the_non_generic_bits_travel_unchanged() {
        let mapping = fixture_mapping();
        assert_eq!(map(0x00FF_0000 | GENERIC_READ, &mapping), 0x00FF_0001);
        assert_eq!(
            map(0x0FFF_FFFF, &mapping),
            0x0FFF_FFFF,
            "no generic bit set"
        );
    }

    #[test]
    fn a_zero_mask_or_mapping_maps_to_zero() {
        let mapping = fixture_mapping();
        assert_eq!(map(0, &mapping), 0);
        let zero = GenericMapping {
            generic_read: 0,
            generic_write: 0,
            generic_execute: 0,
            generic_all: 0,
        };
        assert_eq!(
            map(
                GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL,
                &zero
            ),
            0,
            "a zero mapping strips the generic bits"
        );
    }
}
