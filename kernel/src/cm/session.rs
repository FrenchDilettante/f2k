//! The Session Manager's key, `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager`: the
//! configuration smss reads at its start (smss.md §2.4, `userland/smss`), with Windows 2000's
//! defaults, part of the registry's seed.
//!
//! - The key's own values: `BootExecute` (`autocheck autochk *`: smss runs autochk.exe on every
//!   volume, and passes over it when the file is missing, as F2K has none), `ObjectDirectories`
//!   (`\Windows`, `\RPC Control`), `CriticalSectionTimeout` (30 days in seconds), `GlobalFlag`,
//!   `ProtectionMode`, `ExcludeFromKnownDlls` (empty), and `LicensedProcessors` and
//!   `RegisteredProcessors` (Professional's 2). `PendingFileRenameOperations` is absent, as on a
//!   machine no MoveFileEx(MOVEFILE_DELAY_UNTIL_REBOOT) has asked a rename of, and so is `Initial
//!   Command` (smss's built-in `winlogon.exe`, book question B4).
//! - `DOS Devices`: the names smss links in `\??` and their targets, Windows 2000's six (AUX, PRN
//!   through the serial and parallel ports' own names; MAILSLOT, NUL, PIPE, UNC to their devices).
//! - `Environment`: the system's environment variables setup writes, `%SystemRoot%`-relative as
//!   Windows 2000 keeps them. The processor's variables (PROCESSOR_*, NUMBER_OF_PROCESSORS) are not
//!   seeded: smss writes them at every boot from the kernel's processor information.
//!
//! - `Memory Management`: `PagingFiles`, the paging files smss creates (NtCreatePagingFile), each
//!   `<file> <minimum MB> <maximum MB>`: F2K's `C:\pagefile.sys 8 64` (the test disk is 64 MiB;
//!   Windows 2000's setup writes 1.5 and 3 times the machine's memory, smss.md D14). The key's
//!   other values (ClearPageFileAtShutdown, LargeSystemCache...) are not seeded: nothing reads
//!   them.
//!
//! - `KnownDLLs`: the DLLs smss maps into `\KnownDlls` at every boot (smss.md SM3), Windows 2000's
//!   twenty, each a REG_SZ of its file name under its base name, and `DllDirectory`, where they are
//!   (`%SystemRoot%\system32`, a REG_EXPAND_SZ). The list is sminfo's `knownkey` prediction (high
//!   confidence, uncaptured); F2K's disk carries only some of them, and smss passes over the rest.
//!
//! The subsystems (`SubSystems`) come with the smss slice that reads them (SM4).

use rtl::cstr::ascii_units;

