//! The Session Manager key: its path and its subkeys', the value types smss reads, a REG_SZ's
//! text and a REG_MULTI_SZ's strings, and (on the target) the key opened and its values read as
//! UTF-16 text.
//!
//! Windows 2000's smss reads the whole key in one pass (RtlQueryRegistryValues over its
//! configuration table) before it acts on any of it: so does F2K's (main.rs reads each list into a
//! buffer of its own first), so a BootExecute program's change to the key waits for the next boot,
//! as on Windows 2000.

/// The value types smss reads.
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;

/// The key's path, from the registry's root.
pub const SESSION_MANAGER: &str =
    "\\Registry\\Machine\\System\\CurrentControlSet\\Control\\Session Manager";

/// The subkeys smss reads, below the key.
pub const DOS_DEVICES: &str = "DOS Devices";
pub const ENVIRONMENT: &str = "Environment";
pub const KNOWN_DLLS: &str = "KnownDLLs";
pub const MEMORY_MANAGEMENT: &str = "Memory Management";
pub const SUB_SYSTEMS: &str = "SubSystems";

/// The key's own values smss reads.
pub const BOOT_EXECUTE: &str = "BootExecute";
pub const EXCLUDE_FROM_KNOWN_DLLS: &str = "ExcludeFromKnownDlls";
pub const INITIAL_COMMAND: &str = "Initial Command";
pub const OBJECT_DIRECTORIES: &str = "ObjectDirectories";
pub const PENDING_FILE_RENAME_OPERATIONS: &str = "PendingFileRenameOperations";

/// `Memory Management`'s value smss reads.
pub const PAGING_FILES: &str = "PagingFiles";

/// `SubSystems`' values smss reads: the lists of the subsystem servers' value names.
pub const OPTIONAL: &str = "Optional";
pub const REQUIRED: &str = "Required";

/// A string's text: its units up to its first NUL (a REG_SZ's data holds its terminator).
pub fn text(units: &[u16]) -> &[u16] {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    &units[..end]
}

/// The strings of a REG_MULTI_SZ's data: each up to its NUL, up to the first empty one (the
/// list's end) or the data's end.
pub fn strings(units: &[u16]) -> impl Iterator<Item = &[u16]> {
    // A list's last NUL ends it; data with no terminator ends with its last unit.
    units
        .split(|&unit| unit == 0)
        .take_while(|string| !string.is_empty())
}

/// Whether `units` spell `word`, ASCII letters compared without regard to case.
pub fn is(units: &[u16], word: &str) -> bool {
    units.len() == word.len()
        && units.iter().zip(word.bytes()).all(|(&unit, byte)| {
            u8::try_from(unit).is_ok_and(|unit| unit.eq_ignore_ascii_case(&byte))
        })
}

/// The ASCII `text`'s units, in a string of `N` units.
pub fn wide<const N: usize>(text: &str) -> native::WideBuf<N> {
    native::WideBuf::of(text).unwrap_or_default()
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The key read on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::registry::{Key, KEY_READ, KEY_SET_VALUE};
    use native::{units_of, Status, STATUS_NAME_TOO_LONG};

    use super::{wide, SESSION_MANAGER};

    /// STATUS_OBJECT_NAME_NOT_FOUND: a key or value missing.
    pub const STATUS_OBJECT_NAME_NOT_FOUND: Status = 0xC000_0034;

    /// The largest value answer read here, in bytes: a value of up to 4 KiB of data.
    pub const ANSWER: usize = 4096 + 16;

    /// The Session Manager key, opened to read its values and change the ones smss changes.
    pub fn open() -> Result<Key, Status> {
        Key::open(
            None,
            wide::<96>(SESSION_MANAGER).units(),
            KEY_READ | KEY_SET_VALUE,
        )
    }

    /// The subkey `name` of `key`, opened likewise.
    pub fn subkey(key: &Key, name: &str) -> Result<Key, Status> {
        Key::open(
            Some(key),
            wide::<32>(name).units(),
            KEY_READ | KEY_SET_VALUE,
        )
    }

    /// The value `name` of `key` as units in `out`, with its type: none when the key has none of
    /// the name; STATUS_NAME_TOO_LONG when it does not fit.
    pub fn read<'o>(
        key: &Key,
        name: &str,
        out: &'o mut [u16],
    ) -> Result<Option<(u32, &'o [u16])>, Status> {
        let name = wide::<64>(name);
        read_named(key, name.units(), out)
    }

    /// [`read`] of the value `name` in units: a name a list held, read as it is spelled there.
    pub fn read_named<'o>(
        key: &Key,
        name: &[u16],
        out: &'o mut [u16],
    ) -> Result<Option<(u32, &'o [u16])>, Status> {
        let mut answer = [0u8; ANSWER];
        let value = match key.value(name, &mut answer) {
            Ok(value) => value,
            Err(STATUS_OBJECT_NAME_NOT_FOUND) => return Ok(None),
            Err(status) => return Err(status),
        };
        let units = units_of(value.data, out).map_err(|_| STATUS_NAME_TOO_LONG)?;
        Ok(Some((value.kind, units)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A list's strings end at its empty one, or at the data's end without one.
    #[test]
    fn a_multi_string_lists_its_strings() {
        let list = units("\\Windows\0\\RPC Control\0\0");
        let found: Vec<String> = strings(&list).map(String::from_utf16_lossy).collect();
        assert_eq!(found, ["\\Windows", "\\RPC Control"]);
        let unterminated = units("a\0b");
        assert_eq!(strings(&unterminated).count(), 2);
        assert_eq!(strings(&units("\0")).count(), 0);
        assert_eq!(strings(&[]).count(), 0);
        let after_the_end = units("a\0\0b\0\0");
        assert_eq!(
            strings(&after_the_end).count(),
            1,
            "the empty string ends the list"
        );
    }

    /// A string's text stops at its NUL; words compare without regard to ASCII case.
    #[test]
    fn text_and_words() {
        assert_eq!(text(&units("NUL\0junk")), &units("NUL")[..]);
        assert_eq!(text(&units("NUL")), &units("NUL")[..]);
        assert!(is(&units("AutoCheck"), "autocheck"));
        assert!(!is(&units("autocheck2"), "autocheck"));
        assert!(!is(&units("\u{e9}"), "\u{c9}"));
        assert_eq!(wide::<8>("PIPE").units(), &units("PIPE")[..]);
    }
}
