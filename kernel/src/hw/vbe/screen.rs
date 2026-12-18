//! The screen surface on target: which backend the display has, the graphics mode's set (and the
//! stopgap's leave of it), the framebuffer's mapping, and its pixel memory.
//!
//! The backend follows the firmware the boot record names ([`crate::boot::handoff::Firmware`]), as
//! Windows 2000's setup picks the video driver for the machine it finds: a BIOS boot sets a VBE
//! mode through the real-mode trampoline ([`super::trampoline`]); a UEFI boot has the GOP's
//! framebuffer in the one mode the firmware left ([`crate::hw::gop`]), and never calls the BIOS,
//! which is not there. Both end the same way: the framebuffer mapped into the framebuffer region,
//! the mode recorded for every caller while it stays set. What the screen shows once the mode is
//! set is the window manager's painting, not the driver's ([`crate::win32k::window`]'s
//! `display_changed`).
//!
//! The mode is set once *while it stays set*: the stopgap in [`crate::csr`] leaves it (the text
//! mode back) when the process that set it ends while a console process is still alive, and a
//! later set starts fresh — an accepted divergence from Windows 2000, where the mode persists.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};

use super::{
    Entry,
    Framebuffer,
    Geometry,
    Leave,
    ModeError,
    ModeList,
    ModeRequest,
    ModeSet,
    PixelMemory,
};
use crate::boot::handoff::{self, Firmware};
use crate::hw::gop;
use crate::mem::paging::PAGE_SIZE;
use crate::ob::ObjectId;
use crate::sync::InitOnce;

/// The display's backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    /// VBE through the BIOS, on a BIOS boot.
    Vbe,
    /// The GOP's framebuffer, on a UEFI boot.
    Gop,
}

/// The backend the boot's firmware gives the display.
fn backend() -> Backend {
    match handoff::record().firmware {
        Firmware::Bios => Backend::Vbe,
        Firmware::Uefi => Backend::Gop,
    }
}

/// The GOP's screen: the boot record's framebuffer, when the driver takes it ([`gop::screen`]);
/// a refusal is logged, once, with its reason, and the display then has no graphics mode.
fn gop_screen() -> Result<(Geometry, gop::Order), ModeError> {
    let room = u64::from(crate::mem::layout::FRAMEBUFFER.size());
    gop::screen(handoff::record().framebuffer.as_ref(), room).map_err(|refusal| {
        crate::klog!(Debug, "gop", once, "gop: no graphics mode: {refusal}");
        ModeError::Unsupported
    })
}

/// The GOP's mode, if it answers `request`: the display has no other.
fn gop_mode(request: &ModeRequest) -> Result<Geometry, ModeError> {
    let (geometry, _) = gop_screen()?;
    if request.matches(&geometry) {
        Ok(geometry)
    } else {
        Err(ModeError::Unsupported)
    }
}

/// The framebuffer's pixel memory on target: the kernel's uncached mapping of the framebuffer, at
/// `base` (the framebuffer's own virtual address), `bytes` long (the mode's pitch times its
/// height).
pub struct LfbMemory {
    base: u32,
    bytes: usize,
}

impl LfbMemory {
    /// The framebuffer the mode set mapped at `base` for `geometry`.
    fn new(base: u32, geometry: &Geometry) -> Self {
        let bytes = geometry.bytes() as usize;
        LfbMemory { base, bytes }
    }

    /// The pixel at byte `offset`; the offset is checked against the mapping, as the
    /// framebuffer's geometry, which clips the offsets, is public and may be changed.
    fn pixel(&self, offset: usize) -> *mut u32 {
        let inside = offset.checked_add(4).is_some_and(|end| end <= self.bytes);
        let pixel = (self.base as usize).wrapping_add(offset) as *mut u32;
        assert!(inside && pixel.is_aligned(), "a pixel outside the LFB");
        pixel
    }
}

impl PixelMemory for LfbMemory {
    fn store(&mut self, offset: usize, value: u32) {
        let pixel = self.pixel(offset);
        // SAFETY: the framebuffer is mapped for the kernel's lifetime once the mode is set, `bytes`
        // long, and `pixel` checked the offset inside it. The store is device memory: volatile.
        unsafe { pixel.write_volatile(value) }
    }

