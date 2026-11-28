//! LB_DIR: the files, directories and drives a pattern finds.

use rtl::winerror::ERROR_INVALID_PARAMETER;

use super::consts::{
    DDL_DIRECTORY,
    DDL_DRIVES,
    DDL_EXCLUSIVE,
    DDL_HIDDEN,
    DDL_SYSTEM,
    FILE_ATTRIBUTE_DIRECTORY,
    FILE_BITS,
    LB_ERR,
    LB_ERRSPACE,
};
use super::content::insert;
use crate::imports;

/// `units` NUL-terminated in a buffer of `N` units; none when they do not fit.
pub(super) fn terminated<const N: usize>(units: &[u16]) -> Option<[u16; N]> {
    let mut buffer = [0u16; N];
    let length = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    if length >= N {
        return None;
    }
    buffer[..length].copy_from_slice(&units[..length]);
    Some(buffer)
}

/// The units of a NUL-terminated buffer, without the terminator.
pub(super) fn until_nul(units: &[u16]) -> &[u16] {
    &units[..units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len())]
}

/// Whether LB_DIR lists a file of `attributes` for `wanted`: with DDL_EXCLUSIVE one with an
/// attribute it names, else one neither hidden nor system unless it names those.
fn lists_file(attributes: u32, wanted: u32) -> bool {
    if wanted & DDL_EXCLUSIVE != 0 {
        attributes & wanted & FILE_BITS != 0
    } else {
        attributes & (DDL_HIDDEN | DDL_SYSTEM) & !wanted == 0
    }
}

/// An LB_DIR entry put in at LB_ADDSTRING's place (`sorted`) or the end: its index; none for no
/// room.
fn add_entry(window: usize, text: &[u16], sorted: bool) -> Option<i32> {
    let at = insert(window, if sorted { None } else { Some(-1) }, text, 0);
    (at >= 0).then_some(at)
}

/// LB_DIR: the files `spec` finds as `attributes` asks (see the module notes): the last entry's
/// index, LB_ERR with FindFirstFileW's error for nothing found, LB_ERRSPACE for no room.
pub(super) fn dir(window: usize, attributes: u32, spec: &[u16]) -> i32 {
    let Some(pattern) = terminated::<264>(spec) else {
        imports::set_last_error(ERROR_INVALID_PARAMETER);
        return LB_ERR;
    };
    let mut last = LB_ERR;
    let exclusive = attributes & DDL_EXCLUSIVE != 0;
    let files = !exclusive || attributes & FILE_BITS != 0;
    let searches = files || attributes & DDL_DIRECTORY != 0;
    if searches {
        let Some(search) = imports::FileSearch::new(&pattern) else {
            return LB_ERR;
        };
        if files {
            for entry in search {
                if entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
                    || !lists_file(entry.attributes, attributes)
                {
                    continue;
                }
                match add_entry(window, until_nul(&entry.file_name), true) {
                    Some(at) => last = at,
                    None => return LB_ERRSPACE,
                }
            }
        } else {
            drop(search);
        }
    }
    if attributes & DDL_DIRECTORY != 0 {
        if let Some(search) = imports::FileSearch::new(&pattern) {
            for entry in search {
                let name = until_nul(&entry.file_name);
                if entry.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || name == [u16::from(b'.')] {
                    continue;
                }
                let mut bracketed = [0u16; 262];
                let length = name.len().min(259);
                bracketed[0] = u16::from(b'[');
                bracketed[1..=length].copy_from_slice(&name[..length]);
                bracketed[length + 1] = u16::from(b']');
                match add_entry(window, &bracketed[..length + 2], false) {
                    Some(at) => last = at,
                    None => return LB_ERRSPACE,
                }
            }
        }
    }
    if attributes & DDL_DRIVES != 0 {
        let drives = imports::logical_drives();
        for drive in 0..26u16 {
            if drives & 1 << drive == 0 {
                continue;
            }
            let entry = [
                u16::from(b'['),
                u16::from(b'-'),
                u16::from(b'a') + drive,
                u16::from(b'-'),
                u16::from(b']'),
            ];
            match add_entry(window, &entry, false) {
                Some(at) => last = at,
                None => return LB_ERRSPACE,
            }
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listbox::consts::{DDL_READONLY, DDL_READWRITE};

    /// LB_DIR's file filter: hidden and system files only when asked; DDL_EXCLUSIVE only those
    /// with an attribute asked for.
    #[test]
    fn the_directory_listing_filters_files() {
        assert!(lists_file(0x20, DDL_READWRITE));
        assert!(!lists_file(0x22, DDL_READWRITE));
        assert!(lists_file(0x22, DDL_HIDDEN));
        assert!(!lists_file(0x20, DDL_EXCLUSIVE | DDL_READONLY));
        assert!(lists_file(0x21, DDL_EXCLUSIVE | DDL_READONLY));
    }
}
