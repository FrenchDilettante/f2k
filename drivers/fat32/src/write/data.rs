//! File data and sizes: a write at an offset, growing the file's chain as it needs (a gap before
//! the offset reads as zeros), and a size set — a shrink freeing the clusters past the new end, a
//! growth adding zeros.

use ddk::status::{NtStatus, STATUS_DISK_FULL, STATUS_FILE_CORRUPT_ERROR};

use super::allocate::{free_chain, reserve, Fill, Growth};
use super::entries::update_entry;
use super::{cluster_bytes, next, nth, ZEROS};
use crate::lookup::File;
use crate::volume::Volume;

/// Write `data` at byte `offset` of `file`, whose chain covers the span, along its runs: the
/// clusters that lie one after another on the disk are one run, its whole sectors written in one
/// device request; a partly covered sector is read (through the volume's cache), patched and
/// written back.
fn write_span(volume: &mut Volume, file: &File, offset: u32, data: &[u8]) -> Result<(), NtStatus> {
    let size = cluster_bytes(volume);
    let mut cluster = nth(volume, file.first_cluster, offset / size)?;
    let mut position = offset;
    let mut done = 0;
    // The run gathered so far: its first sector, the offset in it, and where it starts in `data`;
    // it ends at `done`.
    let mut run: Option<(u64, usize, usize)> = None;
    while done < data.len() {
        let within = (position % size) as usize;
        let take = (size as usize - within).min(data.len() - done);
        let lba = volume.layout().cluster_lba(cluster);
        match run {
            Some((first, start, from))
                if within == 0 && first * 512 + (start + done - from) as u64 == lba * 512 => {}
            _ => {
                if let Some((first, start, from)) = run {
                    write_run(volume, first, start, &data[from..done])?;
                }
                run = Some((lba, within, done));
            }
        }
        done += take;
        position += take as u32;
        if done < data.len() {
            cluster = next(volume, cluster)?.ok_or(STATUS_FILE_CORRUPT_ERROR)?;
        }
    }
    match run {
        Some((first, start, from)) => write_run(volume, first, start, &data[from..]),
        None => Ok(()),
    }
}

/// Write `data` from byte `start` of the consecutive sectors at `lba`: the whole sectors in one
/// device request, a partly covered one read, patched and written back.
fn write_run(volume: &mut Volume, lba: u64, start: usize, data: &[u8]) -> Result<(), NtStatus> {
    let mut at = start;
    let mut done = 0;
    while done < data.len() {
        let sector = lba + (at / 512) as u64;
        let within = at % 512;
        let remaining = data.len() - done;
        let take = if within == 0 && remaining >= 512 {
            let whole = remaining / 512 * 512;
            volume.write_sectors(sector, &data[done..done + whole])?;
            whole
        } else {
            let take = (512 - within).min(remaining);
            let mut bytes = [0u8; 512];
            volume.read_sector(sector, &mut bytes)?;
            bytes[within..within + take].copy_from_slice(&data[done..done + take]);
            volume.write_sector(sector, &bytes)?;
            take
        };
        done += take;
        at += take;
    }
    Ok(())
}

/// Zero `file`'s bytes `[from, to)` within its chain.
fn zero_span(volume: &mut Volume, file: &File, from: u32, to: u32) -> Result<(), NtStatus> {
    let mut at = from;
    while at < to {
        let take = (to - at).min(ZEROS.len() as u32);
        write_span(volume, file, at, &ZEROS[..take as usize])?;
        at += take;
    }
    Ok(())
}

/// Grow `file` to `size`: its chain extended (fresh clusters are zeros), and the bytes past the old
/// end in its old last cluster zeroed, up to `written` — a write's start, whose bytes from there on
/// it writes itself (the size, for a growth that writes nothing). All of it or, on a failure, none:
/// the clusters added are given back. The clusters added, for a caller whose later step fails to
/// give back. With [`Fill::Unwritten`] nothing is zeroed.
fn grow(
    volume: &mut Volume,
    file: &mut File,
    size: u32,
    fill: Fill,
    written: u32,
) -> Result<Option<Growth>, NtStatus> {
    // What the old chain covers, in u64: a size near 4 GiB rounds up past u32.
    let had = if file.first_cluster == 0 {
        0
    } else {
        let cluster = u64::from(cluster_bytes(volume));
        u64::from(file.size).div_ceil(cluster) * cluster
    };
    let before = file.first_cluster;
    let growth = reserve(volume, file, size, fill)?;
    let zero_to = match fill {
        Fill::Zeros => u64::from(size).min(had).min(u64::from(written)) as u32,
        Fill::Unwritten => file.size,
    };
    if let Err(status) = zero_span(volume, file, file.size, zero_to) {
        if let Some(growth) = growth {
            let _ = growth.give_back(volume);
        }
        file.first_cluster = before;
        return Err(status);
    }
    file.size = size;
    Ok(growth)
}

/// Write `data` at byte `offset` of `file` (a file), growing it as the write needs (a gap before
/// the offset reads as zeros), and record its entry. A failure gives back the clusters the write
/// added and leaves `file` as it was: the caller does not keep it, so clusters it alone named
/// would be lost.
pub fn write_at(
    volume: &mut Volume,
    file: &mut File,
    offset: u32,
    data: &[u8],
) -> Result<(), NtStatus> {
    if data.is_empty() {
        return Ok(());
    }
    let end = offset
        .checked_add(data.len() as u32)
        .ok_or(STATUS_DISK_FULL)?;
    let before = *file;
    let growth = if end > file.size {
        grow(volume, file, end, Fill::Zeros, offset)?
    } else {
        None
    };
    let written = write_span(volume, file, offset, data).and_then(|()| update_entry(volume, file));
    if let Err(status) = written {
        if let Some(growth) = growth {
            let _ = growth.give_back(volume);
        }
        *file = before;
        return Err(status);
    }
    Ok(())
}

