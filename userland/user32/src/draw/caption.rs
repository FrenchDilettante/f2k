//! DrawCaption and DrawAnimatedRects.
//!
//! DrawCaption draws a window's caption into a rectangle of any DC as the frame draws its own
//! ([`crate::nonclient`]), by its flags (the drawhelp capture's caption block):
//!
//! - with neither DC_TEXT nor DC_ICON it draws nothing at all (the capture's DC_ACTIVE, 0,
//!   DC_GRADIENT and DC_ACTIVE | DC_GRADIENT leave every pixel), answering TRUE;
//! - the bar: COLOR_3DFACE with DC_INBUTTON; with DC_GRADIENT the frame's gradient from
//!   COLOR_ACTIVECAPTION to COLOR_GRADIENTACTIVECAPTION (the inactive pair without DC_ACTIVE);
//!   otherwise COLOR_ACTIVECAPTION, or COLOR_INACTIVECAPTION without DC_ACTIVE, solid;
//! - DC_ICON draws the window's small icon (WM_SETICON's, else its class's small icon, which the
//!   class makes of its icon when it has none, else its class's icon, else the default IDI_WINLOGO:
//!   the frame's choice, [`caption_icon`]) SM_CXSMICON by SM_CYSMICON, 1 pixel in and vertically
//!   centered, in the box at the left the frame keeps for the system menu (the drawhelp capture:
//!   the application icon's gray and silver on the active caption), the text after it; without it
//!   the text starts 3 pixels in;
//! - DC_TEXT: the window's text in the caption font (DC_SMALLCAP's too: F2K keeps no small caption
//!   font of its own), COLOR_CAPTIONTEXT, COLOR_INACTIVECAPTIONTEXT without DC_ACTIVE, or
//!   COLOR_BTNTEXT with DC_INBUTTON, left-aligned and vertically centered, clipped to the
//!   rectangle;
//! - the DC's font, text color and background mode are put back after it;
//! - a handle naming no window (NULL among them) is FALSE with ERROR_INVALID_WINDOW_HANDLE.
//!
//! DrawAnimatedRects animates nothing (Windows 2000 draws its wire frame only with the minimize
//! animation on, and nothing the capture can read): TRUE for a window, FALSE for NULL, the last
//! error untouched (the capture's), and FALSE with ERROR_INVALID_WINDOW_HANDLE for a handle naming
//! no window.

use rtl::display::{
    COLOR_3DFACE,
    COLOR_ACTIVECAPTION,
    COLOR_BTNTEXT,
    COLOR_CAPTIONTEXT,
    COLOR_GRADIENTACTIVECAPTION,
    COLOR_GRADIENTINACTIVECAPTION,
    COLOR_INACTIVECAPTION,
    COLOR_INACTIVECAPTIONTEXT,
};
use rtl::edge::In;
use rtl::gdi::{Rect, TRANSPARENT};
use rtl::winerror::ERROR_INVALID_WINDOW_HANDLE;

