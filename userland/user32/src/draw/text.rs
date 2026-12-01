//! DrawText.
//!
//! DrawText lays its text out in lines: a single line with DT_SINGLELINE (carriage returns and
//! line feeds drawn as characters), lines broken at CR, LF and CR LF otherwise, and with
//! DT_WORDBREAK at the spaces before a word that would cross the rectangle's right side (a word
//! wider than the rectangle has a line of its own, crossing it; the spaces at a break are not
//! drawn). A break at the text's end starts no empty line. Each line is DT_LEFT, DT_CENTER or
//! DT_RIGHT in the rectangle, the lines from its top; a single line is DT_TOP, DT_VCENTER or
//! DT_BOTTOM in it. Unless DT_NOPREFIX, `&` underlines the character after it and `&&` draws one
//! `&` (DT_HIDEPREFIX draws no underline, DT_PREFIXONLY the underlines alone): the underline is a
//! line of the text color one pixel high, on the second row below the baseline (the line's top
//! plus the font's ascent plus one: the built-in font's underscore row), as wide as the character.
//! DT_EXPANDTABS moves a tab to the next stop, every eight average character widths (or the
//! DT_TABSTOP count's), from the line's start. The text is clipped to the rectangle unless
//! DT_NOCLIP. A line is the font's height high (DT_EXTERNALLEADING adds its external leading).
//! DT_CALCRECT draws nothing and sets the rectangle's right side to bound its widest line and its
//! bottom its last. The answer is the text's height, or, for DT_VCENTER and DT_BOTTOM, the bottom
//! of the drawn text from the rectangle's top. The ellipsis flags draw as without them.

use rtl::edge::{InBuf, InStr, InWStr, Out};
use rtl::gdi::*;

use super::Brushed;
use crate::imports;

/// DrawText's format (winuser.h).
pub const DT_TOP: u32 = 0x0000;
pub const DT_LEFT: u32 = 0x0000;
pub const DT_CENTER: u32 = 0x0001;
pub const DT_RIGHT: u32 = 0x0002;
pub const DT_VCENTER: u32 = 0x0004;
pub const DT_BOTTOM: u32 = 0x0008;
pub const DT_WORDBREAK: u32 = 0x0010;
pub const DT_SINGLELINE: u32 = 0x0020;
pub const DT_EXPANDTABS: u32 = 0x0040;
pub const DT_TABSTOP: u32 = 0x0080;
pub const DT_NOCLIP: u32 = 0x0100;
pub const DT_EXTERNALLEADING: u32 = 0x0200;
pub const DT_CALCRECT: u32 = 0x0400;
pub const DT_NOPREFIX: u32 = 0x0800;
pub const DT_HIDEPREFIX: u32 = 0x0010_0000;
pub const DT_PREFIXONLY: u32 = 0x0020_0000;

/// The DrawText formats not drawn yet (drawn as without them), and what each does. Bits 8 to 15
/// are DT_TABSTOP's tab count when it is set: those flags are looked at only without it.
const UNDRAWN_FORMATS: [(u32, &str); 7] = [
    (0x0000_1000, "DT_INTERNAL (the system font)"),
    (0x0000_2000, "DT_EDITCONTROL (an edit control's lines)"),
    (
        0x0000_4000,
        "DT_PATH_ELLIPSIS (a path's middle cut with an ellipsis)",
    ),
    (
        0x0000_8000,
        "DT_END_ELLIPSIS (the text's end cut with an ellipsis)",
    ),
    (
        0x0001_0000,
        "DT_MODIFYSTRING (the caller's string given the ellipsis)",
    ),
    (0x0002_0000, "DT_RTLREADING (right-to-left reading order)"),
    (
        0x0004_0000,
        "DT_WORD_ELLIPSIS (a word cut with an ellipsis)",
    ),
];

/// The DrawText formats logged in this process.
static FORMATS_LOGGED: rtl::stub::Logged<8> = rtl::stub::Logged::new();

/// The formats of a DrawText call (`entry`, `args`) not drawn yet, logged (each once per process).
fn log_undrawn_formats(entry: &rtl::stub::Entry, format: u32, args: &[u64; 5]) {
    for &(flag, what) in &UNDRAWN_FORMATS {
        let in_tab_count = format & DT_TABSTOP != 0 && flag & 0xFF00 != 0;
        if format & flag != 0 && !in_tab_count {
            // SAFETY: DrawText's arguments: its string, the caller's, which the call reads.
            unsafe {
                crate::stub::unhandled_once(
                    &FORMATS_LOGGED,
                    flag,
                    entry,
                    format_args!("{what} is not yet implemented: drawn as without it"),
                    args,
                )
            };
        }
    }
}

