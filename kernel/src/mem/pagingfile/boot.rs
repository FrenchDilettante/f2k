//! The boot's paging file: its size from the volume's free space, and (on the target)
//! `boot_create`, which takes over (or makes) the file at boot and sets the commit limit from it.

use super::{FREE_SPACE_RESERVE_BYTES, PAGE_BYTES};

/// The paging file's size at boot, at most, in pages: 2048 (8 MiB). A boot that finds no file
/// makes it, and on this volume a cluster is one sector, so its length costs the device one
/// allocation per 512 bytes — the boot keeps the file to what it can afford to write and lets it
/// grow in [`super::EXTEND_PAGES`] chunks (which is also what raises the commit limit) when the
/// allocator runs out of room; the next boot cuts it back to this size, as Windows 2000 shrinks a
/// paging file back to its initial size.
pub const BOOT_MAX_PAGES: u64 = 2048;

/// The paging file's size in bytes from the volume's free space: whole pages of what the reserve
/// leaves, capped at the boot's [`BOOT_MAX_PAGES`] (and so at the bitmap's [`super::MAX_PAGES`]).
pub fn size_from_free_space(free_bytes: u64) -> u64 {
    let usable = free_bytes.saturating_sub(FREE_SPACE_RESERVE_BYTES);
    (usable / PAGE_BYTES as u64).min(BOOT_MAX_PAGES) * PAGE_BYTES as u64
}

/// The boot's sizing, from the volume's free space and the machine's physical memory: the paging
/// file's size in bytes, and the commit limit the boot then sets — physical memory plus the file.
pub fn boot_sizing(free_bytes: u64, ram_bytes: u64) -> (u64, u64) {
    let size = size_from_free_space(free_bytes);
    (size, ram_bytes.saturating_add(size))
}

#[cfg(target_arch = "x86")]
pub use target::boot_create;

#[cfg(target_arch = "x86")]
mod target {
    use super::super::store::{BootVolumeStore, PAGING_FILE, PAGING_FILE_NAME, SYSTEM_ACCESS};
    use super::super::PagingFile;
    use super::boot_sizing;
    use crate::fs::fat32::dirent::{ATTR_HIDDEN, ATTR_SYSTEM};
    use crate::fs::fat32::extent::Extents;
    use crate::fs::fat32::lookup::{self, File};
    use crate::fs::fat32::volume::with_boot_volume;
    use crate::fs::fat32::write;
    use crate::fs::file::with_records;
    use crate::status::NtStatus;

    /// The paging file's attributes, as the memory manager's create sets them.
    const ATTRIBUTES: u8 = ATTR_HIDDEN | ATTR_SYSTEM;

    /// The file named [`PAGING_FILE_NAME`] an earlier boot (or the disk's build, as Windows 2000's
    /// setup leaves one) left on the volume, with its runs; none when there is none, or the name
    /// is a directory's.
    fn existing() -> Option<(File, Option<Extents>)> {
        with_boot_volume(|volume| match lookup::lookup(volume, PAGING_FILE_NAME) {
            Ok(file) if !file.directory => {
                let extents = Extents::of(volume, &file).ok().flatten();
                Some((file, extents))
            }
            _ => None,
        })
        .flatten()
    }

    /// Make the paging file's entry, empty, in the volume's root.
    fn create_entry() -> Option<File> {
        with_boot_volume(|volume| -> Result<File, NtStatus> {
            let mut file = File::plain(0, 0, false);
            file.attributes = ATTRIBUTES;
            file.times = crate::fs::io::now();
            write::create_entry(
                volume,
                volume.layout().root_cluster,
                PAGING_FILE_NAME,
                &mut file,
            )?;
            Ok(file)
        })?
        .ok()
    }

