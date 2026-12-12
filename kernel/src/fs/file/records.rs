// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The open files' shared records (NT's FCBs) and the share check over them.

use super::ranges::RangeLock;
use super::{ACCESS_DELETE, ACCESS_READ, ACCESS_WRITE, FILE_RECORDS, RANGE_LOCKS, SHARE_ALL};
use crate::fs::fat32::lookup::File;
#[cfg(target_arch = "x86")]
use crate::level::{self, High, LevelCell};

/// An open file's record, as the file objects of its opens name it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileRecordId(pub(super) u16);

#[cfg(test)]
impl FileRecordId {
    /// The record at `index`, for the object manager's tests, which make file objects without
    /// records.
    pub(crate) const fn at(index: u16) -> Self {
        FileRecordId(index)
    }
}

/// NT's SHARE_ACCESS: how many opens take part in the share check, how many of them read, write
/// and delete, and how many share each.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ShareAccess {
    opens: u16,
    readers: u16,
    writers: u16,
    deleters: u16,
    shared_read: u16,
    shared_write: u16,
    shared_delete: u16,
}

impl ShareAccess {
    /// Whether an open asking `access` and allowing `share` is compatible with the opens in place
    /// (IoCheckShareAccess). An open asking none of the three neither checks nor counts.
    pub fn allows(&self, access: u8, share: u8) -> bool {
        let (read, write, delete) = (
            access & ACCESS_READ != 0,
            access & ACCESS_WRITE != 0,
            access & ACCESS_DELETE != 0,
        );
        if !(read || write || delete) {
            return true;
        }
        let (shares_read, shares_write, shares_delete) = (
            share & ACCESS_READ != 0,
            share & ACCESS_WRITE != 0,
            share & ACCESS_DELETE != 0,
        );
        !((read && self.shared_read < self.opens)
            || (write && self.shared_write < self.opens)
            || (delete && self.shared_delete < self.opens)
            || (self.readers != 0 && !shares_read)
            || (self.writers != 0 && !shares_write)
            || (self.deleters != 0 && !shares_delete))
    }

    /// Count an open asking `access` and allowing `share` (IoUpdateShareAccess / IoSetShareAccess).
    pub fn add(&mut self, access: u8, share: u8) {
        self.adjust(access, share, true);
    }

    /// Uncount it (IoRemoveShareAccess).
    pub fn remove(&mut self, access: u8, share: u8) {
        self.adjust(access, share, false);
    }

    fn adjust(&mut self, access: u8, share: u8, add: bool) {
        if access & SHARE_ALL == 0 {
            return;
        }
        let step = |count: &mut u16, on: bool| {
            if on {
                *count = if add { *count + 1 } else { *count - 1 };
            }
        };
        step(&mut self.opens, true);
        step(&mut self.readers, access & ACCESS_READ != 0);
        step(&mut self.writers, access & ACCESS_WRITE != 0);
        step(&mut self.deleters, access & ACCESS_DELETE != 0);
        step(&mut self.shared_read, share & ACCESS_READ != 0);
        step(&mut self.shared_write, share & ACCESS_WRITE != 0);
        step(&mut self.shared_delete, share & ACCESS_DELETE != 0);
    }
}

/// One open file's shared record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileRecord {
    /// The file's entry as it stands: every write, resize, rename and attribute change through any
    /// open (or by path) updates it.
    pub file: File,
    share: ShareAccess,
    /// How many opens have not been cleaned up (their last handle is still open).
    cleanups: u16,
    /// How many file objects reference the record.
    references: u16,
    /// Whether the file goes with its last cleanup.
    delete_pending: bool,
    /// How many mappings of the file exist (each of its segments holds its file object).
    pub user_mapped: u16,
    /// The file's image and data segments, which its image and its data sections share (NT's
    /// section object pointers): none, or a stale id, until a section of the kind makes one.
    pub image: Option<crate::ob::SegmentId>,
    pub data: Option<crate::ob::SegmentId>,
    /// Whether the system holds the file open for itself (the paging file; FastFat's
    /// FCB_STATE_SYSTEM_FILE): every other open is refused, and the record outlives every process.
    system: bool,
}

