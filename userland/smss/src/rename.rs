//! `PendingFileRenameOperations`: the renames and deletes MoveFileEx(MOVEFILE_DELAY_UNTIL_REBOOT)
//! asked for, which smss performs after `BootExecute`, before anything holds the files open, and
//! then deletes the value.
//!
//! The value is a REG_MULTI_SZ of pairs, each a source and a target, NT names (`\??\C:\...`), as
//! MoveFileEx writes them: an empty target deletes the source (so the list holds empty strings
//! inside it, and is read pair by pair, not up to its first empty string); a target starting with
//! `!` replaces a file of that name (MOVEFILE_REPLACE_EXISTING). The list ends at an empty source
//! or the data's end; a last source with no target string after it is passed over. Each operation
//! that fails is reported and the next one tried, as Windows 2000 goes on; the names are taken as
//! given, as Windows 2000 takes them.

const NUL: u16 = 0;
const BANG: u16 = b'!' as u16;

/// One operation.
#[derive(Debug, PartialEq, Eq)]
pub struct Operation<'d> {
    pub source: &'d [u16],
    /// The new name, none for a delete.
    pub target: Option<&'d [u16]>,
    /// A file of the new name is replaced.
    pub replace: bool,
}

/// The operations of the value's data `data` (see the module notes).
pub fn operations(data: &[u16]) -> impl Iterator<Item = Operation<'_>> {
    let mut strings = data.split(|&unit| unit == NUL);
    core::iter::from_fn(move || {
        let source = strings.next().filter(|source| !source.is_empty())?;
        let target = strings.next()?;
        // An empty target is a delete; a `!` before the name, a replacing rename.
        Some(match target.split_first() {
            None => Operation {
                source,
                target: None,
                replace: false,
            },
            Some((&BANG, rest)) => Operation {
                source,
                target: Some(rest),
                replace: true,
            },
            Some(_) => Operation {
                source,
                target: Some(target),
                replace: false,
            },
        })
    })
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The operations performed on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::registry::Key;
    use native::{debug, Wide};

    use super::operations;
    use crate::config::{wide, PENDING_FILE_RENAME_OPERATIONS};

    /// The operations of `data` (the value as read at the configuration's reading; none when the
    /// key had no such value) performed, then the value deleted from `key`.
    pub fn pending_file_renames(key: &Key, data: Option<&[u16]>) {
        let Some(data) = data else {
            debug!("smss: PendingFileRenameOperations: none\n");
            return;
        };
        for operation in operations(data) {
            let (done, verb) = match operation.target {
                None => (native::file::delete(operation.source), "delete"),
                Some(target) => (
                    native::file::rename(operation.source, target, operation.replace),
                    "rename",
                ),
            };
            let status = done.err().unwrap_or(0);
            match operation.target {
                None => debug!(
                    "smss: {} {}: {:#010x}\n",
                    verb,
                    Wide(operation.source),
                    status
                ),
                Some(target) => debug!(
                    "smss: {} {} => {}{}: {:#010x}\n",
                    verb,
                    Wide(operation.source),
                    Wide(target),
                    if operation.replace {
                        " (replacing)"
                    } else {
                        ""
                    },
                    status
                ),
            }
        }
        let deleted = key.delete(wide::<32>(PENDING_FILE_RENAME_OPERATIONS).units());
        debug!(
            "smss: PendingFileRenameOperations deleted: {:#010x}\n",
            deleted.err().unwrap_or(0)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn listed(data: &str) -> Vec<(String, Option<String>, bool)> {
        let data = units(data);
        operations(&data)
            .map(|op| {
                (
                    String::from_utf16_lossy(op.source),
                    op.target.map(String::from_utf16_lossy),
                    op.replace,
                )
            })
            .collect()
    }

    /// MoveFileEx's pairs: a rename, a delete (an empty target inside the list), a replacing
    /// rename, then the list's end.
    #[test]
    fn the_pairs_are_renames_and_deletes() {
        let data = "\\??\\C:\\a.txt\0\\??\\C:\\b.txt\0\\??\\C:\\old.dll\0\0\\??\\C:\\new.dll\0!\\??\\C:\\x.dll\0\0";
        assert_eq!(
            listed(data),
            [
                (
                    "\\??\\C:\\a.txt".into(),
                    Some("\\??\\C:\\b.txt".into()),
                    false
                ),
                ("\\??\\C:\\old.dll".into(), None, false),
                (
                    "\\??\\C:\\new.dll".into(),
                    Some("\\??\\C:\\x.dll".into()),
                    true
                ),
            ]
        );
    }

    /// A delete last (its empty target, then the list's own NUL); no data; a source with no target
    /// string after it at the data's end.
    #[test]
    fn the_list_ends_at_an_empty_source_or_the_data() {
        assert_eq!(
            listed("\\??\\C:\\gone\0\0\0"),
            [("\\??\\C:\\gone".into(), None, false)]
        );
        assert_eq!(
            listed("\\??\\C:\\gone\0\0"),
            [("\\??\\C:\\gone".into(), None, false)]
        );
        assert!(listed("").is_empty());
        assert!(listed("\0").is_empty());
        assert!(listed("\\??\\C:\\alone").is_empty());
        assert_eq!(
            listed("\\??\\C:\\a\0\\??\\C:\\b"),
            [("\\??\\C:\\a".into(), Some("\\??\\C:\\b".into()), false)]
        );
    }
}
