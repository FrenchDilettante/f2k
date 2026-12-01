//! The paging file on the boot volume (the target): [`BootVolumeStore`] adapts the volume's file
//! layer to [`PageStore`] — whole-page reads and writes at byte offsets and setting the file's
//! length, each operation inside the volume's own locked section — and the system's one paging
//! file lives behind [`with_paging_file`]'s lock. Page I/O goes straight to the device along the
//! file's runs ([`Extents`], made again whenever the length changes), with no chain walk and no
//! directory-entry update, as Windows 2000's paging I/O does; a file in too many pieces for the map
//! goes through the file layer. The system holds the file open for its life, sharing nothing, so no
//! process opens it (its pages are other processes' memory and stale disk contents).

use super::{FileIo, Page, PageStore, PagingFile, StoreError, PAGE_BYTES};
use crate::block::lock::DeviceLock;
use crate::fs::fat32::extent::Extents;
use crate::fs::fat32::lookup::File;
use crate::fs::fat32::read;
use crate::fs::fat32::volume::with_boot_volume;
use crate::fs::fat32::write::{self, Fill};
use crate::fs::file::{with_records, FileRecordId, ACCESS_READ, ACCESS_WRITE};
use crate::mem::pageout::{PageIoError, PagingIo, SlotId, INVALID_SLOT};
use crate::status::{NtStatus, STATUS_DISK_FULL};

/// The store's refusal from the file layer's status: a full volume is no room for the length
/// asked, anything else is an I/O failure.
fn store_error(status: NtStatus) -> StoreError {
    if status == STATUS_DISK_FULL {
        StoreError::NoSpace
    } else {
        StoreError::Io
    }
}

/// The system's open of the paging file: it reads and writes, sharing nothing.
pub(super) const SYSTEM_ACCESS: u8 = ACCESS_READ | ACCESS_WRITE;

/// The paging file on the boot volume: the store over its directory entry, kept by the boot
/// ([`boot_create`]). Every operation runs inside the volume's locked section, so the store
/// itself holds nothing but the entry, the system's open of it and the map of its runs.
pub struct BootVolumeStore {
    pub(super) file: File,
    /// The system's open of the file ([`crate::fs::file::FileRecords::open_system`]), held for
    /// the system's life: every other open of the file is refused. Its record follows the
    /// entry as the store changes it.
    pub(super) record: FileRecordId,
    /// The file's runs as of its last length change; none when it has too many.
    pub(super) extents: Option<Extents>,
}

impl BootVolumeStore {
    /// The open record follows the entry the store just changed.
    fn publish(&self) {
        let file = self.file;
        with_records(|records| records.get_mut(self.record).file = file);
    }

    /// The map, when it covers `len` bytes at `offset`.
    fn mapped(&self, offset: u64, len: usize) -> Option<&Extents> {
        self.extents
            .as_ref()
            .filter(|extents| extents.covers(offset, len))
    }

    /// Write `data` at `offset` straight to the device along the map; none when unmapped.
    fn write_direct(&self, offset: u64, data: &[u8]) -> Option<Result<(), StoreError>> {
        let extents = self.mapped(offset, data.len())?;
        let written = with_boot_volume(|volume| {
            extents.split(offset, data.len(), |lba, range| {
                volume.write_in_place(lba, &data[range])
            })
        });
        Some(
            written
                .ok_or(StoreError::Io)
                .and_then(|w| w.map_err(store_error)),
        )
    }
}

impl PageStore for BootVolumeStore {
    fn read_at(&mut self, offset: u64, page: &mut Page) -> Result<(), StoreError> {
        if let Some(extents) = self.mapped(offset, page.len()) {
            return with_boot_volume(|volume| {
                extents.split(offset, page.len(), |lba, range| {
                    volume.read_sectors(lba, &mut page[range])
                })
            })
            .ok_or(StoreError::Io)?
            .map_err(store_error);
        }
        let offset = u32::try_from(offset).map_err(|_| StoreError::Io)?;
        let count = with_boot_volume(|volume| read::read_at(volume, &self.file, offset, page))
            .ok_or(StoreError::Io)?
            .map_err(store_error)?;
        if count != page.len() {
            return Err(StoreError::Io);
        }
        Ok(())
    }

    fn read_at_many(&mut self, offset: u64, data: &mut [u8]) -> Result<(), StoreError> {
        if let Some(extents) = self.mapped(offset, data.len()) {
            return with_boot_volume(|volume| {
                extents.split(offset, data.len(), |lba, range| {
                    volume.read_sectors(lba, &mut data[range])
                })
            })
            .ok_or(StoreError::Io)?
            .map_err(store_error);
        }
        for (index, page) in data.as_chunks_mut::<PAGE_BYTES>().0.iter_mut().enumerate() {
            self.read_at(offset + (index * PAGE_BYTES) as u64, page)?;
        }
        Ok(())
    }