/// Why an open found no record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenError {
    /// An open of the same file excludes it (ERROR_SHARING_VIOLATION).
    Sharing,
    /// The file is being deleted: it goes with its last open's cleanup (ERROR_ACCESS_DENIED).
    DeletePending,
    /// The system holds the file open for itself (ERROR_ACCESS_DENIED).
    System,
    /// Every record or object is taken.
    Full,
}

/// Whether `a` and `b` are the same entry (its directory and its record index there; a file's
/// first cluster changes as it is written).
pub fn same_entry(a: &File, b: &File) -> bool {
    a.parent_cluster == b.parent_cluster && a.index == b.index
}

/// The open files' records, and their byte-range locks.
pub struct FileRecords {
    records: [Option<FileRecord>; FILE_RECORDS],
    pub(super) locks: [Option<RangeLock>; RANGE_LOCKS],
}

impl FileRecords {
    /// No file open: a constant, so the kernel's records are built at compile time.
    pub const fn empty() -> Self {
        FileRecords {
            records: [None; FILE_RECORDS],
            locks: [None; RANGE_LOCKS],
        }
    }

    /// The record of the entry `file` names, if it is open.
    pub fn find(&self, file: &File) -> Option<FileRecordId> {
        self.records
            .iter()
            .position(|record| record.is_some_and(|record| same_entry(&record.file, file)))
            .map(|index| FileRecordId(index as u16))
    }

    /// Whether an open of the directory starting at `cluster` asking `access` and allowing `share`
    /// passes the share check of the opens in place (IoCheckShareAccess, nothing counted); one no
    /// open holds passes. A directory's first cluster is its identity: it never moves.
    pub fn directory_allows(&self, cluster: u32, access: u8, share: u8) -> bool {
        self.records
            .iter()
            .flatten()
            .filter(|record| record.file.directory && record.file.first_cluster == cluster)
            .all(|record| record.share.allows(access, share))
    }

    /// The entry `file` names as its record holds it, when it is open (the current copy); else
    /// `file` itself.
    pub fn current(&self, file: File) -> File {
        self.find(&file)
            .map_or(file, |record| self.get(record).file)
    }

    /// [`FileRecords::open_implying`] with nothing implied (the tests' shorthand).
    #[cfg(test)]
    pub fn open(&mut self, file: File, access: u8, share: u8) -> Result<FileRecordId, OpenError> {
        self.open_implying(file, access, 0, share)
    }

    /// Open the entry `file` names for `access`, allowing `share`: its record (made when the file
    /// is not open yet), counted for one more open. Refused while a delete is pending, when an open
    /// in place excludes it, or when every record is taken. The share check also counts `implied`,
    /// the access an open's disposition uses beyond what it asks — an overwrite writes and a
    /// supersede deletes (FastFat adds FILE_WRITE_DATA or DELETE to the access it checks), so
    /// neither cuts a file another open excludes writers or deleters from — but the open is
    /// counted for `access` alone.
    pub fn open_implying(
        &mut self,
        file: File,
        access: u8,
        implied: u8,
        share: u8,
    ) -> Result<FileRecordId, OpenError> {
        let index = match self.find(&file) {
            Some(FileRecordId(index)) => {
                let record = self.records[index as usize].as_ref().expect("found");
                if record.system {
                    return Err(OpenError::System);
                }
                if record.delete_pending {
                    return Err(OpenError::DeletePending);
                }
                if !record.share.allows(access | implied, share) {
                    return Err(OpenError::Sharing);
                }
                index
            }
            None => {
                let index = self
                    .records
                    .iter()
                    .position(Option::is_none)
                    .ok_or(OpenError::Full)? as u16;
                self.records[index as usize] = Some(FileRecord {
                    file,
                    share: ShareAccess::default(),
                    cleanups: 0,
                    references: 0,
                    delete_pending: false,
                    user_mapped: 0,
                    image: None,
                    data: None,
                    system: false,
                });
                index
            }
        };
        let record = self.records[index as usize].as_mut().expect("just taken");
        record.share.add(access, share);
        record.cleanups += 1;
        record.references += 1;
        Ok(FileRecordId(index))
    }

