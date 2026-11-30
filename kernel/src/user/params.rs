//! The process parameters block: RTL_USER_PROCESS_PARAMETERS, the NT structure the PEB's
//! ProcessParameters (PEB+0x10) points at — the standard handles, the image's path, the command
//! line and the environment block, as programs (and the platform's own user-mode code) read them.
//!
//! The block leads the parameters pages ([`crate::user::PARAMS_PAGE`]), normalized (its strings'
//! buffers are absolute addresses), its strings after it on the same pages, UTF-16 as the
//! platform's are. kernel32 makes its narrow command line (GetCommandLineA's) and startup
//! information (GetStartupInfoA's) from the block, in user mode and on the process heap, as Windows
//! 2000's does.
//!
//! The kernel writes a boot's program's block alone: a process another process creates
//! (NtCreateProcess) gets its block, its environment and the PEB's pointer from its creator,
//! kernel32's CreateProcess, as on Windows 2000. The kernel writes only the process's starting
//! values and never reads the block back. The
//! current directory starts as the image's own directory, its DOS path alone: ntdll's process
//! start opens its handle, and it is ntdll's to change from then on (RtlSetCurrentDirectory_U) and
//! to resolve relative paths against (its handle the root of the NT names it makes). The
//! environment block the block's Environment points at is user mode's from the start, as on Windows
//! 2000: the kernel maps it ([`ENVIRONMENT_BLOCK`]) holding the variables every process starts
//! with ([`ENVIRONMENT`]), and ntdll's environment functions edit it and move it to a larger
//! allocation when it outgrows its region.

use rtl::cp1252::MB_TO_WC;
use rtl::nt::UnicodeString;
use rtl::params::{CurrentDirectory, ProcessParameters};

use crate::user::shared::NT_SYSTEM_ROOT;

/// The block's size: RTL_USER_PROCESS_PARAMETERS on NT 5.0, x86, the type ntdll builds a new
/// process's block with (`rtl::params`), its pointers 32-bit.
pub const SIZE: u32 = core::mem::size_of::<ProcessParameters<u32>>() as u32;

/// RTL_USER_PROC_PARAMS_NORMALIZED: the strings' buffers are addresses, not offsets.
pub const NORMALIZED: u32 = rtl::params::NORMALIZED;

/// The room of a path string: MAX_PATH characters.
pub const PATH_ROOM: u32 = 2 * 260;
/// The desktop a boot's program starts on: the interactive window station's Default desktop, as
/// a program its console's shell launches finds it (GetStartupInfo's lpDesktop).
pub const DESKTOP: &[u8] = b"WinSta0\\Default";
/// The desktop string's room: its characters and a terminator, dword-rounded.
pub const DESKTOP_ROOM: u32 = (2 * (DESKTOP.len() as u32 + 1)).next_multiple_of(4);
/// The shell information's room: an empty string's terminator, dword-rounded.
pub const SHELL_INFO_ROOM: u32 = 4;
/// Where the block's strings sit on the pages, from the block: the current directory, the image's
/// path, the window title, the desktop and the shell information, and (on the second page) the
/// command line.
pub const CURRENT_DIRECTORY_BUFFER: u32 = SIZE;
pub const IMAGE_PATH_BUFFER: u32 = CURRENT_DIRECTORY_BUFFER + PATH_ROOM;
pub const WINDOW_TITLE_BUFFER: u32 = IMAGE_PATH_BUFFER + PATH_ROOM;
pub const DESKTOP_BUFFER: u32 = WINDOW_TITLE_BUFFER + PATH_ROOM;
pub const SHELL_INFO_BUFFER: u32 = DESKTOP_BUFFER + DESKTOP_ROOM;
pub const COMMAND_LINE_BUFFER: u32 = 0x1000;
/// The command line's room: twice the narrow command line's.
pub const COMMAND_LINE_ROOM: u32 = 0x800;
/// The pages the block and its strings take.
pub const PAGES: u32 = 2;
/// The environment block's starting region, which the block's Environment points at: the
/// starting variables ([`ENVIRONMENT`]) at its start, user mode's from then on (ntdll's
/// RtlSetEnvironmentVariable edits it in place, and moves it to a larger allocation when it
/// outgrows the region, releasing this one). Windows 2000's address: the lowest a process can
/// allocate, below the parameters pages.
pub const ENVIRONMENT_BLOCK: u32 = 0x0001_0000;
/// The region's size in pages.
pub const ENVIRONMENT_BLOCK_PAGES: u32 = 5;

