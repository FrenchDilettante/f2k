//! The DC services' stand-ins: the one DC's opening, objects, attributes, saved states, mapping,
//! fills and pixels, with the kernel's rules.

use super::*;

/// The primary display, by a null name or `\\.\DISPLAY1`: the DC reopened at its defaults.
pub unsafe extern "system" fn NtGdiOpenDCW(device: *const u16, dc: *mut u32) -> u32 {
    served();
    // SAFETY: the tests' own NUL-terminated name.
    let name = (!device.is_null()).then(|| unsafe { rtl::cstr::units_until_nul(device) }.to_vec());
    OPENED.with(|opened| opened.borrow_mut().push(name.clone()));
    if name.is_some_and(|name| String::from_utf16_lossy(&name) != "\\\\.\\DISPLAY1") {
        return STATUS_INVALID_PARAMETER;
    }
    HOST_DC.with(|state| *state.borrow_mut() = HostDc::new());
    answer(dc, DC as u32)
}

pub unsafe extern "system" fn NtGdiDeleteObjectApp(object: usize) -> u32 {
    if global_object_kind(object as u32).is_some() {
        served();
        return 0;
    }
    if is_brush_object(object as u32) {
        served();
        BRUSHES.with(|brushes| {
            brushes
                .borrow_mut()
                .retain(|&(brush, _)| brush as usize != object)
        });
        return 0;
    }
    with_dc(object, |state| {
        state.open = false;
        0
    })
}

pub unsafe extern "system" fn NtGdiGetStockObject(index: u32, object: *mut u32) -> u32 {
    served();
    match stock_handle(index) {
        Some(handle) => answer(object, handle),
        None => STATUS_INVALID_PARAMETER,
    }
}

/// The kernel's rule: a global object of the kind, or a brush object for a brush, is selected;
/// another object is STATUS_OBJECT_TYPE_MISMATCH, a handle that names none
/// STATUS_INVALID_HANDLE.
fn select(dc: usize, kind: u32, object: usize, previous: *mut u32) -> u32 {
    with_dc(dc, |state| {
        if kind == OBJ_FONT && font_object(object).is_some() {
            fonts(|fonts| fonts.selected = Some(object));
            return answer(previous, core::mem::replace(&mut state.font, object as u32));
        }
        if kind == OBJ_FONT {
            fonts(|fonts| fonts.selected = None);
        }
        let slot = match kind {
            OBJ_BRUSH => &mut state.brush,
            OBJ_PEN => &mut state.pen,
            _ => &mut state.font,
        };
        let object = object as u32;
        let live = global_object_kind(object).is_some() || is_brush_object(object);
        match object_kind(object) {
            Some(found) if found == kind && live => {
                answer(previous, core::mem::replace(slot, object))
            }
            Some(_) if live => STATUS_OBJECT_TYPE_MISMATCH,
            _ => STATUS_INVALID_HANDLE,
        }
    })
}

pub unsafe extern "system" fn NtGdiCreateSolidBrush(color: u32, brush: *mut u32) -> u32 {
    served();
    let handle = BRUSHES.with(|brushes| {
        let mut brushes = brushes.borrow_mut();
        let handle = brushes.last().map_or(FIRST_BRUSH, |&(last, _)| last + 4);
        brushes.push((handle, color & RGB_MASK));
        handle
    });
    answer(brush, handle)
}

/// The DC's points, as the kernel keeps them: its origin, its current position and the mapping's
/// extents and origins; another point is not served.
pub unsafe extern "system" fn NtGdiGetDCPoint(dc: usize, which: u32, point: *mut Point) -> u32 {
    with_dc(dc, |state| {
        let (x, y) = match which {
            crate::imports::DCPT_DC_ORG => state.origin,
            DCPT_CURRENT_POSITION => state.current,
            DCPT_VIEWPORT_EXT => state.viewport_ext,
            DCPT_WINDOW_EXT => state.window_ext,
            DCPT_VIEWPORT_ORG => state.viewport_org,
            DCPT_WINDOW_ORG => state.window_org,
            _ => return STATUS_NOT_IMPLEMENTED,
        };
        // SAFETY: the tests' own POINT.
        unsafe { point.write(Point { x, y }) };
        0
    })
}

/// The saved states, by their levels: the DC's level counted alone.
pub unsafe extern "system" fn NtGdiSaveDC(dc: usize, level: *mut u32) -> u32 {
    with_dc(dc, |state| {
        state.saves += 1;
        answer(level, state.saves)
    })
}

