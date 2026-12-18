//! The target's side of the font services: the table behind its lock, the objects, the
//! files, and the boot's font load (mod.rs's notes).

use super::*;
use crate::fs::fat32::lookup::File;
use crate::fs::file::rights::FILE_READ_DATA;
use crate::mem::pool::{self, Block};
use crate::sync::ShortLock;

impl Storage for Block {
    fn allocate(bytes: usize) -> Option<Self> {
        pool::allocate(bytes)
    }
}

/// The kernel's one font table, behind its short lock (Windows 2000 guards its font tables
/// with a semaphore of their own). The rasteriser's buffers inside it make it a few dozen KiB:
/// a static's, never a stack's.
static TABLE: ShortLock<FontTable<Block>> = ShortLock::new(FontTable::new());

/// Run `f` on the locked font table (the bridge for code without a passive token: see
/// `crate::win32k::window::locked`). Never with the caller's memory: copies to and from it go
/// outside.
pub fn with_table<R>(f: impl FnOnce(&mut FontTable<Block>) -> R) -> Option<R> {
    assert_eq!(
        crate::pcr::pcr().current(),
        crate::interrupt::irql::PASSIVE,
        "the font table's bridge entered above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the ledger reads the passive level, and the
    // token stays on this thread, dropped with this frame.
    let mut passive = unsafe { crate::level::At::<crate::level::Passive>::enter() };
    let mut table = TABLE.lock(&mut passive);
    Some(f(&mut table))
}

/// A pool block of `bytes` bytes, for a call's own copy.
pub fn allocate(bytes: usize) -> Option<Block> {
    pool::allocate(bytes)
}

/// The calling process, as the table names an owner: its object's index.
pub fn process_index(call: &mut NtCall) -> u16 {
    call.process().object().index
}

/// The selected font of the DC state `dc`: its font object's LOGFONT, its stock font, or the
/// built-in font for a font object that is gone.
pub fn selected(dc: &Dc) -> Selected {
    if let Some(id) = dc.font_object {
        return crate::ob::locked(|directory| directory.font(id).map(|font| font.log_font))
            .map_or(Selected::BuiltIn, Selected::Font);
    }
    match stock_object(dc.font) {
        Some((index, OBJ_FONT)) => Selected::Stock(index),
        _ => Selected::BuiltIn,
    }
}

/// The DC `handle` names, its state as it is now.
pub fn dc_state(call: &mut NtCall, handle: Handle) -> Result<Dc, NtStatus> {
    super::super::dc::dc_of(call, handle).map(|(_reference, dc)| *dc)
}

/// The LOGFONT of the font object `handle` names in the calling process.
pub fn font_of(handle: Handle) -> Option<LogFontW> {
    let reference = super::super::gdi::reference(handle.raw(), OBJ_FONT)?;
    crate::ob::locked(|directory| directory.font(reference.id()).map(|font| font.log_font))
}

/// The object id of the font object `handle` names in the calling process.
pub fn font_id(handle: Handle) -> Option<crate::ob::ObjectId> {
    super::super::gdi::object(handle.raw(), OBJ_FONT)
}

/// A font object holding `font`, its GDI handle the calling process's, the font kind in its
/// bits ([`rtl::gdi::object_handle`]); STATUS_INSUFFICIENT_RESOURCES when the pool is full, the
/// GDI table's refusal's status (STATUS_NO_MEMORY: the process's quota, the table's ceiling)
/// when it gives no handle.
pub fn publish_font(_call: &mut NtCall, font: FontObject) -> Result<u32, NtStatus> {
    let id = crate::ob::locked(|directory| directory.create_font(font))
        .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    super::super::gdi::insert(id)
}

/// Delete the calling process's font `handle`; STATUS_INVALID_HANDLE when it names none.
pub fn close_font(_call: &mut NtCall, handle: Handle) -> Result<(), NtStatus> {
    if super::super::gdi::delete(handle.raw(), OBJ_FONT) {
        Ok(())
    } else {
        Err(STATUS_INVALID_HANDLE)
    }
}

/// The open disk file `handle` names, read access checked.
fn open_file(handle: Handle) -> Result<File, NtStatus> {
    let object = crate::fs::io::object_of(handle.raw()).ok_or(STATUS_INVALID_HANDLE)?;
    let record = object.disk().ok_or(STATUS_INVALID_PARAMETER)?;
    if object.granted & FILE_READ_DATA == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    Ok(crate::fs::io::file_at(record))
}

fn identity(file: &File) -> FileIdentity {
    FileIdentity {
        parent_cluster: file.parent_cluster,
        index: file.index,
    }
}

/// The identity of the open disk file `handle` names.
pub fn file_identity(handle: Handle) -> Result<FileIdentity, NtStatus> {
    open_file(handle).map(|file| identity(&file))
}

/// A load of the open file `handle` names for `owner`: the faces it holds (see
/// NtGdiAddFontResourceW).
pub fn load_file(handle: Handle, owner: Owner) -> Result<u32, NtStatus> {
    let file = open_file(handle)?;
    if file.directory {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let identity = identity(&file);
    if with_table(|table| table.load_again(identity, owner)) == Some(true) {
        return Ok(1);
    }
    let block = read_whole(&file)?;
    add(block, identity, owner)
}

/// The whole of `file`, read off the volume into a block of the pool, outside any lock but
/// the volume's (the disk's reads may block: a critical region, as the file services' reads).
fn read_whole(file: &File) -> Result<Block, NtStatus> {
    if file.size == 0 || file.size > MAX_FONT_FILE {
        return Err(STATUS_INVALID_IMAGE_FORMAT);
    }
    let mut block = pool::allocate(file.size as usize).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    let read = crate::process::threads::critical_region(|| {
        crate::fs::io::read_file_at(file, 0, block.as_mut())
    });
    read.ok_or(STATUS_IO_DEVICE_ERROR)?;
    Ok(block)
}

fn add(block: Block, identity: FileIdentity, owner: Owner) -> Result<u32, NtStatus> {
    match with_table(|table| table.add(block, identity, owner)) {
        Some(Ok(faces)) => Ok(faces),
        Some(Err(table::AddError::NotAFont)) => Err(STATUS_INVALID_IMAGE_FORMAT),
        _ => Err(STATUS_INSUFFICIENT_RESOURCES),
    }
}

/// The boot's load (see the module notes): each face of [`BOOT_FONTS`] the general volume has,
/// public — the loaded driver's volume once the boot wiring switched the file services to it,
/// else the bootstrap volume's; a file the volume lacks is passed over without a word; a failed
/// load, and the count, logged.
pub fn load_boot_fonts() {
    use core::sync::atomic::Ordering;
    let mut count = 0;
    for path in BOOT_FONTS {
        let found = crate::fs::volume::with_volume(|volume| {
            crate::fs::fat32::lookup::lookup(volume, path.as_bytes())
        });
        let Some(Ok(file)) = found else { continue };
        match read_whole(&file).and_then(|block| add(block, identity(&file), Owner::Public)) {
            Ok(_) => {
                count += 1;
                let frames = pool::pages_for(file.size as usize) as u32;
                BOOT_FRAMES.fetch_add(frames, Ordering::Relaxed);
                crate::klog!(Debug, "win32k", "win32k: font loaded: \\{path}");
            }
            Err(status) => crate::klog!(
                File,
                "win32k",
                "win32k: font not loaded: \\{path} ({:#010x})",
                status.0
            ),
        }
    }
    crate::klog!(File, "win32k", "win32k: {count} fonts loaded");
}

/// The frames the boot's fonts hold: their files' blocks, kept for the system's life.
static BOOT_FRAMES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The frames the boot's fonts ([`load_boot_fonts`]) hold, for the teardown audits: the fonts
/// load at the first win32k service (a start on demand), inside a process and after the
/// audits' baseline, and keep their frames for the system's life, so the audits count them
/// with the free frames, whenever they were taken.
pub fn boot_frames() -> u32 {
    BOOT_FRAMES.load(core::sync::atomic::Ordering::Relaxed)
}

/// The process whose object's index is `process` ended: its private faces go.
pub fn end_process(process: u16) {
    with_table(|table| table.end_process(process));
}