/// The variables every process starts with, each `NAME=value` as the parts that make it, in the
/// order Windows keeps an environment block (sorted by name, without regard to case) and spelled
/// as Windows 2000 spells them. The system's paths are under the system root, the shared
/// page's NtSystemRoot ([`NT_SYSTEM_ROOT`]).
pub const ENVIRONMENT: [&[&[u8]]; 7] = [
    &[b"COMPUTERNAME=QEMU"],
    &[b"ComSpec=", NT_SYSTEM_ROOT, b"\\system32\\cmd.exe"],
    &[b"PATH=", NT_SYSTEM_ROOT, b"\\system32;", NT_SYSTEM_ROOT],
    &[b"PATHEXT=.COM;.EXE;.BAT;.CMD"],
    &[b"SystemRoot=", NT_SYSTEM_ROOT],
    &[b"USERNAME=jeb"],
    &[b"windir=", NT_SYSTEM_ROOT],
];

/// The environment the session manager starts with (`crate::process::smss`), as Windows 2000's
/// phase 1 builds it for smss.exe: the system directory as its Path and the system root, nothing
/// else (smss sets the rest from the Session Manager key's `Environment`). In the block's order.
pub const SESSION_MANAGER_ENVIRONMENT: [&[&[u8]]; 2] = [
    &[b"Path=", NT_SYSTEM_ROOT, b"\\System32"],
    &[b"SystemRoot=", NT_SYSTEM_ROOT],
];

/// The starting environment block's room in bytes: the variables, in UTF-16, fit it.
pub const ENVIRONMENT_ROOM: usize = 0x400;

/// The starting environment block ([`ENVIRONMENT`]) in UTF-16 into `out`: each entry
/// NUL-terminated, a final NUL after the last; the bytes written.
pub fn environment(out: &mut [u8; ENVIRONMENT_ROOM]) -> usize {
    environment_of(&ENVIRONMENT, out)
}

/// The environment block of `entries` (each `NAME=value` as the parts that make it) in UTF-16
/// into `out`, as [`environment`] writes the starting one; the bytes written.
pub fn environment_of(entries: &[&[&[u8]]], out: &mut [u8; ENVIRONMENT_ROOM]) -> usize {
    let mut at = 0;
    for entry in entries {
        for part in *entry {
            at += widen(part, &mut out[at..]);
        }
        // The entry's terminator.
        out[at..at + 2].fill(0);
        at += 2;
    }
    out[at..at + 2].fill(0);
    at + 2
}

/// The standard handles the block carries, per the real-machine trace
/// (`tests/core/hello/trace.txt`): the GetFileType probes after each GetStdHandle, and the
/// WriteFile that prints, name stdin 3, stdout 7, stderr 0xB — the console server's first three
/// handles (`rtl::console::STANDARD_HANDLES`). All three carry the console tag (the low two bits
/// set).
pub(crate) const STD_INPUT: u32 = 3;
pub(crate) const STD_OUTPUT: u32 = 0x07;
pub(crate) const STD_ERROR: u32 = 0x0B;

/// The ANSI path limit, terminator included.
const MAX_PATH: usize = 260;
/// The module file name's room (the image's path in its Win32 form, "C:\RET0.EXE"), terminator
/// included.
pub const MODULE_ROOM: usize = MAX_PATH;

/// A UNICODE_STRING of `length` bytes in a buffer of `maximum` at `buffer`.
fn unicode_string(length: u32, maximum: u32, buffer: u32) -> UnicodeString<u32> {
    UnicodeString {
        length: length as u16,
        maximum_length: maximum as u16,
        buffer,
    }
}

