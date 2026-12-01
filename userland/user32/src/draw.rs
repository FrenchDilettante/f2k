//! The drawing calls the controls and the dialogs draw with: FillRect, FrameRect, InvertRect,
//! DrawFocusRect (here), DrawEdge ([`edge`]) and DrawText ([`text`]), written over gdi32 as
//! Windows 2000's user32 writes them ([`imports`]: SelectObject and PatBlt for the fills, in the
//! system colors' brushes; GetTextMetricsW, GetTextExtentPointW and ExtTextOutW for the text, in
//! the DC's font and colors, whatever font that is).
//!
//! The fills paint with a brush selected into the DC for the call and the DC's own brush put back
//! after it. The rectangles are logical coordinates of the DC, their right and bottom edges
//! outside them.

use rtl::display::SYSTEM_COLORS;
use rtl::edge::In;
use rtl::gdi::*;

use crate::imports;

mod calls;
pub(crate) mod caption;
mod edge;
mod ellipsis;
mod gray;
mod mask;
mod state;
mod tabbed;
mod text;

pub use calls::*;
pub use caption::*;
pub use edge::*;
pub use ellipsis::*;
pub use gray::*;
pub use state::*;
pub use tabbed::*;
pub use text::*;

#[cfg(test)]
mod testkit;

// --- The fills -----------------------------------------------------------------------------------

/// The brush a FillRect argument names: a handle, or a system color as COLOR_* + 1; none for
/// NULL.
fn brush_of(brush: usize) -> Option<usize> {
    match brush {
        0 => None,
        color if color <= SYSTEM_COLORS => sys_color_brush(color as u32 - 1).map(|b| b as usize),
        handle => Some(handle),
    }
}

/// The DC's brush for a drawing call: each [`Brushed::paint`] selects its brush (the DC's own
/// kept), and the DC's own goes back when it drops.
struct Brushed {
    dc: usize,
    own: Option<usize>,
}

impl Brushed {
    fn new(dc: usize) -> Self {
        Brushed { dc, own: None }
    }

    /// The rectangle at (`x`, `y`), `width` by `height`, painted with `brush` by `rop`; whether it
    /// was (nothing painted for an empty extent).
    fn paint(&mut self, brush: usize, x: i32, y: i32, width: i32, height: i32, rop: u32) -> bool {
        let Some(previous) = imports::select_object(self.dc, brush) else {
            return false;
        };
        self.own.get_or_insert(previous);
        imports::pat_blt(self.dc, x, y, width, height, rop)
    }

    /// `rect`'s pixels painted with `brush` by `rop`, when it holds any.
    fn rect(&mut self, brush: usize, rect: Rect, rop: u32) -> bool {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        width <= 0 || height <= 0 || self.paint(brush, rect.left, rect.top, width, height, rop)
    }
}

impl Drop for Brushed {
    fn drop(&mut self) {
        if let Some(own) = self.own {
            imports::select_object(self.dc, own);
        }
    }
}

/// FillRect: the rectangle painted with the brush (a handle, or COLOR_* + 1 for a system color's),
/// its right and bottom edges left; nonzero, or 0 for a brush or a DC gdi32 refuses.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_FillRect")]
pub unsafe extern "system" fn fill_rect(dc: usize, rect: *const Rect, brush: usize) -> i32 {
    // SAFETY: the caller's RECT.
    let rect = unsafe { In::new(rect) }.read();
    fill(dc, rect, brush) as i32
}

/// FillRect's work, for user32's own drawing (the controls, the dialogs, the default window
/// procedure's erase): `rect` painted with `brush` (a handle, or COLOR_* + 1); whether it was.
pub fn fill(dc: usize, rect: Rect, brush: usize) -> bool {
    let Some(brush) = brush_of(brush) else {
        return false;
    };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    Brushed::new(dc).paint(brush, rect.left, rect.top, width, height, PATCOPY)
}

/// FrameRect: a frame one pixel wide just inside the rectangle, painted with the brush (see
/// [`frame_in`]); nonzero, or 0 for a rectangle turned inside out, a brush or a DC gdi32 refuses.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_FrameRect")]
pub unsafe extern "system" fn frame_rect(dc: usize, rect: *const Rect, brush: usize) -> i32 {
    // SAFETY: the caller's RECT.
    let rect = unsafe { In::new(rect) }.read();
    frame_in(dc, rect, brush) as i32
}

