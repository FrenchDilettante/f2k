//! Cluster allocation and chain growth: a free cluster found from the allocator's hint, zeroed,
//! and linked onto a chain's tail; a growth that runs out of room gives every cluster it took
//! back, so a failed write leaves the chain where it was.

use ddk::status::{NtStatus, STATUS_DISK_FULL, STATUS_FILE_CORRUPT_ERROR};

use super::{cluster_bytes, last, ZEROS};
use crate::fat::FatEntry;
use crate::lookup::File;
use crate::volume::Volume;

/// The value that ends a chain.
const END_OF_CHAIN: u32 = 0x0FFF_FFFF;

/// Write zeros over `cluster`.
fn zero_cluster(volume: &mut Volume, cluster: u32) -> Result<(), NtStatus> {
    let first = volume.layout().cluster_lba(cluster);
    let per_write = (ZEROS.len() / 512) as u64;
    let sectors = volume.layout().sectors_per_cluster as u64;
    for offset in (0..sectors).step_by(per_write as usize) {
        let count = (sectors - offset).min(per_write) as usize;
        volume.write_sectors(first + offset, &ZEROS[..count * 512])?;
    }
    Ok(())
}

/// What a growth's new clusters hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fill {
    /// Zeros, as every file's growth reads.
    Zeros,
    /// Whatever the disk held: for the paging file, whose contents never matter.
    Unwritten,
}

/// Allocate a free cluster, zeroed, ending its chain — linked after `previous` when there is one.
/// A link that fails gives the cluster back (best effort), so it is not lost.
pub fn allocate(volume: &mut Volume, previous: Option<u32>) -> Result<u32, NtStatus> {
    allocate_with(volume, previous, Fill::Zeros)
}

fn allocate_with(volume: &mut Volume, previous: Option<u32>, fill: Fill) -> Result<u32, NtStatus> {
    let count = volume.layout().cluster_count;
    let start = volume.next_free().clamp(2, count + 1);
    for step in 0..count {
        let cluster = 2 + (start - 2 + step) % count;
        if volume.fat_entry(cluster)? == FatEntry::Free {
            if fill == Fill::Zeros {
                zero_cluster(volume, cluster)?;
            }
            volume.set_fat_entry(cluster, END_OF_CHAIN)?;
            if let Some(previous) = previous {
                if let Err(status) = volume.set_fat_entry(previous, cluster) {
                    let _ = volume.set_fat_entry(cluster, 0);
                    return Err(status);
                }
            }
            volume.set_next_free(cluster + 1);
            return Ok(cluster);
        }
    }
    Err(STATUS_DISK_FULL)
}

/// Free the chain starting at `first` (none for 0).
pub fn free_chain(volume: &mut Volume, first: u32) -> Result<(), NtStatus> {
    let mut cluster = first;
    for _ in 0..volume.layout().cluster_count {
        if !volume.layout().is_data_cluster(cluster) {
            return Ok(());
        }
        let following = volume.fat_entry(cluster)?;
        volume.set_fat_entry(cluster, 0)?;
        volume.set_next_free(volume.next_free().min(cluster));
        match following {
            FatEntry::Next(next) => cluster = next,
            _ => return Ok(()),
        }
    }
    Err(STATUS_FILE_CORRUPT_ERROR)
}

/// The clusters a growth linked onto a chain: the first of them, and the cluster they follow
/// (none: they are the whole chain).
#[derive(Clone, Copy)]
pub(crate) struct Growth {
    tail: Option<u32>,
    added: u32,
}

impl Growth {
    /// Give the clusters back: the chain ends where it did before the growth.
    pub(crate) fn give_back(self, volume: &mut Volume) -> Result<(), NtStatus> {
        if let Some(tail) = self.tail {
            volume.set_fat_entry(tail, END_OF_CHAIN)?;
        }
        free_chain(volume, self.added)
    }
}

