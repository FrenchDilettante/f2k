//! Deferred positions, SetWindowPos, MoveWindow, UpdateWindow and the process default layout: part
//! of [`crate::window`].

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::user::HWND_LOCK_UPDATE_WINDOW;
use rtl::window::*;
use rtl::winerror::ERROR_NOACCESS;

use super::*;
use crate::imports::{self};
use crate::{answered, failed, Out, ERROR_INVALID_PARAMETER};

// --- Deferred window positions -------------------------------------------------------------------

/// ERROR_INVALID_DWP_HANDLE: an HDWP that names no batch.
const ERROR_INVALID_DWP_HANDLE: u32 = 1405;
/// ERROR_HWNDS_HAVE_DIFF_PARENT: a batch's windows are not all one parent's.
const ERROR_HWNDS_HAVE_DIFF_PARENT: u32 = 1441;

/// A batch's header (an HDWP names it): a fixed local block of user32's own, as Windows 2000's
/// window manager keeps its batches as objects of its own, in four words: [`BATCH_TAG`], how many
/// positions the batch holds, how many its positions' block has room for, and that block's
/// address. The header stays where it is while the positions' block grows, so a batch keeps its
/// handle (the guigeo capture's DeferWindowPos answers its first handle past the count it began
/// with).
const BATCH_TAG: usize = u32::from_le_bytes(*b"DWP ") as usize;
const BATCH_BYTES: usize = 4 * core::mem::size_of::<usize>();

/// The batch an HDWP names: its header, when it is one.
fn batch(handle: usize) -> Option<imports::LocalFixed<usize>> {
    if handle == 0 || imports::local_size(handle) != BATCH_BYTES {
        return None;
    }
    // SAFETY: a live fixed block of a batch header's size, which only the batch calls name, one
    // at a time.
    let header = unsafe { imports::LocalFixed::<usize>::new(handle) }?;
    (header.as_slice()[0] == BATCH_TAG).then_some(header)
}

/// A batch's header and its positions' block freed.
fn free_batch(handle: usize, header: &imports::LocalFixed<usize>) {
    let positions = header.as_slice()[3];
    if positions != 0 {
        imports::local_free(positions);
    }
    imports::local_free(handle);
}

/// BeginDeferWindowPos: a batch with room for `count` positions to begin with; its handle, or NULL
/// with 87 for a negative count (a count of 0 is a batch too, as the guigeo capture shows).
#[unsafe(export_name = "f2k_export_BeginDeferWindowPos")]
pub extern "system" fn begin_defer_window_pos(count: i32) -> usize {
    if count < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let room = (count as usize).max(1);
    let size = room * core::mem::size_of::<WindowPos>();
    let Some(positions) = imports::local_alloc(imports::LMEM_FIXED | imports::LMEM_ZEROINIT, size)
    else {
        return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
    };
    let Some(handle) = imports::local_alloc(imports::LMEM_FIXED, BATCH_BYTES) else {
        imports::local_free(positions);
        return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
    };
    // SAFETY: the header block just made, written whole here.
    if let Some(mut header) = unsafe { imports::LocalFixed::<usize>::new(handle) } {
        header
            .as_mut_slice()
            .copy_from_slice(&[BATCH_TAG, 0, room, positions]);
    }
    handle
}

/// DeferWindowPos: SetWindowPos's arguments added to the batch, carried out at EndDeferWindowPos;
/// the batch's handle, the same as it began with. NULL with 1405 for a handle naming no batch, and
/// with 1400 for a window handle (or an insert-after handle, unless SWP_NOZORDER) naming no window,
/// the batch then freed, as Windows 2000's.
#[unsafe(export_name = "f2k_export_DeferWindowPos")]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn defer_window_pos(
    handle: usize,
    window: usize,
    insert_after: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> usize {
    let Some(mut header) = batch(handle) else {
        return failed(ERROR_INVALID_DWP_HANDLE).unwrap_or(0);
    };
    // HWND_TOP, HWND_BOTTOM, HWND_TOPMOST and HWND_NOTOPMOST.
    let special = matches!(insert_after as isize, -2..=1);
    if !is_window_alive(window)
        || (flags & SWP_NOZORDER == 0 && !special && !is_window_alive(insert_after))
    {
        free_batch(handle, &header);
        return failed(crate::ERROR_INVALID_WINDOW_HANDLE).unwrap_or(0);
    }
    let [_, count, room, mut positions] = {
        let words = header.as_slice();
        [words[0], words[1], words[2], words[3]]
    };
    let size = core::mem::size_of::<WindowPos>();
    let mut room = room;
    if count == room {
        let Some(grown) =
            imports::local_realloc(positions, 2 * room * size, imports::LMEM_MOVEABLE)
        else {
            return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
        };
        positions = grown;
        room *= 2;
    }
    // SAFETY: the batch's positions' block, `room` positions' bytes, written up to `count` and
    // zeroed or written past it; named by its header alone.
    if let Some(mut block) = unsafe { imports::LocalFixed::<WindowPos>::new(positions) } {
        block.as_mut_slice()[count] = WindowPos {
            hwnd: window as u32,
            insert_after: insert_after as u32,
            x,
            y,
            cx,
            cy,
            flags,
        };
    }
    header
        .as_mut_slice()
        .copy_from_slice(&[BATCH_TAG, count + 1, room, positions]);
    handle
}

