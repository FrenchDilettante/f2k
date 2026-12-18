//! GetObject of the stock objects: what GetObjectW and GetObjectA answer for a handle
//! GetStockObject gave, from gdi32 alone (a stock object's description never changes, and the
//! handle names its index: rtl::gdi's `stock_object`).
//!
//! The descriptions are Windows 2000's stock objects on an English system at 96 DPI, every field
//! as the bitmaps fixture's stockobj capture pins them. DC_BRUSH and DC_PEN, which F2K's
//! GetStockObject names (Windows XP's), describe as XP's defaults: a white brush, a black pen.
//!
//! How a buffer takes a description (the capture's short and long buffers):
//! - no buffer (a null pointer): the description's whole size, whatever the count;
//! - a count of 0 with a buffer: 0, nothing written, the last error untouched;
//! - a negative count: no limit (the count read as unsigned);
//! - a font: its first `count` bytes copied, the answer the count up to the font object's whole
//!   body — 356 bytes, its LOGFONTW and the enumeration fields after it. The description here holds
//!   the LOGFONTW alone, so a longer buffer keeps its own bytes past it. GetObjectA answers the
//!   LOGFONTA (60 bytes) the same way up to those 60 bytes, the face name converted;
//! - a pen: the LOGPEN (16 bytes) whole for a count that reaches it, 0 for a shorter buffer, the
//!   last error untouched;
//! - a brush: the LOGBRUSH (12) whole for any count but 0, its first `count` bytes copied;
//! - the palette: its WORD (2) whole for a count that reaches it, 0 for a shorter one.

use rtl::dib::{LogBrush, BS_NULL, BS_SOLID};
use rtl::edge::OutBuf;
use rtl::gdi::*;
use rtl::pod::Pod;

use crate::imports;

/// LOGPEN, Windows 2000's (16 bytes): the style, the width (a POINT whose `y` is unused), the
/// color.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogPen {
    pub style: u32,
    pub width: [i32; 2],
    pub color: u32,
}

// SAFETY: integers, laid out with no padding; every bit pattern is a value.
unsafe impl Pod for LogPen {}

/// The pen styles the stock pens have: a solid line, no line.
pub const PS_SOLID: u32 = 0;
pub const PS_NULL: u32 = 5;

/// LOGFONT's character set of the OEM code page's fonts.
pub const OEM_CHARSET: u8 = 255;

/// The default palette's number of entries (the 20 static colors).
pub const DEFAULT_PALETTE_ENTRIES: u16 = 20;

/// A font object's whole body as GetObjectW answers it (356 bytes): its LOGFONTW and the
/// enumeration fields after it. A stock font's description here holds the LOGFONTW alone.
const FONT_BODY: usize = 356;

/// The output precisions, clip precisions and qualities the stock fonts' LOGFONTs carry
/// (wingdi.h's OUT_*, CLIP_* and *_QUALITY).
const OUT_DEFAULT_PRECIS: u8 = 0;
const OUT_STRING_PRECIS: u8 = 1;
const CLIP_DEFAULT_PRECIS: u8 = 0;
const CLIP_STROKE_PRECIS: u8 = 2;
const DEFAULT_QUALITY: u8 = 0;
const PROOF_QUALITY: u8 = 2;

/// What a stock object is described by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Description {
    Font(LogFontW),
    Pen(LogPen),
    Brush(LogBrush),
    /// The palette's number of entries.
    Palette(u16),
}

/// A stock font's LOGFONTW: the fields given, the rest 0 (no escapement, orientation, italic,
/// underline or strike-out).
#[allow(clippy::too_many_arguments)]
fn font(
    face: &str,
    height: i32,
    width: i32,
    weight: i32,
    char_set: u8,
    out_precision: u8,
    clip_precision: u8,
    quality: u8,
    pitch_and_family: u8,
) -> LogFontW {
    let mut log_font = LogFontW::zeroed();
    log_font.height = height;
    log_font.width = width;
    log_font.weight = weight;
    log_font.char_set = char_set;
    log_font.out_precision = out_precision;
    log_font.clip_precision = clip_precision;
    log_font.quality = quality;
    log_font.pitch_and_family = pitch_and_family;
    rtl::cstr::ascii_into(&mut log_font.face_name, face.as_bytes());
    log_font
}

