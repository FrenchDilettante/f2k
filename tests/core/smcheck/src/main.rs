//! smcheck.exe: a native program (ntdll alone, on the native runtime) that reports what smss's
//! configuration left in the object namespace, the way the basket's sminfo fixture reads it on
//! Windows 2000 (`rootdir`, `dosdir`, `dosdev`), for test_smssboot.py.
//!
//! - Run by smss as `BootExecute`'s program (the test's disk holds it as system32's autochk.exe, so
//!   `autocheck autochk *` starts it after the directories and the DOS devices' links, before the
//!   renames and NtInitializeRegistry): its command line; the types of a fixed list of `\`'s names
//!   (NtQueryDirectoryObject); the targets of `\??`'s links (NtQuerySymbolicLinkObject); and
//!   NtOpenFile's status for `\??\NUL` (smss's link to the null device) and `\??\AUX` (a link to
//!   `\DosDevices\COM1`, which names nothing). It ends with 0.
//! - Run with the argument `initreg` (a boot without smss, the kernel starting it): what
//!   NtInitializeRegistry answers smss's call made a second time (the kernel made the first) and a
//!   condition past the last, as sminfo's `initreg` asks.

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
use native::{debug, Startup, Status, Wide, WideBuf};

native::entry!(main);

/// `\`'s names reported, in this order.
const ROOT_NAMES: [&str; 5] = ["??", "DosDevices", "RPC Control", "Windows", "SystemRoot"];
/// `\??`'s links reported, in this order.
const LINKS: [&str; 7] = ["AUX", "C:", "MAILSLOT", "NUL", "PIPE", "PRN", "UNC"];
/// The files opened.
const OPENS: [&str; 2] = ["\\??\\NUL", "\\??\\AUX"];

fn main(startup: &mut Startup) -> Status {
    let command_line = startup.command_line();
    debug!("smcheck: command line: {}\n", Wide(command_line));
    if command_line.ends_with(&wide::<8>(" initreg").units()[..]) {
        initreg();
    } else {
        root();
        links();
        opens();
    }
    0
}

/// The ASCII `text` as units.
fn wide<const N: usize>(text: &str) -> WideBuf<N> {
    WideBuf::of(text).unwrap_or_default()
}

/// A status, 0 for none.
fn status(result: Result<(), Status>) -> Status {
    result.err().unwrap_or(0)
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