/// Code page 1252 text into UTF-16 (little-endian) in `out`: the bytes written.
pub fn widen(text: &[u8], out: &mut [u8]) -> usize {
    let mut written = 0;
    for (&byte, unit) in text.iter().zip(out.as_chunks_mut::<2>().0) {
        unit.copy_from_slice(&MB_TO_WC[byte as usize].to_le_bytes());
        written += 2;
    }
    written
}

/// What the block records, its strings already placed.
pub struct Header {
    /// The block's address (its strings follow it).
    pub base: u32,
    /// The bytes of the command line, the image's path, the current directory and the window
    /// title, in UTF-16.
    pub command_line: u32,
    pub image_path: u32,
    pub current_directory: u32,
    pub window_title: u32,
    /// The environment block's address.
    pub environment: u32,
    /// The standard input, output and error handles.
    pub standard: [u32; 3],
}

/// The block: normalized, its strings' buffers on its pages, the standard handles and the
/// environment block's address, and the startup values the capture's STARTUPINFOA shows
/// (GetStartupInfoA copies them out): the window one line down (StartingY 1), 100 by 100, shown
/// normally (SW_SHOWNORMAL), no STARTF_* flags. The strings are those a program its console's shell
/// launches gets from CreateProcess: the window title its image's path (no title asked), the
/// desktop [`DESKTOP`] (its creator's), the shell information empty but present (none given); no
/// runtime data, and no DLL search path (the loader has none to give). The current directory has
/// no handle: ntdll's process start opens it.
pub fn header(fields: &Header) -> ProcessParameters<u32> {
    let total = COMMAND_LINE_BUFFER + COMMAND_LINE_ROOM;
    ProcessParameters {
        maximum_length: total,
        length: total,
        flags: NORMALIZED,
        standard_input: fields.standard[0],
        standard_output: fields.standard[1],
        standard_error: fields.standard[2],
        current_directory: CurrentDirectory {
            dos_path: unicode_string(
                fields.current_directory,
                PATH_ROOM,
                fields.base + CURRENT_DIRECTORY_BUFFER,
            ),
            handle: 0,
        },
        image_path_name: unicode_string(
            fields.image_path,
            PATH_ROOM,
            fields.base + IMAGE_PATH_BUFFER,
        ),
        command_line: unicode_string(
            fields.command_line,
            COMMAND_LINE_ROOM,
            fields.base + COMMAND_LINE_BUFFER,
        ),
        environment: fields.environment,
        window_title: unicode_string(
            fields.window_title,
            PATH_ROOM,
            fields.base + WINDOW_TITLE_BUFFER,
        ),
        desktop_info: unicode_string(
            2 * DESKTOP.len() as u32,
            DESKTOP_ROOM,
            fields.base + DESKTOP_BUFFER,
        ),
        shell_info: unicode_string(0, SHELL_INFO_ROOM, fields.base + SHELL_INFO_BUFFER),
        starting_y: 1,
        count_x: 100,
        count_y: 100,
        show_window_flags: 1,
        ..ProcessParameters::default()
    }
}

/// The module file name the image at volume path `module` has (the parameters' ImagePathName,
/// GetModuleFileNameA's answer): its Win32 form, drive and all, in the case the command line gives
/// it ("C:\CORPUS\runtime.exe"). Windows 2000 keeps a path's case as its creator passes it: the
/// path SearchPath makes from the PATH entry and the name as typed, which turning it into an NT
/// name leaves as it is. CreateFileA resolves it back to the image (the volume's names match
/// whatever their case).
pub fn module_file_name(module: &[u8], out: &mut [u8; MODULE_ROOM]) -> usize {
    let path = crate::user::volume_path(module);
    let length = (3 + path.len()).min(MODULE_ROOM - 1);
    out[..3].copy_from_slice(b"C:\\");
    out[3..length].copy_from_slice(&path[..length - 3]);
    length
}

