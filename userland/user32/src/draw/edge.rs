//! DrawEdge.
//!
//! DrawEdge draws each border (the outer, then the inner) one pixel wide, its top and left sides
//! first and its bottom and right sides over them, so the corners at the top right and the bottom
//! left are the bottom-right color's; each border moves the rectangle in by a pixel on the sides
//! it draws. The colors are the 3D system colors: a raised outer border COLOR_3DLIGHT above and to
//! the left, COLOR_3DDKSHADOW below and to the right; a raised inner one COLOR_3DHILIGHT and
//! COLOR_3DSHADOW; a sunken outer one COLOR_3DSHADOW and COLOR_3DHILIGHT; a sunken inner one
//! COLOR_3DDKSHADOW and COLOR_3DLIGHT. BF_SOFT swaps the two borders' top-left colors (the
//! stronger one outside: a push button's white outer edge). BF_MIDDLE fills what the borders leave
//! with COLOR_3DFACE; BF_ADJUST hands that rectangle back. BF_FLAT draws the outer border
//! COLOR_3DSHADOW and the inner one COLOR_3DFACE all round, BF_MONO the outer one COLOR_WINDOWFRAME
//! and the inner one (and the middle) COLOR_WINDOW, BF_MONO winning (the drawhelp capture's edges).
//!
//! BF_DIAGONAL draws each border as a line at 45 degrees across the square on the rectangle's
//! shorter side, from a corner the side flags pick, the inner border's line a pixel beside the
//! outer one's (Wine's reading of Windows' DrawEdge, which the drawhelp capture's
//! BF_DIAGONAL_ENDBOTTOMRIGHT matches), in the borders' bottom-right colors with BF_BOTTOM and
//! their top-left ones otherwise; an inner border alone is drawn in the outer one's place.
//! BF_ADJUST moves the flagged sides in by a pixel a border; BF_MIDDLE's triangle is not filled yet
//! (logged). An edge with both the raised and the sunken bits of a border answers FALSE, drawn in
//! 3D.

use rtl::display::{
    COLOR_3DDKSHADOW,
    COLOR_3DFACE,
    COLOR_3DHILIGHT,
    COLOR_3DLIGHT,
    COLOR_3DSHADOW,
    COLOR_WINDOW,
    COLOR_WINDOWFRAME,
};
use rtl::edge::Out;
use rtl::gdi::*;

use super::Brushed;

/// DrawEdge's borders (winuser.h): the outer border raised or sunken, the inner one raised or
/// sunken, and the edges they make.
pub const BDR_RAISEDOUTER: u32 = 0x0001;
pub const BDR_SUNKENOUTER: u32 = 0x0002;
pub const BDR_RAISEDINNER: u32 = 0x0004;
pub const BDR_SUNKENINNER: u32 = 0x0008;
pub const EDGE_RAISED: u32 = BDR_RAISEDOUTER | BDR_RAISEDINNER;
pub const EDGE_SUNKEN: u32 = BDR_SUNKENOUTER | BDR_SUNKENINNER;
pub const EDGE_ETCHED: u32 = BDR_SUNKENOUTER | BDR_RAISEDINNER;
pub const EDGE_BUMP: u32 = BDR_RAISEDOUTER | BDR_SUNKENINNER;

/// DrawEdge's flags (winuser.h): the sides drawn, and how.
pub const BF_LEFT: u32 = 0x0001;
pub const BF_TOP: u32 = 0x0002;
pub const BF_RIGHT: u32 = 0x0004;
pub const BF_BOTTOM: u32 = 0x0008;
pub const BF_RECT: u32 = BF_LEFT | BF_TOP | BF_RIGHT | BF_BOTTOM;
pub const BF_DIAGONAL: u32 = 0x0010;
pub const BF_MIDDLE: u32 = 0x0800;
pub const BF_SOFT: u32 = 0x1000;
pub const BF_ADJUST: u32 = 0x2000;
pub const BF_FLAT: u32 = 0x4000;
pub const BF_MONO: u32 = 0x8000;

/// A border's colors, above and to the left and below and to the right: a raised or sunken, outer
/// or inner one's; BF_SOFT gives it the other border's top-left color; BF_FLAT and BF_MONO one
/// color all round (see the module notes).
fn border_colors(raised: bool, outer: bool, flags: u32) -> (u32, u32) {
    if flags & BF_MONO != 0 {
        let color = if outer {
            COLOR_WINDOWFRAME
        } else {
            COLOR_WINDOW
        };
        return (color, color);
    }
    if flags & BF_FLAT != 0 {
        let color = if outer { COLOR_3DSHADOW } else { COLOR_3DFACE };
        return (color, color);
    }
    let colors = |outer: bool| match (raised, outer) {
        (true, true) => (COLOR_3DLIGHT, COLOR_3DDKSHADOW),
        (true, false) => (COLOR_3DHILIGHT, COLOR_3DSHADOW),
        (false, true) => (COLOR_3DSHADOW, COLOR_3DHILIGHT),
        (false, false) => (COLOR_3DDKSHADOW, COLOR_3DLIGHT),
    };
    let (light, dark) = colors(outer);
    if flags & BF_SOFT != 0 {
        (colors(!outer).0, dark)
    } else {
        (light, dark)
    }
}