/// Carriage return, line feed, tab, space and the prefix character.
const CR: u16 = 0x0D;
const LF: u16 = 0x0A;
const TAB: u16 = 0x09;
const SPACE: u16 = 0x20;
const PREFIX: u16 = b'&' as u16;

/// The units a run of text is measured and drawn in at a time.
const RUN: usize = 64;

/// What DrawText's format asks for, decoded once.
#[derive(Clone, Copy, Debug)]
struct Format {
    /// The flags (with DT_TABSTOP, its count's bits taken out).
    flags: u32,
    /// The tab stops' spacing, in pixels, when DT_EXPANDTABS.
    tabs: Option<i32>,
}

impl Format {
    fn new(format: u32, metric: &TextMetricW) -> Self {
        let (flags, stops) = if format & DT_TABSTOP != 0 {
            (format & !0xFF00, ((format >> 8) & 0xFF) as i32)
        } else {
            (format, 8)
        };
        let tabs = (flags & DT_EXPANDTABS != 0).then(|| (stops * metric.ave_char_width).max(1));
        Format { flags, tabs }
    }

    fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// Whether `&` is a prefix.
    fn prefixes(&self) -> bool {
        !self.has(DT_NOPREFIX)
    }
}

/// A walk along one line's units: its runs of shown units and the underlined ones, each at its
/// distance from the line's start, measured in the DC's font as it goes.
struct Walk<'a> {
    dc: usize,
    buffer: [u16; RUN],
    length: usize,
    /// The distance of the buffer's first unit from the line's start.
    x: i32,
    /// What a run of units does at its distance (drawn, or nothing when measuring).
    run: &'a mut dyn FnMut(i32, &[u16]),
    /// What an underlined unit does at its distance and width.
    mark: &'a mut dyn FnMut(i32, i32),
}

impl Walk<'_> {
    /// The buffer's units handed on and measured.
    fn flush(&mut self) {
        if self.length == 0 {
            return;
        }
        let units = &self.buffer[..self.length];
        let width = imports::text_width(self.dc, units).unwrap_or(0);
        (self.run)(self.x, units);
        self.x += width;
        self.length = 0;
    }

    fn push(&mut self, unit: u16) {
        if self.length == RUN {
            self.flush();
        }
        self.buffer[self.length] = unit;
        self.length += 1;
    }

    /// A tab: on to the next stop `spacing` apart.
    fn tab(&mut self, spacing: i32) {
        self.flush();
        self.x = (self.x.div_euclid(spacing) + 1) * spacing;
    }

    /// A unit underlined: its own distance and width marked, then it joins the next run.
    fn underlined(&mut self, unit: u16) {
        self.flush();
        let width = imports::text_width(self.dc, &[unit]).unwrap_or(0);
        (self.mark)(self.x, width);
        self.push(unit);
    }
}

/// Walk `line` (its units as the caller gave them, prefixes and tabs included) in `format`: each
/// run of shown units to `run`, each underlined unit to `mark`; the line's width.
fn walk(
    dc: usize,
    line: &[u16],
    format: &Format,
    run: &mut dyn FnMut(i32, &[u16]),
    mark: &mut dyn FnMut(i32, i32),
) -> i32 {
    let mut walk = Walk {
        dc,
        buffer: [0; RUN],
        length: 0,
        x: 0,
        run,
        mark,
    };
    let mut at = 0;
    while at < line.len() {
        let unit = line[at];
        at += 1;
        if unit == PREFIX && format.prefixes() {
            match line.get(at) {
                Some(&PREFIX) => walk.push(PREFIX),
                Some(&next) => walk.underlined(next),
                // A prefix at the end prefixes nothing: it is not drawn.
                None => {}
            }
            at += 1;
            continue;
        }
        match (unit, format.tabs) {
            (TAB, Some(spacing)) => walk.tab(spacing),
            _ => walk.push(unit),
        }
    }
    walk.flush();
    walk.x
}

/// The width of `line` in `format`, nothing drawn.
fn width_of(dc: usize, line: &[u16], format: &Format) -> i32 {
    walk(dc, line, format, &mut |_, _| {}, &mut |_, _| {})
}