fn brush(style: u32, color: u32) -> Description {
    Description::Brush(LogBrush {
        style,
        color,
        hatch: 0,
    })
}

fn pen(style: u32, width: [i32; 2], color: u32) -> Description {
    Description::Pen(LogPen {
        style,
        width,
        color,
    })
}

/// Stock object `index`'s description (see the module notes); none for an index that names no
/// stock object.
pub fn description(index: u32) -> Option<Description> {
    const SWISS: u8 = VARIABLE_PITCH | FF_SWISS;
    const MODERN: u8 = FIXED_PITCH | FF_MODERN;
    const FIXED: u8 = FIXED_PITCH | FF_DONTCARE;
    const VARIABLE: u8 = VARIABLE_PITCH | FF_DONTCARE;
    Some(match index {
        WHITE_BRUSH | DC_BRUSH => brush(BS_SOLID, 0xFF_FFFF),
        LTGRAY_BRUSH => brush(BS_SOLID, 0xC0_C0C0),
        GRAY_BRUSH => brush(BS_SOLID, 0x80_8080),
        DKGRAY_BRUSH => brush(BS_SOLID, 0x40_4040),
        BLACK_BRUSH => brush(BS_SOLID, 0),
        NULL_BRUSH => brush(BS_NULL, 0),
        WHITE_PEN => pen(PS_SOLID, [0, 0], 0xFF_FFFF),
        BLACK_PEN | DC_PEN => pen(PS_SOLID, [0, 0], 0),
        NULL_PEN => pen(PS_NULL, [1, 0], 0),
        OEM_FIXED_FONT => Description::Font(font(
            "Terminal",
            12,
            8,
            FW_NORMAL,
            OEM_CHARSET,
            OUT_STRING_PRECIS,
            CLIP_STROKE_PRECIS,
            PROOF_QUALITY,
            MODERN,
        )),
        ANSI_FIXED_FONT => Description::Font(font(
            "Courier",
            12,
            9,
            FW_NORMAL,
            ANSI_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_STROKE_PRECIS,
            PROOF_QUALITY,
            FIXED,
        )),
        ANSI_VAR_FONT => Description::Font(font(
            "MS Sans Serif",
            12,
            9,
            FW_NORMAL,
            ANSI_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_STROKE_PRECIS,
            PROOF_QUALITY,
            VARIABLE,
        )),
        SYSTEM_FONT | DEVICE_DEFAULT_FONT => Description::Font(font(
            "System",
            16,
            7,
            FW_BOLD,
            ANSI_CHARSET,
            OUT_STRING_PRECIS,
            CLIP_STROKE_PRECIS,
            PROOF_QUALITY,
            SWISS,
        )),
        SYSTEM_FIXED_FONT => Description::Font(font(
            "Fixedsys",
            15,
            8,
            FW_NORMAL,
            ANSI_CHARSET,
            OUT_STRING_PRECIS,
            CLIP_STROKE_PRECIS,
            PROOF_QUALITY,
            MODERN,
        )),
        DEFAULT_GUI_FONT => Description::Font(font(
            "MS Shell Dlg",
            -11,
            0,
            FW_NORMAL,
            ANSI_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            FF_DONTCARE,
        )),
        DEFAULT_PALETTE => Description::Palette(DEFAULT_PALETTE_ENTRIES),
        _ => return None,
    })
}