/// DrawEdge's work on `rect` (logical coordinates): see the module notes. The rectangle the borders
/// leave is answered; whether gdi32 painted every side.
pub fn draw_edge_in(dc: usize, rect: Rect, edge: u32, flags: u32) -> (Rect, bool) {
    let mut brushed = Brushed::new(dc);
    let mut done = true;
    let mut rect = rect;
    let layers = [(edge & 0x3, true), ((edge >> 2) & 0x3, false)];
    for (border, outer) in layers {
        if rect.is_empty() {
            break;
        }
        if border == 0 {
            continue;
        }
        let raised = border & 0x1 != 0;
        let (light, dark) = border_colors(raised, outer, flags);
        let brush = |color| sys_color_brush(color).map_or(0, |brush| brush as usize);
        let Rect {
            left,
            top,
            right,
            bottom,
        } = rect;
        let sides = [
            (
                BF_LEFT,
                light,
                Rect {
                    right: left + 1,
                    ..rect
                },
            ),
            (
                BF_TOP,
                light,
                Rect {
                    bottom: top + 1,
                    ..rect
                },
            ),
            (
                BF_RIGHT,
                dark,
                Rect {
                    left: right - 1,
                    ..rect
                },
            ),
            (
                BF_BOTTOM,
                dark,
                Rect {
                    top: bottom - 1,
                    ..rect
                },
            ),
        ];
        for (side, color, line) in sides {
            if flags & side != 0 {
                done &= brushed.rect(brush(color), line, PATCOPY);
            }
        }
        rect = Rect {
            left: left + (flags & BF_LEFT != 0) as i32,
            top: top + (flags & BF_TOP != 0) as i32,
            right: right - (flags & BF_RIGHT != 0) as i32,
            bottom: bottom - (flags & BF_BOTTOM != 0) as i32,
        };
    }
    if flags & BF_MIDDLE != 0 {
        let middle = if flags & BF_MONO != 0 {
            COLOR_WINDOW
        } else {
            COLOR_3DFACE
        };
        let face = sys_color_brush(middle).map_or(0, |brush| brush as usize);
        done &= brushed.rect(face, rect, PATCOPY);
    }
    (rect, done)
}

/// A line of `color` (a system color) from `from` towards `to`, `to` itself left out: a line at 45
/// degrees, pixel by pixel.
fn diagonal_line(brushed: &mut Brushed, color: u32, from: (i32, i32), to: (i32, i32)) -> bool {
    let brush = sys_color_brush(color).map_or(0, |brush| brush as usize);
    let steps = (to.0 - from.0).abs().max((to.1 - from.1).abs());
    let (dx, dy) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
    (0..steps).all(|i| brushed.paint(brush, from.0 + i * dx, from.1 + i * dy, 1, 1, PATCOPY))
}

