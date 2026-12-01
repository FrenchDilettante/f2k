//! DrawFrameControl's other kinds: DFC_BUTTON's push buttons, check boxes and radio buttons,
//! DFC_SCROLL's arrows, DFC_MENU's (and DFC_POPUPMENU's) glyphs, and a kind that is none.
//!
//! - A push button (DFCS_BUTTONPUSH) is a soft raised edge with a COLOR_3DFACE middle; pushed or
//!   checked, a soft sunken one; DFCS_FLAT and DFCS_MONO draw it as DrawEdge's BF_FLAT and BF_MONO
//!   do (the drawhelp capture's push buttons, pixel for pixel).
//! - A check box (DFCS_BUTTONCHECK, DFCS_BUTTON3STATE) is the largest square centered in the
//!   rectangle: a sunken edge, its middle COLOR_WINDOW (COLOR_3DFACE when pushed or inactive), and
//!   when checked the check mark in COLOR_WINDOWTEXT (COLOR_3DSHADOW when inactive, or a
//!   three-state box's).
//! - A radio button (DFCS_BUTTONRADIO, DFCS_BUTTONRADIOIMAGE) is a circle in that square: its outer
//!   ring COLOR_3DSHADOW above and to the left and COLOR_3DHILIGHT below and to the right, its
//!   inner ring COLOR_3DDKSHADOW and COLOR_3DLIGHT, its inside as a check box's middle, and when
//!   checked a dot of the check mark's color; DFCS_BUTTONRADIOMASK the circle in black on white.
//! - A scroll arrow (DFCS_SCROLLUP, DOWN, LEFT, RIGHT, COMBOBOX: down) is a raised button with the
//!   arrow's triangle in COLOR_BTNTEXT, embossed when DFCS_INACTIVE; pushed, a flat COLOR_3DSHADOW
//!   frame and the triangle a pixel down and to the right. The size grip is the face alone
//!   (logged).
//! - A menu glyph (DFCS_MENUARROW, MENUCHECK, MENUBULLET, MENUARROWRIGHT) is drawn black on white,
//!   the rectangle filled white, as a mask (the drawhelp capture's check mark: white and black
//!   only).
//!
//! The colors as the drawhelp capture reads them (which of the 3D colors, black and COLOR_GRAYTEXT
//! each holds, no other); the shapes are the classic look's, not measured. A kind that is none
//! draws a push button's face and answers FALSE, as the capture's kind 9 does.

use rtl::display::{
    COLOR_3DDKSHADOW,
    COLOR_3DFACE,
    COLOR_3DHILIGHT,
    COLOR_3DLIGHT,
    COLOR_3DSHADOW,
    COLOR_BTNTEXT,
    COLOR_WINDOW,
    COLOR_WINDOWTEXT,
};
use rtl::gdi::{Rect, WHITE_BRUSH};

use super::{DFCS_FLAT, DFCS_INACTIVE, DFCS_MONO, DFCS_PUSHED};
use crate::draw::{self, BF_FLAT, BF_MIDDLE, BF_MONO, BF_RECT, BF_SOFT, EDGE_RAISED, EDGE_SUNKEN};
use crate::imports;
use crate::nonclient::{self, color, Glyph};

/// DFC_BUTTON's parts and DrawFrameControl's DFCS_CHECKED (winuser.h).
pub const DFCS_BUTTONCHECK: u32 = 0x0000;
pub const DFCS_BUTTONRADIOIMAGE: u32 = 0x0001;
pub const DFCS_BUTTONRADIOMASK: u32 = 0x0002;
pub const DFCS_BUTTONRADIO: u32 = 0x0004;
pub const DFCS_BUTTON3STATE: u32 = 0x0008;
pub const DFCS_BUTTONPUSH: u32 = 0x0010;
pub const DFCS_CHECKED: u32 = 0x0400;

/// DFC_SCROLL's parts (winuser.h).
pub const DFCS_SCROLLUP: u32 = 0x0000;
pub const DFCS_SCROLLDOWN: u32 = 0x0001;
pub const DFCS_SCROLLLEFT: u32 = 0x0002;
pub const DFCS_SCROLLRIGHT: u32 = 0x0003;
pub const DFCS_SCROLLCOMBOBOX: u32 = 0x0005;
pub const DFCS_SCROLLSIZEGRIP: u32 = 0x0008;

/// DFC_MENU's parts (winuser.h).
pub const DFCS_MENUARROW: u32 = 0x0000;
pub const DFCS_MENUCHECK: u32 = 0x0001;
pub const DFCS_MENUBULLET: u32 = 0x0002;
pub const DFCS_MENUARROWRIGHT: u32 = 0x0004;