pub unsafe extern "system" fn NtGdiRestoreDC(dc: usize, level: i32) -> u32 {
    with_dc(dc, |state| {
        let target = if level < 0 {
            state.saves as i32 + level + 1
        } else {
            level
        };
        if level == 0 || target < 1 || target > state.saves as i32 {
            return STATUS_INVALID_PARAMETER;
        }
        state.saves = target as u32 - 1;
        0
    })
}

/// The isotropic adjustment asked for: counted.
pub unsafe extern "system" fn NtGdiComputeXformCoefficients(dc: usize) -> u32 {
    with_dc(dc, |state| {
        state.fixes += 1;
        0
    })
}

/// The mapping as MM_TEXT's: the origins alone move a point.
pub unsafe extern "system" fn NtGdiTransformPoints(
    dc: usize,
    points_in: *const Point,
    points_out: *mut Point,
    count: u32,
    mode: u32,
) -> u32 {
    with_dc(dc, |state| {
        let sign = if mode == XFP_LPTODP { 1 } else { -1 };
        for index in 0..count as usize {
            // SAFETY: the tests' own POINTs.
            let point = unsafe { points_in.wrapping_add(index).read() };
            let offset = |at: i32, window: i32, viewport: i32| at + sign * (viewport - window);
            let point = Point {
                x: offset(point.x, state.window_org.0, state.viewport_org.0),
                y: offset(point.y, state.window_org.1, state.viewport_org.1),
            };
            // SAFETY: as above.
            unsafe { points_out.wrapping_add(index).write(point) };
        }
        0
    })
}

pub unsafe extern "system" fn NtGdiFlush() -> u32 {
    served();
    0
}

pub unsafe extern "system" fn NtGdiPatBlt(
    dc: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    rop: u32,
) -> u32 {
    with_dc(dc, |state| {
        if !rop_is_sourceless(rop) {
            return STATUS_INVALID_PARAMETER;
        }
        let fill = Fill {
            x,
            y,
            width,
            height,
            rop,
            brush: state.brush,
        };
        FILLS.with(|fills| fills.borrow_mut().push(fill));
        0
    })
}

pub unsafe extern "system" fn NtGdiSelectBrush(dc: usize, object: usize, out: *mut u32) -> u32 {
    select(dc, OBJ_BRUSH, object, out)
}

pub unsafe extern "system" fn NtGdiSelectPen(dc: usize, object: usize, out: *mut u32) -> u32 {
    select(dc, OBJ_PEN, object, out)
}

pub unsafe extern "system" fn NtGdiSelectFont(dc: usize, object: usize, out: *mut u32) -> u32 {
    select(dc, OBJ_FONT, object, out)
}

pub unsafe extern "system" fn NtGdiGetDCObject(dc: usize, kind: u32, object: *mut u32) -> u32 {
    with_dc(dc, |state| match kind {
        OBJ_BRUSH => answer(object, state.brush),
        OBJ_PEN => answer(object, state.pen),
        OBJ_FONT => answer(object, state.font),
        _ => STATUS_INVALID_PARAMETER,
    })
}

pub unsafe extern "system" fn NtGdiGetDCDword(dc: usize, index: u32, value: *mut u32) -> u32 {
    with_dc(dc, |state| match index {
        DC_TEXT_COLOR => answer(value, state.text_color),
        DC_BK_COLOR => answer(value, state.bk_color),
        DC_BK_MODE => answer(value, state.bk_mode),
        DC_MAP_MODE => answer(value, state.map_mode),
        DC_TEXT_ALIGN => answer(value, state.text_align),
        DC_CHAR_EXTRA => answer(value, state.char_extra),
        DC_BREAK_EXTRA => answer(value, state.break_extra),
        DC_BREAK_COUNT => answer(value, state.break_count),
        DC_OBJECT_TYPE => answer(value, OBJ_DC),
        _ => STATUS_INVALID_PARAMETER,
    })
}