    fn load(&mut self, offset: usize) -> u32 {
        let pixel = self.pixel(offset);
        // SAFETY: as for a store. The load is device memory: volatile.
        unsafe { pixel.read_volatile() }
    }
}

/// The graphics mode's state: set by the caller [`ModeSet::enter`] lets in, left by the caller
/// [`ModeSet::leave`] lets in (the stopgap in [`crate::csr`] leaves it when the process that set
/// it ends while a console process is still alive).
static STATE: ModeSet = ModeSet::new();

/// The mode that was set, behind [`MODE`]: its geometry, the framebuffer's virtual address and
/// the process that set it.
#[derive(Clone, Copy)]
struct ModeRecord {
    geometry: Geometry,
    lfb_va: u32,
    /// The process that set the mode, when the set ran on a process's thread (a boot
    /// diagnostic's set records none): the stopgap in [`crate::csr`] restores the text mode at
    /// that process's end.
    setter: Option<ObjectId>,
}

/// The mode set's record: written only by the caller [`STATE`] lets in (the state is SETTING
/// then, so no reader runs and no other writer does), read only while the state is SET, by
/// readers that check [`ModeSet::is_set`] first (acquire, ordering after the writer's
/// [`ModeSet::finish`] release) or hold the state's claim themselves. A leave clears the state,
/// not the slot: the next set overwrites it under the same claim. The state machine is the
/// slot's only synchronization.
static MODE: ModeSlot = ModeSlot::new();

/// The slot behind [`MODE`]; `Sync` because every access holds [`STATE`]'s claim (see [`MODE`]).
struct ModeSlot(UnsafeCell<MaybeUninit<ModeRecord>>);

// SAFETY: see [`MODE`]: the state machine serializes every writer and gates every reader.
unsafe impl Sync for ModeSlot {}

impl ModeSlot {
    const fn new() -> Self {
        ModeSlot(UnsafeCell::new(MaybeUninit::uninit()))
    }

    /// Write the record; the caller holds [`STATE`]'s SETTING claim.
    fn set(&self, record: ModeRecord) {
        // SAFETY: the caller holds the state's SETTING claim, so no reader runs (readers check
        // is_set first) and no other writer does.
        unsafe { (*self.0.get()).write(record) };
    }

    /// The record; the caller holds [`STATE`]'s SET read or its SETTING claim.
    fn get(&self) -> &ModeRecord {
        // SAFETY: the slot is a live static, so the cell is valid to take a reference to.
        let uninit = unsafe { &*self.0.get() };
        // SAFETY: the caller read the state SET (acquire, ordering after the writer's finish
        // release) or holds the SETTING claim, which excludes every other writer and reader; the
        // cell holds a written record then.
        unsafe { &*uninit.as_ptr() }
    }
}

/// Whether the graphics mode is set.
pub fn graphics_mode_set() -> bool {
    STATE.is_set()
}

/// The display's modes, listed once ([`super::ModeList`]): by the mode set, from what it reads
/// anyway, or by a caller asking before it. Only the caller [`STATE`] lets set the mode lists them,
/// so the list is set once.
static MODES: InitOnce<ModeList> = InitOnce::new();
/// Whether [`MODES`] is set.
static LISTED: AtomicBool = AtomicBool::new(false);

/// The display's modes ([`super::ModeList`]): on a BIOS boot the BIOS's 32-bpp linear modes, on a
/// UEFI boot the GOP's one. A call while another caller sets the mode or lists them is answered
/// [`ModeError::Busy`] at once, never made to wait.
pub fn display_modes() -> Result<&'static ModeList, ModeError> {
    if LISTED.load(Ordering::Acquire) {
        return Ok(MODES.get());
    }
    match STATE.enter() {
        // The mode set lists the modes before it sets one: none means the display listed none.
        Entry::Set => Err(ModeError::Unsupported),
        Entry::Busy => Err(ModeError::Busy),
        Entry::Proceed => {
            let result = match backend() {
                Backend::Vbe => super::trampoline::bios()
                    .ok_or(ModeError::Unsupported)
                    .and_then(|mut bios| record_modes(|list| super::list_modes(&mut bios, list))),
                Backend::Gop => record_gop_modes(),
            };
            STATE.finish(false);
            result
        }
    }
}