    /// The system's own open of the entry `file` names, for `access` and sharing nothing (the
    /// memory manager's open of a paging file, IoCreateFile with SL_OPEN_PAGING_FILE):
    /// share-checked as any open, then the record is the system's for good — every later open of
    /// the file is refused ([`OpenError::System`], FastFat's check of FCB_STATE_SYSTEM_FILE ahead
    /// of the share check) and the quiescent sweep keeps it. No file object stands for the open:
    /// the kernel holds it through the record alone.
    pub fn open_system(&mut self, file: File, access: u8) -> Result<FileRecordId, OpenError> {
        let record = self.open_implying(file, access, 0, 0)?;
        self.get_mut(record).system = true;
        Ok(record)
    }

    /// Whether the open file `record` is held by the system for itself ([`Self::open_system`]).
    pub fn is_system(&self, record: FileRecordId) -> bool {
        self.get(record).system
    }

    /// The record `record` (a live object names it).
    pub fn get(&self, record: FileRecordId) -> &FileRecord {
        self.records[record.0 as usize]
            .as_ref()
            .expect("an open names a live record")
    }

    /// The record `record`, mutably.
    pub fn get_mut(&mut self, record: FileRecordId) -> &mut FileRecord {
        self.records[record.0 as usize]
            .as_mut()
            .expect("an open names a live record")
    }

    /// The entry `old` named changed into `new` (a change made by path, or a rename): an open
    /// record of it follows.
    pub fn refresh(&mut self, old: &File, new: &File) {
        if let Some(record) = self.find(old) {
            self.get_mut(record).file = *new;
        }
    }

    /// Set or clear the pending delete of the open file `record` (FileDispositionInformation): it
    /// goes with its last open's cleanup.
    pub fn set_delete_pending(&mut self, record: FileRecordId, pending: bool) {
        self.get_mut(record).delete_pending = pending;
    }

    /// Whether the open file `record` goes with its last cleanup.
    pub fn delete_pending(&self, record: FileRecordId) -> bool {
        self.get(record).delete_pending
    }

    /// An open's last handle closed (its cleanup): its share access goes, its delete-on-close marks
    /// the file delete-pending. Returns the file to delete now: the last cleanup of a
    /// delete-pending file.
    pub fn cleanup(
        &mut self,
        record: FileRecordId,
        access: u8,
        share: u8,
        delete_on_close: bool,
    ) -> Option<File> {
        let record = self.get_mut(record);
        record.share.remove(access, share);
        record.cleanups -= 1;
        record.delete_pending |= delete_on_close;
        (record.cleanups == 0 && record.delete_pending).then_some(record.file)
    }

    /// A reference of the caller's own on the record `record`, taken while it decides on an open
    /// (the FCB FastFat holds across its create): whatever else lets go of the record meanwhile —
    /// the image cache's file object, when the image is purged — it stays, and the same file's.
    /// [`Self::close`] lets go of it.
    pub fn hold(&mut self, record: FileRecordId) {
        self.get_mut(record).references += 1;
    }

    /// An open's last reference went: the record goes with the last one.
    pub fn close(&mut self, record: FileRecordId) {
        let entry = self.get_mut(record);
        entry.references -= 1;
        if entry.references == 0 {
            self.records[record.0 as usize] = None;
        }
    }

    /// Forget every record (at quiescence) but the system's own and those `cached` names (the
    /// segment cache's: a cached segment holds its file open), returning how many others were.
    pub fn clear(&mut self, mut cached: impl FnMut(FileRecordId) -> bool) -> usize {
        let mut leaked = 0;
        for (index, record) in self.records.iter_mut().enumerate() {
            if record.is_some_and(|record| !record.system) && !cached(FileRecordId(index as u16)) {
                *record = None;
                leaked += 1;
            }
        }
        self.locks.fill(None);
        leaked
    }

