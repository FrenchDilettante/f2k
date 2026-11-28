//! NtFsControlFile's and NtDeviceIoControlFile's access and METHOD_BUFFERED lengths.

/// A control code's required access (its bits 14 and 15, NtFsControlFile's and
/// NtDeviceIoControlFile's): FILE_READ_ACCESS asks FILE_READ_DATA of the handle, FILE_WRITE_ACCESS
/// FILE_WRITE_DATA.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn control_rights(code: u32) -> u32 {
    use crate::fs::file::rights;
    let mut needs = 0;
    if code & 0x4000 != 0 {
        needs |= rights::FILE_READ_DATA;
    }
    if code & 0x8000 != 0 {
        needs |= rights::FILE_WRITE_DATA;
    }
    needs
}

/// Whether `granted` holds every right of `needs`; STATUS_ACCESS_DENIED otherwise.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn check_all(granted: u32, needs: u32) -> Result<(), crate::status::NtStatus> {
    if granted & needs != needs {
        return Err(crate::status::STATUS_ACCESS_DENIED);
    }
    Ok(())
}

/// METHOD_BUFFERED, a control code's transfer type (its low two bits): the one F2K serves.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) const METHOD_BUFFERED: u32 = 0;

/// A METHOD_BUFFERED device control's lengths, a null buffer's none whatever its length says: the
/// input's and the output's, and the system buffer's (the larger, none for no buffer at all).
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn buffered_lengths(input: Option<u32>, output: Option<u32>) -> (u32, u32, usize) {
    let input = input.unwrap_or(0);
    let output = output.unwrap_or(0);
    (input, output, input.max(output) as usize)
}

/// The bytes a device's answer copies back into a caller's buffer of `length` bytes: none for an
/// error status (a warning's or a success's are copied), else as many as its Information says, at
/// most the buffer's length.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn copied_back(
    status: crate::status::NtStatus,
    information: u32,
    length: u32,
) -> Option<u32> {
    if crate::dev::io::nt_error(status) {
        return None;
    }
    Some(information.min(length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A control code's required access, from its bits 14 and 15 (CTL_CODE's Access), held whole
    /// by the handle; a buffered control's lengths and the bytes its answer copies back.
    #[test]
    fn a_control_s_access_and_buffers() {
        use crate::fs::file::rights::{FILE_READ_DATA, FILE_WRITE_DATA};
        use crate::status::*;
        const FSCTL_PIPE_PEEK: u32 = 0x0011_400C;
        let any = 0x0022_0000;
        assert_eq!(control_rights(FSCTL_PIPE_PEEK), FILE_READ_DATA);
        assert_eq!(control_rights(any), 0, "FILE_ANY_ACCESS");
        assert_eq!(control_rights(any | 0x8000), FILE_WRITE_DATA);
        assert_eq!(
            control_rights(any | 0xC000),
            FILE_READ_DATA | FILE_WRITE_DATA
        );
        assert_eq!(control_rights(u32::MAX & !0xC000), 0);
        let both = FILE_READ_DATA | FILE_WRITE_DATA;
        assert_eq!(check_all(both, both), Ok(()));
        assert_eq!(check_all(0, 0), Ok(()));
        assert_eq!(
            check_all(FILE_READ_DATA, both),
            Err(STATUS_ACCESS_DENIED),
            "every one"
        );
        assert_eq!(
            check_all(FILE_WRITE_DATA, FILE_READ_DATA),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(any & 3, METHOD_BUFFERED);

        assert_eq!(buffered_lengths(Some(8), Some(32)), (8, 32, 32));
        assert_eq!(buffered_lengths(Some(64), Some(4)), (64, 4, 64));
        assert_eq!(buffered_lengths(None, Some(4)), (0, 4, 4), "a null input");
        assert_eq!(
            buffered_lengths(Some(64), None),
            (64, 0, 64),
            "a null output"
        );
        assert_eq!(buffered_lengths(None, None), (0, 0, 0));
        assert_eq!(buffered_lengths(Some(0), Some(0)), (0, 0, 0));

        assert_eq!(copied_back(STATUS_SUCCESS, 10, 32), Some(10));
        assert_eq!(
            copied_back(STATUS_SUCCESS, 100, 32),
            Some(32),
            "at most the buffer"
        );
        assert_eq!(
            copied_back(STATUS_BUFFER_OVERFLOW, 32, 32),
            Some(32),
            "a warning"
        );
        assert_eq!(copied_back(STATUS_PENDING, 4, 32), Some(4));
        assert_eq!(copied_back(STATUS_INVALID_DEVICE_REQUEST, 10, 32), None);
        assert_eq!(copied_back(STATUS_ACCESS_DENIED, 0, 0), None);
    }
}
