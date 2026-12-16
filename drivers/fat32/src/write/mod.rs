//! Writes: cluster allocation, file data and sizes, and directory entries — creating (with long
//! names), updating, removing and renaming them, and directories themselves.
//!
//! Every FAT change goes to all the FAT copies (see [`Volume::set_fat_entry`]); a growth batches
//! its changes, each FAT sector written once. A cluster is zeroed when it is allocated, so a file's
//! growth reads as zeros, and so does a new directory's tail (its records are end markers). A file
//! that grows past its old end has the bytes between zeroed too: the old last cluster may still
//! hold what a truncation left there. The paging file alone grows with [`Fill::Unwritten`]: its
//! contents never matter, so nothing is zeroed.
//!
//! An entry is named as Windows 2000 names it on FAT: a name that is a valid 8.3 name is its own
//! 8.3 name, upper-cased — with no long name when its base and its extension are each in one case
//! (a lower-case one marked by the NT case bits), and with a long name holding the case when a part
//! mixes cases (or has a lower-case letter outside ASCII, which the case bits do not restore); any
//! other name gets long-name records and a generated 8.3 alias — the name upper-cased, spaces and
//! extra dots dropped, invalid bytes as `_`, the base cut to six bytes and `~N` appended, the
//! extension cut to three, with the lowest N no other entry of the directory uses. Both are stored
//! in code page 437 (see [`crate::path`]): a name is a valid 8.3 one only when 437 holds each of
//! its characters, and an alias takes a character's best fit, or `_` when 437 has none.
//!
//! The group's pieces: allocation and chain growth ([`allocate`]), file data and sizes ([`data`]),
//! and the directory records ([`entries`]); the chain helpers they share live here.

mod allocate;
mod data;
mod entries;

pub use allocate::*;
pub use data::*;
use ddk::status::{NtStatus, STATUS_FILE_CORRUPT_ERROR};
pub use entries::*;

use super::fat::FatEntry;
use super::lookup::LookupError;
use super::volume::Volume;

/// The bytes in a cluster.
fn cluster_bytes(volume: &Volume) -> u32 {
    volume.layout().sectors_per_cluster * 512
}

/// Any lookup failure is corruption, as the write side reads it.
fn corrupt(_: LookupError) -> NtStatus {
    STATUS_FILE_CORRUPT_ERROR
}

/// The cluster after `cluster` in its chain, or none at its end; anything else is corruption.
fn next(volume: &mut Volume, cluster: u32) -> Result<Option<u32>, NtStatus> {
    if !volume.layout().is_data_cluster(cluster) {
        return Err(STATUS_FILE_CORRUPT_ERROR);
    }
    match volume.fat_entry(cluster)? {
        FatEntry::Next(next) => Ok(Some(next)),
        FatEntry::EndOfChain => Ok(None),
        _ => Err(STATUS_FILE_CORRUPT_ERROR),
    }
}

/// The chain's `n`th cluster (0: the first).
fn nth(volume: &mut Volume, first: u32, n: u32) -> Result<u32, NtStatus> {
    let mut cluster = first;
    for _ in 0..n {
        cluster = next(volume, cluster)?.ok_or(STATUS_FILE_CORRUPT_ERROR)?;
    }
    if !volume.layout().is_data_cluster(cluster) {
        return Err(STATUS_FILE_CORRUPT_ERROR);
    }
    Ok(cluster)
}

/// The chain's last cluster and its length in clusters.
fn last(volume: &mut Volume, first: u32) -> Result<(u32, u32), NtStatus> {
    let mut cluster = first;
    let mut count = 1;
    for _ in 0..volume.layout().cluster_count {
        match next(volume, cluster)? {
            Some(following) => {
                cluster = following;
                count += 1;
            }
            None => return Ok((cluster, count)),
        }
    }
    Err(STATUS_FILE_CORRUPT_ERROR)
}

/// Zeros for the zeroing writes, a page at a time.
static ZEROS: [u8; 4096] = [0; 4096];

