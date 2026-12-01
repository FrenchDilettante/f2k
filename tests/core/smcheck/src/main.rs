//! smcheck.exe: a native program (ntdll alone, on the native runtime) that reports what smss's
//! configuration left in the object namespace, the way the basket's sminfo fixture reads it on
//! Windows 2000 (`rootdir`, `dosdir`, `dosdev`), for test_smssboot.py.
//!
//! - Either way, first: its command line, then its token's user (TokenUser, as text) and the state
//!   of its SeTcbPrivilege and SeCreatePermanentPrivilege (TokenPrivileges' attributes, or not
//!   held): LocalSystem's, enabled by default, when smss started it; the administrator's, the first
//!   not held, when the kernel did.
//! - Run by smss as `BootExecute`'s program (the test's disk holds it as system32's autochk.exe, so
//!   `autocheck autochk *` starts it after the directories and the DOS devices' links, before the
//!   renames and NtInitializeRegistry): the types of a fixed list of `\`'s names
//!   (NtQueryDirectoryObject); the targets of `\??`'s links (NtQuerySymbolicLinkObject); and
//!   NtOpenFile's status for `\??\NUL` (smss's link to the null device) and `\??\AUX` (a link to
//!   `\DosDevices\COM1`, which names nothing). It ends with 0.
//! - Run with the argument `initreg` (a boot without smss, the kernel starting it): what
//!   NtInitializeRegistry answers smss's call made a second time (the kernel made the first) and a
//!   condition past the last, as sminfo's `initreg` asks.
//! - Run with the argument `pagefile` (a boot without smss, whose kernel made the paging file):
//!   NtCreatePagingFile's answers, first with SeCreatePagefilePrivilege as the administrator holds
//!   it (disabled), then enabled: sizes too small and inverted, the paging file in use, another
//!   file, a name on no volume. It never makes a paging file (F2K holds one, the kernel's).
//! - Run with the argument `knowndll` (a boot without smss): a `\KnownDlls` of its own, and its
//!   children's loads through it (src/known.rs); `knownchild` is such a child.

#![no_std]
#![no_main]

use native::file::{open_file, FILE_READ_ATTRIBUTES};
use native::object::{
    directory_entry,
    link_target,
    open_directory,
    open_link,
    DIRECTORY_QUERY,
    SYMBOLIC_LINK_QUERY,
};
use native::registry::initialize_registry;
use native::system::{adjust_privilege, create_paging_file, SE_CREATE_PAGEFILE_PRIVILEGE};
use native::token::{
    open_process_token,
    privilege_attributes,
    query,
    user_sid,
    SidText,
    TOKEN_PRIVILEGES,
    TOKEN_USER,
};
use native::{debug, Startup, Status, Wide, WideBuf};

mod known;

native::entry!(main);

/// `\`'s names reported, in this order.
const ROOT_NAMES: [&str; 5] = ["??", "DosDevices", "RPC Control", "Windows", "SystemRoot"];
/// `\??`'s links reported, in this order.
const LINKS: [&str; 7] = ["AUX", "C:", "MAILSLOT", "NUL", "PIPE", "PRN", "UNC"];
/// The files opened.
const OPENS: [&str; 2] = ["\\??\\NUL", "\\??\\AUX"];
/// The privileges whose state is reported, with their LUIDs' low parts.
const PRIVILEGES: [(&str, u32); 2] = [("SeTcbPrivilege", 7), ("SeCreatePermanentPrivilege", 16)];

fn main(startup: &mut Startup) -> Status {
    let command_line = startup.command_line();
    debug!("smcheck: command line: {}\n", Wide(command_line));
    token();
    let has = |word: &str| {
        let word = wide::<16>(word);
        command_line
            .windows(word.units().len())
            .any(|part| part == word.units())
    };
    if has(" knownchild ") {
        known::child(command_line);
    } else if command_line.ends_with(wide::<9>(" knowndll").units()) {
        known::parent(startup);
    } else if command_line.ends_with(wide::<8>(" initreg").units()) {
        initreg();
    } else if command_line.ends_with(wide::<9>(" pagefile").units()) {
        pagefile();
    } else {
        root();
        links();
        opens();
    }
    0
}

/// The ASCII `text` as units.
pub(crate) fn wide<const N: usize>(text: &str) -> WideBuf<N> {
    WideBuf::of(text).unwrap_or_default()
}

/// A status, 0 for none.
fn status(result: Result<(), Status>) -> Status {
    result.err().unwrap_or(0)
}