/// Whether `unit` is a place a line may break at (DT_WORDBREAK).
fn is_space(unit: u16) -> bool {
    unit == SPACE || unit == TAB
}

/// The line of `text` from `start`, in `format`, at most `limit` pixels wide when DT_WORDBREAK: its
/// end (its last unit's index plus one, a wrap's spaces left out), and where the next line
/// starts (the text's length once none does).
fn next_line(dc: usize, text: &[u16], start: usize, format: &Format, limit: i32) -> (usize, usize) {
    if format.has(DT_SINGLELINE) {
        return (text.len(), text.len());
    }
    let hard = text[start..]
        .iter()
        .position(|&unit| unit == CR || unit == LF)
        .map(|at| start + at);
    let (end, after) = match hard {
        None => (text.len(), text.len()),
        Some(at) if text[at] == CR && text.get(at + 1) == Some(&LF) => (at, at + 2),
        Some(at) => (at, at + 1),
    };
    if !format.has(DT_WORDBREAK) {
        return (end, after);
    }
    let mut fits = None;
    let mut at = start;
    loop {
        let word = (at..end).find(|&i| !is_space(text[i])).unwrap_or(end);
        if word == end {
            break;
        }
        let word_end = (word..end).find(|&i| is_space(text[i])).unwrap_or(end);
        let wide = width_of(dc, &text[start..word_end], format) > limit;
        if wide && fits.is_some() {
            break;
        }
        fits = Some(word_end);
        if wide {
            break;
        }
        at = word_end;
    }
    match fits {
        Some(wrap) if (wrap..end).any(|i| !is_space(text[i])) => {
            let next = (wrap..end).find(|&i| !is_space(text[i])).unwrap_or(end);
            (wrap, next)
        }
        _ => (end, after),
    }
}

/// The underline under a prefixed character at (`x`, `y`), `width` wide: a row of the text color,
/// clipped to `clip` when there is one.
fn underline(dc: usize, x: i32, y: i32, width: i32, clip: Option<&Rect>) {
    let mut line = Rect {
        left: x,
        top: y,
        right: x + width,
        bottom: y + 1,
    };
    if let Some(clip) = clip {
        line = line.intersect(*clip);
    }
    let Some(brush) = imports::create_solid_brush(imports::text_color(dc)) else {
        return;
    };
    Brushed::new(dc).rect(brush, line, PATCOPY);
    imports::delete_object(brush);
}

/// DrawText's work: `text` laid out in `rect` by `format` (see the module notes), drawn unless
/// DT_CALCRECT; the answer, and the rectangle as DT_CALCRECT leaves it. 0 for a DC gdi32 refuses.
pub fn draw_text_in(dc: usize, text: &[u16], rect: Rect, format: u32) -> (i32, Rect) {
    let Some(metric) = imports::text_metrics(dc) else {
        return (0, rect);
    };
    let format = Format::new(format, &metric);
    let height = metric.height
        + if format.has(DT_EXTERNALLEADING) {
            metric.external_leading
        } else {
            0
        };
    let calc = format.has(DT_CALCRECT);
    let clip = (!format.has(DT_NOCLIP)).then_some(&rect);
    let options = if clip.is_some() { ETO_CLIPPED } else { 0 };
    let limit = rect.right - rect.left;
    let single = format.has(DT_SINGLELINE);
    let mut y = rect.top;
    if single && !calc {
        if format.has(DT_BOTTOM) {
            y = rect.bottom - height;
        } else if format.has(DT_VCENTER) {
            y = rect.top + (rect.bottom - rect.top - height) / 2;
        }
    }
    let mut widest = 0;
    let mut lines = 0;
    let mut start = 0;
    while start < text.len() {
        let (end, next) = next_line(dc, text, start, &format, limit);
        let line = &text[start..end];
        let width = width_of(dc, line, &format);
        widest = widest.max(width);
        if !calc {
            let x = if format.has(DT_RIGHT) {
                rect.right - width
            } else if format.has(DT_CENTER) {
                rect.left + (limit - width) / 2
            } else {
                rect.left
            };
            let shown = !format.has(DT_PREFIXONLY);
            let underlined = !format.has(DT_HIDEPREFIX);
            walk(
                dc,
                line,
                &format,
                &mut |at, units| {
                    if shown {
                        imports::ext_text_out(dc, x + at, y, options, clip, units);
                    }
                },
                &mut |at, width| {
                    if underlined {
                        underline(dc, x + at, y + metric.ascent + 1, width, clip);
                    }
                },
            );
        }
        y += height;
        lines += 1;
        start = next;
    }
    let total = lines * height;
    if calc {
        let bound = Rect {
            right: rect.left + widest,
            bottom: rect.top + total,
            ..rect
        };
        return (total, bound);
    }
    let answer = if single && lines > 0 && format.has(DT_VCENTER | DT_BOTTOM) {
        y - rect.top
    } else {
        total
    };
    (answer, rect)
}