/// Keep the modes `list` fills, once: the caller is the one [`STATE`] lets set the mode.
fn record_modes(
    list: impl FnOnce(&mut ModeList) -> Result<(), ModeError>,
) -> Result<&'static ModeList, ModeError> {
    if !LISTED.load(Ordering::Acquire) {
        let mut modes = ModeList::EMPTY;
        list(&mut modes)?;
        MODES.set(modes);
        LISTED.store(true, Ordering::Release);
    }
    Ok(MODES.get())
}

/// Keep the GOP's one mode as the display's list.
fn record_gop_modes() -> Result<&'static ModeList, ModeError> {
    record_modes(|list| {
        let (geometry, _) = gop_screen()?;
        *list = ModeList::one(geometry.width, geometry.height);
        Ok(())
    })
}

/// The geometry of the display's mode: the mode that was set; before it, on a UEFI boot, the GOP's
/// (the display is in it from the boot on); none before it on a BIOS boot (the VGA text mode).
pub fn current_geometry() -> Option<Geometry> {
    if STATE.is_set() {
        return Some(MODE.get().geometry);
    }
    match backend() {
        Backend::Vbe => None,
        Backend::Gop => gop_screen().ok().map(|(geometry, _)| geometry),
    }
}

/// The GOP's mode set: its one mode, when it answers `request`, listed, then its framebuffer mapped
/// into the framebuffer region. Nothing is asked of the firmware: the mode is already set.
fn gop_set(request: &ModeRequest) -> Result<(Geometry, u32), ModeError> {
    let _ = record_gop_modes();
    let (geometry, order) = gop_screen()?;
    if !request.matches(&geometry) {
        return Err(ModeError::Unsupported);
    }
    let lfb_va = super::map_framebuffer(&geometry, &mut |base, bytes| {
        crate::mem::paging::map_framebuffer(base, bytes)
    });
    crate::klog!(
        Debug,
        "gop",
        "gop: {}x{}x32 {}, pitch {}, at {:#010x}",
        geometry.width,
        geometry.height,
        order.name(),
        geometry.pitch,
        geometry.lfb_phys
    );
    Ok((geometry, lfb_va))
}

/// The work of the mode set: the backend's, then the framebuffer mapped. The screen's contents
/// are the window manager's to paint ([`crate::win32k::window`]'s `display_changed`), not the
/// driver's.
fn do_set(request: &ModeRequest) -> Result<(Geometry, u32), ModeError> {
    let (geometry, lfb_va) = match backend() {
        // The modes are listed from the answers the mode set reads anyway (a failure leaves them
        // for the mode set's own to report).
        Backend::Vbe => super::trampoline::set(request, |bios| {
            let _ = record_modes(|list| super::list_modes(bios, list));
        })?,
        Backend::Gop => gop_set(request)?,
    };
    Ok((geometry, lfb_va))
}

/// The mode that was set, if it answers `request`: the mode is set, and no other is offered
/// while it stays set.
fn set_mode_for(request: &ModeRequest) -> Result<Geometry, ModeError> {
    let geometry = MODE.get().geometry;
    if request.matches(&geometry) {
        Ok(geometry)
    } else {
        Err(ModeError::Unsupported)
    }
}

/// Set the graphics mode `request` asks for (while it stays set; later calls are answered the
/// mode that was set, when they answer it): the backend's mode set, the framebuffer mapped. A
/// call while another caller sets or leaves the mode is answered [`ModeError::Busy`] at once,
/// never made to wait.
///
/// A boot diagnostic's set (the stop test, in a `test-hooks` build) records no setter: it runs on
/// no process's thread.
#[cfg(feature = "test-hooks")]
pub fn enter_graphics_mode(request: &ModeRequest) -> Result<Geometry, ModeError> {
    enter_graphics_mode_for(request, None)
}

/// [`enter_graphics_mode`], recording `setter` as the process that set the mode when this call
/// sets it (an answer of the mode already set leaves the earlier setter): the stopgap in
/// [`crate::csr`] restores the text mode at that process's end.
pub fn enter_graphics_mode_for(
    request: &ModeRequest,
    setter: Option<ObjectId>,
) -> Result<Geometry, ModeError> {
    match STATE.enter() {
        Entry::Set => set_mode_for(request),
        Entry::Busy => Err(ModeError::Busy),
        Entry::Proceed => {
            let result = do_set(request);
            if let Ok((geometry, lfb_va)) = result {
                MODE.set(ModeRecord {
                    geometry,
                    lfb_va,
                    setter,
                });
            }
            STATE.finish(result.is_ok());
            result.map(|(geometry, _)| geometry)
        }
    }
}

