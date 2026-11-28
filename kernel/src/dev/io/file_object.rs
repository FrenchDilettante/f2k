//! A device open's id, as a file object's context names it, and what a transfer leaves of it.

use crate::status::*;

/// The device opens' kind of id.
pub enum DeviceFileTag {}

/// An open of a device, as the file object's context names it ([`crate::fs::file::Context`]): the
/// I/O manager's record of its FILE_OBJECT, and the record's uniqueness count.
pub type DeviceFile = crate::slots::Id<DeviceFileTag>;

/// NT_ERROR: a status of the error severity.
pub fn nt_error(status: NtStatus) -> bool {
    status.0 >> 30 == 3
}

/// A synchronous device file's CurrentByteOffset after a transfer at `offset` moved `information`
/// bytes: a wrapping LARGE_INTEGER sum (the offset may be FILE_WRITE_TO_END_OF_FILE, or whatever
/// the driver left in the object).
pub fn position_after(offset: u64, information: u32) -> u64 {
    offset.wrapping_add(u64::from(information))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synchronous device file's position after a transfer wraps as a LARGE_INTEGER sum: a
    /// write at FILE_WRITE_TO_END_OF_FILE, or a driver's position near 2^64, does not overflow.
    #[test]
    fn the_position_after_a_transfer_wraps() {
        assert_eq!(position_after(0x1000, 0x200), 0x1200);
        assert_eq!(position_after(u64::MAX, 2), 1);
        assert_eq!(position_after(u64::MAX - 1, 0), u64::MAX - 1);
    }
}
