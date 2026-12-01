//! DrawTextW and DrawTextA, DrawTextExW and DrawTextExA: the caller's string and RECT, and
//! DrawTextEx's DRAWTEXTPARAMS, handed to the layout ([`super::text`]).
//!
//! As Windows 2000's: DrawText is DrawTextEx with no parameters. DrawTextEx refuses parameters
//! whose cbSize is not the structure's (0, ERROR_INVALID_PARAMETER: the drawhelp capture's cbSize
//! 4) and writes uiLengthDrawn, the units the layout went through: the whole text. DT_MODIFYSTRING
//! with an ellipsis writes the first line so cut, and the text after it, back into the caller's
//! string, NUL-terminated, at most four units past its end (as the platform's documentation allows
//! the call to); the narrow forms write the ANSI code page's bytes.

use rtl::edge::{InBuf, InStr, InWStr, Out, OutBuf};
use rtl::gdi::Rect;
use rtl::winerror::ERROR_INVALID_PARAMETER;

use super::ellipsis::{Cut, DT_MODIFYSTRING};
use super::text::{log_undrawn_formats, Laid, Params, DT_CALCRECT};
use crate::imports;

/// DRAWTEXTPARAMS (winuser.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawTextParams {
    pub cb_size: u32,
    pub tab_length: i32,
    pub left_margin: i32,
    pub right_margin: i32,
    pub length_drawn: u32,
}

/// The units DT_MODIFYSTRING may write past the caller's text.
const ROOM: usize = 4;

/// DrawText's text as a slice: the caller's units when they are aligned, a copy on the process
/// heap otherwise (none when the heap has no room); `f` runs on them.
pub(super) fn with_units<R>(units: InBuf<u16>, f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    if let Some(units) = units.aligned() {
        return Some(f(units));
    }
    let mut block = imports::HeapBlock::new(2 * units.len())?;
    let copy = &mut block.units_mut()[..units.len()];
    units.copy_to(copy);
    Some(f(copy))
}

/// The text DT_MODIFYSTRING leaves, on the process heap, and its length in units.
type Modified = (imports::HeapBlock, usize);

/// The text DT_MODIFYSTRING leaves of `text` when its first line, ending at `end`, is cut by `cut`
/// (none when the heap has no room).
fn modified(text: &[u16], (end, cut): (usize, Cut)) -> Option<Modified> {
    let rest = &text[end..];
    let length = cut.len(end) + rest.len();
    let mut block = imports::HeapBlock::new(2 * length)?;
    let units = block.units_mut();
    let at = cut.write(&text[..end], units);
    units[at..at + rest.len()].copy_from_slice(rest);
    Some((block, length))
}

/// The DRAWTEXTPARAMS a DrawTextEx call names, as the layout reads them: none for no structure;
/// an error for one whose cbSize is not the structure's.
fn params_of(params: Option<&Out<DrawTextParams>>) -> Result<Params, ()> {
    let Some(params) = params else {
        return Ok(Params::default());
    };
    let read = params.get();
    if read.cb_size as usize != core::mem::size_of::<DrawTextParams>() {
        return Err(());
    }
    Ok(Params {
        tab_length: Some(read.tab_length),
        left: read.left_margin,
        right: read.right_margin,
    })
}

/// The layout of a DrawText or DrawTextEx call over its wide `text`: the caller's RECT written by
/// DT_CALCRECT and its parameters' uiLengthDrawn; the answer (0, ERROR_INVALID_PARAMETER, for
/// parameters of the wrong size), and the text DT_MODIFYSTRING leaves, for the caller's string once
/// the text is no longer read.
fn draw(
    dc: usize,
    text: &[u16],
    mut place: Out<Rect>,
    format: u32,
    mut params: Option<Out<DrawTextParams>>,
) -> (i32, Option<Modified>) {
    let Ok(read) = params_of(params.as_ref()) else {
        return (crate::failed(ERROR_INVALID_PARAMETER).unwrap_or(0), None);
    };
    let laid: Laid = super::text::lay_out(dc, text, place.get(), format, &read);
    if format & DT_CALCRECT != 0 {
        place.set(laid.rect);
    }
    if let Some(params) = params.as_mut() {
        let mut written = params.get();
        written.length_drawn = text.len() as u32;
        params.set(written);
    }
    let modified = laid
        .cut
        .filter(|_| format & DT_MODIFYSTRING != 0)
        .and_then(|cut| modified(text, cut));
    (laid.answer, modified)
}