/// The DrawEdge flags DFCS_FLAT and DFCS_MONO stand for.
fn look(state: u32) -> u32 {
    let mut flags = 0;
    if state & DFCS_FLAT != 0 {
        flags |= BF_FLAT;
    }
    if state & DFCS_MONO != 0 {
        flags |= BF_MONO;
    }
    flags
}

/// A push button's face in `rect`, pushed (sunken) or not; whether it was drawn.
pub fn draw_push(dc: usize, rect: Rect, state: u32) -> bool {
    let sunken = state & (DFCS_PUSHED | DFCS_CHECKED) != 0;
    let edge = if sunken { EDGE_SUNKEN } else { EDGE_RAISED };
    let flags = BF_RECT | BF_SOFT | BF_MIDDLE | look(state);
    draw::draw_edge_in(dc, rect, edge, flags).1
}

/// The largest square centered in `rect`.
fn square(rect: Rect) -> Rect {
    let side = (rect.right - rect.left).min(rect.bottom - rect.top).max(0);
    let left = rect.left + (rect.right - rect.left - side) / 2;
    let top = rect.top + (rect.bottom - rect.top - side) / 2;
    Rect::new(left, top, left + side, top + side)
}

/// A check box's or a radio button's middle color and mark color (system colors) in `state`.
fn box_colors(state: u32) -> (u32, u32) {
    let dim = state & (DFCS_PUSHED | DFCS_INACTIVE) != 0;
    let middle = if dim { COLOR_3DFACE } else { COLOR_WINDOW };
    let part = state & 0xFF;
    let grayed = state & DFCS_INACTIVE != 0 || part == DFCS_BUTTON3STATE;
    let mark = if grayed {
        COLOR_3DSHADOW
    } else {
        COLOR_WINDOWTEXT
    };
    (middle, mark)
}

/// A check box in `rect` (see the module notes).
fn draw_check_box(dc: usize, rect: Rect, state: u32) -> bool {
    let (middle, mark) = box_colors(state);
    let (inside, mut done) =
        draw::draw_edge_in(dc, square(rect), EDGE_SUNKEN, BF_RECT | look(state));
    done &= draw::fill(dc, inside, color(middle));
    if state & DFCS_CHECKED != 0 {
        nonclient::draw_glyph(dc, Glyph::Check, inside, true, mark);
    }
    done
}

/// A radio button's pixel at (`x`, `y`) of a circle `side` pixels across: its system color, none
/// outside the circle. The rings are each a pixel wide, by the distance from the center; the
/// top-left half's colors where x + y is below the diagonal.
fn radio_pixel(x: i32, y: i32, side: i32, state: u32) -> Option<u32> {
    // Twice the distances, so the center of an even circle falls between pixels.
    let (dx, dy) = (2 * x + 1 - side, 2 * y + 1 - side);
    let reach = dx * dx + dy * dy;
    let radius = side;
    let ring = |inner: i32| reach < radius * radius && reach >= inner * inner;
    let upper = x + y < side - 1;
    let (middle, mark) = box_colors(state);
    let dot = (side / 3).max(1);
    if ring(radius - 2) {
        Some(if upper {
            COLOR_3DSHADOW
        } else {
            COLOR_3DHILIGHT
        })
    } else if ring(radius - 4) {
        Some(if upper {
            COLOR_3DDKSHADOW
        } else {
            COLOR_3DLIGHT
        })
    } else if reach < (radius - 4) * (radius - 4) {
        let checked = state & DFCS_CHECKED != 0 && reach < dot * dot;
        Some(if checked { mark } else { middle })
    } else {
        None
    }
}

/// A radio button in `rect` (see the module notes), drawn row by row in runs of one color.
fn draw_radio(dc: usize, rect: Rect, state: u32) -> bool {
    let area = square(rect);
    let side = area.right - area.left;
    let mask = state & 0xFF == DFCS_BUTTONRADIOMASK;
    if mask {
        let white = imports::stock_object(WHITE_BRUSH);
        draw::fill(dc, area, white);
    }
    let mut done = true;
    for y in 0..side {
        let mut x = 0;
        while x < side {
            let Some(pixel) = radio_pixel(x, y, side, state) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < side && radio_pixel(x, y, side, state) == Some(pixel) {
                x += 1;
            }
            let brush = if mask {
                color(COLOR_WINDOWTEXT)
            } else {
                color(pixel)
            };
            let run = Rect::new(
                area.left + start,
                area.top + y,
                area.left + x,
                area.top + y + 1,
            );
            done &= draw::fill(dc, run, brush);
        }
    }
    done
}

