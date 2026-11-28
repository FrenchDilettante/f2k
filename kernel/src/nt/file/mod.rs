//! The file services: NtCreateFile and NtOpenFile, NtReadFile and NtWriteFile,
//! NtFlushBuffersFile, NtLockFile and NtUnlockFile, NtQueryInformationFile and
//! NtSetInformationFile, NtQueryDirectoryFile,
//! NtQueryAttributesFile and NtQueryFullAttributesFile, NtQueryVolumeInformationFile,
//! NtCreateNamedPipeFile and NtFsControlFile — FastFat's answers over the boot volume and the
//! named-pipe file system's over its pipes (`fs`), in NTSTATUS. kernel32's Win32 file calls are
//! user-mode code over these, as on Windows 2000: a Win32 error is the status's mapping, or one of
//! kernel32's own special cases.
//!
//! Names are NT paths (see [`name`]), absolute or relative to a directory's file object. A file
//! object keeps the rights its open was granted (the generic ones mapped to the file rights), and
//! names the device it is open on ([`crate::fs::file::Context`]). Each service makes the I/O
//! manager's checks first, the rights it needs among them, then serves the request by the object's
//! device, one match arm per device (the disk's, FastFat's, and a pipe's, the named-pipe file
//! system's). Every call completes in the caller's thread: a disk file's at once, a pipe's once the
//! other end lets it (a read waits for data, a write for room), the wait inside the service. A
//! synchronous object keeps the position a read or write without an offset uses; an event handed
//! to a read, write or listing is reset first and signaled once it completes, and the file
//! object's own event (what a wait on the file's handle waits on) with it, set when no event was
//! handed or the object is synchronous ([`io_checks::sets_own_event`]). An APC routine
//! (ReadFileEx's completion) is not supported.

pub mod info;
pub mod name;

mod control_checks;
mod create_checks;
mod directory_checks;
mod io_checks;
mod lock_checks;
mod pipe_checks;
mod set_checks;

#[cfg(target_arch = "x86")]
mod create;
#[cfg(target_arch = "x86")]
mod device;
#[cfg(target_arch = "x86")]
mod directory;
#[cfg(target_arch = "x86")]
mod io;
#[cfg(target_arch = "x86")]
mod lock;
#[cfg(target_arch = "x86")]
mod object;
#[cfg(target_arch = "x86")]
mod pipe;
#[cfg(target_arch = "x86")]
mod query;
#[cfg(target_arch = "x86")]
mod target;
#[cfg(target_arch = "x86")]
mod volume;
#[cfg(target_arch = "x86")]
mod whole_file;

#[cfg(not(target_arch = "x86"))]
mod host;

#[cfg(target_arch = "x86")]
pub use create::{create_file, open_file};
#[cfg(target_arch = "x86")]
pub use device::device_io_control_file;
#[cfg(target_arch = "x86")]
pub use directory::query_directory_file;
#[cfg(not(target_arch = "x86"))]
pub use host::*;
#[cfg(target_arch = "x86")]
pub use io::{flush_buffers_file, read_file, write_file};
#[cfg(target_arch = "x86")]
pub(crate) use io_checks::transfer_offset;
#[cfg(target_arch = "x86")]
pub use lock::{lock_file, unlock_file};
#[cfg(target_arch = "x86")]
pub use pipe::{create_named_pipe_file, fs_control_file};
#[cfg(target_arch = "x86")]
pub use query::{
    query_attributes_file,
    query_full_attributes_file,
    query_information_file,
    set_information_file,
};
#[cfg(target_arch = "x86")]
pub use volume::query_volume_information_file;
#[cfg(target_arch = "x86")]
pub use whole_file::read_whole_file;