    /// Whether the record `record` is held by one file object alone, cleaned up and not being
    /// deleted: a cached image's file, its segment's file object the only holder.
    pub fn held_by_one_object(&self, record: FileRecordId) -> bool {
        let record = self.get(record);
        record.references == 1
            && record.cleanups == 0
            && !record.delete_pending
            && record.share == ShareAccess::default()
    }

    /// How many records the processes' opens hold (the system's own not counted).
    pub fn live(&self) -> usize {
        self.records
            .iter()
            .flatten()
            .filter(|record| !record.system)
            .count()
    }
}

/// The kernel's file records (Windows 2000's FCB table).
///
/// No interrupt and no DPC reaches them: their callers are system services and the idle thread's
/// reap, which run with interrupts masked. Each step is short: a record copied out, written back or
/// counted, never across a wait (a disk read, the volume's lock, a file object's lock), a copy of
/// caller memory or other high-level state. A change that spans a volume I/O is made under the
/// volume's lock, the record read before the I/O and written back after it, each in a step of its
/// own. So the records live at the high level, reached through the bridge: each step masks
/// interrupts for its own length, as its callers have already, which keeps the interrupt exposure
/// as it was, and a step reaching the records from inside another's borrow is refused. Another
/// processor is kept out by the cell's spin lock, which each step takes with its raise (the
/// level cells' raise + lock): one step at a time across every processor, and a step's shortness
/// bounds how long another spins for it.
// Note: Windows 2000 keeps the FCB table under the volume's lock (the VCB's ERESOURCE), a
// passive-level lock. That is the faithful protection, to adopt together with the object
// directory's lock.
#[cfg(target_arch = "x86")]
static RECORDS: LevelCell<High, FileRecords> = LevelCell::new(FileRecords::empty());

