//! NtCreateNamedPipeFile's checks, and a create's of a pipe's client end.

// The create options a server's create takes (FILE_VALID_PIPE_OPTION_FLAGS, wdm.h): the
// synchronous modes and write-through.
use rtl::file::FILE_VALID_PIPE_OPTION_FLAGS;
use rtl::file::{
    FILE_CREATE,
    FILE_DIRECTORY_FILE,
    FILE_OPEN,
    FILE_OPEN_IF,
    FILE_SYNCHRONOUS_IO_ALERT,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
// The pipe types, read modes and completion modes (ntifs.h's FILE_PIPE_*): byte streams that
// wait are served, messages and non-blocking calls are the stub path.
use rtl::file::{
    FILE_PIPE_BYTE_STREAM_TYPE,
    FILE_PIPE_COMPLETE_OPERATION,
    FILE_PIPE_MESSAGE_MODE,
    FILE_PIPE_MESSAGE_TYPE,
    FILE_PIPE_QUEUE_OPERATION,
};
// The share bits: FILE_SHARE_READ and FILE_SHARE_WRITE make a pipe's configuration;
// FILE_SHARE_DELETE no pipe takes.
use rtl::file::{FILE_SHARE_READ, FILE_SHARE_WRITE};

/// NtCreateNamedPipeFile's checks, before its name: each STATUS_INVALID_PARAMETER — a pipe type,
/// read mode or completion mode (`modes`) past the defined ones, FILE_SHARE_DELETE or no share at
/// all, a disposition other than FILE_CREATE, FILE_OPEN or FILE_OPEN_IF, an option past
/// FILE_VALID_PIPE_OPTION_FLAGS, both synchronous modes or one without SYNCHRONIZE, no instance
/// allowed, a byte stream read as messages; then a message pipe or a non-blocking one, not served
/// (STATUS_NOT_IMPLEMENTED).
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn check_pipe_arguments(
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    (pipe_type, read_mode, completion_mode): (u32, u32, u32),
    max_instances: u32,
) -> Result<(), crate::status::NtStatus> {
    use crate::fs::file::rights;
    use crate::status::{STATUS_INVALID_PARAMETER, STATUS_NOT_IMPLEMENTED};
    let both = FILE_SYNCHRONOUS_IO_ALERT | FILE_SYNCHRONOUS_IO_NONALERT;
    let invalid = pipe_type > FILE_PIPE_MESSAGE_TYPE
        || read_mode > FILE_PIPE_MESSAGE_MODE
        || completion_mode > FILE_PIPE_COMPLETE_OPERATION
        || share & !(FILE_SHARE_READ | FILE_SHARE_WRITE) != 0
        || share == 0
        || !matches!(disposition, FILE_CREATE | FILE_OPEN | FILE_OPEN_IF)
        || options & !FILE_VALID_PIPE_OPTION_FLAGS != 0
        || options & both == both
        || (options & both != 0 && access & rights::SYNCHRONIZE == 0)
        || max_instances == 0
        || (pipe_type == FILE_PIPE_BYTE_STREAM_TYPE && read_mode == FILE_PIPE_MESSAGE_MODE);
    if invalid {
        return Err(STATUS_INVALID_PARAMETER);
    }
    if pipe_type != FILE_PIPE_BYTE_STREAM_TYPE || completion_mode != FILE_PIPE_QUEUE_OPERATION {
        return Err(STATUS_NOT_IMPLEMENTED);
    }
    Ok(())
}

/// A create or open of a pipe's name (its client end): only an open's dispositions (FILE_OPEN,
/// FILE_OPEN_IF) are served (STATUS_NOT_IMPLEMENTED); a directory asked for is
/// STATUS_NOT_A_DIRECTORY.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(super) fn check_client(disposition: u32, options: u32) -> Result<(), crate::status::NtStatus> {
    use crate::status::{STATUS_NOT_A_DIRECTORY, STATUS_NOT_IMPLEMENTED};
    if !matches!(disposition, FILE_OPEN | FILE_OPEN_IF) {
        return Err(STATUS_NOT_IMPLEMENTED);
    }
    if options & FILE_DIRECTORY_FILE != 0 {
        return Err(STATUS_NOT_A_DIRECTORY);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rtl::file::{FILE_NON_DIRECTORY_FILE, FILE_OVERWRITE, FILE_OVERWRITE_IF, FILE_SUPERSEDE};

    use super::*;

    /// NtCreateNamedPipeFile's checks: a byte-stream server that waits passes; each undefined or
    /// inconsistent argument is STATUS_INVALID_PARAMETER, checked before a message or non-blocking
    /// pipe's STATUS_NOT_IMPLEMENTED.
    #[test]
    fn a_pipe_server_s_arguments() {
        use rtl::file::FILE_PIPE_BYTE_STREAM_MODE;

        use crate::fs::file::rights::{FILE_READ_DATA, SYNCHRONIZE};
        use crate::status::*;
        let access = FILE_READ_DATA | SYNCHRONIZE;
        let byte = (
            FILE_PIPE_BYTE_STREAM_TYPE,
            FILE_PIPE_BYTE_STREAM_MODE,
            FILE_PIPE_QUEUE_OPERATION,
        );
        let check = |access, share, disposition, options, modes, instances| {
            check_pipe_arguments(access, share, disposition, options, modes, instances)
        };
        let ok = Ok(());
        let invalid = Err(STATUS_INVALID_PARAMETER);
        let unserved = Err(STATUS_NOT_IMPLEMENTED);
        for share in [1, 2, 3] {
            for disposition in [FILE_CREATE, FILE_OPEN, FILE_OPEN_IF] {
                assert_eq!(check(access, share, disposition, 0, byte, 1), ok);
            }
        }
        assert_eq!(
            check(access, 3, FILE_CREATE, 0x32 & !0x10, byte, u32::MAX),
            ok
        );
        assert_eq!(
            check(access, 0, FILE_CREATE, 0, byte, 1),
            invalid,
            "no share"
        );
        assert_eq!(
            check(access, 7, FILE_CREATE, 0, byte, 1),
            invalid,
            "FILE_SHARE_DELETE"
        );
        for disposition in [FILE_SUPERSEDE, FILE_OVERWRITE, FILE_OVERWRITE_IF, 6] {
            assert_eq!(check(access, 3, disposition, 0, byte, 1), invalid);
        }
        assert_eq!(
            check(access, 3, FILE_CREATE, FILE_DIRECTORY_FILE, byte, 1),
            invalid
        );
        let both = FILE_SYNCHRONOUS_IO_ALERT | FILE_SYNCHRONOUS_IO_NONALERT;
        assert_eq!(check(access, 3, FILE_CREATE, both, byte, 1), invalid);
        for mode in [FILE_SYNCHRONOUS_IO_ALERT, FILE_SYNCHRONOUS_IO_NONALERT] {
            assert_eq!(check(access, 3, FILE_CREATE, mode, byte, 1), ok);
            assert_eq!(
                check(FILE_READ_DATA, 3, FILE_CREATE, mode, byte, 1),
                invalid
            );
        }
        assert_eq!(
            check(access, 3, FILE_CREATE, 0, byte, 0),
            invalid,
            "no instance"
        );
        assert_eq!(check(access, 3, FILE_CREATE, 0, (2, 0, 0), 1), invalid);
        assert_eq!(check(access, 3, FILE_CREATE, 0, (0, 2, 0), 1), invalid);
        assert_eq!(check(access, 3, FILE_CREATE, 0, (0, 0, 2), 1), invalid);
        assert_eq!(
            check(access, 3, FILE_CREATE, 0, (0, 1, 0), 1),
            invalid,
            "a byte stream read as messages"
        );
        assert_eq!(check(access, 3, FILE_CREATE, 0, (1, 1, 0), 1), unserved);
        assert_eq!(check(access, 3, FILE_CREATE, 0, (1, 0, 0), 1), unserved);
        assert_eq!(check(access, 3, FILE_CREATE, 0, (0, 0, 1), 1), unserved);
        assert_eq!(
            check(access, 0, FILE_CREATE, 0, (1, 1, 1), 1),
            invalid,
            "first"
        );

        assert_eq!(check_client(FILE_OPEN, 0), ok);
        assert_eq!(check_client(FILE_OPEN_IF, FILE_NON_DIRECTORY_FILE), ok);
        for disposition in [
            FILE_SUPERSEDE,
            FILE_CREATE,
            FILE_OVERWRITE,
            FILE_OVERWRITE_IF,
        ] {
            assert_eq!(check_client(disposition, 0), unserved);
        }
        assert_eq!(
            check_client(FILE_OPEN, FILE_DIRECTORY_FILE),
            Err(STATUS_NOT_A_DIRECTORY)
        );
    }
}
