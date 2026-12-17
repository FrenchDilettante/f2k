//! shell32's drag-and-drop: DragAcceptFiles, DragQueryFileA and DragQueryFileW, DragQueryPoint and
//! DragFinish, over a drop's HDROP and the window's extended style.
//!
//! A drop's HDROP is a global memory block whose head is a DROPFILES: the offset of the file list
//! within the block, the drop's point, whether it is in the nonclient area, and whether the list
//! is UTF-16; the list itself is double-NUL-terminated paths at that offset. The HDROP is locked
//! (kernel32's GlobalLock) while read and freed (GlobalFree) by DragFinish. DragAcceptFiles sets
//! or clears the window's WS_EX_ACCEPTFILES extended style (user32's
//! GetWindowLongA/SetWindowLongW), as Windows 2000's shell32 does.

use rtl::gdi::Point;

use crate::imports;

/// DROPFILES: a drop's HDROP's head.
#[repr(C)]
#[derive(Clone, Copy)]
struct DropFiles {
    p_files: u32,
    pt: Point,
    f_nc: u32,
    f_wide: u32,
}

/// The index of DragQueryFile's count query.
const COUNT_QUERY: u32 = 0xFFFF_FFFF;

/// WS_EX_ACCEPTFILES: the extended style of a window accepting dropped files.
const WS_EX_ACCEPTFILES: i32 = 0x10;

/// The unit at `at` of a file list: one byte, or a UTF-16 unit where the list is wide.
unsafe fn read_unit(at: usize, wide: bool) -> u32 {
    if wide {
        // SAFETY: the locked block's file list, read unit by unit.
        unsafe { (at as *const u16).read() as u32 }
    } else {
        // SAFETY: as above.
        unsafe { (at as *const u8).read() as u32 }
    }
}

/// `at` advanced past one NUL-terminated string of the list's width.
unsafe fn past_string(mut at: usize, wide: bool) -> usize {
    let unit = if wide { 2 } else { 1 };
    // SAFETY: the locked block's file list, read unit by unit.
    while unsafe { read_unit(at, wide) } != 0 {
        at += unit;
    }
    at + unit
}

/// GlobalLock of the drop's HDROP: its data address; 0 for NULL or a handle naming no block.
fn lock(hdrop: usize) -> usize {
    if hdrop == 0 {
        return 0;
    }
    imports::global_lock(hdrop)
}

/// The requested path of a file list converted into the other width, copied into `lp_file` (of
/// `cb` units, the NUL included): the path's length in the copied width, without the NUL. Called
/// where the list's width differs from the wanted one, so `want_ansi` tells the list's width too.
///
/// # Safety
///
/// `list` is the locked list's path of `len` units in its own width; `lp_file` holds `cb` units.
unsafe fn convert(list: usize, len: u32, lp_file: usize, cb: u32, want_ansi: bool) -> u32 {
    // Room for all but the NUL.
    let take = cb - 1;
    if want_ansi {
        // The list is wide: WideCharToMultiByte, with no room first for the length.
        // SAFETY: the locked list's path; no destination, no length asked for.
        let target = unsafe {
            imports::wide_char_to_multi_byte(
                list as *const u16,
                len as i32,
                core::ptr::null_mut(),
                0,
            )
        };
        // SAFETY: the path of min(take, len) units and the NUL, into the caller's buffer.
        unsafe {
            imports::wide_char_to_multi_byte(
                list as *const u16,
                take.min(len) as i32 + 1,
                lp_file as *mut u8,
                cb as i32,
            )
        };
        target as u32
    } else {
        // The list is ANSI: MultiByteToWideChar, with no room first for the length.
        // SAFETY: as above.
        let target = unsafe {
            imports::multi_byte_to_wide_char(
                list as *const u8,
                len as i32,
                core::ptr::null_mut(),
                0,
            )
        };
        // SAFETY: the path of min(take, len) bytes and the NUL, into the caller's buffer.
        unsafe {
            imports::multi_byte_to_wide_char(
                list as *const u8,
                take.min(len) as i32 + 1,
                lp_file as *mut u16,
                cb as i32,
            )
        };
        target as u32
    }
}