/// Grow `file`'s chain to cover `bytes`: all of it or, when the volume runs out (or a device write
/// fails), none — the clusters taken so far are given back and the chain ends where it did. The
/// clusters added, when it needed any. The FAT changes are one batch.
pub(crate) fn reserve(
    volume: &mut Volume,
    file: &mut File,
    bytes: u32,
    fill: Fill,
) -> Result<Option<Growth>, NtStatus> {
    let first = file.first_cluster;
    volume.hold_fat();
    let reserved = extend_chain(volume, file, bytes, fill);
    match (reserved, volume.release_fat()) {
        (Ok(growth), Ok(())) => Ok(growth),
        (Ok(growth), Err(status)) => {
            if let Some(growth) = growth {
                let _ = growth.give_back(volume);
            }
            file.first_cluster = first;
            Err(status)
        }
        (Err(status), _) => Err(status),
    }
}

fn extend_chain(
    volume: &mut Volume,
    file: &mut File,
    bytes: u32,
    fill: Fill,
) -> Result<Option<Growth>, NtStatus> {
    let size = cluster_bytes(volume);
    let needed = bytes.div_ceil(size);
    let (tail, mut have) = if file.first_cluster == 0 {
        (None, 0)
    } else {
        let (tail, have) = last(volume, file.first_cluster)?;
        (Some(tail), have)
    };
    if have >= needed {
        return Ok(None);
    }
    let added = allocate_with(volume, tail, fill)?;
    let growth = Growth { tail, added };
    let mut end = added;
    while have + 1 < needed {
        match allocate_with(volume, Some(end), fill) {
            Ok(cluster) => end = cluster,
            Err(status) => {
                growth.give_back(volume)?;
                return Err(status);
            }
        }
        have += 1;
    }
    if tail.is_none() {
        file.first_cluster = added;
    }
    Ok(Some(growth))
}

#[cfg(test)]
mod tests {
    use ddk::status::STATUS_DISK_FULL;

    use super::super::last;
    use super::super::tests::{contents, free_clusters, new_file};
    use super::*;
    use crate::fixtures::{file_bytes, Crafted, Crashing};
    use crate::lookup::lookup;
    use crate::write::{set_size, set_size_with, write_at, Fill};

    /// Disk full: a write needing more clusters than the volume has free fails with nothing
    /// allocated, whether they would have been a new file's first or a growing file's next
    /// (otherwise the first ones would leak). What fits is still written.
    #[test]
    fn a_write_that_does_not_fit_allocates_nothing() {
        let mut v = Volume::mount(Crafted::full(6).writable()).unwrap();
        assert_eq!(free_clusters(&mut v), 5);
        let mut file = new_file(&mut v, b"NEW.BIN");
        assert_eq!(
            write_at(&mut v, &mut file, 0, &[1; 6 * 512]),
            Err(STATUS_DISK_FULL)
        );
        assert_eq!((file.first_cluster, file.size), (0, 0));
        assert_eq!(
            free_clusters(&mut v),
            5,
            "the new file's clusters were given back"
        );
        let entry = lookup(&mut v, b"NEW.BIN").unwrap();
        assert_eq!((entry.first_cluster, entry.size), (0, 0));

        write_at(&mut v, &mut file, 0, &[1; 1024]).unwrap();
        assert_eq!(free_clusters(&mut v), 3);
        assert_eq!(
            write_at(&mut v, &mut file, 1024, &[2; 4 * 512]),
            Err(STATUS_DISK_FULL)
        );
        assert_eq!(
            free_clusters(&mut v),
            3,
            "the growth's clusters were given back"
        );
        assert_eq!(last(&mut v, file.first_cluster).unwrap().1, 2);
        assert_eq!(contents(&mut v, b"NEW.BIN"), [1; 1024]);

        write_at(&mut v, &mut file, 1024, &[2; 3 * 512]).unwrap();
        assert_eq!(free_clusters(&mut v), 0);
        assert_eq!(contents(&mut v, b"NEW.BIN").len(), 1024 + 3 * 512);
    }

