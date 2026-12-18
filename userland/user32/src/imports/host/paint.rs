//! The update regions, painting, the DCs and the display.

use core::mem::size_of;
use std::vec::Vec;

use rtl::display::*;
use rtl::gdi::Rect;
use rtl::pod::Pod;
use rtl::status::*;
use rtl::user::*;

use super::*;

/// The rectangle at `rect`, or none.
fn rect_at(rect: usize) -> Option<Rect> {
    // SAFETY: the tests' own rectangle.
    (rect != 0).then(|| unsafe { (rect as *const Rect).read_unaligned() })
}

pub unsafe extern "system" fn NtUserInvalidateRect(window: usize, rect: usize, erase: u32) -> u32 {
    let rect = rect_at(rect);
    wm(|wm| {
        status(wm.window(window).map(|w| {
            if !w.visible {
                return;
            }
            let client = Rect {
                left: 0,
                top: 0,
                right: w.rect.right - w.rect.left,
                bottom: w.rect.bottom - w.rect.top,
            };
            let added = rect.unwrap_or(client);
            w.update = Some(match w.update {
                None => (added, erase != 0),
                Some((old, pending)) => (
                    Rect {
                        left: old.left.min(added.left),
                        top: old.top.min(added.top),
                        right: old.right.max(added.right),
                        bottom: old.bottom.max(added.bottom),
                    },
                    pending || erase != 0,
                ),
            });
        }))
    })
}

pub unsafe extern "system" fn NtUserValidateRect(window: usize, _rect: usize) -> u32 {
    wm(|wm| status(wm.window(window).map(|w| w.update = None)))
}

/// RedrawWindow: no frames or children here; RDW_INVALIDATE is InvalidateRect's, RDW_VALIDATE
/// ValidateRect's.
pub unsafe extern "system" fn NtUserRedrawWindow(
    window: usize,
    rect: usize,
    _region: usize,
    flags: u32,
) -> u32 {
    if flags & rtl::user::RDW_INVALIDATE != 0 {
        // SAFETY: the caller's rectangle, or none.
        return unsafe {
            NtUserInvalidateRect(window, rect, (flags & rtl::user::RDW_ERASE != 0) as u32)
        };
    }
    if flags & rtl::user::RDW_VALIDATE != 0 {
        // SAFETY: as above.
        return unsafe { NtUserValidateRect(window, rect) };
    }
    wm(|wm| status(wm.window(window).map(|_| ())))
}

/// InvalidateRgn: no regions here, so the whole client area.
pub unsafe extern "system" fn NtUserInvalidateRgn(
    window: usize,
    _region: usize,
    erase: u32,
) -> u32 {
    // SAFETY: no rectangle is read.
    unsafe { NtUserInvalidateRect(window, 0, erase) }
}