/// The process's token: its user, and [`PRIVILEGES`]' state.
fn token() {
    let token = match open_process_token() {
        Ok(token) => token,
        Err(status) => {
            debug!("smcheck: token not opened ({:#010x})\n", status);
            return;
        }
    };
    let mut buffer = [0u8; 512];
    match query(&token, TOKEN_USER, &mut buffer) {
        Ok(answer) => match user_sid(answer) {
            Some(sid) => debug!("smcheck: token user {}\n", SidText(sid)),
            None => debug!("smcheck: token user unreadable\n"),
        },
        Err(status) => debug!("smcheck: token user: {:#010x}\n", status),
    }
    let answer = match query(&token, TOKEN_PRIVILEGES, &mut buffer) {
        Ok(answer) => answer,
        Err(status) => {
            debug!("smcheck: token privileges: {:#010x}\n", status);
            return;
        }
    };
    for (name, low) in PRIVILEGES {
        match privilege_attributes(answer, low) {
            Some(attributes) => debug!("smcheck: {} {:#x}\n", name, attributes),
            None => debug!("smcheck: {} not held\n", name),
        }
    }
}

/// `\`'s names of [`ROOT_NAMES`]: each one's type, or absent.
fn root() {
    let directory = match open_directory(None, wide::<1>("\\").units(), DIRECTORY_QUERY) {
        Ok(directory) => directory,
        Err(status) => {
            debug!("smcheck: \\ not opened ({:#010x})\n", status);
            return;
        }
    };
    for name in ROOT_NAMES {
        let wanted = wide::<16>(name);
        let (mut context, mut restart, mut found) = (0, true, None);
        while let Ok(Some(entry)) = directory_entry(&directory, &mut context, restart) {
            restart = false;
            if entry.name.units() == wanted.units() {
                found = Some(entry.type_name);
                break;
            }
        }
        match found {
            Some(type_name) => debug!("smcheck: \\{}: {}\n", name, Wide(type_name.units())),
            None => debug!("smcheck: \\{}: absent\n", name),
        }
    }
}

/// `\??`'s links of [`LINKS`]: each one's target, or its open's status.
fn links() {
    for name in LINKS {
        let mut path = wide::<16>("\\??\\");
        let _ = path.push_str(name);
        match open_link(None, path.units(), SYMBOLIC_LINK_QUERY).and_then(|link| link_target(&link))
        {
            Ok(target) => debug!("smcheck: \\??\\{} -> {}\n", name, Wide(target.units())),
            Err(status) => debug!("smcheck: \\??\\{}: {:#010x}\n", name, status),
        }
    }
}

/// [`OPENS`]' files opened: each one's status.
fn opens() {
    for name in OPENS {
        let opened = open_file(wide::<16>(name).units(), FILE_READ_ATTRIBUTES).map(drop);
        debug!("smcheck: open {}: {:#010x}\n", name, status(opened));
    }
}

/// NtInitializeRegistry's answers: smss's call again, then a condition past the last (1001).
fn initreg() {
    debug!(
        "smcheck: NtInitializeRegistry(REG_INIT_BOOT_SM) a second time: {:#010x}\n",
        status(initialize_registry(0))
    );
    debug!(
        "smcheck: NtInitializeRegistry(1002): {:#010x}\n",
        status(initialize_registry(1002))
    );
}

/// A megabyte.
const MB: u64 = 1024 * 1024;

/// NtCreatePagingFile's calls of `pagefile`, in order: the name, the minimum and the maximum.
const PAGING_FILES: [(&str, u64, u64); 5] = [
    ("\\??\\C:\\pagefile.sys", MB / 2, 64 * MB),
    ("\\??\\C:\\pagefile.sys", 8 * MB, 4 * MB),
    ("\\??\\C:\\pagefile.sys", 8 * MB, 64 * MB),
    ("\\??\\C:\\other.sys", 8 * MB, 64 * MB),
    ("\\??\\NUL", 8 * MB, 64 * MB),
];

/// NtCreatePagingFile's answers (see the module notes).
fn pagefile() {
    let call = |(name, minimum, maximum): (&str, u64, u64)| {
        let made = create_paging_file(wide::<32>(name).units(), minimum, maximum);
        debug!(
            "smcheck: NtCreatePagingFile {} {} KB to {} KB: {:#010x}\n",
            name,
            minimum / 1024,
            maximum / 1024,
            status(made)
        );
    };
    call(PAGING_FILES[2]);
    debug!(
        "smcheck: create-pagefile privilege enabled: {:#010x}\n",
        status(adjust_privilege(SE_CREATE_PAGEFILE_PRIVILEGE, true).map(drop))
    );
    for paging_file in PAGING_FILES {
        call(paging_file);
    }
}