/// DFC_BUTTON's work: the part `state` names drawn in `rect`; whether it was.
pub fn draw_button(dc: usize, rect: Rect, state: u32) -> bool {
    match state & 0xFF {
        part if part & DFCS_BUTTONPUSH != 0 => draw_push(dc, rect, state),
        DFCS_BUTTONRADIO | DFCS_BUTTONRADIOIMAGE | DFCS_BUTTONRADIOMASK => {
            draw_radio(dc, rect, state)
        }
        _ => draw_check_box(dc, rect, state),
    }
}

/// The size grips logged once a process.
static GRIP_LOGGED: rtl::stub::Logged<1> = rtl::stub::Logged::new();

/// DFC_SCROLL's work: the arrow `state` names drawn in `rect` (see the module notes); whether it
/// was.
pub fn draw_scroll(dc: usize, rect: Rect, state: u32) -> bool {
    let glyph = match state & 0xFF {
        DFCS_SCROLLUP => Glyph::Up,
        DFCS_SCROLLDOWN | DFCS_SCROLLCOMBOBOX => Glyph::Down,
        DFCS_SCROLLLEFT => Glyph::Left,
        DFCS_SCROLLRIGHT => Glyph::Right,
        DFCS_SCROLLSIZEGRIP => {
            let args = [dc as u64, 0, 3, u64::from(state)];
            // SAFETY: DrawFrameControl's arguments, its RECT's address left out: nothing read.
            unsafe {
                crate::stub::unhandled_once(
                    &GRIP_LOGGED,
                    0,
                    &crate::spec::DrawFrameControl,
                    "the size grip's lines are not drawn yet: the face alone",
                    &args,
                )
            };
            return draw::fill(dc, rect, color(COLOR_3DFACE));
        }
        _ => return false,
    };
    let enabled = state & DFCS_INACTIVE == 0;
    if state & DFCS_PUSHED != 0 {
        let mut done = draw::frame_in(dc, rect, color(COLOR_3DSHADOW));
        done &= draw::fill(dc, rect.inflate(-1, -1), color(COLOR_3DFACE));
        let inner = rect.inflate(-2, -2).offset(1, 1);
        nonclient::draw_glyph(dc, glyph, inner, enabled, COLOR_BTNTEXT);
        return done;
    }
    let flags = BF_RECT | BF_MIDDLE | look(state);
    let (inner, done) = draw::draw_edge_in(dc, rect, EDGE_RAISED, flags);
    nonclient::draw_glyph(dc, glyph, inner, enabled, COLOR_BTNTEXT);
    done
}

/// DFC_MENU's work: the glyph `state` names, black on the rectangle filled white; whether it was.
pub fn draw_menu(dc: usize, rect: Rect, state: u32) -> bool {
    let glyph = match state & 0xFF {
        DFCS_MENUARROW => Glyph::Arrow,
        DFCS_MENUCHECK => Glyph::Check,
        DFCS_MENUBULLET => Glyph::Bullet,
        DFCS_MENUARROWRIGHT => Glyph::Left,
        _ => return false,
    };
    let done = draw::fill(dc, rect, imports::stock_object(WHITE_BRUSH));
    nonclient::draw_glyph(dc, glyph, rect, true, COLOR_WINDOWTEXT);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A radio button's circle: its rings' colors by half, inside the square, nothing in the
    /// corners; a checked one's dot.
    ///
    /// Pins: user32.DrawFrameControl
    #[test]
    fn a_radio_buttons_pixels() {
        let side = 12;
        assert_eq!(radio_pixel(0, 0, side, 0), None, "a corner");
        assert_eq!(radio_pixel(5, 0, side, 0), Some(COLOR_3DSHADOW));
        assert_eq!(radio_pixel(6, 11, side, 0), Some(COLOR_3DHILIGHT));
        assert_eq!(radio_pixel(5, 1, side, 0), Some(COLOR_3DDKSHADOW));
        assert_eq!(radio_pixel(6, 10, side, 0), Some(COLOR_3DLIGHT));
        assert_eq!(radio_pixel(5, 5, side, 0), Some(COLOR_WINDOW));
        assert_eq!(
            radio_pixel(5, 5, side, DFCS_CHECKED),
            Some(COLOR_WINDOWTEXT)
        );
        assert_eq!(
            radio_pixel(5, 5, side, DFCS_CHECKED | DFCS_INACTIVE),
            Some(COLOR_3DSHADOW)
        );
    }

    /// The square a check box takes: the largest centered in the rectangle.
    ///
    /// Pins: user32.DrawFrameControl
    #[test]
    fn the_square() {
        assert_eq!(square(Rect::new(2, 2, 18, 18)), Rect::new(2, 2, 18, 18));
        assert_eq!(square(Rect::new(0, 0, 20, 10)), Rect::new(5, 0, 15, 10));
    }
}