/// The process that set the mode, while it is set; none before a set or after a leave.
pub fn mode_setter() -> Option<ObjectId> {
    if STATE.is_set() {
        MODE.get().setter
    } else {
        None
    }
}

/// Leave the graphics mode: the text mode back through the trampoline (a BIOS boot; a UEFI
/// boot's GOP has no text mode, and the leave is unsupported there), the framebuffer's mapping
/// removed and the mode's state cleared, so a later set starts fresh.
///
/// This is the stopgap's restore ([`crate::csr::stopgap`]): an accepted divergence from Windows
/// 2000, where a display-mode change persists after the program that made it ends. F2K restores
/// the text mode when the process that set the mode ends while a console process is still alive,
/// because its console is not drawn in the graphics mode. The caller is the console server at
/// the mode-setting process's end, on that process's own thread, at the passive level the mode
/// set itself runs at.
pub fn leave_graphics_mode() -> Result<(), ModeError> {
    match STATE.leave() {
        Leave::Absent => Ok(()),
        Leave::Busy => Err(ModeError::Busy),
        Leave::Claimed => {
            let result = match backend() {
                Backend::Vbe => super::trampoline::leave_text_mode(),
                Backend::Gop => Err(ModeError::Unsupported),
            };
            match result {
                Ok(()) => {
                    unmap_framebuffer();
                    STATE.finish(false);
                    Ok(())
                }
                Err(error) => {
                    // The text mode did not come back: the display is still in the graphics
                    // mode, so the state and the mapping stay as they were.
                    STATE.finish(true);
                    Err(error)
                }
            }
        }
    }
}

/// The framebuffer region's pages the set mapped, unmapped; the physical pages are the device's,
/// kept. The caller holds [`STATE`]'s SETTING claim (from the leave), so the record is readable.
/// The page count is [`super::map_framebuffer`]'s own arithmetic, so the unmap covers exactly
/// what the map mapped.
fn unmap_framebuffer() {
    let geometry = &MODE.get().geometry;
    let offset = geometry.lfb_phys.page_offset();
    let bytes = (offset + geometry.bytes()).div_ceil(PAGE_SIZE) * PAGE_SIZE;
    for page in 0..bytes / PAGE_SIZE {
        crate::mem::paging::unmap_kernel_page(
            crate::mem::layout::FRAMEBUFFER.start + page * PAGE_SIZE,
        );
    }
}

/// The mode [`enter_graphics_mode`] would set for `request`, nothing set: on a BIOS boot the BIOS's
/// list read through the trampoline, on a UEFI boot the GOP's mode; the display left as it is.
pub fn test_graphics_mode(request: &ModeRequest) -> Result<Geometry, ModeError> {
    match STATE.enter() {
        Entry::Set => set_mode_for(request),
        Entry::Busy => Err(ModeError::Busy),
        Entry::Proceed => {
            let result = match backend() {
                Backend::Vbe => super::trampoline::test(request),
                Backend::Gop => gop_mode(request),
            };
            STATE.finish(false);
            result
        }
    }
}

/// Run `f` against the framebuffer, when the graphics mode is set; none before it or after a
/// leave (win32k's DCs paint and read the screen through it). The state is checked again once
/// the record is read: a leave that began meanwhile (the stopgap's, at the mode-setting
/// process's end) unmaps the framebuffer, and a painter that saw the mode set before it must not
/// paint through the unmapped pages. A leave that begins after the second check — another
/// processor, or a preemption in the instructions between — can still unmap under a painter: the
/// stopgap's known limit.
pub fn with_framebuffer<R>(f: impl FnOnce(&mut Framebuffer<LfbMemory>) -> R) -> Option<R> {
    if !STATE.is_set() {
        return None;
    }
    let record = *MODE.get();
    if !STATE.is_set() {
        return None;
    }
    Some(f(&mut Framebuffer::new(
        LfbMemory::new(record.lfb_va, &record.geometry),
        record.geometry,
    )))
}