/// GetUpdateRgn: no regions here; the complexity is the update rectangle's.
pub unsafe extern "system" fn NtUserGetUpdateRgn(
    window: usize,
    _region: usize,
    _erase: u32,
    result: *mut u32,
) -> u32 {
    let answer = wm(|wm| wm.window(window).map(|w| w.update.is_some()));
    match answer {
        Ok(some) => {
            // SAFETY: the caller's out-pointer.
            unsafe { result.write(if some { 2 } else { 1 }) };
            0
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserGetUpdateRect(
    window: usize,
    rect: usize,
    erase: u32,
    result: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        wm.window(window).map(|w| match &mut w.update {
            None => (Rect::default(), 0),
            Some((update, pending)) => {
                let bits = if erase != 0 && *pending {
                    *pending = false;
                    UPDATE_NOT_EMPTY | UPDATE_ERASE
                } else {
                    UPDATE_NOT_EMPTY
                };
                (*update, bits)
            }
        })
    });
    match answer {
        Ok((update, bits)) => {
            // SAFETY: the caller's rectangle (or none) and out-pointer.
            unsafe {
                if rect != 0 {
                    (rect as *mut Rect).write_unaligned(update);
                }
                result.write(bits);
            }
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserBeginPaint(window: usize, paint: usize) -> u32 {
    let answer = wm(|wm| {
        let (rect, erase) = match wm.window(window) {
            Ok(w) => w.update.take().unwrap_or_default(),
            Err(status) => return Err(status),
        };
        if paint == 0 {
            return Err(STATUS_ACCESS_VIOLATION);
        }
        Ok(PaintStruct {
            hdc: wm.new_dc(),
            erase: erase as i32,
            paint: rect,
            ..PaintStruct::default()
        })
    });
    match answer {
        Ok(answer) => {
            // SAFETY: the caller's structure.
            unsafe { (paint as *mut PaintStruct).write_unaligned(answer) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserEndPaint(window: usize, paint: usize) -> u32 {
    if let Err(status) = wm(|wm| wm.window(window).map(|_| ())) {
        return status;
    }
    if paint == 0 {
        return STATUS_ACCESS_VIOLATION;
    }
    // SAFETY: the caller's structure.
    let hdc = unsafe { (paint as *const PaintStruct).read_unaligned() }.hdc;
    // SAFETY: no pointers.
    unsafe { DeleteDC(hdc as usize) };
    STATUS_SUCCESS
}

std::thread_local! {
    /// A test's override for the DC the next NtUserGetDC hands out (the canvas's own, to draw on
    /// it); none for the window manager's table's fresh DC, as without one.
    static GET_DC_OVERRIDE: core::cell::Cell<Option<u32>> = const { core::cell::Cell::new(None) };
}

/// Make the next GetDC hand out `dc` instead of a fresh DC of the table's (a test drawing through
/// a window's own DC).
pub fn get_dc_override(dc: u32) {
    GET_DC_OVERRIDE.with(|next| next.set(Some(dc)));
}

pub unsafe extern "system" fn NtUserGetDC(_window: usize, dc: *mut u32) -> u32 {
    let handle = GET_DC_OVERRIDE
        .with(|next| next.take())
        .unwrap_or_else(|| wm(Wm::new_dc));
    // SAFETY: the caller's out-pointer.
    unsafe { dc.write(handle) };
    STATUS_SUCCESS
}

/// The stand-ins' windows have no DC of their own (no CS_OWNDC or CS_CLASSDC): flags with neither
/// DCX_CACHE nor DCX_USESTYLE get no DC, as win32k answers.
pub unsafe extern "system" fn NtUserGetDCEx(
    window: usize,
    _region: usize,
    flags: u32,
    dc: *mut u32,
) -> u32 {
    if window != 0 && flags & (0x0000_0002 | 0x0001_0000) == 0 {
        // SAFETY: the caller's out-pointer.
        unsafe { dc.write(0) };
        return STATUS_SUCCESS;
    }
    // SAFETY: the caller's out-pointer.
    unsafe { NtUserGetDC(window, dc) }
}

pub unsafe extern "system" fn NtUserGetWindowDC(window: usize, dc: *mut u32) -> u32 {
    // SAFETY: the caller's out-pointer.
    unsafe { NtUserGetDC(window, dc) }
}

/// NtUserPaintDesktop: the desktop painted into a DC the GetDC stand-ins handed out (1), refused
/// for a memory DC (0, the call succeeding); STATUS_INVALID_HANDLE for a handle naming no DC.
pub unsafe extern "system" fn NtUserPaintDesktop(dc: usize, painted: *mut u32) -> u32 {
    wm(|wm| {
        let answer = if wm.mem_dcs.contains(&(dc as u32)) {
            0
        } else if wm.dcs.contains(&(dc as u32)) {
            1
        } else {
            // SAFETY: no out-pointer is written on a failure.
            return STATUS_INVALID_HANDLE;
        };
        // SAFETY: the caller's out-pointer.
        unsafe { painted.write(answer) };
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserEnumDisplaySettings(
    device: usize,
    mode: u32,
    dev_mode: usize,
    _flags: u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    if device != 0 {
        // SAFETY: the tests' own NUL-terminated name.
        let name = unsafe { rtl::cstr::units_until_nul(device as *const u16) };
        if name != "\\\\.\\DISPLAY1".encode_utf16().collect::<Vec<_>>() {
            return STATUS_INVALID_PARAMETER;
        }
    }
    // SAFETY: the caller's DEVMODEW, as long as its dmSize says.
    let size = unsafe { ((dev_mode + DEV_MODE_W_SIZE) as *const u16).read_unaligned() };
    if (size as usize) < DISPLAY_FIELDS_END_W {
        return STATUS_INVALID_PARAMETER;
    }
    let (width, height, current) = match mode {
        ENUM_CURRENT_SETTINGS => (SCREEN.right as u32, SCREEN.bottom as u32, true),
        0 => (LISTED_MODE.0, LISTED_MODE.1, false),
        _ => return STATUS_NO_MORE_ENTRIES,
    };
    // As win32k: its own version, the DEVMODEW ending at dmDisplayFrequency whatever the caller's
    // dmSize; the caller's bytes past it untouched.
    let mut described = DevModeW::zeroed();
    described.spec_version = DM_SPECVERSION;
    described.size = DISPLAY_FIELDS_END_W as u16;
    described.fields =
        DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY;
    if current {
        described.fields |= DM_POSITION | DM_LOGPIXELS;
    }
    described.log_pixels = 96;
    described.bits_per_pel = 32;
    described.pels_width = width;
    described.pels_height = height;
    described.display_frequency = 1;
    // SAFETY: the caller's DEVMODEW, at least DISPLAY_FIELDS_END_W long (its dmSize, checked).
    unsafe {
        core::ptr::copy_nonoverlapping(
            described.as_bytes().as_ptr(),
            dev_mode as *mut u8,
            DISPLAY_FIELDS_END_W,
        )
    };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserEnumDisplayDevices(
    device: usize,
    number: u32,
    out: usize,
    _flags: u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    if device != 0 {
        return STATUS_INVALID_PARAMETER;
    }
    // SAFETY: the caller's structure's cb.
    let cb = unsafe { (out as *const u32).read_unaligned() } as usize;
    if cb < DISPLAY_DEVICE_STATE_END_W {
        return STATUS_INVALID_PARAMETER;
    }
    let (name, string, id, key, state) = match number {
        0 => (
            "\\\\.\\DISPLAY1",
            "VBE Display Adapter",
            "PCI\\VEN_1234&DEV_1111&SUBSYS_00000000&REV_02\\3&13C0B0C5&0&10",
            "\\Registry\\Machine\\System\\CurrentControlSet\\Services\\VBE\\Device0",
            DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE,
        ),
        1 => (
            "\\\\.\\DISPLAY2",
            "VGA Text Display",
            "PCI\\VEN_1234&DEV_1111&SUBSYS_00000000&REV_02\\3&13C0B0C5&0&18",
            "\\Registry\\Machine\\System\\CurrentControlSet\\Services\\VGA\\Device0",
            DISPLAY_DEVICE_VGA_COMPATIBLE,
        ),
        _ => return STATUS_NO_MORE_ENTRIES,
    };
    let mut device = DisplayDeviceW::zeroed();
    device.cb = cb as u32;
    for (unit, value) in device.device_name.iter_mut().zip(name.encode_utf16()) {
        *unit = value;
    }
    for (unit, value) in device.device_string.iter_mut().zip(string.encode_utf16()) {
        *unit = value;
    }
    device.state_flags = state;
    for (unit, value) in device.device_id.iter_mut().zip(id.encode_utf16()) {
        *unit = value;
    }
    for (unit, value) in device.device_key.iter_mut().zip(key.encode_utf16()) {
        *unit = value;
    }
    let length = cb.min(size_of::<DisplayDeviceW>());
    // SAFETY: the caller's structure, as long as its cb says.
    unsafe { core::ptr::copy_nonoverlapping(device.as_bytes().as_ptr(), out as *mut u8, length) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserEnumDisplayMonitors(
    _dc: usize,
    clip: usize,
    monitors: *mut u32,
    rects: *mut Rect,
    count: u32,
    found: *mut u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    let part = match rect_at(clip) {
        None => SCREEN,
        Some(clip) => Rect {
            left: clip.left.max(0),
            top: clip.top.max(0),
            right: clip.right.min(SCREEN.right),
            bottom: clip.bottom.min(SCREEN.bottom),
        },
    };
    let total = (part.left < part.right && part.top < part.bottom) as u32;
    // SAFETY: the caller's arrays of `count` entries, and its count.
    unsafe {
        if total != 0 && count != 0 {
            monitors.write(PRIMARY_MONITOR_HANDLE);
            rects.write(part);
        }
        found.write(total);
    }
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserSetSysColors(
    count: u32,
    indexes: usize,
    colors: usize,
    _flags: u32,
) -> u32 {
    // SAFETY: the caller's arrays of `count` entries.
    let (indexes, colors) = unsafe {
        (
            items(indexes as *const u32, count as usize),
            items(colors as *const u32, count as usize),
        )
    };
    if indexes.iter().any(|&index| index as usize >= SYSTEM_COLORS) {
        return STATUS_INVALID_PARAMETER;
    }
    wm(|wm| {
        wm.colors
            .extend(indexes.iter().copied().zip(colors.iter().copied()))
    });
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserSystemParametersInfo(
    action: u32,
    _ui_param: u32,
    param: usize,
    _win_ini: u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    match action {
        SPI_GETWORKAREA => {
            let work = wm(|wm| wm.work_area);
            // SAFETY: the caller's RECT.
            unsafe { (param as *mut Rect).write_unaligned(work) };
            STATUS_SUCCESS
        }
        SPI_SETWORKAREA => {
            // The kernel's rules as far as the tests reach them: the probe of the rect first,
            // then the decision — a reversed rect refused carrying no error, an empty or
            // outside one STATUS_INVALID_PARAMETER.
            let Some(rect) = rect_at(param) else {
                return STATUS_ACCESS_VIOLATION;
            };
            if rect.right < rect.left || rect.bottom < rect.top {
                return STATUS_UNSUCCESSFUL;
            }
            if rect.is_empty() || SCREEN.intersect(rect) != rect {
                return STATUS_INVALID_PARAMETER;
            }
            wm(|wm| wm.work_area = rect);
            STATUS_SUCCESS
        }
        _ => STATUS_INVALID_PARAMETER,
    }
}
