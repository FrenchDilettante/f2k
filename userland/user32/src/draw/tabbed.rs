//! TabbedTextOutW and TabbedTextOutA, GetTabbedTextExtentW and GetTabbedTextExtentA: a line of text
//! whose tabs move on to tab stops, drawn or measured in the DC's font.
//!
//! As Windows 2000's (and Wine's reading of it, which the drawhelp capture's tabbed block bears
//! out):
//!
//! - the text is drawn in segments between its tabs, each at the pen's place, which a tab then
//!   moves to the next stop past the segment's end; with the DC's background mode OPAQUE, each
//!   segment fills the background on to that stop (ExtTextOut's ETO_OPAQUE);
//! - no stops (none given, or a count of 0): a stop every eight average character widths, the
//!   average GdiGetCharDimensions' (the 52 letters' extent over 26, halved and rounded up: the
//!   capture's default is not 8 x tmAveCharWidth); one stop: a stop every that many pixels; more:
//!   those, then past the last the default's;
//! - the stops are counted from `nTabOrigin`, a coordinate of the DC, not from X;
//! - the answer is the width, from X to where the pen ends, in its low word, and the font's height
//!   in its high word; 0 for no text, or for a DC gdi32 refuses.

use rtl::edge::InBuf;
use rtl::gdi::{Rect, ETO_OPAQUE, OPAQUE};

use crate::imports;

/// A tab.
const TAB: u16 = 0x09;

/// The 52 letters GdiGetCharDimensions averages.
const LETTERS: &[u8; 52] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// GdiGetCharDimensions' average character width in `dc`'s font: the letters' extent over 26,
/// halved and rounded up; none for a DC gdi32 refuses.
pub fn average_width(dc: usize) -> Option<i32> {
    let letters = LETTERS.map(u16::from);
    let total = imports::text_width(dc, &letters)?;
    Some((total / 26 + 1) / 2)
}

/// Where the pen goes from `end` (a coordinate of the DC) at a tab: the next of `stops` past it,
/// counted from `origin`, or the next multiple of `spacing` from `origin` once they are passed (no
/// move for a spacing that is none).
fn next_stop(end: i32, stops: &mut impl Iterator<Item = i32>, origin: i32, spacing: i32) -> i32 {
    if let Some(stop) = stops.find(|&stop| origin + stop > end) {
        return origin + stop;
    }
    if spacing <= 0 {
        return end;
    }
    origin + ((end - origin).div_euclid(spacing) + 1) * spacing
}

/// The tabbed line's work: `text` from (`x`, `y`) with `stops` from `origin`, drawn when `draw`;
/// the answer (see the module notes).
pub fn tabbed_in(
    dc: usize,
    (x, y): (i32, i32),
    text: &[u16],
    stops: &[i32],
    origin: i32,
    draw: bool,
) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let Some(metric) = imports::text_metrics(dc) else {
        return 0;
    };
    let default = 8 * average_width(dc).unwrap_or(metric.ave_char_width);
    let (spacing, mut fixed) = match stops {
        [one] => (*one, stops[..0].iter().copied()),
        many => (default, many.iter().copied()),
    };
    let options = if draw && imports::bk_mode(dc) == OPAQUE {
        ETO_OPAQUE
    } else {
        0
    };
    let mut pen = x;
    let mut segments = text.split(|&unit| unit == TAB).peekable();
    while let Some(segment) = segments.next() {
        let end = pen + imports::text_width(dc, segment).unwrap_or(0);
        let next = if segments.peek().is_some() {
            next_stop(end, &mut fixed, origin, spacing)
        } else {
            end
        };
        if draw {
            let fill = Rect::new(pen, y, next, y + metric.height);
            imports::ext_text_out(dc, pen, y, options, Some(&fill), segment);
        }
        pen = next;
    }
    let width = (pen - x) as u32 & 0xFFFF;
    width | (metric.height as u32) << 16
}

/// The caller's tab stops: `count` of them at `stops`, none for a null array or a count below 1.
///
/// # Safety
///
/// `stops` is null, or the address of `count` INTs the call may read.
unsafe fn stops_of<'a>(count: i32, stops: *const i32) -> InBuf<'a, i32> {
    let count = if stops.is_null() { 0 } else { count.max(0) };
    // SAFETY: the caller's contract: `count` INTs, or none.
    unsafe { InBuf::new(stops, count as usize) }
}

