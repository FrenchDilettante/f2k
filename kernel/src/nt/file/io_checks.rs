//! NtReadFile's and NtWriteFile's checks and counts, and a completion's event rule.

/// ByteOffset's special values: the object's position, and (a write's) the end of the file.
pub(crate) const FILE_USE_FILE_POINTER_POSITION: u64 = 0xFFFF_FFFF_FFFF_FFFE;
pub(crate) const FILE_WRITE_TO_END_OF_FILE: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// The offset a read or a write starts at, as the I/O manager takes ByteOffset (`offset`, none for
/// a null pointer) before it hands the request to the device: none (the object's position) for no
/// offset or FILE_USE_FILE_POINTER_POSITION, which only a synchronous object has (an asynchronous
/// one's is STATUS_INVALID_PARAMETER). Negative offsets are illegal (STATUS_INVALID_PARAMETER) but
/// a write's FILE_WRITE_TO_END_OF_FILE, so every offset a device sees is below 2^63 and an offset
/// plus a 32-bit length cannot overflow.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(crate) fn transfer_offset(
    offset: Option<u64>,
    synchronous: bool,
    write: bool,
) -> Result<Option<u64>, crate::status::NtStatus> {
    use crate::status::STATUS_INVALID_PARAMETER;
    match offset.filter(|&at| at != FILE_USE_FILE_POINTER_POSITION) {
        None if synchronous => Ok(None),
        None => Err(STATUS_INVALID_PARAMETER),
        Some(FILE_WRITE_TO_END_OF_FILE) if write => Ok(Some(FILE_WRITE_TO_END_OF_FILE)),
        Some(at) if (at as i64) < 0 => Err(STATUS_INVALID_PARAMETER),
        Some(at) => Ok(Some(at)),
    }
}

/// Whether a request's completion sets the file object's own event, IopCompleteRequest's rule:
/// when the caller named no event of its own, or the object is synchronous. An overlapped request
/// with an event leaves the file's clear (its start cleared it).
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn sets_own_event(event_named: bool, synchronous: bool) -> bool {
    !event_named || synchronous
}

/// Where a disk file's write starts, `offset` as [`transfer_offset`] left it: the end of the file
/// (`size`) for FILE_WRITE_TO_END_OF_FILE or a handle with append access alone (`append`), else
/// the offset given, else the object's `position`.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn write_start(offset: Option<u64>, append: bool, size: u64, position: u64) -> u64 {
    match offset {
        Some(FILE_WRITE_TO_END_OF_FILE) => size,
        _ if append => size,
        Some(at) => at,
        None => position,
    }
}

/// The rights a read (FILE_READ_DATA) or a write (FILE_WRITE_DATA or FILE_APPEND_DATA) needs of its
/// handle, any of them.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn transfer_rights(write: bool) -> u32 {
    use crate::fs::file::rights::{FILE_APPEND_DATA, FILE_READ_DATA, FILE_WRITE_DATA};
    if write {
        FILE_WRITE_DATA | FILE_APPEND_DATA
    } else {
        FILE_READ_DATA
    }
}

/// A disk transfer's own refusal: a directory has no data (FastFat's
/// STATUS_INVALID_DEVICE_REQUEST).
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn check_data(directory: bool) -> Result<(), crate::status::NtStatus> {
    if directory {
        return Err(crate::status::STATUS_INVALID_DEVICE_REQUEST);
    }
    Ok(())
}

/// How many bytes a disk read of `length` at `start` moves in a file of `size`: none for a
/// zero-length read, anywhere, no lock asked; STATUS_FILE_LOCK_CONFLICT when `may_read` refuses
/// its range (another owner's exclusive lock); STATUS_END_OF_FILE at or past the end; else what
/// remains before the end, at most `length`.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn read_count(
    start: u64,
    size: u32,
    length: u32,
    may_read: impl FnOnce((u64, u64)) -> bool,
) -> Result<u32, crate::status::NtStatus> {
    use crate::status::{STATUS_END_OF_FILE, STATUS_FILE_LOCK_CONFLICT};
    if length == 0 {
        return Ok(0);
    }
    if !may_read((start, u64::from(length))) {
        return Err(STATUS_FILE_LOCK_CONFLICT);
    }
    match crate::fs::file::available(start, size, length) {
        0 => Err(STATUS_END_OF_FILE),
        wanted => Ok(wanted),
    }
}

