//! Dialog units: MulDiv, the dialog base units, GetDialogBaseUnits and MapDialogRect.

use rtl::gdi::{Rect, SYSTEM_FONT};
use rtl::window::WINDOW_DIALOG;
use rtl::winerror::ERROR_WINDOW_NOT_DIALOG;

use super::state::{read_word, UNITS};
use crate::imports;
use crate::{answered, failed, window};

/// MulDiv, kernel32's arithmetic (Windows 2000's user32 imports it): `value * numerator /
/// denominator` over a 64-bit product, the magnitudes' quotient rounded half away from zero, then
/// signed; -1 for a zero denominator or a magnitude past 2^31 - 1, never a result cut to 32 bits.
pub fn mul_div(value: i32, numerator: i32, denominator: i32) -> i32 {
    if denominator == 0 {
        return -1;
    }
    let product = i64::from(value) * i64::from(numerator);
    let divisor = i64::from(denominator).unsigned_abs();
    let magnitude = (product.unsigned_abs() + divisor / 2) / divisor;
    let Ok(magnitude) = i32::try_from(magnitude) else {
        return -1;
    };
    if (product < 0) != (denominator < 0) {
        -magnitude
    } else {
        magnitude
    }
}

/// The 52 letters whose average width is the width unit.
const LETTERS: [u16; 52] = {
    let mut letters = [0u16; 52];
    let mut at = 0;
    while at < 26 {
        letters[at] = b'A' as u16 + at as u16;
        letters[26 + at] = b'a' as u16 + at as u16;
        at += 1;
    }
    letters
};

/// The base units of `font` (none: the system font) as the documentation's formula gives them:
/// the 52 letters' extent `cx` makes the width unit (cx / 26 + 1) / 2, the font's height the
/// height unit; none when the screen's DC cannot measure.
pub(super) fn font_units(font: Option<usize>) -> Option<(i32, i32)> {
    let dc = crate::dc::get_dc(0);
    if dc == 0 {
        return None;
    }
    let font = font.unwrap_or_else(|| imports::stock_object(SYSTEM_FONT));
    let previous = imports::select_object(dc, font);
    let units = measured_units(dc);
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
    crate::dc::release_dc(0, dc);
    units
}

/// The base units of the font selected into `dc` ([`font_units`]'s formula); none when gdi32
/// cannot measure.
fn measured_units(dc: usize) -> Option<(i32, i32)> {
    let width = imports::text_width(dc, &LETTERS)?;
    let metrics = imports::text_metrics(dc)?;
    Some(((width / 26 + 1) / 2, metrics.height))
}

/// The base units of the font selected into `dc`; the system font's when it cannot be measured.
pub fn units_in(dc: usize) -> (i32, i32) {
    measured_units(dc).unwrap_or_else(system_units)
}

/// The system font's base units, measured once.
pub(super) fn system_units() -> (i32, i32) {
    use core::sync::atomic::{AtomicU32, Ordering};
    static UNITS: AtomicU32 = AtomicU32::new(0);
    let known = UNITS.load(Ordering::Relaxed);
    if known != 0 {
        return ((known & 0xFFFF) as i32, (known >> 16) as i32);
    }
    let (x, y) = font_units(None).unwrap_or((8, 16));
    UNITS.store((x as u32 & 0xFFFF) | (y as u32) << 16, Ordering::Relaxed);
    (x, y)
}

/// The base units of the dialog `dialog`: its font's, the system font's for none.
fn dialog_units(dialog: usize) -> (i32, i32) {
    match read_word(dialog, UNITS) {
        0 => system_units(),
        units => (i32::from(units & 0xFF), i32::from(units >> 8)),
    }
}

/// GetDialogBaseUnits: the system font's base units, the width in the low word and the height in
/// the high word.
#[unsafe(export_name = "f2k_export_GetDialogBaseUnits")]
pub extern "system" fn get_dialog_base_units() -> i32 {
    let (x, y) = system_units();
    ((y as u32) << 16 | (x as u32 & 0xFFFF)) as i32
}

/// MapDialogRect: the caller's rectangle in the dialog's units mapped to pixels, each side on its
/// own; TRUE, or FALSE with 1400 for a handle naming no window, 1420 for a window that is no
/// dialog.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_MapDialogRect")]
pub unsafe extern "system" fn map_dialog_rect(dialog: usize, rect: *mut Rect) -> u32 {
    let Some(data) = answered(window::window_data(dialog)) else {
        return 0;
    };
    if data.flags & WINDOW_DIALOG == 0 {
        return failed(ERROR_WINDOW_NOT_DIALOG).unwrap_or(0);
    }
    // SAFETY: the caller's RECT.
    let mut rect = unsafe { crate::Out::new(rect) };
    let (x, y) = dialog_units(dialog);
    let r = rect.get();
    rect.set(Rect {
        left: mul_div(r.left, x, 4),
        top: mul_div(r.top, y, 8),
        right: mul_div(r.right, x, 4),
        bottom: mul_div(r.bottom, y, 8),
    });
    1
}

#[cfg(test)]
mod tests {

    use super::*;

    /// MulDiv rounds half away from zero.
    #[test]
    fn mul_div_rounds_half_away_from_zero() {
        assert_eq!(mul_div(44, 13, 8), 72);
        assert_eq!(mul_div(58, 13, 8), 94);
        assert_eq!(mul_div(-3, 1, 2), -2);
        assert_eq!(mul_div(3, 1, -2), -2);
        assert_eq!(mul_div(1, 1, 0), -1);
    }

    /// MulDiv's overflow is kernel32's -1, not a quotient cut to 32 bits: a magnitude past
    /// 2^31 - 1, whichever the sign (-2^31 included, as the utility fixture's capture shows).
    #[test]
    fn mul_div_overflows_to_minus_one() {
        assert_eq!(mul_div(i32::MAX, 4, 1), -1);
        assert_eq!(mul_div(i32::MAX, -4, 1), -1);
        assert_eq!(mul_div(i32::MIN, 1, 1), -1);
        assert_eq!(mul_div(i32::MAX, 1, 1), i32::MAX);
        assert_eq!(mul_div(i32::MIN + 1, 1, 1), i32::MIN + 1);
        assert_eq!(mul_div(0x4000_0000, 4, 2), -1);
        assert_eq!(mul_div(0x4000_0000, 4, 8), 0x2000_0000);
    }
}
