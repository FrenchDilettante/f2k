//! The names the file services take: an NT path in an OBJECT_ATTRIBUTES, as ntdll's
//! RtlDosPathNameToNtPathName_U makes it — absolute (`\??\C:\DIR\FILE`), or relative to a
//! directory's file object (the RootDirectory handle: ntdll's names under the current directory)
//! or to an object directory. The Win32 rules (separators, `.` and `..`, trailing dots and spaces,
//! the current directory) are user mode's: the kernel walks the components it is given.
//!
//! An absolute name is looked up in the object namespace ([`crate::ob::links`]), through its
//! links (`\??\C:` to `\Device\HarddiskVolume1`, `\DosDevices` to `\??`, `\??\NUL` to
//! `\Device\Null`), to the device it is on; the rest of the name is the device's ([`on_device`]):
//!
//! - On the boot volume, a path below its root (none: the volume itself). A component is a FAT long
//!   name: no control character and none of `"*/:<>?\|` (wildcards included: FastFat's open refuses
//!   them), not `.` or `..`, at most 255 units, and in code page 1252 (the volume's names are kept
//!   as its bytes: unverified); an empty component is no name either (STATUS_OBJECT_NAME_INVALID).
//! - On the named-pipe file system (`\Device\NamedPipe\`), a pipe's name, the file system's to look
//!   up: the rest of the name, whatever it holds (a pipe's name may hold separators), up to
//!   [`crate::fs::pipes::MAX_PIPE_NAME`] units (STATUS_OBJECT_NAME_INVALID past it). The file
//!   system's own root (`\Device\NamedPipe` or `\Device\NamedPipe\`) is not served
//!   (STATUS_NOT_IMPLEMENTED).
//! - The null device takes no name of its own (STATUS_OBJECT_PATH_NOT_FOUND for one).
//! - On a loaded driver's device, whatever the driver makes of it (the I/O manager's open).

use super::super::attributes::MAX_NAME;
use crate::fs::pipes::PipeName;
use crate::ob::DeviceKind;
use crate::status::*;

/// The longest component, in units (a FAT long name's).
pub const MAX_COMPONENT: usize = 255;

const SEPARATOR: u16 = b'\\' as u16;

/// A name the file services walk: the components below where it starts (the volume's root for an
/// absolute name, the root directory's for a relative one), `\`-joined in code page 1252 bytes.
pub struct FileName {
    bytes: [u8; MAX_NAME],
    length: usize,
    /// Whether the name ended in a separator (it then names a directory).
    pub trailing: bool,
    /// Whether the name is the volume itself (`\??\C:`).
    pub volume: bool,
}