/// Set `file`'s size: a shrink frees the clusters past the new end, a growth adds zeros. Records
/// its entry — a shrink before it trims the chain, so a crash in between leaves clusters past the
/// size (lost to chkdsk), never a size past the chain's end. A growth whose entry cannot be
/// recorded gives its clusters back and leaves `file` as it was.
pub fn set_size(volume: &mut Volume, file: &mut File, size: u32) -> Result<(), NtStatus> {
    set_size_with(volume, file, size, Fill::Zeros)
}

/// [`set_size`], a growth's new bytes holding what `fill` says.
pub fn set_size_with(
    volume: &mut Volume,
    file: &mut File,
    size: u32,
    fill: Fill,
) -> Result<(), NtStatus> {
    if size >= file.size {
        let before = *file;
        let growth = if size > file.size {
            grow(volume, file, size, fill, size)?
        } else {
            None
        };
        if let Err(status) = update_entry(volume, file) {
            if let Some(growth) = growth {
                let _ = growth.give_back(volume);
            }
            *file = before;
            return Err(status);
        }
        return Ok(());
    }
    let needed = size.div_ceil(cluster_bytes(volume));
    let first = file.first_cluster;
    // The tail is found before anything changes: a broken chain fails the call untouched.
    let tail = if needed == 0 {
        None
    } else {
        Some(nth(volume, first, needed - 1)?)
    };
    file.size = size;
    if tail.is_none() {
        file.first_cluster = 0;
    }
    update_entry(volume, file)?;
    match tail {
        None => free_chain(volume, first),
        Some(tail) => match next(volume, tail)? {
            Some(rest) => {
                volume.set_fat_entry(tail, END_OF_CHAIN)?;
                free_chain(volume, rest)
            }
            None => Ok(()),
        },
    }
}

/// The value that ends a chain.
const END_OF_CHAIN: u32 = 0x0FFF_FFFF;

#[cfg(test)]
mod tests {
    use super::super::tests::{contents, new_file, volume};
    use super::*;
    use crate::fat::FatEntry;
    use crate::fixtures::{file_bytes, Crafted, Crashing};
    use crate::lookup::lookup;
    use crate::write::set_size;

    /// A file written in pieces across clusters reads back; its entry records the size.
    #[test]
    fn writes_grow_a_file_across_clusters() {
        let mut v = volume(40);
        let mut file = new_file(&mut v, b"DATA.BIN");
        let bytes = file_bytes(5000);
        for (i, piece) in bytes.chunks(777).enumerate() {
            write_at(&mut v, &mut file, (i * 777) as u32, piece).unwrap();
        }
        assert_eq!(lookup(&mut v, b"DATA.BIN").unwrap().size, 5000);
        assert_eq!(contents(&mut v, b"DATA.BIN"), bytes);
    }

    /// A write past the end leaves zeros in the gap, even where a truncation left old bytes.
    #[test]
    fn gaps_and_regrowth_read_as_zeros() {
        let mut v = volume(40);
        let mut file = new_file(&mut v, b"GAP.BIN");
        write_at(&mut v, &mut file, 0, &[0xAA; 1500]).unwrap();
        set_size(&mut v, &mut file, 100).unwrap();
        set_size(&mut v, &mut file, 1400).unwrap();
        write_at(&mut v, &mut file, 3000, b"far").unwrap();
        let data = contents(&mut v, b"GAP.BIN");
        assert_eq!(data.len(), 3003);
        assert!(data[..100].iter().all(|&b| b == 0xAA));
        assert!(data[100..3000].iter().all(|&b| b == 0));
        assert_eq!(&data[3000..], b"far");
    }

    /// Truncation to zero frees the chain; the clusters come back for the next file.
    #[test]
    fn truncation_frees_clusters() {
        let mut v = volume(12);
        let mut file = new_file(&mut v, b"BIG.BIN");
        write_at(&mut v, &mut file, 0, &file_bytes(4000)).unwrap();
        let first = file.first_cluster;
        set_size(&mut v, &mut file, 0).unwrap();
        assert_eq!(file.first_cluster, 0);
        assert_eq!(v.fat_entry(first).unwrap(), FatEntry::Free);
        v.set_next_free(2);
        let mut other = new_file(&mut v, b"NEXT.BIN");
        write_at(&mut v, &mut other, 0, b"x").unwrap();
        assert_eq!(other.first_cluster, first);
    }

    /// A shrink records the smaller size before it frees the clusters past it: a crash after any
    /// of its writes leaves an entry whose size its chain covers (otherwise the chain would be
    /// trimmed first, leaving a size past the chain's end).
    #[test]
    fn a_shrink_records_the_size_before_trimming() {
        for budget in 0.. {
            let crashing = Crashing::over(Crafted::new(1, 20).writable());
            let mut v = Volume::mount(crashing).unwrap();
            let mut file = new_file(&mut v, b"SHRINK.BIN");
            write_at(&mut v, &mut file, 0, &file_bytes(5 * 512)).unwrap();
            crashing.crash_after(budget);
            set_size(&mut v, &mut file, 512).unwrap();
            let mut after = Volume::mount(crashing.image()).unwrap();
            let entry = lookup(&mut after, b"SHRINK.BIN").unwrap();
            let (_, chain) = super::super::last(&mut after, entry.first_cluster).unwrap();
            let size = entry.size;
            assert!(
                size <= chain * 512,
                "after {budget} writes: size {size} over {chain} clusters"
            );
            if crashing.dropped() == 0 {
                assert_eq!((entry.size, chain), (512, 1));
                break;
            }
        }
    }
}