    /// Set up the paging file on the boot volume — reusing the one an earlier boot (or the disk's
    /// build) left, made only when there is none — sized from the volume's free space (see
    /// [`super::size_from_free_space`]; the old file's clusters count as free, being the paging
    /// file's to keep), and set the system's commit limit to physical memory plus the file's size.
    /// As Windows 2000's memory manager does (MmCreatePagingFile, which SMSS calls at each boot),
    /// an old file longer than the size is cut back, a shorter one grown, and its contents are
    /// never cleared: no slot is read before it is written. Boot context, after the volume's mount.
    /// A boot with no volume, or whose volume cannot hold the file, leaves the limit at physical
    /// memory.
    pub fn boot_create() {
        PAGING_FILE.init();
        let existing = existing();
        let free_bytes = with_boot_volume(|volume| {
            let cluster = u64::from(volume.layout().sectors_per_cluster) * 512;
            let kept = existing.as_ref().map_or(0, |(file, _)| {
                u64::from(file.size).div_ceil(cluster) * cluster
            });
            volume
                .free_clusters()
                .map(|free| u64::from(free) * cluster + kept)
        });
        let Some(Ok(free_bytes)) = free_bytes else {
            return;
        };
        // Physical memory while the limit is unset: the boot's physical pages.
        let ram_bytes = crate::mem::system_commit_limit();
        let (size, limit) = boot_sizing(free_bytes, ram_bytes);

        let (mut file, extents) = match existing {
            Some(existing) => existing,
            None => match create_entry() {
                Some(file) => (file, None),
                None => return,
            },
        };
        let current = u64::from(file.size);
        if file.attributes != ATTRIBUTES {
            // The create's attributes, as Windows 2000's supersede of the old file sets them.
            file.attributes = ATTRIBUTES;
            if with_boot_volume(|volume| write::update_entry(volume, &file)) != Some(Ok(())) {
                return;
            }
        }
        // The memory manager's open of the file (IoCreateFile with SL_OPEN_PAGING_FILE), held for
        // the system's life: no process opens the file after it.
        let Ok(record) = with_records(|records| records.open_system(file, SYSTEM_ACCESS)) else {
            return;
        };
        let store = BootVolumeStore {
            file,
            record,
            extents,
        };
        let file = match PagingFile::reuse(store, current, size) {
            Ok(file) => file,
            Err(_) => {
                with_records(|records| {
                    let _ = records.cleanup(record, SYSTEM_ACCESS, 0, false);
                    records.close(record);
                });
                return;
            }
        };
        crate::mem::set_system_commit_limit(limit);
        let (pages, mib, committed) = (file.pages(), size / (1024 * 1024), limit / 4096);
        PAGING_FILE.with(|slot| *slot = Some(file));
        // Leave the volume as the boot found it: the file's writes are all on disk, so the flush
        // counts its free clusters into FSInfo and marks it clean (nothing to do when the old file
        // was kept as it was), and a shutdown later finds nothing to write.
        let _ = with_boot_volume(|volume| volume.flush());
        crate::klog!(
            File,
            "mem",
            sos,
            "paging file: {pages} pages ({mib} MiB), commit limit {committed} pages"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_PAGES;
    use super::*;

    /// The boot sizes the file from the volume's free space — the reserve stays free, the rest
    /// goes in whole pages up to the boot's cap — and sets the commit limit to physical memory
    /// plus the file.
    #[test]
    fn the_boot_sizes_the_file_from_the_free_space_and_sets_the_limit() {
        let mib = 1024 * 1024;
        let (size, limit) = boot_sizing(44 * mib + 123, 32 * mib);
        assert_eq!(
            size,
            BOOT_MAX_PAGES * PAGE_BYTES as u64,
            "the boot's cap binds on a roomy volume"
        );
        assert_eq!(size % PAGE_BYTES as u64, 0);
        assert_eq!(limit, 32 * mib + size, "RAM plus the paging file");
        assert_eq!(limit - 32 * mib, size);

        // A volume with less free than the cap takes what it has past the reserve, in whole pages.
        let (size, limit) = boot_sizing(FREE_SPACE_RESERVE_BYTES + 10_000, 32 * mib);
        assert_eq!(size, 2 * PAGE_BYTES as u64);
        assert_eq!(limit, 32 * mib + 2 * PAGE_BYTES as u64);

        // A nearly full volume: nothing past the reserve, so no file, and the limit is RAM alone.
        let (size, limit) = boot_sizing(FREE_SPACE_RESERVE_BYTES, 32 * mib);
        assert_eq!((size, limit), (0, 32 * mib));
        let (size, limit) = boot_sizing(1024, 32 * mib);
        assert_eq!((size, limit), (0, 32 * mib));
    }

    /// A volume with more free space than the boot's cap: the file stops at the cap, which stays
    /// under the bitmap's.
    #[test]
    fn the_file_is_capped_at_the_boots_cap() {
        let mib = 1024 * 1024;
        assert!(BOOT_MAX_PAGES <= MAX_PAGES);
        let (size, limit) = boot_sizing(u64::MAX, 32 * mib);
        assert_eq!(size, BOOT_MAX_PAGES * PAGE_BYTES as u64);
        assert_eq!(limit, 32 * mib + BOOT_MAX_PAGES * PAGE_BYTES as u64);

        let (size, _) = boot_sizing(
            FREE_SPACE_RESERVE_BYTES + (MAX_PAGES + 5) * PAGE_BYTES as u64,
            0,
        );
        assert_eq!(
            size,
            BOOT_MAX_PAGES * PAGE_BYTES as u64,
            "the boot's cap binds before the bitmap's"
        );
    }
}