/// DragQueryFileA/W's core: `i_file` 0xFFFFFFFF counts the files; otherwise the `i_file`-th path
/// copied into `lp_file` (of `cb` units, the NUL included): the path's length in the copied width,
/// without the NUL; 0 for an index past the list. A HDROP that cannot be locked answers the
/// index unchanged. `want_ansi` selects the copied width.
///
/// # Safety
///
/// `hdrop` is the caller's drop handle; `lp_file` holds `cb` units of the copied width.
unsafe fn query(hdrop: usize, i_file: u32, lp_file: usize, cb: u32, want_ansi: bool) -> u32 {
    let at = lock(hdrop);
    if at == 0 {
        return i_file;
    }
    // SAFETY: the locked block holds a DROPFILES at its head, read whole. Only the NT layout is
    // read: a Win31-style HDROP (its pFiles the 16-bit header's size) is not distinguished, which
    // no drop the corpus fabricates or the shell builds uses.
    let head = unsafe { core::ptr::read(at as *const DropFiles) };
    let wide = head.p_files as usize == core::mem::size_of::<DropFiles>() && head.f_wide != 0;
    let unit = if wide { 2 } else { 1 };
    let mut list = at + head.p_files as usize;
    // Walk to the iFile-th path, or past the list's end counting them all.
    let mut i: u32 = 0;
    // SAFETY: the locked block's file list, walked to the iFile-th path or its end.
    while (i_file == COUNT_QUERY || i != i_file) && unsafe { read_unit(list, wide) } != 0 {
        // SAFETY: the locked block's file list, one path skipped.
        list = unsafe { past_string(list, wide) };
        i += 1;
    }
    if i_file == COUNT_QUERY {
        imports::global_unlock(hdrop);
        return i;
    }
    // The requested path's length in the list's units, without the NUL (0 past the list's end).
    let mut len: u32 = 0;
    // SAFETY: the locked block's file list, the requested path's length read unit by unit.
    while unsafe { read_unit(list + len as usize * unit, wide) } != 0 {
        len += 1;
    }
    let answer = if len == 0 || cb == 0 || lp_file == 0 {
        len
    } else if wide == !want_ansi {
        // Same width: copy min(cb - 1, len) units and the NUL.
        let take = (cb - 1).min(len) as usize * unit;
        // SAFETY: the locked list's path copied into the caller's buffer of `cb` units, both
        // within their blocks.
        unsafe { core::ptr::copy_nonoverlapping(list as *const u8, lp_file as *mut u8, take) };
        if wide {
            // SAFETY: the copy's NUL, a whole UTF-16 unit, at the caller's buffer's end.
            unsafe {
                core::ptr::write((lp_file as *mut u8).wrapping_add(take).cast::<u16>(), 0u16)
            };
        } else {
            // SAFETY: the copy's NUL byte, at the caller's buffer's end.
            unsafe { core::ptr::write((lp_file as *mut u8).wrapping_add(take), 0u8) };
        }
        len
    } else {
        // The other width: through the code page.
        // SAFETY: the locked list's path and the caller's buffer, of the sizes given.
        unsafe { convert(list, len, lp_file, cb, want_ansi) }
    };
    imports::global_unlock(hdrop);
    answer
}

/// DragQueryFileA: the ANSI form of [`query`].
///
/// # Safety
///
/// `hdrop` is the caller's drop handle; `lp_file` holds `cb` bytes.
#[unsafe(export_name = "f2k_export_DragQueryFileA")]
pub unsafe extern "system" fn drag_query_file_a(
    hdrop: usize,
    i_file: u32,
    lp_file: usize,
    cb: u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { query(hdrop, i_file, lp_file, cb, true) }
}

/// DragQueryFileW: the UTF-16 form of [`query`].
///
/// # Safety
///
/// `hdrop` is the caller's drop handle; `lp_file` holds `cb` UTF-16 units.
#[unsafe(export_name = "f2k_export_DragQueryFileW")]
pub unsafe extern "system" fn drag_query_file_w(
    hdrop: usize,
    i_file: u32,
    lp_file: usize,
    cb: u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { query(hdrop, i_file, lp_file, cb, false) }
}

/// DragQueryPoint: the drop's point into `pt`; nonzero (the window the drop lands on) where the
/// drop is in the window's client area, NULL for a HDROP that cannot be locked.
///
/// # Safety
///
/// `hdrop` is the caller's drop handle; `pt` is the caller's POINT.
#[unsafe(export_name = "f2k_export_DragQueryPoint")]
pub unsafe extern "system" fn drag_query_point(hdrop: usize, pt: usize) -> usize {
    if pt == 0 {
        return 0;
    }
    let at = lock(hdrop);
    if at == 0 {
        return 0;
    }
    // SAFETY: the locked block's DROPFILES head, read whole; the caller's POINT, written whole.
    // As in DragQueryFile, only the NT layout is read: a Win31-style HDROP is not distinguished.
    let head = unsafe { core::ptr::read(at as *const DropFiles) };
    // SAFETY: the caller's POINT, written whole.
    unsafe { core::ptr::write(pt as *mut Point, head.pt) };
    imports::global_unlock(hdrop);
    let f_nc = head.f_nc;
    if f_nc != 0 {
        0
    } else {
        1
    }
}