pub unsafe extern "system" fn NtGdiGetAndSetDCDword(
    dc: usize,
    index: u32,
    value: u32,
    previous: *mut u32,
) -> u32 {
    with_dc(dc, |state| {
        let scalable = matches!(state.map_mode, MM_ISOTROPIC | MM_ANISOTROPIC);
        let coordinate = match index {
            DC_WINDOW_ORG_X => Some(&mut state.window_org.0),
            DC_WINDOW_ORG_Y => Some(&mut state.window_org.1),
            DC_VIEWPORT_ORG_X => Some(&mut state.viewport_org.0),
            DC_VIEWPORT_ORG_Y => Some(&mut state.viewport_org.1),
            DC_WINDOW_EXT_X if scalable && value != 0 => Some(&mut state.window_ext.0),
            DC_WINDOW_EXT_Y if scalable && value != 0 => Some(&mut state.window_ext.1),
            DC_VIEWPORT_EXT_X if scalable && value != 0 => Some(&mut state.viewport_ext.0),
            DC_VIEWPORT_EXT_Y if scalable && value != 0 => Some(&mut state.viewport_ext.1),
            _ => None,
        };
        if let Some(coordinate) = coordinate {
            return answer(
                previous,
                core::mem::replace(coordinate, value as i32) as u32,
            );
        }
        let field = match index {
            DC_TEXT_COLOR => &mut state.text_color,
            DC_BK_COLOR => &mut state.bk_color,
            DC_BK_MODE if matches!(value, TRANSPARENT | OPAQUE) => &mut state.bk_mode,
            DC_MAP_MODE if (MM_TEXT..=MM_ANISOTROPIC).contains(&value) => &mut state.map_mode,
            DC_TEXT_ALIGN => &mut state.text_align,
            DC_CHAR_EXTRA => &mut state.char_extra,
            DC_BREAK_EXTRA => &mut state.break_extra,
            DC_BREAK_COUNT => &mut state.break_count,
            _ => return STATUS_INVALID_PARAMETER,
        };
        answer(previous, core::mem::replace(field, value))
    })
}

pub unsafe extern "system" fn NtGdiSetPixel(
    dc: usize,
    x: i32,
    y: i32,
    color: u32,
    set: *mut u32,
) -> u32 {
    with_dc(dc, |state| {
        PIXELS.with(|pixels| pixels.borrow_mut().push((x, y, color & RGB_MASK)));
        if (x, y) != (100, 100) {
            return answer(set, CLR_INVALID);
        }
        state.pixel = color & RGB_MASK;
        answer(set, state.pixel)
    })
}

/// The current position moved, the one it had into the POINT at `previous` (unless null).
pub unsafe extern "system" fn NtGdiMoveTo(dc: usize, x: i32, y: i32, previous: *mut Point) -> u32 {
    with_dc(dc, |state| {
        if !previous.is_null() {
            // SAFETY: the tests' own POINT.
            unsafe {
                previous.write(Point {
                    x: state.current.0,
                    y: state.current.1,
                })
            };
        }
        state.current = (x, y);
        0
    })
}

/// The figures whose point counts are `counts` drawn: recorded; a count below 2 or none at all
/// is STATUS_INVALID_PARAMETER, as the kernel's.
pub unsafe extern "system" fn NtGdiPolyPolyDraw(
    dc: u32,
    points: *const u8,
    counts: *const u32,
    count: u32,
    function: u32,
    result: *mut u32,
) -> u32 {
    served();
    if count == 0 || count as usize > 32 {
        return STATUS_INVALID_PARAMETER;
    }
    let counts = core::slice::from_raw_parts(counts, count as usize);
    let total: usize = counts.iter().map(|&c| c as usize).sum();
    if counts.iter().any(|&c| c < 2) || total > 4096 {
        return STATUS_INVALID_PARAMETER;
    }
    let points = core::slice::from_raw_parts(points as *const Point, total).to_vec();
    let counts = counts.to_vec();
    if dc as usize != DC {
        return STATUS_INVALID_HANDLE;
    }
    DRAWS.with(|draws| {
        draws
            .borrow_mut()
            .push((dc as usize, points, counts, function))
    });
    // SAFETY: the tests' own result.
    unsafe { result.write(1) };
    0
}

pub unsafe extern "system" fn NtGdiGetPixel(dc: usize, x: i32, y: i32, color: *mut u32) -> u32 {
    with_dc(dc, |state| {
        answer(
            color,
            match (x, y) {
                (100, 100) => state.pixel,
                (0..SCREEN_WIDTH, 0..SCREEN_HEIGHT) => DEFAULT_BK_COLOR,
                _ => CLR_INVALID,
            },
        )
    })
}