/// The caller's wide text: `count` units at `text` (none for a count below 1).
///
/// # Safety
///
/// `text` is the address of `count` units the call may read.
unsafe fn wide_of<'a>(text: *const u16, count: i32) -> InBuf<'a, u16> {
    // SAFETY: the caller's contract.
    unsafe { InBuf::new(text, count.max(0) as usize) }
}

/// The tabbed line over a wide `text` and the caller's stops (copied when unaligned, the first 32).
fn tabbed_units(
    dc: usize,
    at: (i32, i32),
    text: &[u16],
    stops: InBuf<i32>,
    origin: i32,
    draw: bool,
) -> u32 {
    let mut kept = [0i32; 32];
    let stops = match stops.aligned() {
        Some(stops) => stops,
        None => {
            let count = stops.len().min(kept.len());
            (0..count).for_each(|i| kept[i] = stops.get(i));
            &kept[..count]
        }
    };
    tabbed_in(dc, at, text, stops, origin, draw)
}

/// The tabbed line over the caller's wide text.
fn tabbed_wide(
    dc: usize,
    at: (i32, i32),
    text: InBuf<u16>,
    stops: InBuf<i32>,
    origin: i32,
    draw: bool,
) -> u32 {
    let drawn = super::calls::with_units(text, |units| {
        tabbed_units(dc, at, units, stops, origin, draw)
    });
    drawn.unwrap_or(0)
}

/// The tabbed line over the caller's ANSI text, converted to its wide form.
fn tabbed_narrow(
    dc: usize,
    at: (i32, i32),
    text: &[u8],
    stops: InBuf<i32>,
    origin: i32,
    draw: bool,
) -> u32 {
    let drawn = crate::with_wide(text, |units| {
        tabbed_units(dc, at, units, stops, origin, draw)
    });
    drawn.unwrap_or(0)
}

/// TabbedTextOutW: the text drawn from (X, Y), its tabs moved to the stops (see the module notes);
/// its width and height.
///
/// # Safety
///
/// The caller's text (`count` units) and tab stops (`stop_count` INTs, or null), as for the
/// platform's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_TabbedTextOutW")]
pub unsafe extern "system" fn tabbed_text_out_w(
    dc: usize,
    x: i32,
    y: i32,
    text: *const u16,
    count: i32,
    stop_count: i32,
    stops: *const i32,
    origin: i32,
) -> u32 {
    // SAFETY: the caller's text, `count` units.
    let text = unsafe { wide_of(text, count) };
    // SAFETY: the caller's stops, `stop_count` of them or none.
    let stops = unsafe { stops_of(stop_count, stops) };
    tabbed_wide(dc, (x, y), text, stops, origin, true)
}

/// TabbedTextOutA: TabbedTextOutW's, the text ANSI (`count` bytes).
///
/// # Safety
///
/// As TabbedTextOutW's, the text ANSI.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_TabbedTextOutA")]
pub unsafe extern "system" fn tabbed_text_out_a(
    dc: usize,
    x: i32,
    y: i32,
    text: *const u8,
    count: i32,
    stop_count: i32,
    stops: *const i32,
    origin: i32,
) -> u32 {
    // SAFETY: the caller's text, `count` bytes.
    let bytes = unsafe { InBuf::new(text, count.max(0) as usize) }.bytes();
    // SAFETY: the caller's stops.
    let stops = unsafe { stops_of(stop_count, stops) };
    tabbed_narrow(dc, (x, y), bytes, stops, origin, true)
}

/// GetTabbedTextExtentW: TabbedTextOutW's answer from 0 with the stops from 0, nothing drawn.
///
/// # Safety
///
/// The caller's text (`count` units) and tab stops (`stop_count` INTs, or null), as for the
/// platform's.
#[unsafe(export_name = "f2k_export_GetTabbedTextExtentW")]
pub unsafe extern "system" fn get_tabbed_text_extent_w(
    dc: usize,
    text: *const u16,
    count: i32,
    stop_count: i32,
    stops: *const i32,
) -> u32 {
    // SAFETY: the caller's text, `count` units.
    let text = unsafe { wide_of(text, count) };
    // SAFETY: the caller's stops, `stop_count` of them or none.
    let stops = unsafe { stops_of(stop_count, stops) };
    tabbed_wide(dc, (0, 0), text, stops, 0, false)
}