use super::records::Key;
use super::registry::Registry;
use super::values::{REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

/// The Session Manager's key, below the root.
pub const SESSION_MANAGER: &str = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager";

/// A seeded value's data.
#[derive(Clone, Copy)]
enum Data {
    /// A REG_SZ of the text.
    Sz(&'static str),
    /// A REG_EXPAND_SZ of the text.
    Expand(&'static str),
    /// A REG_MULTI_SZ of the strings.
    Multi(&'static [&'static str]),
    /// A REG_DWORD.
    Dword(u32),
}

/// The key's own values.
const VALUES: [(&str, Data); 8] = [
    ("BootExecute", Data::Multi(&["autocheck autochk *"])),
    ("CriticalSectionTimeout", Data::Dword(0x0027_8D00)),
    ("ExcludeFromKnownDlls", Data::Multi(&[])),
    ("GlobalFlag", Data::Dword(0)),
    ("LicensedProcessors", Data::Dword(2)),
    (
        "ObjectDirectories",
        Data::Multi(&["\\Windows", "\\RPC Control"]),
    ),
    ("ProtectionMode", Data::Dword(0)),
    ("RegisteredProcessors", Data::Dword(2)),
];

/// `DOS Devices`'s values: a name in `\??` and its link's target.
const DOS_DEVICES: [(&str, Data); 6] = [
    ("AUX", Data::Sz("\\DosDevices\\COM1")),
    ("MAILSLOT", Data::Sz("\\Device\\MailSlot")),
    ("NUL", Data::Sz("\\Device\\Null")),
    ("PIPE", Data::Sz("\\Device\\NamedPipe")),
    ("PRN", Data::Sz("\\DosDevices\\LPT1")),
    ("UNC", Data::Sz("\\Device\\Mup")),
];

/// `Environment`'s values: the system's variables.
const ENVIRONMENT: [(&str, Data); 8] = [
    ("ComSpec", Data::Expand("%SystemRoot%\\system32\\cmd.exe")),
    (
        "Os2LibPath",
        Data::Expand("%SystemRoot%\\system32\\os2\\dll;"),
    ),
    (
        "Path",
        Data::Expand("%SystemRoot%\\system32;%SystemRoot%;%SystemRoot%\\System32\\Wbem"),
    ),
    ("windir", Data::Expand("%SystemRoot%")),
    ("OS", Data::Sz("Windows_NT")),
    (
        "PATHEXT",
        Data::Sz(".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH"),
    ),
    ("TEMP", Data::Expand("%SystemRoot%\\TEMP")),
    ("TMP", Data::Expand("%SystemRoot%\\TEMP")),
];

/// `Memory Management`'s values: the paging files.
const MEMORY_MANAGEMENT: [(&str, Data); 1] =
    [("PagingFiles", Data::Multi(&["C:\\pagefile.sys 8 64"]))];

/// `KnownDLLs`' values: each known DLL's file name under its base name, and their directory.
const KNOWN_DLLS: [(&str, Data); 21] = [
    ("advapi32", Data::Sz("advapi32.dll")),
    ("comdlg32", Data::Sz("comdlg32.dll")),
    ("DllDirectory", Data::Expand("%SystemRoot%\\system32")),
    ("gdi32", Data::Sz("gdi32.dll")),
    ("imagehlp", Data::Sz("imagehlp.dll")),
    ("kernel32", Data::Sz("kernel32.dll")),
    ("lz32", Data::Sz("lz32.dll")),
    ("ole32", Data::Sz("ole32.dll")),
    ("oleaut32", Data::Sz("oleaut32.dll")),
    ("olecli32", Data::Sz("olecli32.dll")),
    ("olecnv32", Data::Sz("olecnv32.dll")),
    ("olesvr32", Data::Sz("olesvr32.dll")),
    ("olethk32", Data::Sz("olethk32.dll")),
    ("rpcrt4", Data::Sz("rpcrt4.dll")),
    ("shell32", Data::Sz("shell32.dll")),
    ("url", Data::Sz("url.dll")),
    ("urlmon", Data::Sz("urlmon.dll")),
    ("user32", Data::Sz("user32.dll")),
    ("version", Data::Sz("version.dll")),
    ("wininet", Data::Sz("wininet.dll")),
    ("wldap32", Data::Sz("wldap32.dll")),
];

/// The room a seeded value's data takes at most, in bytes.
const ROOM: usize = 256;

/// `text`'s units, UTF-16LE, after `at` in `out`: where they end.
fn put(out: &mut [u8; ROOM], at: usize, text: &str) -> usize {
    let mut end = at;
    for byte in text.bytes() {
        out[end] = byte;
        out[end + 1] = 0;
        end += 2;
    }
    end
}

/// The value's type and its bytes in `out`: a string's with its NUL (UTF-16LE, zeroed already),
/// a list's each with its NUL and one more after the last (a lone NUL for no string).
fn encode(data: Data, out: &mut [u8; ROOM]) -> (u32, usize) {
    match data {
        Data::Sz(text) => (REG_SZ, put(out, 0, text) + 2),
        Data::Expand(text) => (REG_EXPAND_SZ, put(out, 0, text) + 2),
        Data::Multi(strings) => {
            let end = strings.iter().fold(0, |at, text| put(out, at, text) + 2);
            (REG_MULTI_SZ, end + 2)
        }
        Data::Dword(number) => {
            out[..4].copy_from_slice(&number.to_le_bytes());
            (REG_DWORD, 4)
        }
    }
}

impl Registry {
    /// The Session Manager's key and its subkeys, with their values (see the module notes).
    pub(super) fn seed_session_manager(&mut self) {
        let key = self.seed_key(SESSION_MANAGER, false);
        self.seed_values(key, &VALUES);
        let key = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\DOS Devices",
            false,
        );
        self.seed_values(key, &DOS_DEVICES);
        let key = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
            false,
        );
        self.seed_values(key, &ENVIRONMENT);
        let key = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management",
            false,
        );
        self.seed_values(key, &MEMORY_MANAGEMENT);
        let key = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\KnownDLLs",
            false,
        );
        self.seed_values(key, &KNOWN_DLLS);
    }

    /// `values` set on `key`, in order.
    fn seed_values(&mut self, key: Key, values: &[(&str, Data)]) {
        for &(name, data) in values {
            let mut bytes = [0; ROOM];
            let (kind, length) = encode(data, &mut bytes);
            let name = ascii_units::<32>(name);
            let named = name.iter().position(|&unit| unit == 0).unwrap_or(32);
            self.set_bytes(key, &name[..named], kind, &bytes[..length], 0)
                .expect("the registry holds the seed");
        }
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::*;

    /// A value's type and data, read back as text: a list's strings joined by `|`.
    fn read(r: &Registry, key: &str, name: &str) -> (u32, String) {
        let key = r.open(r.root(), &wide(key)).unwrap();
        let value = r.query_value(key, &wide(name)).unwrap();
        let units: Vec<u16> = value
            .data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let text = match value.kind {
            REG_DWORD => format!("{:#x}", u32::from_le_bytes(value.data.try_into().unwrap())),
            REG_MULTI_SZ => {
                assert_eq!(
                    &units[units.len() - 1..],
                    [0],
                    "{name}: the list's last NUL"
                );
                let strings: Vec<String> = units[..units.len() - 1]
                    .split(|&unit| unit == 0)
                    .filter(|string| !string.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect();
                strings.join("|")
            }
            _ => {
                assert_eq!(units.last(), Some(&0), "{name}: the string's NUL");
                String::from_utf16_lossy(&units[..units.len() - 1])
            }
        };
        (value.kind, text)
    }

    /// The key's own values, Windows 2000's defaults; the two absent ones absent.
    #[test]
    fn the_session_manager_key_holds_windows_2000s_defaults() {
        let r = registry();
        let key = "machine\\system\\currentcontrolset\\control\\session manager";
        assert_eq!(
            read(r, key, "BootExecute"),
            (REG_MULTI_SZ, "autocheck autochk *".into())
        );
        assert_eq!(
            read(r, key, "ObjectDirectories"),
            (REG_MULTI_SZ, "\\Windows|\\RPC Control".into())
        );
        assert_eq!(
            read(r, key, "CriticalSectionTimeout"),
            (REG_DWORD, "0x278d00".into())
        );
        assert_eq!(read(r, key, "GlobalFlag"), (REG_DWORD, "0x0".into()));
        assert_eq!(
            read(r, key, "RegisteredProcessors"),
            (REG_DWORD, "0x2".into())
        );
        let open = r.open(r.root(), &wide(key)).unwrap();
        let empty = r.query_value(open, &wide("ExcludeFromKnownDlls")).unwrap();
        assert_eq!((empty.kind, empty.data), (REG_MULTI_SZ, &[0, 0][..]));
        for absent in ["PendingFileRenameOperations", "Initial Command"] {
            assert!(r.query_value(open, &wide(absent)).is_err(), "{absent}");
        }
    }

    /// The DOS devices' targets and the environment's variables, by name in any case.
    #[test]
    fn the_dos_devices_and_the_environment_are_seeded() {
        let r = registry();
        let devices = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\DOS Devices";
        assert_eq!(
            read(r, devices, "aux"),
            (REG_SZ, "\\DosDevices\\COM1".into())
        );
        assert_eq!(read(r, devices, "NUL"), (REG_SZ, "\\Device\\Null".into()));
        assert_eq!(read(r, devices, "UNC"), (REG_SZ, "\\Device\\Mup".into()));
        let environment =
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment";
        assert_eq!(
            read(r, environment, "ComSpec"),
            (REG_EXPAND_SZ, "%SystemRoot%\\system32\\cmd.exe".into())
        );
        assert_eq!(read(r, environment, "os"), (REG_SZ, "Windows_NT".into()));
        assert_eq!(
            read(r, environment, "TMP"),
            (REG_EXPAND_SZ, "%SystemRoot%\\TEMP".into())
        );
        let key = r.open(r.root(), &wide(environment)).unwrap();
        assert!(r.query_value(key, &wide("NUMBER_OF_PROCESSORS")).is_err());
    }

    /// The known DLLs: Windows 2000's list, each a REG_SZ of its file name, and their directory.
    #[test]
    fn the_known_dlls_are_seeded() {
        let r = registry();
        let key = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\KnownDLLs";
        assert_eq!(read(r, key, "kernel32"), (REG_SZ, "kernel32.dll".into()));
        assert_eq!(read(r, key, "URL"), (REG_SZ, "url.dll".into()));
        assert_eq!(
            read(r, key, "DllDirectory"),
            (REG_EXPAND_SZ, "%SystemRoot%\\system32".into())
        );
        let open = r.open(r.root(), &wide(key)).unwrap();
        let count = (0..)
            .take_while(|&index| matches!(r.value_at(open, index), Ok(Some(_))))
            .count();
        assert_eq!(count, 21, "sminfo's knownkey: 21 values");
    }

    /// The paging files smss creates: F2K's one, 8 MB growing to 64 MB.
    #[test]
    fn the_paging_files_are_seeded() {
        let r = registry();
        let key = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management";
        assert_eq!(
            read(r, key, "PagingFiles"),
            (REG_MULTI_SZ, "C:\\pagefile.sys 8 64".into())
        );
    }
}