/// The diagonal BF_DIAGONAL draws in `rect` (see the module notes); the rectangle BF_ADJUST leaves
/// is written back into it. The answer is DrawEdge's.
fn draw_diagonal(dc: usize, rect: &mut Rect, edge: u32, flags: u32) -> bool {
    let (outer_bits, inner_bits) = (edge & 0x3, (edge >> 2) & 0x3);
    let both = outer_bits == 0x3 || inner_bits == 0x3;
    let answer = !(both && flags & (BF_FLAT | BF_MONO) == 0);
    // The borders as drawn, each raised or not and outer or not.
    let (outer, inner) = match (outer_bits, inner_bits) {
        (0, 0) => (None, None),
        (0, i) => (Some((i & 0x1 != 0, false)), None),
        (o, 0) => (Some((o & 0x1 != 0, true)), None),
        (o, i) => (Some((o & 0x1 != 0, true)), Some((i & 0x1 != 0, false))),
    };
    let color = |border: Option<(bool, bool)>| {
        border.map(|(raised, outer)| {
            let (light, dark) = border_colors(raised, outer, flags);
            if flags & BF_BOTTOM != 0 {
                dark
            } else {
                light
            }
        })
    };
    let small = (rect.right - rect.left).min(rect.bottom - rect.top);
    // The outer line's ends: from the bottom left, the top left or the top right.
    let (sx, sy, ex, ey) = match flags & BF_RECT {
        0x0 | BF_LEFT | BF_BOTTOM | 0x9 => {
            let (ex, ey) = (rect.left - 1, rect.bottom);
            (ex + small, ey - small, ex, ey)
        }
        0x3 | 0xC => {
            let (ex, ey) = (rect.left - 1, rect.top - 1);
            (ex + small, ey + small, ex, ey)
        }
        _ => {
            let (sx, sy) = (rect.left, rect.bottom - 1);
            (sx, sy, sx + small, sy - small)
        }
    };
    // The inner line's, beside it.
    let (from, to) = match flags & (BF_RECT | BF_DIAGONAL) {
        0x1C => ((sx - 1, sy), (ex, ey + 1)),
        0x1E | 0x1F | 0x16 | 0x17 => ((sx + 1, sy), (ex, ey + 1)),
        0x13 => ((sx, sy - 1), (ex + 1, ey)),
        0x12 | 0x1A | 0x1B => ((sx + 1, sy - 1), (ex, ey)),
        0x14 | 0x15 | 0x1D => ((sx, sy), (ex - 1, ey + 1)),
        _ => ((sx - 1, sy), (ex, ey - 1)),
    };
    let mut brushed = Brushed::new(dc);
    let mut done = answer;
    if let Some(color) = color(outer) {
        done &= diagonal_line(&mut brushed, color, (sx, sy), (ex, ey));
    }
    if let Some(color) = color(inner) {
        done &= diagonal_line(&mut brushed, color, from, to);
    }
    if flags & BF_MIDDLE != 0 {
        log_unhandled_middle(dc, edge, flags);
    }
    if flags & BF_ADJUST != 0 {
        let add = outer.is_some() as i32 + inner.is_some() as i32;
        let side = |flag: u32| if flags & flag != 0 { add } else { 0 };
        *rect = Rect {
            left: rect.left + side(BF_LEFT),
            top: rect.top + side(BF_TOP),
            right: rect.right - side(BF_RIGHT),
            bottom: rect.bottom - side(BF_BOTTOM),
        };
    }
    done
}

/// The diagonals' BF_MIDDLE logged once a process.
static MIDDLE_LOGGED: rtl::stub::Logged<1> = rtl::stub::Logged::new();

/// A diagonal's BF_MIDDLE, not filled yet: logged.
fn log_unhandled_middle(dc: usize, edge: u32, flags: u32) {
    let args = [dc as u64, 0, u64::from(edge), u64::from(flags)];
    // SAFETY: DrawEdge's arguments, its RECT's address left out: nothing the log reads.
    unsafe {
        crate::stub::unhandled_once(
            &MIDDLE_LOGGED,
            0,
            &crate::spec::DrawEdge,
            "BF_MIDDLE's triangle beside a diagonal is not filled yet",
            &args,
        )
    };
}

/// DrawEdge: the borders `edge` names drawn on the sides `flags` names (see the module notes),
/// the rectangle moved in past them when BF_ADJUST; TRUE, or FALSE for a DC gdi32 refuses.
///
/// # Safety
///
/// The caller's RECT, read and (with BF_ADJUST) written, as for the platform's.
#[unsafe(export_name = "f2k_export_DrawEdge")]
pub unsafe extern "system" fn draw_edge(dc: usize, rect: *mut Rect, edge: u32, flags: u32) -> u32 {
    // SAFETY: the caller's RECT.
    let mut place = unsafe { Out::new(rect) };
    if flags & BF_DIAGONAL != 0 {
        let mut area = place.get();
        let done = draw_diagonal(dc, &mut area, edge, flags);
        if flags & BF_ADJUST != 0 {
            place.set(area);
        }
        return done as u32;
    }
    let (inside, done) = draw_edge_in(dc, place.get(), edge, flags);
    if flags & BF_ADJUST != 0 {
        place.set(inside);
    }
    done as u32
}

#[cfg(test)]
mod tests {
    use super::super::testkit::*;
    use super::*;
    use crate::imports::host::canvas::*;

    fn edge(area: Rect, edge: u32, flags: u32) -> (u32, Rect) {
        let mut area = area;
        // SAFETY: the test's own RECT.
        let done = unsafe { draw_edge(DC, &mut area, edge, flags) };
        (done, area)
    }

    /// EDGE_RAISED: the outer border light above and left, dark-shadowed below and right, the
    /// inner one highlighted and shadowed; the bottom-right sides own the far corners; BF_MIDDLE
    /// fills the rest with the face color, BF_ADJUST hands it back.
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn a_raised_edge() {
        reset_canvas();
        let (done, inside) = edge(Rect::new(1, 1, 7, 6), EDGE_RAISED, BF_RECT | BF_ADJUST);
        assert_eq!((done, inside), (1, Rect::new(3, 3, 5, 4)));
        assert_eq!(
            picture(Rect::new(0, 0, 8, 7)),
            [
                "........", //
                ".LLLLLD.", ".LHHHSD.", ".LH..SD.", ".LSSSSD.", ".DDDDDD.", "........",
            ]
        );
        let (_, untouched) = edge(Rect::new(1, 1, 7, 6), EDGE_RAISED, BF_RECT | BF_MIDDLE);
        assert_eq!(untouched, Rect::new(1, 1, 7, 6), "without BF_ADJUST");
        assert_eq!(picture(Rect::new(1, 3, 7, 4)), ["LHLLSD"]);
        left_as_found();
    }

