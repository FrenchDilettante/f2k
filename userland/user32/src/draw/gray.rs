//! GrayStringW and GrayStringA: a text, or what the caller's OutputProc draws, grayed: drawn black
//! on white into a monochrome mask ([`super::mask`]), dithered, and painted into the DC at (X, Y)
//! with the brush, or COLOR_WINDOWTEXT's for none (the drawhelp capture's gray block: black only,
//! fewer pixels than TextOut's, within its box).
//!
//! As Windows 2000's:
//!
//! - nCount 0 with no OutputProc is the whole NUL-terminated string;
//! - with nWidth or nHeight 0, the size is lpData's extent as a string of nCount characters in the
//!   DC's font; an OutputProc with nCount 0 and no size is FALSE, never called;
//! - the OutputProc is called once with the mask's DC (not the caller's), lpData and nCount;
//!   answering FALSE, it makes GrayString FALSE, nothing painted;
//! - otherwise the text is drawn at the mask's top left; the answer is TRUE.

use rtl::display::COLOR_WINDOWTEXT;
use rtl::edge::{InBuf, InStr, InWStr};
use rtl::gdi::sys_color_brush;

use super::mask::Mask;
use crate::imports;

/// What GrayString draws into its mask.
#[derive(Clone, Copy, Debug)]
pub enum Output<'a> {
    /// The OutputProc at `proc`, with the caller's data and count.
    Proc { proc: u32, data: usize, count: i32 },
    /// The text.
    Text(&'a [u16]),
}

/// GrayString's work: `output` grayed into `dc` at (`x`, `y`), `size` large, painted with `brush`
/// (0: COLOR_WINDOWTEXT's); whether it was. `size` is the one the call gave or measured.
pub fn gray_string_in(
    dc: usize,
    brush: usize,
    output: Output,
    (x, y): (i32, i32),
    size: (i32, i32),
) -> bool {
    let Some(mask) = Mask::new(dc, size.0, size.1) else {
        return false;
    };
    let drawn = match output {
        Output::Proc { proc, data, count } => {
            imports::call_gray_string_procedure(proc, mask.dc, data, count) != 0
        }
        Output::Text(units) => imports::ext_text_out(mask.dc, 0, 0, 0, None, units),
    };
    if !drawn {
        return false;
    }
    mask.dither();
    let brush = match brush {
        0 => sys_color_brush(COLOR_WINDOWTEXT).map_or(0, |brush| brush as usize),
        brush => brush,
    };
    mask.paint(dc, (x, y), brush)
}

/// The size GrayString draws at: `width` by `height`, or with either 0 `text`'s extent in `dc`'s
/// font and the font's height.
fn size_of(dc: usize, text: &[u16], (width, height): (i32, i32)) -> (i32, i32) {
    if width != 0 && height != 0 {
        return (width, height);
    }
    let cx = imports::text_width(dc, text).unwrap_or(0);
    let cy = imports::text_metrics(dc).map_or(0, |metric| metric.height);
    (cx, cy)
}

/// GrayStringW: the text at lpData (nCount units, 0 for the whole string), or what the OutputProc
/// draws, grayed at (X, Y) (see the module notes); TRUE, or FALSE for an OutputProc answering
/// FALSE, one with no count and no size, or a DC gdi32 refuses.
///
/// # Safety
///
/// lpData is the caller's string (nCount units, or NUL-terminated) unless an OutputProc is given
/// and the size is; the OutputProc's address, as for the platform's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_GrayStringW")]
pub unsafe extern "system" fn gray_string_w(
    dc: usize,
    brush: usize,
    proc: u32,
    data: usize,
    count: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> u32 {
    let sized = width != 0 && height != 0;
    if proc != 0 && count == 0 && !sized {
        return 0;
    }
    let string = data as *const u16;
    let measured = || {
        if proc != 0 && sized {
            return None;
        }
        Some(if count > 0 {
            // SAFETY: the caller's string, `count` units long.
            unsafe { InBuf::new(string, count as usize) }
        } else {
            // SAFETY: the caller's string, NUL-terminated.
            unsafe { InWStr::new(string) }.units()
        })
    };
    let done = match measured() {
        None => {
            let output = Output::Proc { proc, data, count };
            gray_string_in(dc, brush, output, (x, y), (width, height))
        }
        Some(units) => super::calls::with_units(units, |units| {
            let size = size_of(dc, units, (width, height));
            let output = if proc != 0 {
                Output::Proc { proc, data, count }
            } else {
                Output::Text(units)
            };
            gray_string_in(dc, brush, output, (x, y), size)
        })
        .unwrap_or(false),
    };
    done as u32
}

/// GrayStringA: GrayStringW's, the text ANSI (converted to its wide form; an OutputProc gets the
/// caller's lpData as it is).
///
/// # Safety
///
/// As GrayStringW's, the string ANSI (nCount bytes, or NUL-terminated).
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_GrayStringA")]
pub unsafe extern "system" fn gray_string_a(
    dc: usize,
    brush: usize,
    proc: u32,
    data: usize,
    count: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> u32 {
    let sized = width != 0 && height != 0;
    if proc != 0 {
        if count == 0 && !sized {
            return 0;
        }
        if sized {
            let output = Output::Proc { proc, data, count };
            return gray_string_in(dc, brush, output, (x, y), (width, height)) as u32;
        }
    }
    let string = data as *const u8;
    let bytes = if count > 0 {
        // SAFETY: the caller's string, `count` bytes long.
        unsafe { InBuf::new(string, count as usize) }.bytes()
    } else {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InStr::new(string) }.bytes()
    };
    let done = crate::with_wide(bytes, |units| {
        let size = size_of(dc, units, (width, height));
        let output = if proc != 0 {
            Output::Proc { proc, data, count }
        } else {
            Output::Text(units)
        };
        gray_string_in(dc, brush, output, (x, y), size)
    });
    done.unwrap_or(false) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::canvas::*;

    fn counted(_: usize, _: usize, _: i32) -> u32 {
        panic!("an OutputProc with no count and no size is never called")
    }

    /// An OutputProc with no count and no size is FALSE, never called.
    ///
    /// Pins: user32.GrayStringA, user32.GrayStringW
    #[test]
    fn no_count_and_no_size() {
        reset_canvas();
        let proc = gray_string_procedure(counted);
        // SAFETY: an OutputProc of the test's own; no string read.
        let (narrow, wide) = unsafe {
            (
                gray_string_a(CANVAS_DC, 0, proc, 0x4321, 0, 2, 2, 0, 0),
                gray_string_w(CANVAS_DC, 0, proc, 0x4321, 0, 2, 2, 0, 0),
            )
        };
        assert_eq!((narrow, wide), (0, 0));
    }

    /// The size: the one given, or the text's extent and the font's height.
    ///
    /// Pins: user32.GrayStringW
    #[test]
    fn the_size() {
        reset_canvas();
        let gray: std::vec::Vec<u16> = "Gray".encode_utf16().collect();
        assert_eq!(
            size_of(CANVAS_DC, &gray, (0, 0)),
            (4 * CELL_WIDTH, CELL_HEIGHT)
        );
        assert_eq!(size_of(CANVAS_DC, &gray, (5, 6)), (5, 6));
        assert_eq!(
            size_of(CANVAS_DC, &gray, (5, 0)),
            (4 * CELL_WIDTH, CELL_HEIGHT)
        );
    }
}