use super::{DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use crate::{imports, nonclient};

/// DrawCaption's flags (winuser.h's DC_*).
pub const DC_ACTIVE: u32 = 0x0001;
pub const DC_SMALLCAP: u32 = 0x0002;
pub const DC_ICON: u32 = 0x0004;
pub const DC_TEXT: u32 = 0x0008;
pub const DC_INBUTTON: u32 = 0x0010;
pub const DC_GRADIENT: u32 = 0x0020;

/// The text's left inset without an icon, and the icon box's width (the frame's).
const TEXT_INSET: i32 = 3;
const ICON_BOX: i32 = rtl::nonclient::SIZE;

/// The bar's colors (system colors): its left and right, and the text's.
fn colors(flags: u32) -> (u32, u32, u32) {
    let active = flags & DC_ACTIVE != 0;
    if flags & DC_INBUTTON != 0 {
        return (COLOR_3DFACE, COLOR_3DFACE, COLOR_BTNTEXT);
    }
    let (from, gradient, text) = if active {
        (
            COLOR_ACTIVECAPTION,
            COLOR_GRADIENTACTIVECAPTION,
            COLOR_CAPTIONTEXT,
        )
    } else {
        (
            COLOR_INACTIVECAPTION,
            COLOR_GRADIENTINACTIVECAPTION,
            COLOR_INACTIVECAPTIONTEXT,
        )
    };
    let to = if flags & DC_GRADIENT != 0 {
        gradient
    } else {
        from
    };
    (from, to, text)
}

/// Where the caption's text goes in `rect`: after the icon's box with DC_ICON.
fn text_rect(rect: Rect, flags: u32) -> Rect {
    let inset = if flags & DC_ICON != 0 {
        ICON_BOX + 1
    } else {
        TEXT_INSET
    };
    Rect {
        left: (rect.left + inset).min(rect.right),
        ..rect
    }
}

/// The side of a small icon, SM_CXSMICON and SM_CYSMICON.
const SMALL_ICON: i32 = 16;

/// The class fields of its icons (winuser.h's GCL_HICONSM, GCL_HICON).
const GCL_HICONSM: i32 = -34;
const GCL_HICON: i32 = -14;

/// IDI_WINLOGO: the icon a caption shows for a window with none of its own.
const IDI_WINLOGO: u16 = 32517;

/// The small icon of `window`'s own a caption shows (see the module notes); 0 for none.
pub(crate) fn own_small_icon(window: usize) -> usize {
    let own = crate::defrecords::icon_of(window, crate::defrecords::ICON_SMALL);
    if own != 0 {
        return own as usize;
    }
    let error = imports::last_error();
    let class = |index: i32| crate::class::get_class_long_w(window, index) as usize;
    let icon = match class(GCL_HICONSM) {
        0 => class(GCL_HICON),
        small => small,
    };
    imports::set_last_error(error);
    icon
}

/// The small icon a caption shows of `window`: its own ([`own_small_icon`]), else the default one,
/// the stock IDI_WINLOGO (the menus capture's caption of a window whose class has no icon), the
/// last error untouched.
pub(crate) fn caption_icon(window: usize) -> usize {
    match own_small_icon(window) {
        0 => {
            let error = imports::last_error();
            let icon = crate::cursor::stock(IDI_WINLOGO, rtl::icon::RT_ICON);
            imports::set_last_error(error);
            icon
        }
        own => own,
    }
}

/// DrawCaption's work: `window`'s caption drawn into `dc` in `rect` by `flags` (see the module
/// notes); FALSE with ERROR_INVALID_WINDOW_HANDLE for a handle naming no window.
pub fn draw_caption_in(window: usize, dc: usize, rect: Rect, flags: u32) -> bool {
    let Some(title) = (window != 0)
        .then(|| crate::message::window_text(window))
        .flatten()
    else {
        return crate::failed(ERROR_INVALID_WINDOW_HANDLE).unwrap_or(false);
    };
    if flags & (DC_TEXT | DC_ICON) == 0 {
        return true;
    }
    let (from, to, text) = colors(flags);
    let color = |index: u32| crate::display::get_sys_color(index as i32);
    if from == to {
        super::fill(dc, rect, nonclient::color(from));
    } else {
        nonclient::gradient(dc, rect, color(from), color(to));
    }
    if flags & DC_ICON != 0 {
        let icon = caption_icon(window);
        let side = SMALL_ICON;
        let at = (
            rect.left + 1,
            rect.top + (rect.bottom - rect.top - side) / 2,
        );
        if icon != 0 {
            let normal = crate::icon::draw::DI_NORMAL;
            crate::icon::draw::draw_icon_in(dc, at, icon, (side, side), 0, normal);
        }
    }
    if flags & DC_TEXT != 0 {
        let font = nonclient::caption_font();
        let previous = (font != 0)
            .then(|| imports::select_object(dc, font))
            .flatten();
        let mode = imports::set_bk_mode(dc, TRANSPARENT);
        let ink = imports::set_text_color(dc, color(text));
        let format = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        super::draw_text_in(dc, title.as_slice(), text_rect(rect, flags), format);
        imports::set_text_color(dc, ink);
        imports::set_bk_mode(dc, mode);
        if let Some(previous) = previous {
            imports::select_object(dc, previous);
        }
    }
    true
}

/// DrawCaption: `window`'s caption drawn into the DC in the rectangle (see the module notes);
/// TRUE, or FALSE for a handle naming no window.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_DrawCaption")]
pub unsafe extern "system" fn draw_caption(
    window: usize,
    dc: usize,
    rect: *const Rect,
    flags: u32,
) -> u32 {
    // SAFETY: the caller's RECT.
    let rect = unsafe { In::new(rect) }.read();
    draw_caption_in(window, dc, rect, flags) as u32
}

/// DrawAnimatedRects: nothing animated (see the module notes); TRUE for a window.
#[unsafe(export_name = "f2k_export_DrawAnimatedRects")]
pub extern "system" fn draw_animated_rects(
    window: usize,
    _id: i32,
    _from: usize,
    _to: usize,
) -> u32 {
    if window == 0 {
        return 0;
    }
    if crate::window::window_info(window).is_err() {
        return crate::failed(ERROR_INVALID_WINDOW_HANDLE).unwrap_or(0);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar's and the text's colors by the flags: DC_INBUTTON's face, DC_GRADIENT's pair, the
    /// inactive ones without DC_ACTIVE.
    ///
    /// Pins: user32.DrawCaption
    #[test]
    fn the_colors() {
        assert_eq!(
            colors(DC_ACTIVE),
            (COLOR_ACTIVECAPTION, COLOR_ACTIVECAPTION, COLOR_CAPTIONTEXT)
        );
        assert_eq!(
            colors(DC_GRADIENT),
            (
                COLOR_INACTIVECAPTION,
                COLOR_GRADIENTINACTIVECAPTION,
                COLOR_INACTIVECAPTIONTEXT
            )
        );
        assert_eq!(
            colors(DC_INBUTTON | DC_ACTIVE),
            (COLOR_3DFACE, COLOR_3DFACE, COLOR_BTNTEXT)
        );
        assert_eq!(text_rect(Rect::new(0, 0, 160, 18), 0).left, 3);
        assert_eq!(
            text_rect(Rect::new(0, 0, 160, 18), DC_ICON).left,
            ICON_BOX + 1
        );
    }

    /// A handle naming no window: DrawCaption FALSE with ERROR_INVALID_WINDOW_HANDLE;
    /// DrawAnimatedRects FALSE for NULL, the last error untouched.
    ///
    /// Pins: user32.DrawCaption, user32.DrawAnimatedRects
    #[test]
    fn no_window() {
        use crate::imports::host::LAST_ERROR;
        LAST_ERROR.with(|error| error.set(0));
        let rect = Rect::new(0, 0, 160, 18);
        assert!(!draw_caption_in(0, 0x5C, rect, DC_TEXT));
        assert_eq!(
            LAST_ERROR.with(|error| error.get()),
            ERROR_INVALID_WINDOW_HANDLE
        );
        LAST_ERROR.with(|error| error.set(0));
        assert_eq!(draw_animated_rects(0, 3, 0, 0), 0);
        assert_eq!(LAST_ERROR.with(|error| error.get()), 0);
    }
}
