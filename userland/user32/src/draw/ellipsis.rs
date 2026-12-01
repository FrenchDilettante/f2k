//! DrawText's ellipses: a line wider than its rectangle cut short with "...", as Windows 2000's
//! DrawText cuts it.
//!
//! - DT_END_ELLIPSIS keeps as many of the line's first units as fit before the ellipsis;
//! - DT_WORD_ELLIPSIS keeps whole words: the line up to the last space before which the words fit
//!   with the ellipsis after them (the spaces before the ellipsis dropped), or nothing of it when
//!   its first word does not fit;
//! - DT_PATH_ELLIPSIS keeps the path's last part, from its last backslash (or slash), whole, and as
//!   many of the first units as fit before the ellipsis in front of it (the drawhelp capture's
//!   `C:\folder\another folder\file.txt` in the width of "Draw help text" is `C:\fol...\file.txt`).
//!
//! A line that fits is left as it is. The cut is two indices into the line, the ellipsis between
//! them ([`Cut`]); DT_MODIFYSTRING writes the line so cut back into the caller's string
//! ([`super::calls`]).

use super::text::{width_of, Format};

/// DrawText's ellipsis formats (winuser.h).
pub const DT_PATH_ELLIPSIS: u32 = 0x0000_4000;
pub const DT_END_ELLIPSIS: u32 = 0x0000_8000;
pub const DT_MODIFYSTRING: u32 = 0x0001_0000;
pub const DT_WORD_ELLIPSIS: u32 = 0x0004_0000;

/// Any of the three ellipses.
pub const ELLIPSES: u32 = DT_PATH_ELLIPSIS | DT_END_ELLIPSIS | DT_WORD_ELLIPSIS;

/// The ellipsis itself.
pub const ELLIPSIS: [u16; 3] = [b'.' as u16; 3];

/// A line cut short: its units before `keep`, the ellipsis, then its units from `resume`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cut {
    pub(super) keep: usize,
    pub(super) resume: usize,
}

impl Cut {
    /// The cut line's length, in units.
    pub(super) fn len(&self, line: usize) -> usize {
        self.keep + ELLIPSIS.len() + (line - self.resume)
    }

    /// The cut line written into `out` (at least [`Cut::len`] long): its length.
    pub(super) fn write(&self, line: &[u16], out: &mut [u16]) -> usize {
        let tail = &line[self.resume..];
        out[..self.keep].copy_from_slice(&line[..self.keep]);
        out[self.keep..self.keep + ELLIPSIS.len()].copy_from_slice(&ELLIPSIS);
        let at = self.keep + ELLIPSIS.len();
        out[at..at + tail.len()].copy_from_slice(tail);
        at + tail.len()
    }
}

/// The cut `line` needs to fit `limit` pixels by `format`'s ellipsis; none when it fits, or the
/// format asks for no ellipsis.
pub(super) fn cut(dc: usize, line: &[u16], format: &Format, limit: i32) -> Option<Cut> {
    if !format.has(ELLIPSES) || width_of(dc, line, format) <= limit {
        return None;
    }
    let dots = width_of(dc, &ELLIPSIS, format);
    let fits = |keep: usize, resume: usize| {
        let tail = width_of(dc, &line[resume..], format);
        width_of(dc, &line[..keep], format) + dots + tail <= limit
    };
    let longest = |resume: usize, allowed: &dyn Fn(usize) -> bool| {
        (0..=resume)
            .rev()
            .find(|&keep| allowed(keep) && fits(keep, resume))
            .unwrap_or(0)
    };
    let end = line.len();
    if format.has(DT_PATH_ELLIPSIS) {
        let slash = |&unit: &u16| unit == u16::from(b'\\') || unit == u16::from(b'/');
        let resume = line.iter().rposition(slash).unwrap_or(0);
        return Some(Cut {
            keep: longest(resume, &|_| true),
            resume,
        });
    }
    if format.has(DT_WORD_ELLIPSIS) {
        let space = |at: usize| at < end && line[at] == u16::from(b' ');
        let keep = longest(end, &|keep| keep == 0 || space(keep));
        let keep = (0..=keep)
            .rev()
            .find(|&k| k == 0 || !space(k - 1))
            .unwrap_or(0);
        return Some(Cut { keep, resume: end });
    }
    Some(Cut {
        keep: longest(end, &|_| true),
        resume: end,
    })
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use rtl::gdi::TextMetricW;

    use super::*;
    use crate::imports::host::canvas::*;

    /// `text`'s cut in `limit` pixels by `flags`, in the canvas's 8-pixel cells, as the line it
    /// leaves.
    fn cut_of(text: &str, flags: u32, limit: i32) -> Option<std::string::String> {
        reset_canvas();
        let metric = TextMetricW {
            ave_char_width: CELL_WIDTH,
            ..TextMetricW::default()
        };
        let format = Format::new(flags, &metric, None);
        let units: Vec<u16> = text.encode_utf16().collect();
        let made = cut(CANVAS_DC, &units, &format, limit)?;
        let mut out = std::vec![0; made.len(units.len())];
        made.write(&units, &mut out);
        Some(std::string::String::from_utf16_lossy(&out))
    }

    /// DT_END_ELLIPSIS keeps the first units that fit with the ellipsis; a line that fits is not
    /// cut; no ellipsis flag cuts nothing.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn the_end_ellipsis() {
        assert_eq!(
            cut_of("abcdefghij", DT_END_ELLIPSIS, 64).as_deref(),
            Some("abcde...")
        );
        assert_eq!(cut_of("abcd", DT_END_ELLIPSIS, 64), None);
        assert_eq!(cut_of("abcdefghij", 0, 64), None);
        assert_eq!(
            cut_of("abcdefghij", DT_END_ELLIPSIS, 8).as_deref(),
            Some("..."),
            "nothing fits: the ellipsis alone"
        );
    }

    /// DT_WORD_ELLIPSIS keeps whole words, the spaces before the ellipsis dropped.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn the_word_ellipsis() {
        assert_eq!(
            cut_of("ab cd efgh", DT_WORD_ELLIPSIS, 64).as_deref(),
            Some("ab cd...")
        );
        assert_eq!(
            cut_of("abcdefghij", DT_WORD_ELLIPSIS, 64).as_deref(),
            Some("...")
        );
    }

    /// DT_PATH_ELLIPSIS keeps the last part from its backslash, the ellipsis before it after the
    /// first units that fit.
    ///
    /// Pins: user32.DrawTextW
    #[test]
    fn the_path_ellipsis() {
        assert_eq!(
            cut_of("C:\\folder\\more\\file.txt", DT_PATH_ELLIPSIS, 18 * 8).as_deref(),
            Some("C:\\fol...\\file.txt")
        );
        assert_eq!(
            cut_of("C:/a/bbbbbbbbbb/f", DT_PATH_ELLIPSIS, 10 * 8).as_deref(),
            Some("C:/a/.../f")
        );
    }
}
