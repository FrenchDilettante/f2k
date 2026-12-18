//! The memory manager's open of a paging file on the boot volume (the target), MmCreatePagingFile's
//! work for the boot's own file (`super::boot`) and for NtCreatePagingFile ([`create`]): the file
//! taken over when it exists, made otherwise, sized, held open by the system for its life, and
//! published as the system's paging file, the commit limit raised by its size.
//!
//! As Windows 2000's memory manager does, an old file longer than the size is cut back, a shorter
//! one grown, and its contents are never cleared: no slot is read before it is written. The file
//! gets the create's attributes, hidden and system. The whole open runs under the paging file's
//! lock, so two creates never race for the one slot; the volume's and the file records' locks are
//! taken inside it, in the order the page I/O takes them.
//!
//! F2K holds one paging file (Windows 2000 holds sixteen): a second create is
//! STATUS_TOO_MANY_PAGING_FILES, or STATUS_SHARING_VIOLATION when it names the file already in use
//! (the system's open shares nothing, so Windows 2000's supersede of it fails so). The file is made
//! in place in the system's slot: its bitmap (8 KiB) never moves through a system service's stack.

use super::rules::{self, Sizing};
use super::store::{BootVolumeStore, SystemPagingFile, PAGING_FILE, SYSTEM_ACCESS};
use super::StoreError;
use crate::fs::fat32::dirent::{ATTR_HIDDEN, ATTR_SYSTEM};
use crate::fs::fat32::extent::Extents;
use crate::fs::fat32::lookup::{self, File, LookupError};
use crate::fs::fat32::write;
use crate::fs::file::{same_entry, with_records};
use crate::fs::io::{open_status, with_volume};
use crate::fs::volume::with_volume as with_general_volume;
use crate::status::*;

/// The paging file's attributes, as the memory manager's create sets them.
const ATTRIBUTES: u8 = ATTR_HIDDEN | ATTR_SYSTEM;

/// A path's separator, in the volume's bytes.
const SEPARATOR: u8 = b'\\';

/// The file at the root-relative `path`, with its runs; none when there is none.
/// STATUS_FILE_IS_A_DIRECTORY for a directory's name, STATUS_OBJECT_PATH_NOT_FOUND when a
/// directory on the way is missing.
fn existing(path: &[u8]) -> Result<Option<(File, Option<Extents>)>, NtStatus> {
    with_volume(|volume| match lookup::lookup(volume, path) {
        Ok(file) if file.directory => Err(STATUS_FILE_IS_A_DIRECTORY),
        Ok(file) => {
            let extents = Extents::of(volume, &file).ok().flatten();
            Ok(Some((file, extents)))
        }
        Err(LookupError::NotFound) => {
            // The file missing is a create; a directory on the way missing is no path.
            let parent = path.iter().rposition(|&byte| byte == SEPARATOR);
            match parent.map(|at| lookup::lookup(volume, &path[..at])) {
                None
                | Some(Ok(File {
                    directory: true, ..
                })) => Ok(None),
                Some(_) => Err(STATUS_OBJECT_PATH_NOT_FOUND),
            }
        }
        Err(error) => Err(error.status()),
    })
}

/// Make the file's entry at `path`, empty, in its directory (found by [`existing`]).
fn create_entry(path: &[u8]) -> Result<File, NtStatus> {
    with_volume(|volume| {
        let (parent, name) = match path.iter().rposition(|&byte| byte == SEPARATOR) {
            Some(at) => (
                lookup::lookup(volume, &path[..at])
                    .map_err(|_| STATUS_OBJECT_PATH_NOT_FOUND)?
                    .first_cluster,
                &path[at + 1..],
            ),
            None => (volume.layout().root_cluster, path),
        };
        let mut file = File::plain(0, 0, false);
        file.attributes = ATTRIBUTES;
        file.times = crate::fs::io::now();
        write::create_entry(volume, parent, name, &mut file)?;
        Ok(file)
    })
}