/// The current directory a process starts in: the directory of the image's Win32 path, with its
/// trailing separator (`C:\` for the root, `C:\DIR\` otherwise), into `out`; its length.
pub fn starting_directory(image_path: &[u8], out: &mut [u8; MODULE_ROOM]) -> usize {
    let length = image_path
        .iter()
        .rposition(|&byte| byte == b'\\')
        .map_or(0, |at| at + 1)
        .min(MODULE_ROOM);
    out[..length].copy_from_slice(&image_path[..length]);
    length
}

/// Map the parameters pages at [`crate::user::PARAMS_PAGE`] into `process`'s address space (the
/// current one) and write the block: the command line, the image's Win32 path (from its volume
/// path `module`, its window title too), the current directory (the image's own), the desktop, the
/// standard handles and the environment block's address. The environment block's region is mapped
/// too, the starting variables written at its start. The pages are mapped in one hold of the
/// address space, and written once it is released.
#[cfg(target_arch = "x86")]
pub fn map(process: &crate::process::Process, command_line: &[u8], module: &[u8]) {
    use rtl::pod::Pod;

    use crate::mem::{paging::PAGE_SIZE, vm};
    use crate::user::syscall::write_user;
    assert!(
        command_line.len() < COMMAND_LINE_ROOM as usize / 2,
        "command line too long for the parameters"
    );
    let base = crate::user::PARAMS_PAGE;
    process.with_space(|space| {
        for page in 0..PAGES {
            vm::map_zeroed(space, base + page * PAGE_SIZE, vm::PAGE_READWRITE);
        }
        for page in 0..ENVIRONMENT_BLOCK_PAGES {
            vm::map_zeroed(
                space,
                ENVIRONMENT_BLOCK + page * PAGE_SIZE,
                vm::PAGE_READWRITE,
            );
        }
    });
    let mut name = [0u8; MODULE_ROOM];
    let name_length = module_file_name(module, &mut name);
    // The boot's first program takes the screen from the boot console, and names the console
    // every program shares.
    crate::bootcon::take_over();
    crate::csr::name_console(&name[..name_length]);
    // The pages are fresh, mapped and writable: the writes cannot fail.
    let mut wide = [0u8; COMMAND_LINE_ROOM as usize];
    let command_line_bytes = widen(command_line, &mut wide[..COMMAND_LINE_ROOM as usize - 2]);
    let _ = write_user(base + COMMAND_LINE_BUFFER, &wide[..command_line_bytes]);
    let image_path_bytes = widen(&name[..name_length], &mut wide[..PATH_ROOM as usize - 2]);
    let _ = write_user(base + IMAGE_PATH_BUFFER, &wide[..image_path_bytes]);
    let _ = write_user(base + WINDOW_TITLE_BUFFER, &wide[..image_path_bytes]);
    let mut directory = [0u8; MODULE_ROOM];
    let directory_length = starting_directory(&name[..name_length], &mut directory);
    let current_directory_bytes = widen(
        &directory[..directory_length],
        &mut wide[..PATH_ROOM as usize - 2],
    );
    let _ = write_user(
        base + CURRENT_DIRECTORY_BUFFER,
        &wide[..current_directory_bytes],
    );
    let desktop_bytes = widen(DESKTOP, &mut wide[..DESKTOP_ROOM as usize - 2]);
    let _ = write_user(base + DESKTOP_BUFFER, &wide[..desktop_bytes]);
    let block = header(&Header {
        base,
        command_line: command_line_bytes as u32,
        image_path: image_path_bytes as u32,
        current_directory: current_directory_bytes as u32,
        window_title: image_path_bytes as u32,
        environment: ENVIRONMENT_BLOCK,
        standard: [STD_INPUT, STD_OUTPUT, STD_ERROR],
    });
    let _ = write_user(base, block.as_bytes());
    let mut environment_block = [0u8; ENVIRONMENT_ROOM];
    let environment_bytes = environment(&mut environment_block);
    let _ = write_user(ENVIRONMENT_BLOCK, &environment_block[..environment_bytes]);
}

