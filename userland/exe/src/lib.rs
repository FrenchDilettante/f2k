//! The runtime of F2K's own programs: Win32 console programs written in Rust, without a C runtime,
//! that import kernel32 (and user32 and advapi32, for one that sets the display mode or shuts the
//! machine down) as Windows 2000's own programs do, so they run unchanged on Windows 2000 too.
//!
//! A program is a crate of its own (userland/<program>) whose binary names its `main` with
//! [`entry!`] and builds with build-support/exe.rs's `build_exe`. This crate gives it:
//! - the entry point the linker names: the program's `main`, then ExitProcess with its code;
//! - the standard output and error ([`stdout`], [`stderr`]): `core::fmt::Write` writers, to a
//!   console as UTF-16 (WriteConsoleW), redirected as bytes in the OEM code page (WriteFile), as
//!   Windows 2000's own console tools write theirs, or as UTF-16LE once a shell started with `/U`
//!   asks for it ([`set_unicode_output`]);
//! - a panic handler: the panic's message on the standard error, then exit code 3;
//! - the standard input's lines, from a console ([`read_line`]), or its bytes from a file or a pipe
//!   ([`read_standard_input`]), and a shell's survival of Ctrl+C and Ctrl+Break
//!   ([`outlive_interrupts`], [`take_interrupt`]);
//! - the standard handles, read and replaced ([`standard_handle`], [`set_standard_handle`]), and
//!   what a shell's redirections open: a file or a device ([`open_redirection`]), a handle's
//!   duplicate ([`duplicate`]), an anonymous pipe ([`create_pipe`]);
//! - the calls the programs make, wrapped safely ([`command_line`], [`current_directory`],
//!   [`set_current_directory`], [`create_process`], [`create_process_of`] and [`create_process_in`]
//!   and the [`Process`] they start, [`exit`], the program's own path; the environment's variables
//!   and block; the local time; whether a file exists, and its bytes; OEM text decoded; the
//!   console's screen cleared), the system's process list ([`ProcessSnapshot`], kernel32's
//!   ToolHelp), the child processes FiSH starts ([`create_child`] over a NUL-terminated
//!   [`CommandLine`]), and the display mode it sets through user32 ([`change_display_mode`],
//!   [`current_display_mode`]);
//! - the file system's calls a shell's built-ins make (src/files.rs: names made full or short,
//!   files found by a pattern with their times, created, deleted, copied, moved and written, a
//!   volume's label, serial number and free space, a file time made local, the local time set) and
//!   its console's (src/console.rs: the title, the window's size, the screen's colours, one key
//!   read), and a buffer from the process heap ([`Buffer`], src/heap.rs);
//! - the calls that shut the machine down (src/shutdown.rs: the computer's name, a privilege
//!   enabled in the process's token through advapi32, ExitWindowsEx through user32), and a
//!   [`sleep`];
//! - ASCII text widened to UTF-16 ([`ascii_into`], src/text.rs).
//!
//! `unsafe` lives here, at the seam to the system's DLLs (src/sys.rs, src/stream.rs, src/child.rs,
//! src/display.rs, src/toolhelp.rs, src/files.rs, src/console.rs, src/heap.rs, src/shutdown.rs);
//! the programs are safe Rust. The writer's buffering and its UTF-16LE bytes (src/output.rs), the
//! command line (src/command.rs) and the widening (src/text.rs) are host-tested; the rest is only
//! built for F2K's target.

#![cfg_attr(not(test), no_std)]

// What the compiler expects of an MSVC environment without its CRT: the 64-bit division helpers
// and the `_fltused` marker (core's formatting calls them) and the stack probe, linked into every
// program.
extern crate compiler_helpers as _;

#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod child;
mod command;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod console;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod display;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod fileapi;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod files;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod heap;
mod output;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod shutdown;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod stream;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod sys;
mod text;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod toolhelp;
pub mod winerror;
pub mod winuser;

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use child::{command_line_a, create_child, Child};
pub use command::CommandLine;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use console::{
    clear_screen,
    colour_screen,
    read_key,
    screen_attribute,
    set_title,
    window_size,
};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use display::{change_display_mode, current_display_mode};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use files::{
    attributes,
    copy_file,
    create_directory,
    create_file,
    delete_file,
    find,
    free_bytes,
    full_path,
    local_file_time,
    move_file,
    remove_directory,
    set_attributes,
    set_local_time,
    short_path,
    volume,
    Find,
    Found,
    OutputFile,
    Volume,
};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use heap::Buffer;
pub use output::{little_endian, Error, Sink, Writer};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use shutdown::{
    computer_name,
    exit_windows,
    lookup_privilege,
    Luid,
    Token,
    EWX_FORCE,
    EWX_REBOOT,
    EWX_SHUTDOWN,
    MAX_COMPUTERNAME_LENGTH,
    SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES,
    TOKEN_QUERY,
};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use stream::{set_unicode_output, stderr, stdout, write_stdout_bytes, Stream};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use sys::{
    command_line,
    create_pipe,
    create_process,
    create_process_in,
    create_process_of,
    current_directory,
    duplicate,
    environment,
    environment_variable,
    exit,
    file_exists,
    local_time,
    oem_to_wide,
    open_file,
    open_redirection,
    outlive_interrupts,
    program_path,
    read_line,
    read_standard_input,
    set_current_directory,
    set_environment_variable,
    set_standard_handle,
    sleep,
    standard_handle,
    standard_input_is_console,
    take_interrupt,
    Environment,
    File,
    Handle,
    Input,
    Process,
    Redirect,
    Standard,
    SystemTime,
    INFINITE,
    MAX_PATH,
};
pub use text::ascii_into;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use toolhelp::{ProcessEntry, ProcessSnapshot, Processes};

/// The program's entry point: `entry!(main)` in its binary's root defines the function the
/// linker's /ENTRY names (build-support/exe.rs), which runs `main` (`fn() -> u32`) and ends the
/// process with the code it returns.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        /// The image's entry point (the runtime's: `exe::entry!`).
        #[unsafe(no_mangle)]
        extern "C" fn f2k_start() -> ! {
            $crate::exit($main())
        }
    };
}

/// A panic ends the program: its message on the standard error, then exit code 3 (the code the
/// C runtime's `abort` ends a program with).
#[cfg(all(target_arch = "x86", target_os = "windows"))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = stderr().print(format_args!("{info}\r\n"));
    exit(3)
}