/// The volume's free bytes, the clusters of `kept` (the file taken over) counted free: they are
/// the paging file's to keep.
fn free_bytes(kept: Option<&File>) -> Result<u64, NtStatus> {
    with_volume(|volume| {
        let cluster = u64::from(volume.layout().sectors_per_cluster) * 512;
        let kept = kept.map_or(0, |file| u64::from(file.size).div_ceil(cluster) * cluster);
        volume
            .free_clusters()
            .map(|free| u64::from(free) * cluster + kept)
    })
}

/// Open the paging file at the root-relative `path` (see the module notes), sized by `size` from
/// the volume's free bytes, and publish it: its length in pages. The paging file's lock is held
/// throughout, and the file is made in its slot, in place.
pub fn open(
    path: &[u8],
    size: impl FnOnce(u64) -> Result<Sizing, NtStatus>,
) -> Result<u64, NtStatus> {
    crate::process::threads::critical_region(|| {
        PAGING_FILE.with(|slot| {
            let existing = existing(path)?;
            if let Some(held) = slot.store().as_ref() {
                let same = existing
                    .as_ref()
                    .is_some_and(|(file, _)| same_entry(file, &held.file));
                return Err(if same {
                    STATUS_SHARING_VIOLATION
                } else {
                    STATUS_TOO_MANY_PAGING_FILES
                });
            }
            let sizing = size(free_bytes(existing.as_ref().map(|(file, _)| file))?)?;
            take_over(slot, path, existing, sizing)?;
            Ok(slot.pages())
        })
    })
}

/// The file `existing` (or a new one at `path`) set to `sizing`'s size and held open by the system,
/// made in `slot`; the commit limit raised by its size.
fn take_over(
    slot: &mut SystemPagingFile,
    path: &[u8],
    existing: Option<(File, Option<Extents>)>,
    sizing: Sizing,
) -> Result<(), NtStatus> {
    let (mut file, extents) = match existing {
        Some(existing) => existing,
        None => (create_entry(path)?, None),
    };
    let current = u64::from(file.size);
    if file.attributes != ATTRIBUTES {
        // The create's attributes, as Windows 2000's supersede of the old file sets them.
        file.attributes = ATTRIBUTES;
        with_volume(|volume| write::update_entry(volume, &file))?;
    }
    // The memory manager's open of the file (IoCreateFile with SL_OPEN_PAGING_FILE), held for the
    // system's life: no process opens the file after it.
    let record =
        with_records(|records| records.open_system(file, SYSTEM_ACCESS)).map_err(open_status)?;
    let store = BootVolumeStore {
        file,
        record,
        extents,
    };
    if let Err(error) = slot.reset(Some(store), current, sizing.size) {
        let _ = slot.store_mut().take();
        with_records(|records| {
            let _ = records.cleanup(record, SYSTEM_ACCESS, 0, false);
            records.close(record);
        });
        return Err(match error {
            StoreError::NoSpace => STATUS_DISK_FULL,
            StoreError::Io => STATUS_IO_DEVICE_ERROR,
        });
    }
    slot.set_maximum(sizing.maximum_pages);
    let limit = crate::mem::system_commit_limit() + slot.size_bytes();
    crate::mem::set_system_commit_limit(limit);
    // Leave the volume clean: the file's writes are all on disk, so the flush counts its free
    // clusters into FSInfo and marks it clean (nothing to do when the old file was kept as it
    // was), and a shutdown later finds nothing to write.
    let _ = with_general_volume(|volume| volume.flush());
    let (pages, mib) = (slot.pages(), slot.size_bytes() / (1024 * 1024));
    crate::klog!(
        File,
        "mem",
        sos,
        "paging file: {pages} pages ({mib} MiB), commit limit {} pages",
        limit / 4096
    );
    Ok(())
}

/// NtCreatePagingFile's work: the paging file at the root-relative `path` on the boot volume, made
/// at `minimum` bytes, growing to `maximum` (sizes [`rules::check_sizes`] passed), bounded by the
/// volume's free space ([`rules::sizing`]). Its length in pages.
pub fn create(path: &[u8], minimum: u64, maximum: u64) -> Result<u64, NtStatus> {
    if path.is_empty() {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    open(path, |free| rules::sizing(minimum, maximum, free))
}
