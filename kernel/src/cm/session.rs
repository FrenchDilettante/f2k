//! The Session Manager's key, `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager`: the
//! configuration smss reads at its start (smss.md §2.4, `userland/smss`), with Windows 2000's
//! defaults, part of the registry's seed.
//!
//! - The key's own values: `BootExecute` (`autocheck autochk *`: smss runs autochk.exe on every
//!   volume, and passes over it when the file is missing, as F2K has none), `ObjectDirectories`
//!   (`\Windows`, `\RPC Control`), `CriticalSectionTimeout` (30 days in seconds), `GlobalFlag`,
//!   `ProtectionMode`, `ExcludeFromKnownDlls` (empty), and `LicensedProcessors` and
//!   `RegisteredProcessors` (Professional's 2). `PendingFileRenameOperations` is absent, as on a
//!   machine no MoveFileEx(MOVEFILE_DELAY_UNTIL_REBOOT) has asked a rename of. `Initial Command` is
//!   absent on a real machine (smss then runs its built-in `winlogon.exe`, book question B4); F2K's
//!   seed carries a stand-in command line, so the default boot runs it through the started session.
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
//! - `SubSystems`: the subsystem servers, as the capture shows the real machine's key: `Required`
//!   and `Optional`, REG_MULTI_SZ lists of the value names to start (`Debug` and `Windows`, `Os2`
//!   and `Posix`), and one REG_EXPAND_SZ per named entry, its image under `%SystemRoot%` (left
//!   unexpanded in the seed) with its parameters (`csrss.exe` with nine, `win32k.sys` for `Kmode`,
//!   `winlogon.exe` for `Debug`, no parameters for the rest). `Kmode` is not in either list: the
//!   kernel mode subsystem is not started as a process.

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
const VALUES: [(&str, Data); 9] = [
    ("BootExecute", Data::Multi(&["autocheck autochk *"])),
    ("CriticalSectionTimeout", Data::Dword(0x0027_8D00)),
    ("ExcludeFromKnownDlls", Data::Multi(&[])),
    ("GlobalFlag", Data::Dword(0)),
    (
        "Initial Command",
        Data::Expand("%SystemRoot%\\System32\\userinit.exe"),
    ),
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

/// `SubSystems`' values: the lists of the subsystem servers' names, and each named entry's image
/// and parameters, a REG_EXPAND_SZ with `%SystemRoot%` unexpanded.
const SUB_SYSTEMS: [(&str, Data); 7] = [
    (
        "Debug",
        Data::Expand("%SystemRoot%\\System32\\winlogon.exe"),
    ),
    ("Kmode", Data::Expand("%SystemRoot%\\System32\\win32k.sys")),
    ("Optional", Data::Multi(&["Os2", "Posix"])),
    ("Os2", Data::Expand("%SystemRoot%\\System32\\os2ss.exe")),
    ("Posix", Data::Expand("%SystemRoot%\\System32\\psxss.exe")),
    ("Required", Data::Multi(&["Debug", "Windows"])),
    (
        "Windows",
        Data::Expand(
            "%SystemRoot%\\System32\\csrss.exe ObjectDirectory=\\Windows \
             SharedSection=1024,3072,512 Windows=On SubSystemType=Windows ServerDll=basesrv,1 \
             ServerDll=winsrv:UserServerDllInitialization,3 \
             ServerDll=winsrv:ConServerDllInitialization,2 ProfileControl=Off \
             MaxRequestThreads=16",
        ),
    ),
];

/// The room a seeded value's data takes at most, in bytes.
const ROOM: usize = 1024;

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
        let key = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\SubSystems",
            false,
        );
        self.seed_values(key, &SUB_SYSTEMS);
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

    /// The key's own values, Windows 2000's defaults, and the one absent value absent.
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
        // F2K's seed's stand-in, so the default boot runs the Initial Command through the session;
        // a real machine leaves the value absent.
        assert_eq!(
            read(r, key, "Initial Command"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32\\userinit.exe".into())
        );
        assert!(
            r.query_value(open, &wide("PendingFileRenameOperations"))
                .is_err(),
            "PendingFileRenameOperations"
        );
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

    /// `SubSystems`: the seven values of the real-machine capture, in its enumeration order,
    /// each with its type and its data (%SystemRoot% unexpanded), the Required/Optional lists
    /// naming their entries, and each entry an image plus its parameters.
    #[test]
    fn the_subsystems_key_is_seeded() {
        let r = registry();
        let key = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\SubSystems";
        let open = r.open(r.root(), &wide(key)).unwrap();
        let listed: Vec<(String, u32)> = (0..)
            .map_while(|index| r.value_at(open, index).unwrap())
            .map(|value| (text(value.name), value.kind))
            .collect();
        assert_eq!(
            listed,
            [
                ("Debug".into(), REG_EXPAND_SZ),
                ("Kmode".into(), REG_EXPAND_SZ),
                ("Optional".into(), REG_MULTI_SZ),
                ("Os2".into(), REG_EXPAND_SZ),
                ("Posix".into(), REG_EXPAND_SZ),
                ("Required".into(), REG_MULTI_SZ),
                ("Windows".into(), REG_EXPAND_SZ),
            ]
        );
        let info = r.info(open).unwrap();
        assert_eq!((info.values, info.max_value_name), (7, 16));
        assert_eq!(
            read(r, key, "Required"),
            (REG_MULTI_SZ, "Debug|Windows".into())
        );
        assert_eq!(read(r, key, "Optional"), (REG_MULTI_SZ, "Os2|Posix".into()));
        assert_eq!(
            read(r, key, "Kmode"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32\\win32k.sys".into())
        );
        assert_eq!(
            read(r, key, "Os2"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32\\os2ss.exe".into())
        );
        assert_eq!(
            read(r, key, "Posix"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32\\psxss.exe".into())
        );
        assert_eq!(
            read(r, key, "Debug"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32\\winlogon.exe".into())
        );
        let (kind, windows) = read(r, key, "Windows");
        assert_eq!(kind, REG_EXPAND_SZ);
        let mut parts = windows.splitn(2, ' ');
        let image = parts.next().unwrap();
        let parameters = parts.next().unwrap();
        assert!(image.starts_with("%SystemRoot%\\") && image.ends_with("\\csrss.exe"));
        let parameters: Vec<&str> = parameters.split(' ').collect();
        assert_eq!(parameters.len(), 9);
        assert!(parameters.iter().all(|parameter| parameter.contains('=')));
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
