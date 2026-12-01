//! The paging files: `Memory Management\PagingFiles`, which smss creates after the pending renames
//! and before NtInitializeRegistry, one NtCreatePagingFile each (smss.md §2.2, step 7).
//!
//! Each string of the REG_MULTI_SZ is `<file> [<minimum MB> [<maximum MB>]]`, separated by spaces
//! (or tabs), as Windows 2000's setup writes it: `C:\pagefile.sys 96 192`. The file is a DOS path,
//! made an NT one under `\??\` (a name already starting with `\` is taken as an NT path). Sizes
//! are decimal megabytes; one that is missing, 0 or no number takes Windows 2000's default, from
//! the machine's memory (its recommended initial size, which its setup writes: 1.5 times the
//! memory, and a maximum of twice the initial size, 3 times the memory); a maximum below the
//! minimum is raised to it. The kernel then checks the sizes and bounds the file by the volume's
//! free space (NtCreatePagingFile's rules). A paging file that cannot be made is reported and the
//! next one tried: the system goes on without it, as Windows 2000's does.

use native::{Full, WideBuf};

/// A megabyte, the sizes' unit.
pub const MB: u64 = 1024 * 1024;

/// The longest NT name made of an entry's file, in units.
pub const MAX_NAME: usize = 280;

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const BACKSLASH: u16 = b'\\' as u16;

/// One string of the value: the file and its sizes in megabytes, as written (none when missing,
/// 0 or no number).
#[derive(Debug, PartialEq, Eq)]
pub struct Entry<'d> {
    pub file: &'d [u16],
    pub minimum: Option<u64>,
    pub maximum: Option<u64>,
}

/// A size in decimal megabytes: none for no number (or one past any size).
fn megabytes(units: &[u16]) -> Option<u64> {
    units.iter().try_fold(0u64, |total, &unit| {
        let digit = u64::from(
            unit.checked_sub(u16::from(b'0'))
                .filter(|&digit| digit < 10)?,
        );
        total.checked_mul(10)?.checked_add(digit)
    })
}

/// The string `units` as an entry; none for a blank one.
pub fn entry(units: &[u16]) -> Option<Entry<'_>> {
    let mut words = units
        .split(|&unit| unit == SPACE || unit == TAB)
        .filter(|word| !word.is_empty());
    let file = words.next()?;
    let mut size = || words.next().and_then(megabytes).filter(|&size| size != 0);
    let minimum = size();
    let maximum = size();
    Some(Entry {
        file,
        minimum,
        maximum,
    })
}

/// The entry's sizes in bytes, the minimum and the maximum, on a machine of `memory` bytes (see
/// the module notes).
pub fn sizes(entry: &Entry, memory: u64) -> (u64, u64) {
    let minimum = entry
        .minimum
        .unwrap_or((memory / 2 * 3).div_ceil(MB))
        .saturating_mul(MB);
    let maximum = entry
        .maximum
        .map_or(minimum.saturating_mul(2), |size| size.saturating_mul(MB));
    (minimum, maximum.max(minimum))
}