/// Give `process`, which [`map`] made and which has not run yet, the environment `entries` in place
/// of the starting one: the block's region rewritten from its start, the rest of the starting
/// block's room zeroed. The process's address space must be the current one (attached).
#[cfg(target_arch = "x86")]
pub fn replace_environment(entries: &[&[&[u8]]]) {
    let mut block = [0u8; ENVIRONMENT_ROOM];
    environment_of(entries, &mut block);
    // The region is mapped and writable (`map`): the write cannot fail.
    let _ = crate::user::syscall::write_user(ENVIRONMENT_BLOCK, &block);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The NT 5.0 layout user code reads.
    #[test]
    fn the_block_is_the_nt_layout() {
        assert_eq!(SIZE, 0x290);
    }

    /// The block: normalized, its strings' buffers at their places after it, their lengths in
    /// bytes, the environment's address and the standard handles, the capture's startup values.
    #[test]
    fn the_block_points_at_its_strings() {
        use rtl::pod::Pod;
        let base = 0x0002_0000;
        let block = header(&Header {
            base,
            command_line: 8,
            image_path: 22,
            current_directory: 6,
            window_title: 22,
            environment: ENVIRONMENT_BLOCK,
            standard: [3, 7, 11],
        });
        assert_eq!(block.flags, NORMALIZED);
        assert_eq!(block.length, block.maximum_length);
        assert_eq!(
            (block.command_line.length, block.command_line.buffer),
            (8, base + COMMAND_LINE_BUFFER)
        );
        assert_eq!(
            (block.image_path_name.length, block.image_path_name.buffer),
            (22, base + IMAGE_PATH_BUFFER)
        );
        let directory = block.current_directory.dos_path;
        assert_eq!(
            (directory.length, directory.maximum_length, directory.buffer),
            (6, PATH_ROOM as u16, base + CURRENT_DIRECTORY_BUFFER)
        );
        assert_eq!(block.environment, ENVIRONMENT_BLOCK);
        assert_eq!(
            (
                block.standard_input,
                block.standard_output,
                block.standard_error
            ),
            (3, 7, 11)
        );
        assert_eq!(block.dll_path, UnicodeString::default(), "no DLL path");
        // The startup values GetStartupInfoA copies out (StartingX to ShowWindowFlags, at
        // 0x4C..0x70): the capture's.
        let startup: Vec<u32> = block.as_bytes()[0x4C..0x70]
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        assert_eq!(startup, [0, 1, 100, 100, 0, 0, 0, 0, 1]);
        assert_eq!(
            (block.window_title.length, block.window_title.buffer),
            (22, base + WINDOW_TITLE_BUFFER),
            "the image's path"
        );
        assert_eq!(
            (block.desktop_info.length, block.desktop_info.buffer),
            (30, base + DESKTOP_BUFFER),
            "WinSta0\\Default"
        );
        assert_eq!(
            (block.shell_info.length, block.shell_info.buffer),
            (0, base + SHELL_INFO_BUFFER),
            "empty, with a buffer"
        );
        assert_eq!(block.runtime_data, UnicodeString::default(), "none");
        // Nothing else: the remaining words are zero, the drive table included.
        let blank = ProcessParameters {
            maximum_length: block.maximum_length,
            length: block.length,
            flags: block.flags,
            standard_input: block.standard_input,
            standard_output: block.standard_output,
            standard_error: block.standard_error,
            current_directory: block.current_directory,
            image_path_name: block.image_path_name,
            command_line: block.command_line,
            environment: block.environment,
            window_title: block.window_title,
            desktop_info: block.desktop_info,
            shell_info: block.shell_info,
            starting_y: 1,
            count_x: 100,
            count_y: 100,
            show_window_flags: 1,
            ..ProcessParameters::default()
        };
        assert_eq!(block.as_bytes(), blank.as_bytes());
    }

    /// A process starts in its image's directory, its trailing separator kept (a root's too), in
    /// the image path's case.
    #[test]
    fn the_starting_directory_is_the_images() {
        let mut out = [0u8; MODULE_ROOM];
        let length = starting_directory(b"C:\\CORPUS\\files.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\CORPUS\\");
        let length = starting_directory(b"C:\\ret0.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\");
        let length = starting_directory(b"C:\\WINNT\\system32\\cmd.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\WINNT\\system32\\");
    }

    /// The pages' contents do not overlap: the block and its strings, all on the two pages; the
    /// environment block's region lies below them, both at allocation-granularity bases (Windows
    /// 2000's 0x00010000 and 0x00020000).
    #[test]
    fn the_pages_hold_everything_apart() {
        assert!(IMAGE_PATH_BUFFER + PATH_ROOM <= WINDOW_TITLE_BUFFER);
        assert!(SHELL_INFO_BUFFER + SHELL_INFO_ROOM <= COMMAND_LINE_BUFFER);
        assert!(COMMAND_LINE_BUFFER + COMMAND_LINE_ROOM <= PAGES * 0x1000);
        assert!(ENVIRONMENT_BLOCK + ENVIRONMENT_BLOCK_PAGES * 0x1000 <= crate::user::PARAMS_PAGE);
        assert_eq!(
            ENVIRONMENT_BLOCK % 0x1_0000,
            0,
            "an allocation-granularity base"
        );
    }

    /// The starting environment: its entries in order, under the system root, sorted by their
    /// upper-cased names as ntdll keeps a block, ended by an empty entry.
    #[test]
    fn the_environment_block_holds_the_starting_variables() {
        let mut out = [0xFFu8; ENVIRONMENT_ROOM];
        let length = environment(&mut out);
        let units: Vec<u16> = out[..length]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        assert_eq!(rtl::env::block_length(&units), units.len());
        let text = String::from_utf16(&units).unwrap();
        let entries: Vec<&str> = text.split('\0').collect();
        assert_eq!(
            entries,
            [
                "COMPUTERNAME=QEMU",
                "ComSpec=C:\\WINNT\\system32\\cmd.exe",
                "PATH=C:\\WINNT\\system32;C:\\WINNT",
                "PATHEXT=.COM;.EXE;.BAT;.CMD",
                "SystemRoot=C:\\WINNT",
                "USERNAME=jeb",
                "windir=C:\\WINNT",
                "",
                "",
            ]
        );
        let names: Vec<String> = entries[..ENVIRONMENT.len()]
            .iter()
            .map(|entry| entry.split('=').next().unwrap().to_ascii_uppercase())
            .collect();
        assert!(names.is_sorted(), "{names:?}");
        assert!(length <= (ENVIRONMENT_BLOCK_PAGES * 0x1000) as usize);
    }

    /// The session manager's environment: Path, the system directory, and SystemRoot, in the
    /// block's order.
    #[test]
    fn the_session_managers_environment_is_path_and_the_system_root() {
        let mut out = [0xFFu8; ENVIRONMENT_ROOM];
        let length = environment_of(&SESSION_MANAGER_ENVIRONMENT, &mut out);
        let units: Vec<u16> = out[..length]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        assert_eq!(rtl::env::block_length(&units), units.len());
        let text = String::from_utf16(&units).unwrap();
        assert_eq!(
            text.split('\0').collect::<Vec<_>>(),
            ["Path=C:\\WINNT\\System32", "SystemRoot=C:\\WINNT", "", ""]
        );
    }

    /// Text widens through code page 1252.
    #[test]
    fn text_widens_through_1252() {
        let mut wide = [0u8; 8];
        assert_eq!(widen(b"A\x80", &mut wide), 4);
        assert_eq!(
            wide[..4],
            [0x41, 0, 0xAC, 0x20],
            "0x80 is the euro sign in 1252"
        );
    }

    /// The module file name is the image's Win32 path: drive-qualified, in the case the command
    /// line gives it, and it resolves back to the volume path the image came from.
    #[test]
    fn the_module_file_name_is_absolute() {
        let mut out = [0u8; MODULE_ROOM];
        let length = module_file_name(b"fileio.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\fileio.exe");
        assert_eq!(crate::user::volume_path(&out[..length]), b"fileio.exe");
        let length = module_file_name(b"CORPUS\\runtime.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\CORPUS\\runtime.exe");
        let length = module_file_name(b"WINNT\\system32\\cmd.exe", &mut out);
        assert_eq!(&out[..length], b"C:\\WINNT\\system32\\cmd.exe");
    }
}