/// GetTabbedTextExtentA: GetTabbedTextExtentW's, the text ANSI (`count` bytes).
///
/// # Safety
///
/// As GetTabbedTextExtentW's, the text ANSI.
#[unsafe(export_name = "f2k_export_GetTabbedTextExtentA")]
pub unsafe extern "system" fn get_tabbed_text_extent_a(
    dc: usize,
    text: *const u8,
    count: i32,
    stop_count: i32,
    stops: *const i32,
) -> u32 {
    // SAFETY: the caller's text, `count` bytes.
    let bytes = unsafe { InBuf::new(text, count.max(0) as usize) }.bytes();
    // SAFETY: the caller's stops.
    let stops = unsafe { stops_of(stop_count, stops) };
    tabbed_narrow(dc, (0, 0), bytes, stops, 0, false)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::imports::host::canvas::*;

    /// The tabbed line's answer and the segments drawn (their x and text).
    fn tabbed(
        x: i32,
        text: &str,
        stops: &[i32],
        origin: i32,
    ) -> (u32, Vec<(i32, std::string::String)>) {
        reset_canvas();
        let units: Vec<u16> = text.encode_utf16().collect();
        let answer = tabbed_in(CANVAS_DC, (x, 0), &units, stops, origin, true);
        let drawn = canvas(|canvas| {
            canvas
                .text
                .iter()
                .map(|call| (call.x, call.text.clone()))
                .collect()
        });
        (answer, drawn)
    }

    fn answer(width: i32) -> u32 {
        width as u32 | (CELL_HEIGHT as u32) << 16
    }

    /// No stops: one every eight average widths (the 8-pixel cells' average: (416 / 26 + 1) / 2,
    /// 8); one stop: repeated; more: those, then the default's past the last.
    ///
    /// Pins: user32.TabbedTextOutW
    #[test]
    fn the_stops() {
        let (width, drawn) = tabbed(0, "ab\tc", &[], 0);
        assert_eq!(width, answer(64 + 8));
        assert_eq!(drawn[1].0, 64);
        assert_eq!(tabbed(0, "a\tb\tc", &[40], 0).0, answer(80 + 8));
        assert_eq!(tabbed(0, "a\tb\tc", &[30, 90], 0).0, answer(90 + 8));
        let (past, drawn) = tabbed(0, "a\tb\tc\td", &[30, 90], 0);
        assert_eq!(drawn[3].0, 128, "past the last stop, the default's");
        assert_eq!(past, answer(128 + 8));
    }

    /// The stops count from the origin; the width from X; no text is 0.
    ///
    /// Pins: user32.TabbedTextOutA
    #[test]
    fn the_origin() {
        assert_eq!(tabbed(20, "a\tb", &[40], 20).0, answer(40 + 8));
        assert_eq!(tabbed(20, "a\tb", &[40], 0).0, answer(20 + 8));
        assert_eq!(tabbed(0, "", &[], 0).0, 0);
        let call = canvas(|canvas| canvas.text.len());
        assert_eq!(call, 0);
    }

    /// GetTabbedTextExtent measures as TabbedTextOut draws, nothing drawn.
    ///
    /// Pins: user32.GetTabbedTextExtentW, user32.GetTabbedTextExtentA
    #[test]
    fn the_extent() {
        reset_canvas();
        let units: Vec<u16> = "ab\tc".encode_utf16().collect();
        // SAFETY: the test's own text, no stops.
        let wide =
            unsafe { get_tabbed_text_extent_w(CANVAS_DC, units.as_ptr(), 4, 0, core::ptr::null()) };
        // SAFETY: as above.
        let narrow = unsafe {
            get_tabbed_text_extent_a(CANVAS_DC, c"ab\tc".as_ptr().cast(), 4, 0, core::ptr::null())
        };
        assert_eq!((wide, narrow), (answer(72), answer(72)));
        assert!(canvas(|canvas| canvas.text.is_empty()));
    }
}