/// The entry's file as an NT name: `\??\` before a DOS path.
pub fn nt_name(file: &[u16]) -> Result<WideBuf<MAX_NAME>, Full> {
    let mut name = WideBuf::new();
    if file.first() != Some(&BACKSLASH) {
        name.push_str("\\??\\")?;
    }
    name.push_units(file)?;
    Ok(name)
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The paging files created on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::system::{commit_limit, create_paging_file, physical_memory};
    use native::{debug, Wide};

    use super::{entry, nt_name, sizes, MB};
    use crate::config::strings;

    /// The paging files of the value's data `data` (none when the key has no such value), each
    /// created and reported with the commit limit before and after it; a failure is reported and
    /// passed over.
    pub fn create_paging_files(data: Option<&[u16]>) {
        let Some(data) = data else {
            debug!("smss: PagingFiles: none\n");
            return;
        };
        let memory = physical_memory().unwrap_or(0);
        for entry in strings(data).filter_map(entry) {
            let (minimum, maximum) = sizes(&entry, memory);
            let Ok(name) = nt_name(entry.file) else {
                debug!("smss: paging file {}: name too long\n", Wide(entry.file));
                continue;
            };
            let before = commit_limit().unwrap_or(0);
            let status = create_paging_file(name.units(), minimum, maximum)
                .err()
                .unwrap_or(0);
            let after = commit_limit().unwrap_or(0);
            debug!(
                "smss: paging file {} {} MB to {} MB: {:#010x}, commit limit {} pages, was {}\n",
                Wide(name.units()),
                minimum / MB,
                maximum / MB,
                status,
                after,
                before
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn parsed(text: &str) -> Option<(String, Option<u64>, Option<u64>)> {
        let units = units(text);
        entry(&units).map(|entry| {
            (
                String::from_utf16_lossy(entry.file),
                entry.minimum,
                entry.maximum,
            )
        })
    }

    /// Setup's form, sizes missing, extra spaces and tabs, a blank string.
    #[test]
    fn an_entry_is_a_file_and_two_sizes() {
        assert_eq!(
            parsed("C:\\pagefile.sys 96 192"),
            Some(("C:\\pagefile.sys".into(), Some(96), Some(192)))
        );
        assert_eq!(
            parsed("  D:\\pagefile.sys\t8   64  "),
            Some(("D:\\pagefile.sys".into(), Some(8), Some(64)))
        );
        assert_eq!(
            parsed("C:\\pagefile.sys"),
            Some(("C:\\pagefile.sys".into(), None, None))
        );
        assert_eq!(
            parsed("C:\\pagefile.sys 20"),
            Some(("C:\\pagefile.sys".into(), Some(20), None))
        );
        assert_eq!(parsed(""), None);
        assert_eq!(parsed("   "), None);
    }

    /// A 0 or a word that is no number is a size not given.
    #[test]
    fn zero_or_no_number_is_no_size() {
        assert_eq!(
            parsed("C:\\pagefile.sys 0 0"),
            Some(("C:\\pagefile.sys".into(), None, None))
        );
        assert_eq!(
            parsed("C:\\pagefile.sys 1x 64"),
            Some(("C:\\pagefile.sys".into(), None, Some(64)))
        );
        assert_eq!(
            parsed("C:\\pagefile.sys 99999999999999999999 64"),
            Some(("C:\\pagefile.sys".into(), None, Some(64)))
        );
    }

    /// Given sizes in megabytes; missing ones from the memory (1.5 times, then twice the
    /// minimum); a maximum below the minimum raised to it.
    #[test]
    fn the_sizes_default_from_the_memory() {
        let entry = |minimum, maximum| Entry {
            file: &[],
            minimum,
            maximum,
        };
        let memory = 128 * MB;
        assert_eq!(sizes(&entry(Some(8), Some(64)), memory), (8 * MB, 64 * MB));
        assert_eq!(sizes(&entry(None, None), memory), (192 * MB, 384 * MB));
        assert_eq!(sizes(&entry(Some(20), None), memory), (20 * MB, 40 * MB));
        assert_eq!(sizes(&entry(None, Some(500)), memory), (192 * MB, 500 * MB));
        assert_eq!(sizes(&entry(Some(64), Some(8)), memory), (64 * MB, 64 * MB));
        // 1.5 times an odd memory size, rounded up to a megabyte.
        assert_eq!(sizes(&entry(None, None), 33 * MB).0, 50 * MB);
    }

    /// A DOS path goes under `\??\`; an NT path stays.
    #[test]
    fn the_file_is_named_under_dos_devices() {
        let name = |file: &str| String::from_utf16_lossy(nt_name(&units(file)).unwrap().units());
        assert_eq!(name("C:\\pagefile.sys"), "\\??\\C:\\pagefile.sys");
        assert_eq!(name("\\??\\C:\\pagefile.sys"), "\\??\\C:\\pagefile.sys");
        assert!(nt_name(&units(&"x".repeat(MAX_NAME))).is_err());
    }
}