/// Run `step` on the kernel's file records (see [`RECORDS`]), through the bridge to the high level.
///
/// # Panics
///
/// The processor is already at the high level: `step`, or code it calls, reaching the records
/// again from inside its own borrow, or the caller holding other high-level state.
#[cfg(target_arch = "x86")]
pub fn with_records<R>(step: impl FnOnce(&mut FileRecords) -> R) -> R {
    level::raised::<High, _>(|high| step(&mut RECORDS.get(high)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: u32) -> File {
        File::plain(3, size, false)
    }

    fn entry(index: u32) -> File {
        let mut file = File::plain(3, 10, false);
        file.index = index;
        file
    }

    /// A rename's target directory open (writing, sharing reads and writes) against the
    /// directory's opens: refused by MoveFileEx's own open of a directory moved into itself (it
    /// deletes, sharing reads and writes: the fswrite capture's moveinto block,
    /// ERROR_SHARING_VIOLATION) and by an open sharing only reads; passed by one sharing reads and
    /// writes, by an open of another directory and by one asking for none of the three accesses
    /// (the current directory's).
    #[test]
    fn a_rename_s_target_directory_open_is_share_checked() {
        let directory = |cluster| {
            let mut file = File::plain(cluster, 0, true);
            file.parent_cluster = 2;
            file.index = cluster;
            file
        };
        let allows = |records: &FileRecords, cluster| {
            records.directory_allows(cluster, ACCESS_WRITE, ACCESS_READ | ACCESS_WRITE)
        };
        let mut records = FileRecords::empty();
        assert!(allows(&records, 7), "a directory no one holds open");
        records.open(directory(8), 0, 0).unwrap();
        assert!(allows(&records, 8), "an open asking none of the three");
        let mover = records
            .open(directory(7), ACCESS_DELETE, ACCESS_READ | ACCESS_WRITE)
            .unwrap();
        assert!(!allows(&records, 7), "the directory's own move's open");
        assert!(allows(&records, 9), "another directory");
        records.cleanup(mover, ACCESS_DELETE, ACCESS_READ | ACCESS_WRITE, false);
        records.close(mover);
        assert!(allows(&records, 7), "once it is closed");
        records
            .open(directory(9), ACCESS_READ, ACCESS_READ)
            .unwrap();
        assert!(!allows(&records, 9), "an open sharing only reads");
        records
            .open(directory(10), ACCESS_READ, ACCESS_READ | ACCESS_WRITE)
            .unwrap();
        assert!(allows(&records, 10), "an open sharing reads and writes");
    }

    /// The share check: an open without sharing excludes any second open that reads, writes or
    /// deletes, and a second open that shares nothing is excluded by any first; reads that share
    /// reads coexist; other entries are never consulted.
    #[test]
    fn opens_respect_each_others_sharing() {
        let mut records = FileRecords::empty();
        let first = records.open(entry(1), ACCESS_READ, 0).unwrap();
        assert_eq!(
            records.open(entry(1), ACCESS_READ, SHARE_ALL),
            Err(OpenError::Sharing)
        );
        assert!(records.cleanup(first, ACCESS_READ, 0, false).is_none());
        records.close(first);
        let reader = records.open(entry(1), ACCESS_READ, ACCESS_READ).unwrap();
        assert_eq!(
            records.open(entry(1), ACCESS_READ, ACCESS_READ),
            Ok(reader),
            "one record"
        );
        assert_eq!(
            records.open(entry(1), ACCESS_READ, 0),
            Err(OpenError::Sharing),
            "exclusive"
        );
        assert_eq!(
            records.open(entry(1), ACCESS_WRITE, SHARE_ALL),
            Err(OpenError::Sharing),
            "not shared"
        );
        assert!(
            records.open(entry(9), ACCESS_READ, 0).is_ok(),
            "another entry"
        );
    }

    /// CopyFileA onto the source's own entry under another spelling. The target's open (for
    /// writing and delete, sharing nothing) finds the source's record — the same entry, however
    /// its lookup filled the rest — and is refused by the source's open (reading, sharing reads)
    /// before the overwrite can cut the file: ERROR_SHARING_VIOLATION.
    #[test]
    fn a_copy_onto_its_own_source_is_a_sharing_violation() {
        let mut records = FileRecords::empty();
        let source = records.open(entry(1), ACCESS_READ, ACCESS_READ).unwrap();
        let mut spelled = entry(1);
        spelled.size = 0;
        assert_eq!(records.find(&spelled), Some(source), "the same entry");
        assert_eq!(
            records.open(spelled, ACCESS_WRITE | ACCESS_DELETE, 0),
            Err(OpenError::Sharing)
        );
    }

    /// An overwrite or a supersede is share-checked for the write or the delete it implies, not
    /// only for the access it asks: an open sharing reads alone refuses an overwrite that asks
    /// reading. The implied access is not counted: a later reader sharing reads alone still opens.
    #[test]
    fn an_overwrite_is_checked_for_the_access_it_implies() {
        let mut records = FileRecords::empty();
        let reader = records.open(entry(1), ACCESS_READ, ACCESS_READ).unwrap();
        for implied in [ACCESS_WRITE, ACCESS_DELETE] {
            assert_eq!(
                records.open_implying(entry(1), ACCESS_READ, implied, SHARE_ALL),
                Err(OpenError::Sharing)
            );
        }
        let shares = records.open(entry(2), ACCESS_READ, SHARE_ALL).unwrap();
        let overwriter = records
            .open_implying(entry(2), ACCESS_READ, ACCESS_WRITE, SHARE_ALL)
            .unwrap();
        assert_eq!(overwriter, shares);
        assert_eq!(
            records.open(entry(2), ACCESS_READ, ACCESS_READ),
            Ok(shares),
            "the implied write is not counted"
        );
        assert_eq!(records.open(entry(1), ACCESS_READ, ACCESS_READ), Ok(reader));
    }

    /// An open asking no data access (attributes only) neither checks nor counts, whichever
    /// comes first.
    #[test]
    fn opens_without_data_access_take_no_part() {
        let mut records = FileRecords::empty();
        let reader = records.open(entry(1), ACCESS_READ, 0).unwrap();
        assert_eq!(
            records.open(entry(1), 0, 0),
            Ok(reader),
            "an attributes open beside an exclusive one"
        );
        let mut other = FileRecords::empty();
        other.open(entry(1), 0, 0).unwrap();
        assert!(
            other.open(entry(1), ACCESS_READ | ACCESS_WRITE, 0).is_ok(),
            "and before one"
        );
    }

    /// IoCheckShareAccess both ways: a new open must share what existing opens use, and must use
    /// only what they all share.
    #[test]
    fn the_share_check_runs_both_ways() {
        let mut access = ShareAccess::default();
        access.add(ACCESS_READ, ACCESS_READ | ACCESS_WRITE);
        assert!(
            access.allows(ACCESS_WRITE, ACCESS_READ),
            "a writer sharing the reader's read"
        );
        assert!(
            !access.allows(ACCESS_WRITE, ACCESS_WRITE),
            "but not sharing read"
        );
        assert!(
            !access.allows(ACCESS_DELETE, SHARE_ALL),
            "delete is not shared"
        );
        access.add(ACCESS_WRITE, ACCESS_READ);
        assert!(
            !access.allows(ACCESS_WRITE, SHARE_ALL),
            "the writer does not share writes"
        );
        access.remove(ACCESS_WRITE, ACCESS_READ);
        assert!(access.allows(ACCESS_WRITE, SHARE_ALL));
        access.remove(ACCESS_READ, ACCESS_READ | ACCESS_WRITE);
        assert_eq!(access, ShareAccess::default());
    }

    /// The system's own open (the paging file's): every other open of the file is refused, an
    /// attributes-only one, a delete and an overwrite included, as FastFat refuses a system file.
    #[test]
    fn the_systems_open_refuses_every_other() {
        let mut records = FileRecords::empty();
        let held = records
            .open_system(entry(1), ACCESS_READ | ACCESS_WRITE)
            .unwrap();
        assert!(records.is_system(held));
        for (access, implied, share) in [
            (ACCESS_READ, 0, SHARE_ALL),
            (ACCESS_WRITE, 0, SHARE_ALL),
            (ACCESS_DELETE, 0, SHARE_ALL),
            (0, 0, 0),
            (0, ACCESS_WRITE, SHARE_ALL),
        ] {
            assert_eq!(
                records.open_implying(entry(1), access, implied, share),
                Err(OpenError::System),
                "access {access:#x} implied {implied:#x} share {share:#x}"
            );
        }
        assert!(
            records.open(entry(2), ACCESS_READ, 0).is_ok(),
            "another file opens"
        );
        assert_eq!(
            records.get(held).share,
            ShareAccess {
                opens: 1,
                readers: 1,
                writers: 1,
                ..ShareAccess::default()
            },
            "the system reads and writes, sharing nothing"
        );
    }

    /// The system's open is share-checked as any: a file a process holds open is not taken.
    #[test]
    fn the_systems_open_is_share_checked() {
        let mut records = FileRecords::empty();
        let reader = records.open(entry(1), ACCESS_READ, SHARE_ALL).unwrap();
        assert_eq!(
            records.open_system(entry(1), ACCESS_READ | ACCESS_WRITE),
            Err(OpenError::Sharing)
        );
        assert!(!records.is_system(reader), "the refusal marked nothing");
    }

    /// The quiescent sweep keeps the system's open, and counts it as no leak.
    #[test]
    fn the_sweep_keeps_the_systems_open() {
        let mut records = FileRecords::empty();
        let held = records
            .open_system(entry(1), ACCESS_READ | ACCESS_WRITE)
            .unwrap();
        records.open(entry(2), ACCESS_READ, 0).unwrap();
        assert_eq!(records.live(), 1, "the system's open is not a process's");
        assert_eq!(
            records.clear(|_| false),
            1,
            "only the process's open leaked"
        );
        assert_eq!(records.find(&entry(1)), Some(held));
        assert_eq!(records.find(&entry(2)), None);
        assert_eq!(
            records.open(entry(1), 0, SHARE_ALL),
            Err(OpenError::System),
            "still refused"
        );
    }

    /// The quiescent sweep keeps a cached image's file record, held by the image's file object
    /// alone (its open cleaned up), and counts it as no leak.
    #[test]
    fn the_sweep_keeps_a_cached_images_record() {
        let mut records = FileRecords::empty();
        let image = records.open(entry(1), ACCESS_READ, ACCESS_READ).unwrap();
        assert!(
            !records.held_by_one_object(image),
            "its open is not cleaned up yet"
        );
        let _ = records.cleanup(image, ACCESS_READ, ACCESS_READ, false);
        assert!(
            records.held_by_one_object(image),
            "the segment's object alone"
        );
        let leaked = records.open(entry(2), ACCESS_READ, 0).unwrap();
        assert_eq!(records.clear(|record| record == image), 1, "the other open");
        assert_eq!(records.find(&entry(1)), Some(image));
        assert_eq!(records.find(&entry(2)), None);
        let _ = leaked;
    }

    /// An open for writing of a file only its cached image holds (fswrite's imagewrite: the
    /// image's views unmapped, its section closed) holds the record while it asks whether the
    /// image is in use: the purge that answers closes the image's file object, the record's last
    /// holder but the open's, and the record stays readable until the open lets go of it — the
    /// open then makes the file a record of its own. Without the hold, the purge freed the record
    /// under the question and its next read panicked the kernel.
    #[test]
    fn a_held_record_outlives_its_cached_images_close() {
        let mut records = FileRecords::empty();
        let image = records.open(entry(1), ACCESS_READ, ACCESS_READ).unwrap();
        let _ = records.cleanup(image, ACCESS_READ, ACCESS_READ, false);
        assert!(
            records.held_by_one_object(image),
            "the cached image's alone"
        );
        let found = records.find(&entry(1)).unwrap();
        records.hold(found);
        // The purge: the image's file object closes.
        records.close(image);
        assert_eq!(records.find(&entry(1)), Some(found), "held");
        assert!(records.get(found).image.is_none());
        records.close(found);
        assert_eq!(records.find(&entry(1)), None, "gone with the hold");
        let opened = records
            .open(entry(1), ACCESS_READ | ACCESS_WRITE, SHARE_ALL)
            .unwrap();
        assert_eq!(records.find(&entry(1)), Some(opened));
    }

    /// Delete-on-close is the file's, not the handle's: the flagged open's cleanup marks it
    /// pending, new opens are refused meanwhile, and the last cleanup — whichever open's — deletes.
    #[test]
    fn delete_on_close_waits_for_the_last_cleanup() {
        let mut records = FileRecords::empty();
        let flagged = records
            .open(entry(1), ACCESS_READ | ACCESS_DELETE, SHARE_ALL)
            .unwrap();
        let other = records.open(entry(1), ACCESS_READ, SHARE_ALL).unwrap();
        assert_eq!(flagged, other);
        assert_eq!(
            records.cleanup(flagged, ACCESS_READ | ACCESS_DELETE, SHARE_ALL, true),
            None,
            "another open remains"
        );
        assert_eq!(
            records.open(entry(1), ACCESS_READ, SHARE_ALL),
            Err(OpenError::DeletePending)
        );
        assert!(records.delete_pending(flagged));
        assert_eq!(
            records.cleanup(other, ACCESS_READ, SHARE_ALL, false),
            Some(entry(1)),
            "the last cleanup deletes"
        );
        records.close(flagged);
        records.close(other);
        assert_eq!(records.live(), 0);
    }

    /// A disposition marks an open file pending (it goes with the last open's cleanup) and can take
    /// the mark back.
    #[test]
    fn a_disposition_marks_the_file_pending() {
        let mut records = FileRecords::empty();
        let open = records.open(entry(1), ACCESS_DELETE, SHARE_ALL).unwrap();
        let other = records.open(entry(1), ACCESS_READ, SHARE_ALL).unwrap();
        records.set_delete_pending(open, true);
        records.set_delete_pending(open, false);
        assert_eq!(
            records.cleanup(open, ACCESS_DELETE, SHARE_ALL, false),
            None,
            "taken back"
        );
        records.set_delete_pending(other, true);
        assert_eq!(
            records.cleanup(other, ACCESS_READ, SHARE_ALL, false),
            Some(entry(1)),
            "the last cleanup deletes"
        );
    }

    /// The record is the one copy of the file every open sees: a write through one open shows
    /// to the others, and a rename by path re-keys the record.
    #[test]
    fn every_open_sees_the_records_file() {
        let mut records = FileRecords::empty();
        let a = records.open(entry(1), ACCESS_WRITE, SHARE_ALL).unwrap();
        let b = records.open(entry(1), ACCESS_WRITE, SHARE_ALL).unwrap();
        records.get_mut(a).file.size = 4096;
        records.get_mut(a).file.first_cluster = 9;
        assert_eq!(
            (records.get(b).file.size, records.get(b).file.first_cluster),
            (4096, 9)
        );
        let mut moved = records.get(a).file;
        moved.parent_cluster = 7;
        moved.index = 4;
        let old = records.get(a).file;
        records.refresh(&old, &moved);
        assert_eq!(records.find(&moved), Some(a));
        assert_eq!(records.find(&old), None);
    }

    /// The record goes with its last reference, which a mapping can hold past the cleanups.
    #[test]
    fn a_record_lives_while_referenced() {
        let mut records = FileRecords::empty();
        let index = records.open(entry(1), ACCESS_READ, SHARE_ALL).unwrap();
        assert_eq!(records.cleanup(index, ACCESS_READ, SHARE_ALL, false), None);
        assert_eq!(records.live(), 1, "an object still references it");
        assert!(
            records.open(entry(1), ACCESS_WRITE, 0).is_ok(),
            "its share access went with the cleanup"
        );
        records.close(index);
        records.close(index);
        assert_eq!(records.live(), 0);
    }

    /// The records exhaust at their capacity: a file not open yet is refused, one open already
    /// still opens, and a record its last close frees serves the next file.
    #[test]
    fn the_records_exhaust() {
        let mut records = Box::new(FileRecords::empty());
        let opened: Vec<_> = (0..FILE_RECORDS as u32)
            .map(|index| {
                records
                    .open(entry(index + 1), ACCESS_READ, SHARE_ALL)
                    .unwrap()
            })
            .collect();
        let another = entry(FILE_RECORDS as u32 + 1);
        assert_eq!(
            records.open(another, ACCESS_READ, SHARE_ALL),
            Err(OpenError::Full)
        );
        assert_eq!(records.live(), FILE_RECORDS, "the refusal took nothing");
        let again = records.open(entry(1), ACCESS_READ, SHARE_ALL).unwrap();
        assert_eq!(again, opened[0], "an open file shares its record");
        let _ = records.cleanup(again, ACCESS_READ, SHARE_ALL, false);
        records.close(again);

        let freed = opened[FILE_RECORDS / 2];
        let _ = records.cleanup(freed, ACCESS_READ, SHARE_ALL, false);
        records.close(freed);
        assert_eq!(records.open(another, ACCESS_READ, SHARE_ALL), Ok(freed));
        assert_eq!(
            records.open(entry(FILE_RECORDS as u32 + 2), ACCESS_READ, SHARE_ALL),
            Err(OpenError::Full)
        );
        assert_eq!(records.clear(|_| false), FILE_RECORDS);
    }
}