#[cfg(test)]
pub(crate) mod tests {
    use crate::dir::walk;
    use crate::fat::FatEntry;
    use crate::fixtures::Crafted;
    use crate::lookup::{lookup, root, File};
    use crate::read::read_at;
    use crate::volume::Volume;

    pub(crate) fn volume(clusters: usize) -> Volume {
        Volume::mount(Crafted::new(1, clusters).writable()).unwrap()
    }

    pub(crate) fn new_file(volume: &mut Volume, name: &[u8]) -> File {
        let parent = root(volume).first_cluster;
        let mut file = File::plain(0, 0, false);
        file.attributes = 0x20;
        super::create_entry(volume, parent, name, &mut file).unwrap();
        file
    }

    pub(crate) fn contents(volume: &mut Volume, path: &[u8]) -> Vec<u8> {
        let file = lookup(volume, path).unwrap();
        let mut out = vec![0u8; file.size as usize];
        read_at(volume, &file, 0, &mut out).unwrap();
        out
    }

    pub(crate) fn free_clusters(volume: &mut Volume) -> u32 {
        let max = volume.layout().max_cluster();
        (2..=max)
            .filter(|&cluster| volume.fat_entry(cluster) == Ok(FatEntry::Free))
            .count() as u32
    }

    /// The names a listing shows for the root's entries: the long (or case-applied) name and the
    /// 8.3 name as stored.
    pub(crate) fn listing(volume: &mut Volume) -> Vec<(String, String)> {
        let mut seen = Vec::new();
        let root_cluster = root(volume).first_cluster;
        walk(volume, root_cluster, |listed| {
            let (mut name, mut short) = ([0u8; 255], [0u8; 12]);
            let (n, s) = (listed.name(&mut name), listed.short_name(&mut short));
            seen.push((
                String::from_utf8_lossy(&name[..n]).into_owned(),
                String::from_utf8_lossy(&short[..s]).into_owned(),
            ));
            true
        })
        .unwrap();
        seen
    }

    /// The entries of the directory starting at `cluster`, but its dot records: each one's name
    /// and first cluster.
    pub(crate) fn entries(volume: &mut Volume, cluster: u32) -> Vec<(String, u32)> {
        let mut seen = Vec::new();
        walk(volume, cluster, |listed| {
            if !listed.dot {
                let mut name = [0u8; 255];
                let n = listed.name(&mut name);
                seen.push((
                    String::from_utf8_lossy(&name[..n]).into_owned(),
                    listed.entry.first_cluster,
                ));
            }
            true
        })
        .unwrap();
        seen
    }

    /// Every entry of the tree beneath the directory starting at `cluster`, each with its path and
    /// first cluster; panics on two entries sharing a first cluster (a cross-link).
    pub(crate) fn tree(volume: &mut Volume, cluster: u32) -> Vec<(String, u32)> {
        let mut all = Vec::new();
        let mut pending = vec![(String::new(), cluster)];
        while let Some((path, cluster)) = pending.pop() {
            for (name, first) in entries(volume, cluster) {
                let path = format!("{path}\\{name}");
                if lookup(volume, path[1..].as_bytes()).unwrap().directory {
                    pending.push((path.clone(), first));
                }
                all.push((path, first));
            }
        }
        let mut clusters: Vec<u32> = all.iter().map(|&(_, c)| c).filter(|&c| c != 0).collect();
        clusters.sort();
        let count = clusters.len();
        clusters.dedup();
        assert_eq!(clusters.len(), count, "two entries share clusters: {all:?}");
        all.sort();
        all
    }

    /// A file of `bytes` named `name` in the directory starting at `parent`.
    pub(crate) fn file_in(volume: &mut Volume, parent: u32, name: &[u8], bytes: &[u8]) -> File {
        let mut file = File::plain(0, 0, false);
        file.attributes = 0x20;
        super::create_entry(volume, parent, name, &mut file).unwrap();
        super::write_at(volume, &mut file, 0, bytes).unwrap();
        file
    }

    pub(crate) fn stored_index(volume: &mut Volume, name: &[u8]) -> u32 {
        lookup(volume, name).unwrap().index
    }
}
