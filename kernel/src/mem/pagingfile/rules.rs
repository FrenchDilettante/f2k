//! NtCreatePagingFile's size rules, Windows 2000's (MmCreatePagingFile's checks), and the size the
//! file is made at.
//!
//! - The minimum size is at least [`MINIMUM_SIZE`] (1 MiB, MINIMUM_PAGE_FILE_SIZE's 256 pages) and
//!   at most [`MAXIMUM_SIZE`] (MI_MAXIMUM_PAGEFILE_SIZE, a 32-bit x86's 4095 MiB); otherwise
//!   STATUS_INVALID_PARAMETER_2.
//! - The maximum size is at least the minimum and at most [`MAXIMUM_SIZE`]; otherwise
//!   STATUS_INVALID_PARAMETER_3.
//! - The file is made at the minimum size, bounded by the volume's free space less the reserve
//!   ([`super::FREE_SPACE_RESERVE_BYTES`], as the boot's own file is) and by the bitmap's
//!   [`MAX_PAGES`]; a volume with no room past the reserve is STATUS_DISK_FULL. It may grow to the
//!   maximum (bounded by the bitmap too).

use super::{FREE_SPACE_RESERVE_BYTES, MAX_PAGES, PAGE_BYTES};
use crate::status::{
    NtStatus,
    STATUS_DISK_FULL,
    STATUS_INVALID_PARAMETER_2,
    STATUS_INVALID_PARAMETER_3,
};

/// A page, in bytes, as a size.
const PAGE: u64 = PAGE_BYTES as u64;

/// The smallest minimum size: 1 MiB (Windows 2000's MINIMUM_PAGE_FILE_SIZE, 256 pages).
pub const MINIMUM_SIZE: u64 = 256 * PAGE;

/// The largest size: one page short of 4 GiB (Windows 2000's MI_MAXIMUM_PAGEFILE_SIZE on x86).
pub const MAXIMUM_SIZE: u64 = ((1 << 20) - 1) * PAGE;

/// The sizes NtCreatePagingFile was given, as LARGE_INTEGERs: STATUS_INVALID_PARAMETER_2 for a
/// minimum out of range, STATUS_INVALID_PARAMETER_3 for a maximum below the minimum or past the
/// largest size (see the module notes); the two in bytes otherwise.
pub fn check_sizes(minimum: i64, maximum: i64) -> Result<(u64, u64), NtStatus> {
    let minimum = u64::try_from(minimum).map_err(|_| STATUS_INVALID_PARAMETER_2)?;
    if !(MINIMUM_SIZE..=MAXIMUM_SIZE).contains(&minimum) {
        return Err(STATUS_INVALID_PARAMETER_2);
    }
    let maximum = u64::try_from(maximum).map_err(|_| STATUS_INVALID_PARAMETER_3)?;
    if !(minimum..=MAXIMUM_SIZE).contains(&maximum) {
        return Err(STATUS_INVALID_PARAMETER_3);
    }
    Ok((minimum, maximum))
}

/// The size a paging file is made at, and how far it may grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizing {
    /// Its length, in bytes (whole pages).
    pub size: u64,
    /// The length it may grow to, in pages.
    pub maximum_pages: u64,
}

/// The file for checked sizes `minimum` and `maximum` (bytes) on a volume with `free_bytes` free
/// (the file's own clusters counted free, when it is taken over): see the module notes.
pub fn sizing(minimum: u64, maximum: u64, free_bytes: u64) -> Result<Sizing, NtStatus> {
    let room = free_bytes.saturating_sub(FREE_SPACE_RESERVE_BYTES) / PAGE;
    let pages = minimum.div_ceil(PAGE).min(room).min(MAX_PAGES);
    if pages == 0 {
        return Err(STATUS_DISK_FULL);
    }
    Ok(Sizing {
        size: pages * PAGE,
        maximum_pages: maximum.div_ceil(PAGE).clamp(pages, MAX_PAGES),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    /// Windows 2000's checks, in its order: the minimum first (too small, too large, negative),
    /// then the maximum against it and against the largest size.
    #[test]
    fn the_sizes_are_checked_as_windows_2000_checks_them() {
        let mib = MIB as i64;
        assert_eq!(check_sizes(8 * mib, 64 * mib), Ok((8 * MIB, 64 * MIB)));
        assert_eq!(check_sizes(mib, mib), Ok((MIB, MIB)), "1 MiB is the least");
        assert_eq!(
            check_sizes(mib - 1, 64 * mib),
            Err(STATUS_INVALID_PARAMETER_2)
        );
        assert_eq!(check_sizes(0, 0), Err(STATUS_INVALID_PARAMETER_2));
        assert_eq!(check_sizes(-1, 64 * mib), Err(STATUS_INVALID_PARAMETER_2));
        let largest = MAXIMUM_SIZE as i64;
        assert_eq!(
            check_sizes(largest, largest),
            Ok((MAXIMUM_SIZE, MAXIMUM_SIZE))
        );
        assert_eq!(
            check_sizes(largest + 1, largest + 1),
            Err(STATUS_INVALID_PARAMETER_2)
        );
        assert_eq!(
            check_sizes(8 * mib, 8 * mib - 1),
            Err(STATUS_INVALID_PARAMETER_3)
        );
        assert_eq!(
            check_sizes(8 * mib, largest + 1),
            Err(STATUS_INVALID_PARAMETER_3)
        );
        assert_eq!(check_sizes(8 * mib, -1), Err(STATUS_INVALID_PARAMETER_3));
        assert_eq!(
            check_sizes(0, -1),
            Err(STATUS_INVALID_PARAMETER_2),
            "the minimum is checked first"
        );
    }

    /// The file is made at the minimum when the volume has room, whole pages; it may grow to the
    /// maximum.
    #[test]
    fn the_file_is_made_at_the_minimum() {
        assert_eq!(
            sizing(8 * MIB, 64 * MIB, 40 * MIB),
            Ok(Sizing {
                size: 8 * MIB,
                maximum_pages: 64 * MIB / PAGE
            })
        );
        let odd = sizing(MIB + 1, 2 * MIB + 1, 40 * MIB).unwrap();
        assert_eq!(odd.size, MIB + PAGE, "rounded up to whole pages");
        assert_eq!(odd.maximum_pages, 2 * MIB / PAGE + 1);
    }

    /// A volume short of room makes the file smaller: what the reserve leaves, in whole pages; no
    /// room past the reserve is a full disk.
    #[test]
    fn the_volume_s_free_space_bounds_the_file() {
        let small = sizing(8 * MIB, 64 * MIB, FREE_SPACE_RESERVE_BYTES + 3 * PAGE + 100).unwrap();
        assert_eq!(small.size, 3 * PAGE);
        assert_eq!(small.maximum_pages, 64 * MIB / PAGE, "the maximum stays");
        assert_eq!(
            sizing(8 * MIB, 64 * MIB, FREE_SPACE_RESERVE_BYTES + PAGE - 1),
            Err(STATUS_DISK_FULL)
        );
        assert_eq!(sizing(8 * MIB, 64 * MIB, 0), Err(STATUS_DISK_FULL));
    }

    /// The bitmap bounds both sizes.
    #[test]
    fn the_bitmap_bounds_the_file() {
        let large = sizing(MAXIMUM_SIZE, MAXIMUM_SIZE, u64::MAX).unwrap();
        assert_eq!(large.size, MAX_PAGES * PAGE);
        assert_eq!(large.maximum_pages, MAX_PAGES);
    }
}