/// FrameRect's work, for user32's own drawing: a frame one pixel wide just inside `rect`, painted
/// with `brush` (a handle, or COLOR_* + 1); whether it was. As Windows 2000's (the drawhelp
/// capture's fills): FALSE for a rectangle turned inside out, nothing drawn; otherwise the top and
/// bottom rows whole, then the left and right columns between them, each painted even when the
/// rectangle is empty (a rectangle no pixel wide still paints its columns' rows, the right one a
/// pixel left of the left one).
pub fn frame_in(dc: usize, rect: Rect, brush: usize) -> bool {
    if rect.right < rect.left || rect.bottom < rect.top {
        return false;
    }
    let Some(brush) = brush_of(brush) else {
        return false;
    };
    let Rect {
        left,
        top,
        right,
        bottom,
    } = rect;
    let mut brushed = Brushed::new(dc);
    let mut done = brushed.rect(brush, Rect::new(left, top, right, top + 1), PATCOPY);
    done &= brushed.rect(brush, Rect::new(left, bottom - 1, right, bottom), PATCOPY);
    done &= brushed.rect(
        brush,
        Rect::new(left, top + 1, left + 1, bottom - 1),
        PATCOPY,
    );
    let right_column = Rect::new(right - 1, top + 1, right, bottom - 1);
    done &= brushed.rect(brush, right_column, PATCOPY);
    done
}

/// The frame just inside `rect`, painted with `brush` by `rop`, each pixel once (an XOR frame
/// stays a frame): the top and bottom rows whole, the sides between them; nothing for an empty
/// rectangle.
fn frame(brushed: &mut Brushed, brush: usize, rect: Rect, rop: u32) -> bool {
    let Rect {
        left,
        top,
        right,
        bottom,
    } = rect;
    if right <= left || bottom <= top {
        return true;
    }
    let row = |y| Rect {
        left,
        top: y,
        right,
        bottom: y + 1,
    };
    let column = |x| Rect {
        left: x,
        top: top + 1,
        right: x + 1,
        bottom: bottom - 1,
    };
    let mut done = brushed.rect(brush, row(top), rop);
    if bottom - top > 1 {
        done &= brushed.rect(brush, row(bottom - 1), rop);
    }
    done &= brushed.rect(brush, column(left), rop);
    if right - left > 1 {
        done &= brushed.rect(brush, column(right - 1), rop);
    }
    done
}

/// InvertRect: the rectangle's pixels inverted (PatBlt's DSTINVERT); TRUE, or FALSE for a DC
/// gdi32 refuses.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_InvertRect")]
pub unsafe extern "system" fn invert_rect(dc: usize, rect: *const Rect) -> u32 {
    // SAFETY: the caller's RECT.
    let rect = unsafe { In::new(rect) }.read();
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    imports::pat_blt(dc, rect.left, rect.top, width, height, DSTINVERT) as u32
}

/// DrawFocusRect: the dotted frame just inside the rectangle, every other pixel inverted (the gray
/// brush, Windows 2000's checkerboard, PATINVERTed: drawn twice, the frame is gone), the DC's
/// colors and brush as they were after it; TRUE, or FALSE for a DC gdi32 refuses. The pixels
/// inverted are those whose x + y is odd (the drawhelp capture's focus): the gray brush's
/// text-color pixels, so the text color is white and the background black for the call.
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_DrawFocusRect")]
pub unsafe extern "system" fn draw_focus_rect(dc: usize, rect: *const Rect) -> u32 {
    // SAFETY: the caller's RECT.
    let rect = unsafe { In::new(rect) }.read();
    focus_rect_in(dc, rect) as u32
}

/// DrawFocusRect's work, for user32's own drawing: the dotted frame just inside `rect`; whether it
/// was drawn.
pub fn focus_rect_in(dc: usize, rect: Rect) -> bool {
    if rect.is_empty() {
        return true;
    }
    let text = imports::set_text_color(dc, 0x00FF_FFFF);
    if text == CLR_INVALID {
        return false;
    }
    let background = imports::set_bk_color(dc, 0x0000_0000);
    let done = frame(
        &mut Brushed::new(dc),
        HALFTONE_BRUSH as usize,
        rect,
        PATINVERT,
    );
    imports::set_bk_color(dc, background);
    imports::set_text_color(dc, text);
    done
}

#[cfg(test)]
mod tests {
    use rtl::display::COLOR_3DSHADOW;

    use super::testkit::*;
    use super::*;
    use crate::imports::host::canvas::*;

    fn fill(area: Rect, brush: usize) -> i32 {
        // SAFETY: the test's own RECT.
        unsafe { fill_rect(DC, &area, brush) }
    }

