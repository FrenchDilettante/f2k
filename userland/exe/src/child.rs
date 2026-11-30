//! The process calls FiSH makes: its own command line as bytes, and a child started from a
//! NUL-terminated command line, waited for and its exit code read.

use crate::command::CommandLine;
use crate::output::Error;
use crate::sys::{close, exit_code, last_error, terminated_at};

/// STARTUPINFOA, as CreateProcessA takes it (68 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct StartupInfoA {
    pub cb: u32,
    pub reserved: *const u8,
    pub desktop: *const u8,
    pub title: *const u8,
    pub values: [u32; 7],
    pub flags: u32,
    pub show_window: u16,
    pub reserved2_length: u16,
    pub reserved2: *const u8,
    pub standard_input: u32,
    pub standard_output: u32,
    pub standard_error: u32,
}

const _: () = assert!(core::mem::size_of::<StartupInfoA>() == 68);

/// PROCESS_INFORMATION, as CreateProcessA fills it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ProcessInformationA {
    pub process: usize,
    pub thread: usize,
    pub process_id: u32,
    pub thread_id: u32,
}

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    /// The calling process's command line, NUL-terminated.
    fn GetCommandLineA() -> *const u8;
    /// Start a process from `command_line` (the image is its first token), inheriting the
    /// standard handles; nonzero on success.
    fn CreateProcessA(
        application_name: *const u8,
        command_line: *mut u8,
        process_attributes: *const u8,
        thread_attributes: *const u8,
        inherit_handles: u32,
        flags: u32,
        environment_block: *const u8,
        current_directory: *const u8,
        startup_info: *const StartupInfoA,
        process_information: *mut ProcessInformationA,
    ) -> u32;
}

/// The calling process's command line as bytes up to its terminator (empty when none), as
/// GetCommandLineA gives it.
pub fn command_line_a() -> &'static [u8] {
    // SAFETY: the call returns the command line's address, NUL-terminated, for the process's life.
    let pointer = unsafe { GetCommandLineA() };
    if pointer.is_null() {
        return &[];
    }
    // SAFETY: the pointer is the command line's, NUL-terminated, unchanged for the process's life.
    unsafe { terminated_at(pointer) }
}

/// A child process: its process and thread handles, closed when it is dropped.
pub struct Child {
    process: usize,
    thread: usize,
}

/// Start the child `command_line` names (its first token is the image), inheriting the standard
/// handles. The failure's last error.
pub fn create_child(command_line: &mut CommandLine) -> Result<Child, Error> {
    let startup = StartupInfoA {
        cb: 68,
        reserved: core::ptr::null(),
        desktop: core::ptr::null(),
        title: core::ptr::null(),
        values: [0; 7],
        flags: 0,
        show_window: 0,
        reserved2_length: 0,
        reserved2: core::ptr::null(),
        standard_input: 0,
        standard_output: 0,
        standard_error: 0,
    };
    let mut information = ProcessInformationA::default();
    // SAFETY: the command line is a writable buffer holding its terminator (`CommandLine`'s
    // invariant), which the call reads to and may write within; `startup` and `information` are
    // the structures the call reads and writes; the rest are null/zero.
    let ok = unsafe {
        CreateProcessA(
            core::ptr::null(),
            command_line.as_mut_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            1,
            0,
            core::ptr::null(),
            core::ptr::null(),
            &raw const startup,
            &raw mut information,
        )
    };
    if ok == 0 {
        return Err(last_error());
    }
    Ok(Child {
        process: information.process,
        thread: information.thread,
    })
}

impl Child {
    /// Wait for the child to end, then its exit code. The wait's or the query's last error on
    /// failure. The handles are closed either way.
    pub fn wait_exit_code(self) -> Result<u32, Error> {
        exit_code(self.process)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        close(self.process);
        close(self.thread);
    }
}