/// How many bytes a disk write of `length` at `start` (see [`write_start`]) moves: none for a
/// zero-length write, no lock asked; STATUS_FILE_LOCK_CONFLICT when `may_write` refuses its range;
/// STATUS_DISK_FULL when it would end past FAT32's largest file (4 GiB less a byte); else all of
/// it.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn write_count(
    start: u64,
    length: u32,
    may_write: impl FnOnce((u64, u64)) -> bool,
) -> Result<u32, crate::status::NtStatus> {
    use crate::status::{STATUS_DISK_FULL, STATUS_FILE_LOCK_CONFLICT};
    if length == 0 {
        return Ok(0);
    }
    if !may_write((start, u64::from(length))) {
        return Err(STATUS_FILE_LOCK_CONFLICT);
    }
    if start
        .checked_add(u64::from(length))
        .is_none_or(|end| end > u64::from(u32::MAX))
    {
        return Err(STATUS_DISK_FULL);
    }
    Ok(length)
}

/// A transfer's I/O status: STATUS_SUCCESS and the count moved, or the failure and nothing.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn transfer_status(
    result: Result<u32, crate::status::NtStatus>,
) -> (crate::status::NtStatus, u32) {
    match result {
        Ok(moved) => (crate::status::STATUS_SUCCESS, moved),
        Err(code) => (code, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::STATUS_INVALID_PARAMETER;

    /// A completion sets the file object's own event unless the caller named an event of its own
    /// on an overlapped object: the fswrite capture's overlap block finds the file's handle
    /// signaled after a read with no event.
    #[test]
    fn a_completion_sets_the_file_s_event_as_iop_complete_request_does() {
        assert!(sets_own_event(false, false), "overlapped, no event");
        assert!(!sets_own_event(true, false), "overlapped, an event");
        assert!(sets_own_event(false, true), "synchronous, no event");
        assert!(sets_own_event(true, true), "synchronous, an event");
    }

    /// ByteOffset as the I/O manager takes it: the position for none or -2 on a synchronous
    /// object only; -1 a write's end of file, refused for a read; any other negative offset
    /// refused (one near 2^64 used to overflow the write's end and panic); the largest positive
    /// one kept.
    #[test]
    fn a_transfer_offset_is_never_negative() {
        assert_eq!(transfer_offset(None, true, false), Ok(None));
        assert_eq!(
            transfer_offset(None, false, false),
            Err(STATUS_INVALID_PARAMETER)
        );
        let position = Some(FILE_USE_FILE_POINTER_POSITION);
        assert_eq!(transfer_offset(position, true, true), Ok(None));
        assert_eq!(
            transfer_offset(position, false, true),
            Err(STATUS_INVALID_PARAMETER)
        );
        let end = Some(FILE_WRITE_TO_END_OF_FILE);
        assert_eq!(transfer_offset(end, false, true), Ok(end));
        assert_eq!(
            transfer_offset(end, true, false),
            Err(STATUS_INVALID_PARAMETER)
        );
        for wild in [0xFFFF_FFFF_FFFF_FFF0, 1 << 63, 0x8000_0000_0000_1000] {
            assert_eq!(
                transfer_offset(Some(wild), true, true),
                Err(STATUS_INVALID_PARAMETER)
            );
            assert_eq!(
                transfer_offset(Some(wild), true, false),
                Err(STATUS_INVALID_PARAMETER)
            );
        }
        let last = Some(i64::MAX as u64);
        assert_eq!(transfer_offset(last, false, true), Ok(last));
        assert!(i64::MAX as u64 + u64::from(u32::MAX) > i64::MAX as u64);
        assert_eq!(transfer_offset(Some(0), false, false), Ok(Some(0)));
    }

    /// A disk write starts at the end for FILE_WRITE_TO_END_OF_FILE or an append-only handle
    /// (whatever offset it gives), at the offset given, else at the object's position.
    #[test]
    fn a_write_starts_where_its_offset_and_its_access_say() {
        let (size, position) = (1000, 40);
        let end = Some(FILE_WRITE_TO_END_OF_FILE);
        assert_eq!(write_start(end, false, size, position), size);
        assert_eq!(write_start(end, true, size, position), size);
        assert_eq!(write_start(Some(7), true, size, position), size);
        assert_eq!(write_start(None, true, size, position), size);
        assert_eq!(write_start(Some(7), false, size, position), 7);
        assert_eq!(write_start(Some(5000), false, size, position), 5000);
        assert_eq!(write_start(None, false, size, position), position);
    }

    /// A transfer's rights by direction, a directory's refusal, and its I/O status.
    #[test]
    fn a_transfer_s_rights_and_status() {
        use crate::fs::file::rights::*;
        use crate::status::*;
        assert_eq!(transfer_rights(false), FILE_READ_DATA);
        assert_eq!(transfer_rights(true), FILE_WRITE_DATA | FILE_APPEND_DATA);
        assert_eq!(check_data(false), Ok(()));
        assert_eq!(check_data(true), Err(STATUS_INVALID_DEVICE_REQUEST));
        assert_eq!(transfer_status(Ok(12)), (STATUS_SUCCESS, 12));
        assert_eq!(transfer_status(Ok(0)), (STATUS_SUCCESS, 0));
        assert_eq!(
            transfer_status(Err(STATUS_END_OF_FILE)),
            (STATUS_END_OF_FILE, 0)
        );
    }

    /// A disk read: a zero-length one moves nothing anywhere and asks no lock; a locked range
    /// refuses it; at or past the end it is STATUS_END_OF_FILE; else it moves what remains, at
    /// most its length.
    #[test]
    fn a_disk_read_s_count() {
        use crate::status::*;
        let free = |_| true;
        let never = |_: (u64, u64)| -> bool { panic!("a zero-length read asks no lock") };
        assert_eq!(read_count(0, 100, 0, never), Ok(0));
        assert_eq!(read_count(5000, 100, 0, never), Ok(0));
        assert_eq!(read_count(0, 100, 40, free), Ok(40));
        assert_eq!(read_count(60, 100, 40, free), Ok(40));
        assert_eq!(read_count(90, 100, 40, free), Ok(10));
        assert_eq!(read_count(99, 100, u32::MAX, free), Ok(1));
        assert_eq!(read_count(100, 100, 1, free), Err(STATUS_END_OF_FILE));
        assert_eq!(
            read_count(u64::MAX >> 1, 100, 1, free),
            Err(STATUS_END_OF_FILE)
        );
        assert_eq!(read_count(0, 0, 1, free), Err(STATUS_END_OF_FILE));
        let mut asked = None;
        let locked = read_count(10, 100, 5, |range| {
            asked = Some(range);
            false
        });
        assert_eq!(locked, Err(STATUS_FILE_LOCK_CONFLICT));
        assert_eq!(asked, Some((10, 5)), "the range asked of the locks");
        assert_eq!(
            read_count(200, 100, 5, |_| false),
            Err(STATUS_FILE_LOCK_CONFLICT),
            "the locks are asked before the end"
        );
    }

    /// A disk write: a zero-length one moves nothing and asks no lock; a locked range refuses it;
    /// one ending past 4 GiB less a byte is STATUS_DISK_FULL, one ending there fits.
    #[test]
    fn a_disk_write_s_count() {
        use crate::status::*;
        let free = |_| true;
        let never = |_: (u64, u64)| -> bool { panic!("a zero-length write asks no lock") };
        let largest = u64::from(u32::MAX);
        assert_eq!(write_count(0, 0, never), Ok(0));
        assert_eq!(write_count(largest + 5, 0, never), Ok(0));
        assert_eq!(write_count(0, 10, free), Ok(10));
        assert_eq!(
            write_count(5000, 10, free),
            Ok(10),
            "past the end: the file grows"
        );
        assert_eq!(write_count(largest - 1, 1, free), Ok(1));
        assert_eq!(write_count(largest, 1, free), Err(STATUS_DISK_FULL));
        assert_eq!(write_count(0, u32::MAX, free), Ok(u32::MAX));
        assert_eq!(write_count(1, u32::MAX, free), Err(STATUS_DISK_FULL));
        assert_eq!(write_count(i64::MAX as u64, 1, free), Err(STATUS_DISK_FULL));
        assert_eq!(
            write_count(10, 5, |_| false),
            Err(STATUS_FILE_LOCK_CONFLICT)
        );
        assert_eq!(
            write_count(largest, 1, |_| false),
            Err(STATUS_FILE_LOCK_CONFLICT),
            "the locks are asked before the size"
        );
    }
}