    /// FillRect paints the rectangle, its right and bottom edges left, with a brush or a system
    /// color's (COLOR_* + 1), the DC's own brush put back; NULL, or a DC that is none, is 0.
    ///
    /// Pins: user32.FillRect
    #[test]
    fn fill_rect_paints_with_the_brush() {
        reset_canvas();
        let red = imports::create_solid_brush(0x0000_00FF).unwrap();
        assert_ne!(fill(Rect::new(1, 1, 4, 3), red), 0);
        assert_ne!(
            fill(Rect::new(4, 2, 6, 4), (COLOR_3DSHADOW + 1) as usize),
            0
        );
        assert_eq!(
            picture(Rect::new(0, 0, 7, 5)),
            [
                ".......", //
                ".RRR...", ".RRRSS.", "....SS.", ".......",
            ]
        );
        assert_eq!(fill(Rect::new(0, 0, 2, 2), 0), 0, "no brush");
        // SAFETY: the test's own RECT.
        assert_eq!(unsafe { fill_rect(0x99, &Rect::new(0, 0, 2, 2), red) }, 0);
        imports::delete_object(red);
        left_as_found();
    }

    /// FrameRect paints the one-pixel frame just inside the rectangle; a rectangle turned inside
    /// out draws nothing and is 0; an empty one still paints its columns' rows.
    ///
    /// Pins: user32.FrameRect
    #[test]
    fn frame_rect_paints_a_frame() {
        reset_canvas();
        let black = stock_handle(BLACK_BRUSH).unwrap() as usize;
        // SAFETY: the tests' own RECTs.
        unsafe {
            assert_ne!(frame_rect(DC, &Rect::new(1, 1, 6, 5), black), 0);
            assert_ne!(frame_rect(DC, &Rect::new(8, 1, 9, 3), black), 0);
            assert_eq!(frame_rect(DC, &Rect::new(5, 4, 2, 2), black), 0);
            assert_ne!(frame_rect(DC, &Rect::new(3, 1, 3, 4), black), 0);
        }
        assert_eq!(
            picture(Rect::new(0, 0, 10, 6)),
            [
                "..........", //
                ".KKKKK..K.",
                ".KKK.K..K.",
                ".K...K....",
                ".KKKKK....",
                "..........",
            ]
        );
        left_as_found();
    }

    /// InvertRect inverts the rectangle's pixels: twice, they are as they were.
    ///
    /// Pins: user32.InvertRect
    #[test]
    fn invert_rect_inverts() {
        reset_canvas();
        // SAFETY: the test's own RECT.
        unsafe {
            assert_eq!(invert_rect(DC, &Rect::new(1, 1, 3, 2)), 1);
            assert_eq!(canvas(|canvas| canvas.at(1, 1)), !PAPER & RGB_MASK);
            assert_eq!(canvas(|canvas| canvas.at(3, 1)), PAPER);
            assert_eq!(invert_rect(DC, &Rect::new(1, 1, 3, 2)), 1);
            assert_eq!(invert_rect(0x99, &Rect::new(1, 1, 3, 2)), 0);
        }
        assert!(picture(Rect::new(0, 0, 8, 8))
            .iter()
            .all(|row| row == "........"));
    }

    /// DrawFocusRect inverts every other pixel of the frame just inside the rectangle, those whose
    /// x + y is odd; drawn again, it is gone; the DC's colors and brush are
    /// as they were.
    ///
    /// Pins: user32.DrawFocusRect
    #[test]
    fn draw_focus_rect_is_a_dotted_xor_frame() {
        reset_canvas();
        canvas(|canvas| {
            canvas.text_color = 0x0000_00FF;
            canvas.bk_color = 0x0000_FF00;
        });
        // SAFETY: the test's own RECT.
        assert_eq!(unsafe { draw_focus_rect(DC, &Rect::new(1, 1, 6, 5)) }, 1);
        let inverted = !PAPER & RGB_MASK;
        let legend = [(PAPER, '.'), (inverted, 'X')];
        assert_eq!(
            canvas(|canvas| canvas.picture(Rect::new(0, 0, 7, 6), &legend)),
            [
                ".......", //
                "..X.X..", ".X...X.", ".......", ".X.X.X.", ".......",
            ]
        );
        assert_eq!(
            canvas(|canvas| (canvas.text_color, canvas.bk_color)),
            (0x0000_00FF, 0x0000_FF00)
        );
        // SAFETY: the test's own RECT.
        assert_eq!(unsafe { draw_focus_rect(DC, &Rect::new(1, 1, 6, 5)) }, 1);
        assert!(canvas(|canvas| canvas
            .pixels
            .iter()
            .all(|&pixel| pixel == PAPER)));
        // SAFETY: the test's own RECTs.
        unsafe {
            assert_eq!(
                draw_focus_rect(DC, &Rect::new(3, 3, 3, 9)),
                1,
                "empty: nothing"
            );
            assert_eq!(draw_focus_rect(0x99, &Rect::new(1, 1, 6, 5)), 0);
        }
        left_as_found();
    }
}