/// GetObjectW (`narrow` false) and GetObjectA (true) of stock object `index`: its description into
/// `buffer` (see the module notes); 0 for an index that names none.
pub(crate) fn get_object(index: u32, size: i32, buffer: usize, narrow: bool) -> i32 {
    let narrow_font;
    let palette;
    let Some(description) = description(index) else {
        return 0;
    };
    let font_narrow = narrow && matches!(description, Description::Font(_));
    let bytes: &[u8] = match &description {
        Description::Font(wide) if font_narrow => {
            narrow_font = narrow_log_font(wide, imports::unicode_to_multi_byte);
            narrow_font.as_bytes()
        }
        Description::Font(wide) => wide.as_bytes(),
        Description::Pen(pen) => pen.as_bytes(),
        Description::Brush(brush) => brush.as_bytes(),
        Description::Palette(entries) => {
            palette = entries.to_le_bytes();
            &palette[..]
        }
    };
    // No buffer: the description's whole size, whatever the count.
    if buffer == 0 {
        return bytes.len() as i32;
    }
    // A negative count is no limit; a count of 0 takes nothing.
    let count = if size < 0 { usize::MAX } else { size as usize };
    let (copied, answered): (usize, usize) = match (&description, font_narrow) {
        // A font's answer follows its object's whole body; the description holds the LOGFONT
        // alone. The narrow form answers its LOGFONTA up to those bytes.
        (Description::Font(_), false) => (count.min(bytes.len()), count.min(FONT_BODY)),
        (Description::Font(_), true) => {
            let taken = count.min(bytes.len());
            (taken, taken)
        }
        // A pen's LOGPEN and the palette's WORD go whole or not at all.
        (Description::Pen(_), _) | (Description::Palette(_), _) => {
            if count < bytes.len() {
                (0, 0)
            } else {
                (bytes.len(), bytes.len())
            }
        }
        // A brush's LOGBRUSH goes whole for any count but none, its first `count` bytes copied.
        (Description::Brush(_), _) => {
            if count == 0 {
                (0, 0)
            } else {
                (count.min(bytes.len()), bytes.len())
            }
        }
    };
    if copied != 0 {
        // SAFETY: the caller's buffer of `size` bytes, at least `copied`.
        let mut out = unsafe { OutBuf::new(buffer as *mut u8, copied) };
        out.put(&bytes[..copied]);
    }
    answered as i32
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;
    use crate::bitmap::get_object_type;
    use crate::brush::create_solid_brush;
    use crate::dc::{delete_object, get_stock_object};
    use crate::font::{get_object_a, get_object_w};
    use crate::imports::host::{BRUSHES, LAST_ERROR};
    use crate::ERROR_INVALID_HANDLE;

    fn reset() {
        BRUSHES.with(|brushes| brushes.borrow_mut().clear());
        LAST_ERROR.with(|error| error.set(0xF2F2));
    }

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn stock(index: u32) -> usize {
        get_stock_object(index as i32)
    }

    /// GetObjectW of `object` into a buffer of `room` bytes filled with 0xCC, with a count of
    /// `size`: the answer and the whole buffer.
    fn wide(object: usize, room: usize, size: i32) -> (i32, vec::Vec<u8>) {
        let mut buffer = vec![0xCCu8; room.max(1)];
        let answer = get_object_w(object, size, buffer.as_mut_ptr() as usize);
        (answer, buffer)
    }

    /// GetObjectA, as [`wide`].
    fn narrow(object: usize, room: usize, size: i32) -> (i32, vec::Vec<u8>) {
        let mut buffer = vec![0xCCu8; room.max(1)];
        // SAFETY: the test's own buffer of `room` bytes.
        let answer = unsafe { get_object_a(object, size, buffer.as_mut_ptr()) };
        (answer, buffer)
    }

    fn face_units(name: &str) -> [u16; LF_FACESIZE] {
        let mut units = [0u16; LF_FACESIZE];
        for (unit, byte) in units.iter_mut().zip(name.bytes()) {
            *unit = u16::from(byte);
        }
        units
    }

    /// With no buffer, each stock object answers its description's size: a font's LOGFONTW (92) or
    /// LOGFONTA (60), a pen's LOGPEN (16), a brush's LOGBRUSH (12), the palette's WORD (2); and
    /// GetObjectType its kind. The last error is untouched.
    ///
    /// Pins: gdi32.GetObjectW, gdi32.GetObjectA, gdi32.GetObjectType
    #[test]
    fn every_stock_object_answers_its_size() {
        reset();
        for index in (0..=19).filter(|&index| index != 9) {
            let object = stock(index);
            let kind = stock_kind(index).unwrap();
            let (w, a) = match kind {
                OBJ_FONT => (92, 60),
                OBJ_PEN => (16, 16),
                OBJ_BRUSH => (12, 12),
                _ => (2, 2),
            };
            assert_eq!(get_object_w(object, 0, 0), w, "{index}");
            // SAFETY: no buffer.
            assert_eq!(unsafe { get_object_a(object, 0, core::ptr::null_mut()) }, a);
            assert_eq!(get_object_type(object), kind, "{index}");
        }
        assert_eq!(last_error(), 0xF2F2);
    }

    /// Each stock font's LOGFONTW as the bitmaps capture's stockobj section pins it, every field:
    /// the height, width and weight, the character set, the output and clip precisions and the
    /// quality, the pitch and family, the face name — and its LOGFONTA the same with the face name
    /// narrow. No escapement, orientation, italic, underline or strike-out.
    ///
    /// Pins: gdi32.GetObjectW, gdi32.GetObjectA
    #[test]
    fn the_stock_fonts_answer_their_logfonts() {
        reset();
        let cases: &[(u32, i32, i32, i32, u8, u8, u8, u8, u8, &str)] = &[
            (
                OEM_FIXED_FONT,
                12,
                8,
                FW_NORMAL,
                OEM_CHARSET,
                1,
                2,
                2,
                0x31,
                "Terminal",
            ),
            (
                ANSI_FIXED_FONT,
                12,
                9,
                FW_NORMAL,
                ANSI_CHARSET,
                0,
                2,
                2,
                0x01,
                "Courier",
            ),
            (
                ANSI_VAR_FONT,
                12,
                9,
                FW_NORMAL,
                ANSI_CHARSET,
                0,
                2,
                2,
                0x02,
                "MS Sans Serif",
            ),
            (
                SYSTEM_FONT,
                16,
                7,
                FW_BOLD,
                ANSI_CHARSET,
                1,
                2,
                2,
                0x22,
                "System",
            ),
            (
                DEVICE_DEFAULT_FONT,
                16,
                7,
                FW_BOLD,
                ANSI_CHARSET,
                1,
                2,
                2,
                0x22,
                "System",
            ),
            (
                SYSTEM_FIXED_FONT,
                15,
                8,
                FW_NORMAL,
                ANSI_CHARSET,
                1,
                2,
                2,
                0x31,
                "Fixedsys",
            ),
            (
                DEFAULT_GUI_FONT,
                -11,
                0,
                FW_NORMAL,
                ANSI_CHARSET,
                0,
                0,
                0,
                0x00,
                "MS Shell Dlg",
            ),
        ];
        for &(index, height, width, weight, char_set, out, clip, quality, pitch, face) in cases {
            let (answer, bytes) = wide(stock(index), 92, 92);
            assert_eq!(answer, 92, "{index}");
            let font = LogFontW::from_bytes(&bytes).unwrap();
            assert_eq!(
                (
                    font.height,
                    font.width,
                    font.escapement,
                    font.orientation,
                    font.weight
                ),
                (height, width, 0, 0, weight),
                "{index}"
            );
            assert_eq!(
                (
                    font.italic,
                    font.underline,
                    font.strike_out,
                    font.char_set,
                    font.out_precision,
                    font.clip_precision,
                    font.quality,
                    font.pitch_and_family
                ),
                (0, 0, 0, char_set, out, clip, quality, pitch),
                "{index}"
            );
            assert_eq!(font.face_name, face_units(face), "{index}");

            let (answer, bytes) = narrow(stock(index), 60, 60);
            assert_eq!(answer, 60, "{index}");
            let narrow = LogFontA::from_bytes(&bytes).unwrap();
            assert_eq!(
                (
                    narrow.height,
                    narrow.width,
                    narrow.escapement,
                    narrow.orientation,
                    narrow.weight
                ),
                (height, width, 0, 0, weight),
                "{index}"
            );
            assert_eq!(
                (
                    narrow.italic,
                    narrow.underline,
                    narrow.strike_out,
                    narrow.char_set,
                    narrow.out_precision,
                    narrow.clip_precision,
                    narrow.quality,
                    narrow.pitch_and_family
                ),
                (0, 0, 0, char_set, out, clip, quality, pitch),
                "{index}"
            );
            assert_eq!(&narrow.face_name[..face.len()], face.as_bytes(), "{index}");
            assert!(
                narrow.face_name[face.len()..].iter().all(|&byte| byte == 0),
                "{index}"
            );
        }
        assert_eq!(last_error(), 0xF2F2);
    }

    /// The stock pens' LOGPENs, the brushes' LOGBRUSHes and the palette's 20 entries, as the
    /// capture pins them: the null pen a pixel wide, the brushes' gray shades.
    ///
    /// Pins: gdi32.GetObjectW, gdi32.GetObjectA
    #[test]
    fn the_stock_pens_brushes_and_palette_answer_their_descriptions() {
        reset();
        let pen_of = |index| {
            let (answer, bytes) = wide(stock(index), 16, 16);
            assert_eq!(answer, 16);
            LogPen::from_bytes(&bytes).unwrap()
        };
        assert_eq!(
            pen_of(WHITE_PEN),
            LogPen {
                style: PS_SOLID,
                width: [0, 0],
                color: 0xFF_FFFF
            }
        );
        assert_eq!(
            pen_of(BLACK_PEN),
            LogPen {
                style: PS_SOLID,
                width: [0, 0],
                color: 0
            }
        );
        assert_eq!(
            pen_of(NULL_PEN),
            LogPen {
                style: PS_NULL,
                width: [1, 0],
                color: 0
            }
        );
        let brush_of = |index| {
            let (answer, bytes) = narrow(stock(index), 12, 12);
            assert_eq!(answer, 12);
            LogBrush::from_bytes(&bytes).unwrap()
        };
        let colors = [0xFF_FFFF, 0xC0_C0C0, 0x80_8080, 0x40_4040, 0];
        for (index, color) in (WHITE_BRUSH..=BLACK_BRUSH).zip(colors) {
            assert_eq!(
                brush_of(index),
                LogBrush {
                    style: BS_SOLID,
                    color,
                    hatch: 0
                }
            );
        }
        assert_eq!(
            brush_of(NULL_BRUSH),
            LogBrush {
                style: BS_NULL,
                color: 0,
                hatch: 0
            }
        );
        assert_eq!(wide(stock(DEFAULT_PALETTE), 2, 2), (2, vec![20, 0]));
        assert_eq!(last_error(), 0xF2F2);
    }

    /// The capture's short and long buffers: a font's buffer takes its first bytes however few and
    /// answers the count up to its object's whole body (356), a negative count no limit; a pen's
    /// or the palette's too-small buffer takes nothing (0, the last error untouched); a brush's
    /// answers its LOGBRUSH whole for any count but none, its first bytes copied.
    ///
    /// Pins: gdi32.GetObjectW, gdi32.GetObjectA
    #[test]
    fn short_and_long_buffers() {
        reset();
        let (answer, bytes) = wide(stock(SYSTEM_FONT), 8, 6);
        assert_eq!(answer, 6);
        assert_eq!(&bytes[..6], &[16, 0, 0, 0, 7, 0]);
        assert_eq!(bytes[6], 0xCC, "past the count untouched");
        let (answer, bytes) = narrow(stock(DEFAULT_GUI_FONT), 32, 30);
        assert_eq!(answer, 30);
        assert_eq!(&bytes[28..30], b"MS");
        assert_eq!(bytes[30], 0xCC, "past the count untouched");
        assert_eq!(wide(stock(ANSI_VAR_FONT), 256, 256).0, 256);
        assert_eq!(wide(stock(SYSTEM_FONT), 4096, -1).0, 356);
        assert_eq!(wide(stock(BLACK_PEN), 15, 15), (0, vec![0xCC; 15]));
        assert_eq!(
            wide(stock(BLACK_PEN), 16, -1).0,
            16,
            "a negative count is no limit"
        );
        let (answer, bytes) = wide(stock(WHITE_PEN), 20, 20);
        assert_eq!(answer, 16);
        assert_eq!(&bytes[16..], &[0xCC; 4]);
        let (answer, bytes) = wide(stock(WHITE_BRUSH), 16, 11);
        assert_eq!(answer, 12, "a brush answers its LOGBRUSH whole");
        assert_eq!(
            &bytes[..11],
            &[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0],
            "its first 11 bytes copied"
        );
        assert_eq!(bytes[11], 0xCC, "past the count untouched");
        assert_eq!(wide(stock(WHITE_BRUSH), 12, -1).0, 12);
        assert_eq!(wide(stock(GRAY_BRUSH), 256, 256).0, 12);
        assert_eq!(wide(stock(WHITE_BRUSH), 8, 0), (0, vec![0xCC; 8]));
        assert_eq!(narrow(stock(DEFAULT_PALETTE), 1, 1), (0, vec![0xCC]));
        assert_eq!(last_error(), 0xF2F2);
        // No buffer answers the whole size whatever the count, a negative one included, in both
        // forms.
        assert_eq!(get_object_w(stock(SYSTEM_FONT), -1, 0), 92);
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { get_object_a(stock(SYSTEM_FONT), -1, core::ptr::null_mut()) },
            60
        );
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { get_object_a(stock(BLACK_PEN), -1, core::ptr::null_mut()) },
            16
        );
        assert_eq!(last_error(), 0xF2F2);
    }

    /// A solid brush's LOGBRUSH is answered as a stock brush's: whole for any count but none, its
    /// first bytes copied; a deleted brush fails with the service's error.
    ///
    /// Pins: gdi32.GetObjectW, gdi32.GetObjectA
    #[test]
    fn a_solid_brush_answers_as_a_stock_brush() {
        reset();
        let brush = create_solid_brush(0x0012_3456);
        let (answer, bytes) = narrow(brush, 12, 12);
        assert_eq!(answer, 12);
        assert_eq!(
            LogBrush::from_bytes(&bytes).unwrap(),
            LogBrush {
                style: BS_SOLID,
                color: 0x12_3456,
                hatch: 0
            }
        );
        let (answer, bytes) = wide(brush, 16, 11);
        assert_eq!(answer, 12, "a buffer one byte short still answers it whole");
        assert_eq!(&bytes[..11], &[0, 0, 0, 0, 0x56, 0x34, 0x12, 0, 0, 0, 0]);
        assert_eq!(bytes[11], 0xCC, "past the count untouched");
        assert_eq!(
            wide(brush, 8, 0),
            (0, vec![0xCC; 8]),
            "no count takes nothing"
        );
        assert_eq!(get_object_w(brush, 0, 0), 12);
        assert_eq!(last_error(), 0xF2F2);
        assert_eq!(delete_object(brush), 1);
        assert_eq!(wide(brush, 8, 8).0, 0);
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);
    }
}