/// DrawTextExW's work for DrawTextW and DrawTextExW: the call's arguments as the platform's.
///
/// # Safety
///
/// The caller's string (`count` units, or NUL-terminated for a negative count; written with
/// DT_MODIFYSTRING, four units past it), RECT and DRAWTEXTPARAMS (or null), as for the platform's.
unsafe fn draw_wide(
    entry: &rtl::stub::Entry,
    dc: usize,
    text: *mut u16,
    count: i32,
    rect: *mut Rect,
    format: u32,
    params: *mut DrawTextParams,
) -> i32 {
    let args = [
        dc,
        text as usize,
        count as usize,
        rect as usize,
        format as usize,
        params as usize,
    ];
    log_undrawn_formats(entry, format, &args.map(|arg| arg as u32 as u64));
    let units = if count < 0 {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InWStr::new(text) }.units()
    } else {
        // SAFETY: the caller's string, `count` long.
        unsafe { InBuf::new(text, count as usize) }
    };
    let length = units.len();
    // SAFETY: the caller's RECT.
    let place = unsafe { Out::new(rect) };
    // SAFETY: the caller's DRAWTEXTPARAMS, or null.
    let params = unsafe { Out::optional(params) };
    let drawn = with_units(units, |units| draw(dc, units, place, format, params));
    let (answer, modified) = drawn.unwrap_or((0, None));
    if let Some((block, length_modified)) = modified {
        let shown = length_modified.min(length + ROOM - 1);
        // SAFETY: the caller's string, which DT_MODIFYSTRING may write to four units past its end
        // (no longer read: the layout is done).
        let mut out = unsafe { OutBuf::new(text, length + ROOM) };
        out.put(&block.units()[..shown]);
        out.set(shown, 0);
    }
    answer
}

/// DrawTextExA's work for DrawTextA and DrawTextExA: the text converted to its wide form, then
/// DrawTextExW's drawing.
///
/// # Safety
///
/// As [`draw_wide`]'s, the string ANSI (`count` bytes).
unsafe fn draw_narrow(
    entry: &rtl::stub::Entry,
    dc: usize,
    text: *mut u8,
    count: i32,
    rect: *mut Rect,
    format: u32,
    params: *mut DrawTextParams,
) -> i32 {
    let args = [
        dc,
        text as usize,
        count as usize,
        rect as usize,
        format as usize,
        params as usize,
    ];
    log_undrawn_formats(entry, format, &args.map(|arg| arg as u32 as u64));
    let bytes = if count < 0 {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InStr::new(text) }.bytes()
    } else {
        // SAFETY: the caller's string, `count` long.
        unsafe { InBuf::new(text, count as usize) }.bytes()
    };
    let length = bytes.len();
    // SAFETY: the caller's RECT.
    let place = unsafe { Out::new(rect) };
    // SAFETY: the caller's DRAWTEXTPARAMS, or null.
    let params = unsafe { Out::optional(params) };
    let drawn = crate::with_wide(bytes, |units| draw(dc, units, place, format, params));
    let (answer, modified) = drawn.unwrap_or((0, None));
    if let Some((block, length_modified)) = modified {
        let mut narrow = [0u8; 512];
        let room = (length + ROOM - 1).min(narrow.len());
        let units = &block.units()[..length_modified];
        let written = imports::unicode_to_multi_byte(&mut narrow[..room], units);
        // SAFETY: the caller's string, which DT_MODIFYSTRING may write to four bytes past its end
        // (no longer read: the layout is done).
        let mut out = unsafe { OutBuf::new(text, length + ROOM) };
        out.put(&narrow[..written]);
        out.set(written, 0);
    }
    answer
}

/// DrawTextW: the text (`count` units, or NUL-terminated for a negative count) drawn in the
/// rectangle by the format (see [`super::text`]); the text's height, or 0 for a DC gdi32 refuses.
///
/// # Safety
///
/// The caller's string and RECT (read, and written with DT_CALCRECT and DT_MODIFYSTRING), as for
/// the platform's.
#[unsafe(export_name = "f2k_export_DrawTextW")]
pub unsafe extern "system" fn draw_text_w(
    dc: usize,
    text: *const u16,
    count: i32,
    rect: *mut Rect,
    format: u32,
) -> i32 {
    let entry = &crate::spec::DrawTextW;
    let none = core::ptr::null_mut();
    // SAFETY: the caller's arguments, as DrawTextExW's with no parameters.
    unsafe { draw_wide(entry, dc, text.cast_mut(), count, rect, format, none) }
}

/// DrawTextA: the text (`count` bytes, or NUL-terminated for a negative count) converted to its
/// wide form, then DrawTextW's drawing.
///
/// # Safety
///
/// The caller's string and RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_DrawTextA")]
pub unsafe extern "system" fn draw_text_a(
    dc: usize,
    text: *const u8,
    count: i32,
    rect: *mut Rect,
    format: u32,
) -> i32 {
    let entry = &crate::spec::DrawTextA;
    let none = core::ptr::null_mut();
    // SAFETY: the caller's arguments, as DrawTextExA's with no parameters.
    unsafe { draw_narrow(entry, dc, text.cast_mut(), count, rect, format, none) }
}

/// DrawTextExW: DrawTextW's drawing with the DRAWTEXTPARAMS' tab length and margins (see
/// [`super::text`]), their uiLengthDrawn written; 0 with ERROR_INVALID_PARAMETER for parameters
/// whose cbSize is not the structure's.
///
/// # Safety
///
/// The caller's string, RECT and DRAWTEXTPARAMS (or null), as for the platform's.
#[unsafe(export_name = "f2k_export_DrawTextExW")]
pub unsafe extern "system" fn draw_text_ex_w(
    dc: usize,
    text: *mut u16,
    count: i32,
    rect: *mut Rect,
    format: u32,
    params: *mut DrawTextParams,
) -> i32 {
    let entry = &crate::spec::DrawTextExW;
    // SAFETY: the caller's arguments, as the platform's.
    unsafe { draw_wide(entry, dc, text, count, rect, format, params) }
}