/// DrawText's text as a slice: the caller's units when they are aligned, a copy on the process
/// heap otherwise (none when the heap has no room); `f` runs on them.
fn with_units<R>(units: InBuf<u16>, f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    if let Some(units) = units.aligned() {
        return Some(f(units));
    }
    let mut block = imports::HeapBlock::new(2 * units.len())?;
    let copy = &mut block.units_mut()[..units.len()];
    units.copy_to(copy);
    Some(f(copy))
}

/// DrawText's core over a wide text and the caller's RECT (written by DT_CALCRECT).
fn draw_text(dc: usize, text: &[u16], mut place: Out<Rect>, format: u32) -> i32 {
    let (answer, rect) = draw_text_in(dc, text, place.get(), format);
    if format & DT_CALCRECT != 0 {
        place.set(rect);
    }
    answer
}

/// DrawTextW: the text (`count` units, or NUL-terminated for a negative count) drawn in the
/// rectangle by the format (see the module notes); the text's height, or 0 for a DC gdi32 refuses
/// or no text.
///
/// # Safety
///
/// The caller's string and RECT (read, and written with DT_CALCRECT), as for the platform's.
#[unsafe(export_name = "f2k_export_DrawTextW")]
pub unsafe extern "system" fn draw_text_w(
    dc: usize,
    text: *const u16,
    count: i32,
    rect: *mut Rect,
    format: u32,
) -> i32 {
    let args = [
        dc as u64,
        text as u64,
        count as u32 as u64,
        rect as u64,
        u64::from(format),
    ];
    log_undrawn_formats(&crate::spec::DrawTextW, format, &args);
    let units = if count < 0 {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InWStr::new(text) }.units()
    } else {
        // SAFETY: the caller's string, `count` long.
        unsafe { InBuf::new(text, count as usize) }
    };
    // SAFETY: the caller's RECT.
    let place = unsafe { Out::new(rect) };
    with_units(units, |units| draw_text(dc, units, place, format)).unwrap_or(0)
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
    let args = [
        dc as u64,
        text as u64,
        count as u32 as u64,
        rect as u64,
        u64::from(format),
    ];
    log_undrawn_formats(&crate::spec::DrawTextA, format, &args);
    let bytes = if count < 0 {
        // SAFETY: the caller's string, NUL-terminated.
        unsafe { InStr::new(text) }.bytes()
    } else {
        // SAFETY: the caller's string, `count` long.
        unsafe { InBuf::new(text, count as usize) }.bytes()
    };
    // SAFETY: the caller's RECT.
    let place = unsafe { Out::new(rect) };
    crate::with_wide(bytes, |units| draw_text(dc, units, place, format)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use super::super::testkit::*;
    use super::*;
    use crate::imports::host::canvas::*;

    fn text(string: &str, area: Rect, format: u32) -> (i32, Rect) {
        let units: Vec<u16> = string.encode_utf16().collect();
        let mut area = area;
        // SAFETY: the test's own string and RECT.
        let answer =
            unsafe { draw_text_w(DC, units.as_ptr(), units.len() as i32, &mut area, format) };
        (answer, area)
    }

    fn drawn() -> Vec<(i32, i32, String)> {
        canvas(|canvas| {
            canvas
                .text
                .iter()
                .map(|call| (call.x, call.y, call.text.clone()))
                .collect()
        })
    }

    /// A single line, by the alignments: the text's position in the rectangle, clipped to it, and
    /// the answer (the height, or the drawn text's bottom from the top for DT_VCENTER and
    /// DT_BOTTOM).
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn a_single_line_aligns_in_its_rectangle() {
        let area = Rect::new(0, 0, 40, 30);
        let cases = [
            (DT_LEFT | DT_TOP, (0, 0), 16),
            (DT_CENTER | DT_VCENTER, (12, 7), 23),
            (DT_RIGHT | DT_BOTTOM, (24, 14), 30),
            (DT_CENTER, (12, 0), 16),
            (DT_RIGHT | DT_VCENTER, (24, 7), 23),
        ];
        for (format, (x, y), answer) in cases {
            reset_canvas();
            assert_eq!(
                text("Hi", area, DT_SINGLELINE | format).0,
                answer,
                "{format:#x}"
            );
            assert_eq!(drawn(), [(x, y, String::from("Hi"))], "{format:#x}");
            let call = canvas(|canvas| canvas.text[0].clone());
            assert_eq!((call.options, call.rect), (ETO_CLIPPED, Some(area)));
        }
        reset_canvas();
        let unclipped = text("Hi", Rect::new(10, 20, 50, 50), DT_SINGLELINE | DT_NOCLIP);
        assert_eq!(unclipped.0, 16);
        let call = canvas(|canvas| canvas.text[0].clone());
        assert_eq!((call.x, call.y, call.options, call.rect), (10, 20, 0, None));
    }

    /// Lines break at CR LF, LF and CR, one below the other; a break at the end starts no line;
    /// DT_SINGLELINE keeps them on its one line; the vertical alignments are DT_SINGLELINE's
    /// alone.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn lines_break_at_carriage_returns_and_line_feeds() {
        reset_canvas();
        let area = Rect::new(0, 0, 40, 100);
        assert_eq!(
            text("ab\r\ncd\nef\rg\n", area, DT_CENTER | DT_VCENTER).0,
            64
        );
        assert_eq!(
            drawn(),
            [
                (12, 0, String::from("ab")),
                (12, 16, String::from("cd")),
                (12, 32, String::from("ef")),
                (16, 48, String::from("g")),
            ]
        );
        reset_canvas();
        assert_eq!(text("a\nb", area, DT_SINGLELINE).0, 16);
        assert_eq!(drawn(), [(0, 0, String::from("a\nb"))]);
        reset_canvas();
        assert_eq!(text("", area, DT_SINGLELINE | DT_VCENTER).0, 0, "no text");
        assert!(drawn().is_empty());
    }

    /// DT_WORDBREAK breaks before the word that would cross the right side, the spaces at the
    /// break not drawn; a word wider than the rectangle has its own line; DT_CALCRECT draws
    /// nothing and bounds the lines.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn words_wrap_and_the_rectangle_is_calculated() {
        reset_canvas();
        let area = Rect::new(0, 0, 48, 100);
        assert_eq!(text("aa bbb   cc", area, DT_WORDBREAK).0, 32);
        assert_eq!(
            drawn(),
            [(0, 0, String::from("aa bbb")), (0, 16, String::from("cc"))]
        );
        reset_canvas();
        let right = text(
            "abcdefghij x",
            Rect::new(0, 0, 40, 100),
            DT_WORDBREAK | DT_RIGHT,
        );
        assert_eq!(right.0, 32);
        assert_eq!(
            drawn(),
            [
                (-40, 0, String::from("abcdefghij")),
                (32, 16, String::from("x"))
            ]
        );
        reset_canvas();
        let calc = DT_WORDBREAK | DT_CALCRECT;
        assert_eq!(
            text("aa bbb cc", Rect::new(5, 5, 53, 100), calc),
            (32, Rect::new(5, 5, 53, 37))
        );
        assert_eq!(
            text("abcdefghij x", Rect::new(0, 0, 40, 10), calc),
            (32, Rect::new(0, 0, 80, 32)),
            "widened to the long word"
        );
        assert_eq!(
            text(
                "Hello",
                Rect::new(3, 4, 10, 10),
                DT_SINGLELINE | DT_CALCRECT
            ),
            (16, Rect::new(3, 4, 43, 20))
        );
        assert!(drawn().is_empty(), "DT_CALCRECT draws nothing");
    }

    /// `&` underlines the character after it: a row of the text color on the second row below the
    /// baseline, as wide as the character, the `&` not drawn; `&&` is one `&`; a last `&` is
    /// nothing; DT_NOPREFIX draws them all, DT_HIDEPREFIX no underline, DT_PREFIXONLY the
    /// underline alone.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn prefixes_underline_their_character() {
        reset_canvas();
        assert_eq!(text("Sa&ve", Rect::new(2, 1, 40, 30), DT_SINGLELINE).0, 16);
        assert_eq!(
            drawn(),
            [(2, 1, String::from("Sa")), (18, 1, String::from("ve"))]
        );
        assert_eq!(picture(Rect::new(17, 14, 27, 15)), [".KKKKKKKK."]);
        let unmarked = |row: &String| !row.contains('K');
        assert!(picture(Rect::new(0, 13, 40, 14)).iter().all(unmarked));
        left_as_found();

        reset_canvas();
        text("a&&b&", Rect::new(0, 0, 40, 30), DT_SINGLELINE);
        assert_eq!(drawn(), [(0, 0, String::from("a&b"))]);
        reset_canvas();
        text(
            "&File",
            Rect::new(0, 0, 40, 30),
            DT_SINGLELINE | DT_NOPREFIX,
        );
        assert_eq!(drawn(), [(0, 0, String::from("&File"))]);
        assert!(picture(Rect::new(0, 13, 40, 14)).iter().all(unmarked));
        reset_canvas();
        text(
            "&File",
            Rect::new(0, 0, 40, 30),
            DT_SINGLELINE | DT_HIDEPREFIX,
        );
        assert_eq!(drawn(), [(0, 0, String::from("File"))]);
        assert!(picture(Rect::new(0, 13, 40, 14)).iter().all(unmarked));
        reset_canvas();
        text(
            "&File",
            Rect::new(0, 0, 40, 30),
            DT_SINGLELINE | DT_PREFIXONLY,
        );
        assert!(drawn().is_empty());
        assert_eq!(picture(Rect::new(0, 13, 9, 14)), ["KKKKKKKK."]);
        reset_canvas();
        text("&File", Rect::new(0, 0, 5, 30), DT_SINGLELINE);
        assert_eq!(
            picture(Rect::new(0, 13, 9, 14)),
            ["KKKKK...."],
            "clipped to the rectangle"
        );
        left_as_found();
    }

    /// DT_EXPANDTABS moves a tab to the next stop, eight average widths apart (or DT_TABSTOP's
    /// count, its bits no flags then); without it, a tab is a character.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn tabs_expand_to_their_stops() {
        reset_canvas();
        text(
            "a\tb\tc",
            Rect::new(4, 0, 400, 30),
            DT_SINGLELINE | DT_EXPANDTABS,
        );
        assert_eq!(
            drawn(),
            [
                (4, 0, String::from("a")),
                (68, 0, String::from("b")),
                (132, 0, String::from("c")),
            ]
        );
        reset_canvas();
        let format = DT_SINGLELINE | DT_EXPANDTABS | DT_TABSTOP | (3 << 8);
        text("a\tb", Rect::new(0, 0, 400, 30), format);
        assert_eq!(
            drawn(),
            [(0, 0, String::from("a")), (24, 0, String::from("b"))]
        );
        let clipped = canvas(|canvas| canvas.text[0].options);
        assert_eq!(clipped, ETO_CLIPPED, "the count's bits are no DT_NOCLIP");
        reset_canvas();
        text("a\tb", Rect::new(0, 0, 400, 30), DT_SINGLELINE);
        assert_eq!(drawn(), [(0, 0, String::from("a\tb"))]);
    }

    /// DrawTextA converts its text; a negative count is a NUL-terminated string; a DC that is none
    /// draws nothing and answers 0.
    ///
    /// Pins: user32.DrawTextA, user32.DrawTextW
    #[test]
    fn the_narrow_form_and_the_terminated_strings() {
        reset_canvas();
        let mut area = Rect::new(0, 0, 40, 30);
        let wide: Vec<u16> = "Yo\0".encode_utf16().collect();
        // SAFETY: the test's own strings and RECT.
        unsafe {
            let hi = c"Hi".as_ptr().cast();
            assert_eq!(draw_text_a(DC, hi, -1, &mut area, DT_SINGLELINE), 16);
            assert_eq!(
                draw_text_a(DC, c"Hello".as_ptr().cast(), 3, &mut area, 0),
                16
            );
            assert_eq!(draw_text_w(DC, wide.as_ptr(), -1, &mut area, 0), 16);
            assert_eq!(draw_text_w(0x99, wide.as_ptr(), -1, &mut area, 0), 0);
        }
        assert_eq!(
            drawn(),
            [
                (0, 0, String::from("Hi")),
                (0, 0, String::from("Hel")),
                (0, 0, String::from("Yo")),
            ]
        );
    }
}