    fn write_at(&mut self, offset: u64, page: &Page) -> Result<(), StoreError> {
        if let Some(written) = self.write_direct(offset, page) {
            return written;
        }
        let offset = u32::try_from(offset).map_err(|_| StoreError::Io)?;
        let written =
            with_boot_volume(|volume| write::write_at(volume, &mut self.file, offset, page))
                .ok_or(StoreError::Io)?;
        self.publish();
        written.map_err(store_error)
    }

    fn write_at_many(&mut self, offset: u64, data: &[u8]) -> Result<(), StoreError> {
        if let Some(written) = self.write_direct(offset, data) {
            return written;
        }
        let offset = u32::try_from(offset).map_err(|_| StoreError::Io)?;
        let written =
            with_boot_volume(|volume| write::write_at(volume, &mut self.file, offset, data))
                .ok_or(StoreError::Io)?;
        self.publish();
        written.map_err(store_error)
    }

    fn set_len(&mut self, len: u64) -> Result<(), StoreError> {
        let len = u32::try_from(len).map_err(|_| StoreError::NoSpace)?;
        let file = &mut self.file;
        let (set, extents) = with_boot_volume(|volume| {
            let set = write::set_size_with(volume, file, len, Fill::Unwritten);
            (set, Extents::of(volume, file).ok().flatten())
        })
        .ok_or(StoreError::Io)?;
        self.extents = extents;
        self.publish();
        set.map_err(store_error)
    }
}

/// The system's one paging file, made in place by the boot or by NtCreatePagingFile
/// (`super::open`): empty, with no store, until then — or for good, on a boot with no volume or no
/// room — behind the lock that serializes its users.
pub type SystemPagingFile = PagingFile<Option<BootVolumeStore>>;

/// The system's paging file's slot (see [`SystemPagingFile`]).
pub(super) static PAGING_FILE: DeviceLock<SystemPagingFile> =
    DeviceLock::new(PagingFile::empty(None));

/// Run `body` on the paging file, serialized against its other users; none while there is none.
pub fn with_paging_file<R>(body: impl FnOnce(&mut SystemPagingFile) -> R) -> Option<R> {
    crate::process::threads::critical_region(|| {
        PAGING_FILE.with(|file| file.store().is_some().then(|| body(file)))
    })
}

/// One store operation's outcome as the page-out slice's I/O error: no file, or the store's
/// refusal, is an I/O failure.
fn io_result(outcome: Option<Result<(), StoreError>>) -> Result<(), PageIoError> {
    match outcome {
        Some(Ok(())) => Ok(()),
        _ => Err(PageIoError::Io),
    }
}

/// The system's one paging file as a [`PagingIo`]: each operation runs through
/// [`with_paging_file`], so the store is reached serialized — and never while the caller
/// borrows the memory manager's database (the level rules: the file's disk I/O waits, the
/// database is borrowed at the high level). The page-out slice's relief and page-in stage
/// their transfers around this adapter.
pub struct PagingFileIo;

impl PagingIo for PagingFileIo {
    fn allocate_slot(&mut self) -> Option<SlotId> {
        with_paging_file(|file| file.allocate_slot())
            .flatten()
            .map(|slot| slot as SlotId)
    }

    fn write(&mut self, slot: SlotId, page: &[u8]) -> Result<(), PageIoError> {
        let page: &Page = page.try_into().map_err(|_| PageIoError::Io)?;
        io_result(with_paging_file(|file| {
            file.write_page(u64::from(slot), page)
        }))
    }

    fn read(&mut self, slot: SlotId, page: &mut [u8]) -> Result<(), PageIoError> {
        let page: &mut Page = page.try_into().map_err(|_| PageIoError::Io)?;
        io_result(with_paging_file(|file| {
            file.read_page(u64::from(slot), page)
        }))
    }

    fn free_slot(&mut self, slot: SlotId) {
        if slot != INVALID_SLOT {
            let _ = with_paging_file(|file| {
                let slot = u64::from(slot);
                if file.is_allocated(slot) {
                    file.free_slot(slot);
                }
            });
        }
    }
}

/// The same store through a file the caller already holds: [`FileIo`] over it, for the paths
/// that run inside one [`with_paging_file`] hold.
pub fn io_of(file: &mut SystemPagingFile) -> FileIo<'_, Option<BootVolumeStore>> {
    FileIo::new(file)
}