/// EndDeferWindowPos: the batch's positions carried out in order, as SetWindowPos's (a window the
/// batch names twice takes each in turn: see the kernel's EndDeferWindowPos), the messages they
/// sent received, and the batch freed; TRUE. FALSE with 1405 for a handle naming no batch. A batch
/// whose windows are not all one parent's changes nothing and answers TRUE with 1441, as the
/// guigeo capture shows Windows 2000's.
#[unsafe(export_name = "f2k_export_EndDeferWindowPos")]
pub extern "system" fn end_defer_window_pos(handle: usize) -> u32 {
    let Some(header) = batch(handle) else {
        return failed(ERROR_INVALID_DWP_HANDLE).unwrap_or(0);
    };
    let count = header.as_slice()[1];
    let positions = header.as_slice()[3];
    // SAFETY: the batch's positions' block, its first `count` positions written.
    let answer = match unsafe { imports::LocalFixed::<WindowPos>::new(positions) } {
        Some(block) => {
            let batch = &block.as_slice()[..count];
            let parent = |pos: &WindowPos| links(pos.hwnd as usize).map_or(0, |l| l.parent);
            match batch.first().map(parent) {
                Some(first) if batch.iter().any(|pos| parent(pos) != first) => {
                    imports::set_last_error(ERROR_HWNDS_HAVE_DIFF_PARENT);
                    1
                }
                _ => {
                    let mut answer = 1;
                    for part in batch.chunks(DEFER_PART) {
                        let done = imports::end_defer_window_pos(part);
                        if answered(done).is_none() {
                            answer = 0;
                            break;
                        }
                    }
                    answer
                }
            }
        }
        None => 1,
    };
    free_batch(handle, &header);
    answer
}

/// The most positions handed to the window manager at once (its DEFER_POSITIONS).
const DEFER_PART: usize = 64;

/// SetWindowPos: the window's place, size and z-order changed as the SWP_ flags say; TRUE, or
/// FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_SetWindowPos")]
pub extern "system" fn set_window_pos(
    window: usize,
    insert_after: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> u32 {
    let answer = imports::set_window_pos(window, insert_after, x, y, cx, cy, flags);
    answered(answer).is_some() as u32
}

/// MoveWindow: the window's place and size changed; TRUE, or FALSE with 1400 for a handle naming
/// no window.
#[unsafe(export_name = "f2k_export_MoveWindow")]
pub extern "system" fn move_window(
    window: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    repaint: u32,
) -> u32 {
    let answer = imports::move_window(window, x, y, cx, cy, repaint != 0);
    answered(answer).is_some() as u32
}

/// UpdateWindow: a WM_PAINT sent to the window when its update region is not empty, received
/// before the call returns; TRUE, or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_UpdateWindow")]
pub extern "system" fn update_window(window: usize) -> u32 {
    let answer = imports::call_hwnd_lock(window, HWND_LOCK_UPDATE_WINDOW);
    answered(answer).is_some() as u32
}

/// LAYOUT_RTL: a right-to-left (mirrored) default layout.
pub const LAYOUT_RTL: u32 = 1;

/// The process's default layout: 0, left to right, until SetProcessDefaultLayout changes it.
/// user32's own data is per process, so this is the process's.
static DEFAULT_LAYOUT: AtomicU32 = AtomicU32::new(0);

/// GetProcessDefaultLayout: the layout windows the process creates take by default, read from the
/// process's stored one (0, left to right, at start). TRUE; FALSE with 998 for a NULL pointer.
///
/// # Safety
///
/// The caller's DWORD, as for the platform's.
#[unsafe(export_name = "f2k_export_GetProcessDefaultLayout")]
pub unsafe extern "system" fn get_process_default_layout(layout: *mut u32) -> u32 {
    if layout.is_null() {
        return failed(ERROR_NOACCESS).unwrap_or(0);
    }
    // SAFETY: the caller's DWORD.
    unsafe { Out::new(layout) }.set(DEFAULT_LAYOUT.load(Ordering::Relaxed));
    1
}

/// SetProcessDefaultLayout: the process's default layout set to `layout`, TRUE for the two layouts
/// Windows 2000 documents, 0 and LAYOUT_RTL, FALSE with ERROR_INVALID_PARAMETER for any other,
/// which leaves the stored one unchanged.
#[unsafe(export_name = "f2k_export_SetProcessDefaultLayout")]
pub extern "system" fn set_process_default_layout(layout: u32) -> u32 {
    if layout & !LAYOUT_RTL != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    DEFAULT_LAYOUT.store(layout, Ordering::Relaxed);
    1
}
