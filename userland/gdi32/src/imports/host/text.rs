//! The text services' stand-ins: the text drawn and measured recorded, in the stand-in's font.

use super::*;

pub unsafe extern "system" fn NtGdiExtTextOutW(
    dc: usize,
    x: i32,
    y: i32,
    options: u32,
    rect: *const Rect,
    string: *const u16,
    count: u32,
    dx: *const i32,
) -> u32 {
    with_dc(dc, |_| {
        // SAFETY: the tests' own rectangle, string and advances, of the lengths given.
        let rect = (!rect.is_null()).then(|| unsafe { rect.read() });
        // SAFETY: as above.
        let units = unsafe { items(string, count as usize) }.to_vec();
        // SAFETY: as above.
        let dx = (!dx.is_null()).then(|| unsafe { items(dx, count as usize) }.to_vec());
        let call = TextCall {
            dc,
            x,
            y,
            options,
            rect,
            units,
            dx,
        };
        TEXT.with(|text| text.borrow_mut().push(call));
        0
    })
}

pub unsafe extern "system" fn NtGdiGetTextMetricsW(dc: usize, metric: *mut TextMetricW) -> u32 {
    with_dc(dc, |_| {
        // SAFETY: the tests' own structure.
        unsafe {
            metric.write(TextMetricW {
                height: 16,
                ave_char_width: 8,
                first_char: 0x20,
                last_char: 0x20AC,
                ..TextMetricW::default()
            })
        };
        0
    })
}

pub unsafe extern "system" fn NtGdiGetTextExtent(
    dc: usize,
    string: *const u16,
    count: u32,
    size: *mut Size,
    flags: u32,
) -> u32 {
    with_dc(dc, |state| {
        // SAFETY: the tests' own string and SIZE.
        let units = unsafe { items(string, count as usize) }.to_vec();
        TEXT.with(|text| {
            text.borrow_mut().push(TextCall {
                dc,
                x: 0,
                y: 0,
                options: 0,
                rect: None,
                units: units.clone(),
                dx: None,
            })
        });
        // The GTEEFL_INDICES units are glyph indices over an outline face, the characters' codes
        // over a raster-style one (measured as characters).
        let as_glyphs = flags & GTEEFL_INDICES != 0 && !state.raster_face;
        let mut width = 0i32;
        for &unit in &units {
            let unit = if as_glyphs {
                unit.wrapping_add(0x1D)
            } else {
                unit
            };
            width += host_advance(unit) + state.char_extra as i32;
        }
        let extent = Size {
            cx: width,
            cy: if count == 0 { 0 } else { 16 },
        };
        // SAFETY: as above.
        unsafe { size.write(extent) };
        0
    })
}

/// The stand-in's font: every character 8 pixels wide, but 'i', 'l' and the space 4, 16 high.
/// A raster-style face's glyph index of a character is its code; an outline face's maps through
/// its cmap, where the glyph of an index is the character that index plus 0x1D stands for ('H'
/// the glyph 0x2B); the missing glyph is 0.
pub fn host_advance(unit: u16) -> i32 {
    match unit {
        0x20 | 0x69 | 0x6C => 4,
        _ => 8,
    }
}

pub unsafe extern "system" fn NtGdiGetTextExtentExW(
    dc: usize,
    string: *const u16,
    count: u32,
    max: u32,
    fit: *mut u32,
    dx: *mut i32,
    size: *mut Size,
    flags: u32,
) -> u32 {
    with_dc(dc, |state| {
        // SAFETY: the tests' own string (units, or glyph indices with GTEEFL_INDICES).
        let units = unsafe { items(string, count as usize) }.to_vec();
        let mut width = 0i32;
        let mut fitted = 0u32;
        for (index, &unit) in units.iter().enumerate() {
            let unit = if flags & GTEEFL_INDICES != 0 {
                unit.wrapping_add(0x1D)
            } else {
                unit
            };
            width += host_advance(unit) + state.char_extra as i32;
            if i64::from(width) <= i64::from(max) && fitted == index as u32 {
                fitted += 1;
            }
            if !dx.is_null() {
                // SAFETY: the tests' own array, `count` long.
                unsafe { dx.wrapping_add(index).write(width) };
            }
        }
        if !fit.is_null() {
            // SAFETY: the tests' own fit.
            unsafe { fit.write(fitted) };
        }
        let extent = Size {
            cx: width,
            cy: if count == 0 { 0 } else { 16 },
        };
        // SAFETY: the tests' own SIZE.
        unsafe { size.write(extent) };
        0
    })
}

pub unsafe extern "system" fn NtGdiGetGlyphIndicesW(
    dc: usize,
    string: *const u16,
    count: u32,
    glyphs: *mut u16,
    _flags: u32,
    converted: *mut u32,
) -> u32 {
    with_dc(dc, |state| {
        // SAFETY: the tests' own string and array, `count` long.
        for (index, &unit) in unsafe { items(string, count as usize) }.iter().enumerate() {
            // A raster-style face's glyph index is the code itself; an outline face's maps
            // through its cmap (the glyph 0x1D below the character's).
            let glyph = if state.raster_face {
                unit
            } else {
                unit.saturating_sub(0x1D)
            };
            // SAFETY: as above.
            unsafe { glyphs.wrapping_add(index).write(glyph) };
        }
        answer(converted, count)
    })
}

pub unsafe extern "system" fn NtGdiGetTextCharsetInfo(
    dc: usize,
    signature: *mut FontSignature,
    _flags: u32,
    char_set: *mut u32,
) -> u32 {
    with_dc(dc, |_| {
        if !signature.is_null() {
            // SAFETY: the tests' own structure.
            unsafe {
                signature.write(FontSignature {
                    usb: [0; 4],
                    csb: [0x0000_0060, 0],
                })
            };
        }
        answer(char_set, u32::from(ANSI_CHARSET))
    })
}