    /// A write or a growth with one of its device writes failing — each in turn — fails with the
    /// clusters it took given back and the file as it was (its caller keeps the old copy, so
    /// clusters only the new one named were lost): a new file's first write, an existing file's
    /// growth, and a size set past the end.
    #[test]
    fn a_failed_growth_gives_its_clusters_back() {
        for case in 0..3 {
            for n in 0.. {
                let crashing = Crashing::over(Crafted::full(12).writable());
                let mut v = Volume::mount(crashing).unwrap();
                let mut file = new_file(&mut v, b"GROW.BIN");
                if case != 0 {
                    write_at(&mut v, &mut file, 0, &[1; 700]).unwrap();
                }
                let (before, free) = (file, free_clusters(&mut v));
                crashing.fail_write(n);
                let grown = match case {
                    0 => write_at(&mut v, &mut file, 0, &file_bytes(3 * 512)),
                    1 => write_at(&mut v, &mut file, 1500, &file_bytes(1000)),
                    _ => set_size(&mut v, &mut file, 3000),
                };
                if grown.is_err() {
                    assert_eq!(file, before, "case {case}, write {n}");
                    assert_eq!(free_clusters(&mut v), free, "case {case}, write {n}");
                    let entry = lookup(&mut v, b"GROW.BIN").unwrap();
                    assert_eq!(
                        (entry.first_cluster, entry.size),
                        (before.first_cluster, before.size)
                    );
                }
                if !crashing.failed() {
                    assert!(grown.is_ok());
                    break;
                }
            }
        }
    }

    /// A growth writes each FAT sector it changes once, not once per entry; an unwritten growth
    /// (the paging file's) leaves its clusters as the disk held them, a zeroed one clears them.
    #[test]
    fn a_growth_batches_its_fat_writes_and_may_leave_clusters_unwritten() {
        for fill in [Fill::Unwritten, Fill::Zeros] {
            let mut crafted = Crafted::full(300);
            crafted.cluster(200, &[0xAA; 512]);
            let crashing = Crashing::over(crafted.writable());
            let mut v = Volume::mount(crashing).unwrap();
            let mut file = new_file(&mut v, b"PAGE.SYS");
            let before = crashing.written();
            set_size_with(&mut v, &mut file, 250 * 512, fill).unwrap();
            // Clusters 3..=252 span FAT sectors 0 and 1; then the directory entry.
            let zeros = if fill == Fill::Zeros { 250 } else { 0 };
            assert_eq!(crashing.written() - before, 2 + 1 + zeros, "{fill:?}");
            let data = contents(&mut v, b"PAGE.SYS");
            let expected = if fill == Fill::Zeros { 0 } else { 0xAA };
            assert!(data[197 * 512..198 * 512].iter().all(|&b| b == expected));
            let mut after = Volume::mount(crashing.image()).unwrap();
            let entry = lookup(&mut after, b"PAGE.SYS").unwrap();
            assert_eq!(last(&mut after, entry.first_cluster).unwrap(), (252, 250));
        }
    }

    /// A file whose size rounds up past 4 GiB (its last cluster's end) grows without overflowing:
    /// the volume has not the room, so STATUS_DISK_FULL, nothing taken.
    #[test]
    fn a_growth_near_4_gib_does_not_overflow() {
        let mut crafted = Crafted::full(4);
        crafted
            .directory(
                2,
                &[crate::fixtures::record(
                    b"HUGE    BIN",
                    0x20,
                    3,
                    0xFFFF_FE01,
                )],
            )
            .chain(&[3]);
        let mut v = Volume::mount(crafted.writable()).unwrap();
        let mut file = lookup(&mut v, b"HUGE.BIN").unwrap();
        let free = free_clusters(&mut v);
        assert_eq!(set_size(&mut v, &mut file, u32::MAX), Err(STATUS_DISK_FULL));
        assert_eq!(
            write_at(&mut v, &mut file, 0xFFFF_FFF0, &[1; 15]),
            Err(STATUS_DISK_FULL)
        );
        assert_eq!(free_clusters(&mut v), free);
        assert_eq!(file.size, 0xFFFF_FE01);
    }
}