    /// EDGE_SUNKEN: shadowed above and left, highlighted below and right, the inner border dark
    /// above and light below; BF_SOFT swaps the borders' top-left colors (a push button's white
    /// outer edge).
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn a_sunken_edge_and_a_soft_one() {
        reset_canvas();
        edge(Rect::new(0, 0, 6, 5), EDGE_SUNKEN, BF_RECT);
        assert_eq!(
            picture(Rect::new(0, 0, 6, 5)),
            [
                "SSSSSH", //
                "SDDDLH", "SD..LH", "SLLLLH", "HHHHHH",
            ]
        );
        reset_canvas();
        edge(Rect::new(0, 0, 6, 5), EDGE_RAISED, BF_RECT | BF_SOFT);
        assert_eq!(
            picture(Rect::new(0, 0, 6, 5)),
            [
                "HHHHHD", //
                "HLLLSD", "HL..SD", "HSSSSD", "DDDDDD",
            ]
        );
        reset_canvas();
        edge(Rect::new(0, 0, 6, 5), EDGE_ETCHED, BF_RECT);
        assert_eq!(picture(Rect::new(0, 0, 6, 2)), ["SSSSSH", "SHHHSH"]);
        left_as_found();
    }

    /// The sides drawn are the flags': each border moves the rectangle in on those sides alone; a
    /// border missing leaves the other at the rectangle's edge; an empty rectangle draws nothing.
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn an_edge_on_some_sides() {
        reset_canvas();
        let (_, inside) = edge(
            Rect::new(0, 0, 4, 3),
            BDR_RAISEDINNER,
            BF_LEFT | BF_TOP | BF_ADJUST,
        );
        assert_eq!(inside, Rect::new(1, 1, 4, 3));
        assert_eq!(
            picture(Rect::new(0, 0, 5, 4)),
            ["HHHH.", "H....", "H....", "....."]
        );
        reset_canvas();
        let (_, inside) = edge(Rect::new(0, 0, 4, 3), EDGE_RAISED, BF_BOTTOM | BF_ADJUST);
        assert_eq!(inside, Rect::new(0, 0, 4, 1));
        assert_eq!(picture(Rect::new(0, 0, 4, 3)), ["....", "SSSS", "DDDD"]);
        reset_canvas();
        let (done, _) = edge(Rect::new(3, 3, 3, 8), EDGE_RAISED, BF_RECT | BF_MIDDLE);
        assert_eq!(done, 1);
        assert!(canvas(|canvas| canvas
            .pixels
            .iter()
            .all(|&pixel| pixel == PAPER)));
        left_as_found();
    }

    /// BF_DIAGONAL: the outer border's line from the corner the sides pick, the inner one's beside
    /// it, in the bottom-right colors with BF_BOTTOM (the drawhelp capture's
    /// BF_DIAGONAL_ENDBOTTOMRIGHT); BF_ADJUST moves the flagged sides in by the borders drawn.
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn a_diagonal_edge() {
        reset_canvas();
        let flags = BF_DIAGONAL | BF_BOTTOM | BF_RIGHT | BF_ADJUST;
        let (done, inside) = edge(Rect::new(1, 1, 9, 7), EDGE_RAISED, flags);
        assert_eq!((done, inside), (1, Rect::new(1, 1, 7, 5)));
        assert_eq!(
            picture(Rect::new(0, 0, 10, 8)),
            [
                "..........",
                ".D........",
                ".SD.......",
                "..SD......",
                "...SD.....",
                "....SD....",
                ".....SD...",
                "..........",
            ]
        );
        left_as_found();
    }

    /// BF_FLAT draws the outer border shadowed and the inner one face-colored all round; BF_MONO
    /// the outer one in the window frame's color and the inner one in the window's.
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn flat_and_mono_edges() {
        reset_canvas();
        edge(Rect::new(0, 0, 4, 4), EDGE_SUNKEN, BF_RECT | BF_FLAT);
        assert_eq!(picture(Rect::new(0, 0, 4, 2)), ["SSSS", "SLLS"]);
        reset_canvas();
        edge(Rect::new(0, 0, 4, 4), EDGE_RAISED, BF_RECT | BF_MONO);
        assert_eq!(picture(Rect::new(0, 0, 4, 2)), ["KKKK", "KHHK"]);
        left_as_found();
    }
}