/// DragFinish: the drop's HDROP freed.
///
/// # Safety
///
/// `hdrop` is the caller's drop handle (NULL is refused by kernel32's GlobalFree, harmlessly).
#[unsafe(export_name = "f2k_export_DragFinish")]
pub unsafe extern "system" fn drag_finish(hdrop: usize) {
    imports::global_free(hdrop);
}

/// DragAcceptFiles: the window set to accept (`fAccept`) or refuse dropped files, through its
/// WS_EX_ACCEPTFILES extended style.
///
/// # Safety
///
/// `hwnd` is the caller's window.
#[unsafe(export_name = "f2k_export_DragAcceptFiles")]
pub unsafe extern "system" fn drag_accept_files(hwnd: usize, f_accept: u32) {
    let mut exstyle = imports::window_exstyle(hwnd);
    if f_accept != 0 {
        exstyle |= WS_EX_ACCEPTFILES;
    } else {
        exstyle &= !WS_EX_ACCEPTFILES;
    }
    imports::set_window_exstyle(hwnd, exstyle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::{self, WINDOW_EXSTYLES};

    /// A fabricated HDROP listing `first` and `second`, ANSI or wide.
    fn make_hdrop(wide: bool, first: &str, second: &str) -> usize {
        let head = core::mem::size_of::<DropFiles>();
        let bytes = if wide {
            let units = first.encode_utf16().count() + 1 + second.encode_utf16().count() + 1 + 1;
            head + units * 2
        } else {
            head + first.len() + 1 + second.len() + 1 + 1
        };
        // SAFETY: the stand-ins' global memory.
        let hdrop = unsafe { host::GlobalAlloc(0, bytes) };
        assert_ne!(hdrop, 0);
        // SAFETY: the block just allocated.
        let at = unsafe { host::GlobalLock(hdrop) } as *mut u8;
        unsafe {
            let head_ptr = at as *mut DropFiles;
            (*head_ptr).p_files = head as u32;
            (*head_ptr).pt = Point { x: 11, y: -7 };
            (*head_ptr).f_nc = 0;
            (*head_ptr).f_wide = wide as u32;
            let list = at.add(head);
            if wide {
                let list = list as *mut u16;
                for (i, unit) in first.encode_utf16().chain(core::iter::once(0)).enumerate() {
                    *list.add(i) = unit;
                }
                let base = first.encode_utf16().count() + 1;
                for (i, unit) in second
                    .encode_utf16()
                    .chain(core::iter::once(0))
                    .chain(core::iter::once(0))
                    .enumerate()
                {
                    *list.add(base + i) = unit;
                }
            } else {
                core::ptr::copy_nonoverlapping(first.as_ptr(), list, first.len());
                *list.add(first.len()) = 0;
                let base = first.len() + 1;
                core::ptr::copy_nonoverlapping(second.as_ptr(), list.add(base), second.len());
                *list.add(base + second.len()) = 0;
                *list.add(base + second.len() + 1) = 0;
            }
        }
        // SAFETY: the block just locked above.
        unsafe { host::GlobalUnlock(hdrop) };
        hdrop
    }

    /// The ANSI list's two paths.
    const KID: &str = "C:\\SCRATCH\\KID.EXE";
    const NOTE: &str = "C:\\SCRATCH\\NOTE.TXT";

    #[test]
    fn query_counts_indexes_and_copies_ansi_paths() {
        let hdrop = make_hdrop(false, KID, NOTE);
        let mut buf = [0u8; 260];
        // The count query.
        assert_eq!(unsafe { drag_query_file_a(hdrop, COUNT_QUERY, 0, 0) }, 2);
        // Per-index copies, the length without the NUL answered.
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 0, buf.as_mut_ptr() as usize, buf.len() as u32) },
            KID.len() as u32
        );
        assert_eq!(&buf[..KID.len()], KID.as_bytes());
        assert_eq!(buf[KID.len()], 0);
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 1, buf.as_mut_ptr() as usize, buf.len() as u32) },
            NOTE.len() as u32
        );
        assert_eq!(&buf[..NOTE.len()], NOTE.as_bytes());
        // Out of range: 0.
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 2, buf.as_mut_ptr() as usize, buf.len() as u32) },
            0
        );
        // NULL buffer and too-small buffer: the length, no copy.
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 0, 0, 0) },
            KID.len() as u32
        );
        buf[..4].fill(0xAA);
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 0, buf.as_mut_ptr() as usize, 3) },
            KID.len() as u32
        );
        assert_eq!(&buf[..2], &KID.as_bytes()[..2]);
        assert_eq!(buf[2], 0);
        assert_eq!(buf[3], 0xAA);
        // A NULL HDROP answers the index unchanged.
        assert_eq!(
            unsafe { drag_query_file_a(0, COUNT_QUERY, 0, 0) },
            COUNT_QUERY
        );
        // Every query locked and unlocked the HDROP in pairs.
        assert_eq!(host::lock_count(hdrop), 0);
        unsafe { drag_finish(hdrop) };
    }

    #[test]
    fn query_reads_a_wide_list_through_the_w_form() {
        let hdrop = make_hdrop(true, KID, NOTE);
        let mut buf = [0xAAAAu16; 260];
        assert_eq!(unsafe { drag_query_file_w(hdrop, COUNT_QUERY, 0, 0) }, 2);
        assert_eq!(
            unsafe { drag_query_file_w(hdrop, 0, buf.as_mut_ptr() as usize, buf.len() as u32) },
            KID.encode_utf16().count() as u32
        );
        let text: Vec<u16> = buf[..KID.encode_utf16().count()].to_vec();
        assert_eq!(text, KID.encode_utf16().collect::<Vec<u16>>());
        // The terminating NUL is a whole UTF-16 unit, both bytes zero.
        assert_eq!(buf[KID.encode_utf16().count()], 0);
        assert_eq!(buf[KID.encode_utf16().count() + 1], 0xAAAA);
        assert_eq!(
            unsafe { drag_query_file_w(hdrop, 5, buf.as_mut_ptr() as usize, buf.len() as u32) },
            0
        );
        unsafe { drag_finish(hdrop) };
    }

    #[test]
    fn query_converts_a_wide_list_for_the_a_form() {
        let hdrop = make_hdrop(true, KID, NOTE);
        let mut buf = [0u8; 260];
        assert_eq!(
            unsafe { drag_query_file_a(hdrop, 1, buf.as_mut_ptr() as usize, buf.len() as u32) },
            NOTE.len() as u32
        );
        assert_eq!(&buf[..NOTE.len()], NOTE.as_bytes());
        unsafe { drag_finish(hdrop) };
    }

    #[test]
    fn query_point_writes_the_drop_point_and_answers_the_client_area() {
        let hdrop = make_hdrop(false, KID, NOTE);
        let mut pt = Point { x: 0, y: 0 };
        assert_eq!(
            unsafe { drag_query_point(hdrop, &mut pt as *mut Point as usize) },
            1
        );
        assert_eq!((pt.x, pt.y), (11, -7));
        // Every path locks and unlocks the HDROP in pairs, a NULL pt included.
        assert_eq!(host::lock_count(hdrop), 0);
        assert_eq!(unsafe { drag_query_point(hdrop, 0) }, 0);
        assert_eq!(host::lock_count(hdrop), 0);
        assert_eq!(
            unsafe { drag_query_point(0, &mut pt as *mut Point as usize) },
            0
        );
        unsafe { drag_finish(hdrop) };
    }

    #[test]
    fn finish_frees_the_hdrop_and_tolerates_null() {
        let hdrop = make_hdrop(false, KID, NOTE);
        assert!(host::live_globals().contains(&hdrop));
        unsafe { drag_finish(hdrop) };
        assert!(!host::live_globals().contains(&hdrop));
        // NULL: GlobalFree refuses it, no crash.
        unsafe { drag_finish(0) };
        assert!(host::live_globals().is_empty());
    }

    #[test]
    fn accept_files_sets_and_clears_the_window_exstyle() {
        let hwnd = 0x5150;
        WINDOW_EXSTYLES.with(|w| w.borrow_mut().push((hwnd, 0x40)));
        unsafe { drag_accept_files(hwnd, 1) };
        assert_eq!(
            unsafe { host::GetWindowLongA(hwnd, imports::GWL_EXSTYLE) },
            0x40 | WS_EX_ACCEPTFILES
        );
        unsafe { drag_accept_files(hwnd, 0) };
        assert_eq!(
            unsafe { host::GetWindowLongA(hwnd, imports::GWL_EXSTYLE) },
            0x40
        );
        WINDOW_EXSTYLES.with(|w| w.borrow_mut().clear());
    }
}