impl FileName {
    /// The components, `\`-joined (empty: where the name starts).
    pub fn path(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// The components, in order.
    pub fn components(&self) -> impl Iterator<Item = &[u8]> {
        self.path()
            .split(|&byte| byte == SEPARATOR as u8)
            .filter(|component| !component.is_empty())
    }

    /// The last component (empty for where the name starts).
    pub fn last(&self) -> &[u8] {
        let path = self.path();
        path.iter()
            .rposition(|&byte| byte == SEPARATOR as u8)
            .map_or(path, |at| &path[at + 1..])
    }

    /// Whether the name is where it starts (no component).
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    fn empty() -> FileName {
        FileName {
            bytes: [0; MAX_NAME],
            length: 0,
            trailing: false,
            volume: false,
        }
    }
}

/// Whether a unit may be in a component.
fn valid_unit(unit: u16) -> bool {
    unit >= 0x20
        && !matches!(unit as u8, b'"' | b'*' | b'/' | b':' | b'<' | b'>' | b'?' | b'\\' | b'|' if unit < 0x80)
}

/// The components of `units` (no leading separator) into `name`, validated. A `.` or `..` is no
/// folding here (ntdll folded the DOS path's): inside the path it is a name the volume's
/// directories never answer to (their dot entries match no name), so the walk finds the path
/// missing, as Windows 2000's does (the files capture: `DATA\...\SMALL.TXT`, which ntdll makes
/// `DATA\..\SMALL.TXT`, is ERROR_PATH_NOT_FOUND); as the last component it is invalid.
fn components(units: &[u16], name: &mut FileName) -> Result<(), NtStatus> {
    if units.is_empty() {
        return Ok(());
    }
    let (body, trailing) = match units.split_last() {
        Some((&SEPARATOR, body)) => (body, true),
        _ => (units, false),
    };
    let count = body.split(|&unit| unit == SEPARATOR).count();
    for (index, component) in body.split(|&unit| unit == SEPARATOR).enumerate() {
        let dot = u16::from(b'.');
        let is_dot = component == [dot] || component == [dot, dot];
        if component.is_empty()
            || component.len() > MAX_COMPONENT
            || (is_dot && index + 1 == count)
            || !component.iter().all(|&unit| valid_unit(unit))
        {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
        if index > 0 {
            name.bytes[name.length] = SEPARATOR as u8;
            name.length += 1;
        }
        for &unit in component {
            let narrow = rtl::cp1252::wc_to_mb(unit);
            if rtl::cp1252::MB_TO_WC[narrow as usize] != unit {
                return Err(STATUS_OBJECT_NAME_INVALID);
            }
            name.bytes[name.length] = narrow;
            name.length += 1;
        }
    }
    name.trailing = trailing;
    Ok(())
}

/// What an absolute NT name names, by the device it is on: a path on the boot volume, a pipe, the
/// null device, or a loaded driver's device (whose name is the driver's: the file services' open
/// takes it to the I/O manager, see `target`).
// Made once per call and matched at once, never kept: the variants' sizes do not matter.
#[allow(clippy::large_enum_variant)]
pub enum Absolute {
    Disk(FileName),
    Pipe(PipeName),
    Null,
    Driver,
}

/// What the rest of a name, after the device `kind` it is on, names there (see the module notes):
/// `rest` is empty or starts with a separator.
pub fn on_device(kind: DeviceKind, rest: &[u16]) -> Result<Absolute, NtStatus> {
    match (kind, rest) {
        (DeviceKind::Driver(_), _) => Ok(Absolute::Driver),
        (DeviceKind::Null, []) => Ok(Absolute::Null),
        (DeviceKind::Null, _) => Err(STATUS_OBJECT_PATH_NOT_FOUND),
        (DeviceKind::NamedPipe, [] | [SEPARATOR]) => Err(STATUS_NOT_IMPLEMENTED),
        (DeviceKind::NamedPipe, [_, name @ ..]) => PipeName::new(name)
            .map(Absolute::Pipe)
            .ok_or(STATUS_OBJECT_NAME_INVALID),
        (DeviceKind::BootVolume, []) => {
            let mut name = FileName::empty();
            name.volume = true;
            Ok(Absolute::Disk(name))
        }
        (DeviceKind::BootVolume, [_, path @ ..]) => {
            let mut name = FileName::empty();
            components(path, &mut name)?;
            Ok(Absolute::Disk(name))
        }
    }
}

/// An absolute NT name, or one relative to the object directory `start`, looked up in the
/// namespace (`path` left as its links made it) and taken by the device it ends at
/// ([`on_device`]). The look-up's statuses (see [`crate::ob::Directory::parse_device`]).
#[cfg(target_arch = "x86")]
pub fn absolute(
    start: Option<crate::ob::ObjectId>,
    path: &mut super::super::attributes::Name,
) -> Result<Absolute, NtStatus> {
    let (kind, rest) = crate::ob::locked(|directory| directory.parse_device(start, path))?;
    on_device(kind, &path[rest..])
}

/// A name relative to a directory: the components below it (none: the directory itself). A
/// leading separator is no relative name.
pub fn relative(units: &[u16]) -> Result<FileName, NtStatus> {
    if units.first() == Some(&SEPARATOR) {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    let mut name = FileName::empty();
    components(units, &mut name)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    fn path(
        name: Result<impl Into<Option<FileName>>, NtStatus>,
    ) -> Result<(std::string::String, bool, bool), NtStatus> {
        name.map(|name| {
            let name = name.into().expect("a disk path");
            (
                std::string::String::from_utf8(name.path().to_vec()).unwrap(),
                name.trailing,
                name.volume,
            )
        })
    }

    /// A path on the boot volume, below its device's name.
    fn disk(rest: &str) -> Result<FileName, NtStatus> {
        match on_device(DeviceKind::BootVolume, &wide(rest))? {
            Absolute::Disk(name) => Ok(name),
            _ => panic!("{rest} is a disk path"),
        }
    }

    /// The volume's paths and the volume itself.
    #[test]
    fn the_boot_volume_s_paths() {
        assert_eq!(
            path(disk("\\CORPUS\\DATA\\SMALL.TXT")),
            Ok(("CORPUS\\DATA\\SMALL.TXT".into(), false, false))
        );
        assert_eq!(path(disk("\\CORPUS\\")), Ok(("CORPUS".into(), true, false)));
        assert_eq!(path(disk("\\")), Ok(("".into(), false, false)));
        assert_eq!(path(disk("")), Ok(("".into(), false, true)));
        let name = disk("\\A\\B\\C.TXT").unwrap();
        assert_eq!(
            name.components().collect::<std::vec::Vec<_>>(),
            [&b"A"[..], b"B", b"C.TXT"]
        );
        assert_eq!(name.last(), b"C.TXT");
    }

    /// A name on the named-pipe file system is a pipe's, all of the rest of it; the device's root
    /// is not served, and a name past the limit is invalid.
    #[test]
    fn pipe_names_are_the_named_pipe_file_system_s() {
        let pipe = |rest: &str| match on_device(DeviceKind::NamedPipe, &wide(rest)) {
            Ok(Absolute::Pipe(name)) => Ok(std::string::String::from_utf16_lossy(name.units())),
            Ok(_) => panic!("{rest} is a pipe"),
            Err(status) => Err(status),
        };
        assert_eq!(
            pipe("\\Win32Pipes.0000001c.00000001"),
            Ok("Win32Pipes.0000001c.00000001".into())
        );
        assert_eq!(pipe("\\a\\b"), Ok("a\\b".into()));
        assert_eq!(pipe(""), Err(STATUS_NOT_IMPLEMENTED));
        assert_eq!(pipe("\\"), Err(STATUS_NOT_IMPLEMENTED));
        let long = "x".repeat(crate::fs::pipes::MAX_PIPE_NAME + 1);
        assert_eq!(
            pipe(&std::format!("\\{long}")),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
    }

    /// The null device: its own name only.
    #[test]
    fn the_null_device_takes_no_name() {
        assert!(matches!(
            on_device(DeviceKind::Null, &[]),
            Ok(Absolute::Null)
        ));
        assert!(matches!(
            on_device(DeviceKind::Null, &wide("\\x")),
            Err(STATUS_OBJECT_PATH_NOT_FOUND)
        ));
    }

    /// What no component may be.
    #[test]
    fn components_are_fat_long_names() {
        for bad in [
            "SMA*.TXT", "A?B", "A<B", "A\"B", "A|B", "A\u{9}B", "A\\\\B", ".", "..", "\u{4E2D}",
        ] {
            let text = std::format!("\\DATA\\{bad}");
            assert_eq!(
                path(disk(&text)).err(),
                Some(STATUS_OBJECT_NAME_INVALID),
                "{bad}"
            );
        }
        let long = "x".repeat(MAX_COMPONENT);
        assert!(disk(&std::format!("\\{long}")).is_ok());
        assert_eq!(
            path(disk(&std::format!("\\{long}x"))).err(),
            Some(STATUS_OBJECT_NAME_INVALID)
        );
        // Inside the path, `.` and `..` are names the walk will not find (the files capture).
        let name = disk("\\DATA\\..\\SMALL.TXT").unwrap();
        assert_eq!(
            name.components().collect::<std::vec::Vec<_>>(),
            [&b"DATA"[..], b"..", b"SMALL.TXT"]
        );
        let name = disk("\\caf\u{E9}.txt").unwrap();
        assert_eq!(
            name.path(),
            b"caf\xE9.txt",
            "the code page 1252 bytes, as the volume keeps names"
        );
    }

    /// A name relative to a directory: its components, the directory itself for none.
    impl From<Absolute> for Option<FileName> {
        fn from(name: Absolute) -> Self {
            match name {
                Absolute::Disk(name) => Some(name),
                Absolute::Pipe(_) | Absolute::Null | Absolute::Driver => None,
            }
        }
    }

    #[test]
    fn relative_names_start_at_their_directory() {
        assert_eq!(
            path(relative(&wide("DATA\\SMALL.TXT"))),
            Ok(("DATA\\SMALL.TXT".into(), false, false))
        );
        assert_eq!(path(relative(&wide(""))), Ok(("".into(), false, false)));
        assert_eq!(
            path(relative(&wide("SUB\\"))),
            Ok(("SUB".into(), true, false))
        );
        assert_eq!(
            path(relative(&wide("\\X"))).err(),
            Some(STATUS_OBJECT_NAME_INVALID)
        );
        assert!(relative(&wide("")).unwrap().is_empty());
    }
}