/// DrawTextExA: DrawTextExW's, the text ANSI.
///
/// # Safety
///
/// As DrawTextExW's, the string ANSI.
#[unsafe(export_name = "f2k_export_DrawTextExA")]
pub unsafe extern "system" fn draw_text_ex_a(
    dc: usize,
    text: *mut u8,
    count: i32,
    rect: *mut Rect,
    format: u32,
    params: *mut DrawTextParams,
) -> i32 {
    let entry = &crate::spec::DrawTextExA;
    // SAFETY: the caller's arguments, as the platform's.
    unsafe { draw_narrow(entry, dc, text, count, rect, format, params) }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::draw::testkit::DC;
    use crate::draw::{DT_END_ELLIPSIS, DT_EXPANDTABS, DT_SINGLELINE, DT_TABSTOP};
    use crate::imports::host::canvas::*;
    use crate::imports::host::LAST_ERROR;

    fn params(tab_length: i32, left: i32, right: i32) -> DrawTextParams {
        DrawTextParams {
            cb_size: core::mem::size_of::<DrawTextParams>() as u32,
            tab_length,
            left_margin: left,
            right_margin: right,
            length_drawn: 0,
        }
    }

    /// The margins move the text in; uiLengthDrawn is the text's length; DT_CALCRECT's rectangle
    /// reaches past the text by the right margin; with DT_TABSTOP, iTabLength is the stops'
    /// spacing and the format's bits 8 to 15 are flags (DT_CALCRECT among them).
    ///
    /// Pins: user32.DrawTextExW
    #[test]
    fn the_parameters() {
        reset_canvas();
        let mut text: Vec<u16> = "Hi".encode_utf16().collect();
        let mut area = Rect::new(0, 0, 40, 30);
        let mut p = params(0, 5, 0);
        // SAFETY: the test's own string, RECT and parameters.
        let answer =
            unsafe { draw_text_ex_w(DC, text.as_mut_ptr(), 2, &mut area, DT_SINGLELINE, &mut p) };
        assert_eq!((answer, p.length_drawn), (CELL_HEIGHT, 2));
        assert_eq!(canvas(|canvas| canvas.text[0].x), 5);

        let mut tabbed: Vec<u16> = "a\tb".encode_utf16().collect();
        let mut area = Rect::new(0, 0, 0, 0);
        let mut p = params(2, 0, 3);
        let format = DT_CALCRECT | DT_SINGLELINE | DT_EXPANDTABS | DT_TABSTOP;
        // SAFETY: as above.
        unsafe { draw_text_ex_w(DC, tabbed.as_mut_ptr(), 3, &mut area, format, &mut p) };
        assert_eq!(
            area,
            Rect::new(0, 0, 2 * CELL_WIDTH + CELL_WIDTH + 3, CELL_HEIGHT)
        );
        assert_eq!(p.length_drawn, 3);
    }

    /// Parameters whose cbSize is not the structure's are refused: 0, ERROR_INVALID_PARAMETER.
    ///
    /// Pins: user32.DrawTextExA
    #[test]
    fn a_wrong_size_is_refused() {
        reset_canvas();
        let mut text = *b"Hi\0";
        let mut area = Rect::new(0, 0, 40, 30);
        let mut p = DrawTextParams {
            cb_size: 4,
            ..DrawTextParams::default()
        };
        // SAFETY: the test's own string, RECT and parameters.
        let answer = unsafe { draw_text_ex_a(DC, text.as_mut_ptr(), -1, &mut area, 0, &mut p) };
        assert_eq!(answer, 0);
        assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_PARAMETER);
        assert!(canvas(|canvas| canvas.text.is_empty()));
    }

    /// DT_MODIFYSTRING writes the cut line back, terminated, in both forms.
    ///
    /// Pins: user32.DrawTextA, user32.DrawTextW
    #[test]
    fn the_string_is_modified() {
        reset_canvas();
        let mut narrow = *b"abcdefghij\0\0\0\0";
        let mut area = Rect::new(0, 0, 64, 16);
        let format = DT_SINGLELINE | DT_END_ELLIPSIS | DT_MODIFYSTRING;
        // SAFETY: the test's own string, with room for the ellipsis, and RECT.
        unsafe { draw_text_a(DC, narrow.as_mut_ptr().cast_const(), -1, &mut area, format) };
        assert_eq!(&narrow[..9], b"abcde...\0");
        let mut wide: Vec<u16> = "abcdefghij\0\0\0\0".encode_utf16().collect();
        // SAFETY: as above.
        unsafe { draw_text_w(DC, wide.as_mut_ptr().cast_const(), 10, &mut area, format) };
        let expected: Vec<u16> = "abcde...\0".encode_utf16().collect();
        assert_eq!(&wide[..9], &expected[..]);
        let drawn = canvas(|canvas| {
            canvas
                .text
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(drawn, ["abcde...", "abcde..."]);
    }
}
