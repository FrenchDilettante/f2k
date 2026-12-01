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
//! with COLOR_3DFACE; BF_ADJUST hands that rectangle back. BF_FLAT and BF_MONO draw as the 3D
//! borders; BF_DIAGONAL goes to the stub routine.

use rtl::display::{
    COLOR_3DDKSHADOW,
    COLOR_3DFACE,
    COLOR_3DHILIGHT,
    COLOR_3DLIGHT,
    COLOR_3DSHADOW,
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
/// or inner one's; BF_SOFT (`soft`) gives it the other border's top-left color.
fn border_colors(raised: bool, outer: bool, soft: bool) -> (u32, u32) {
    let colors = |outer: bool| match (raised, outer) {
        (true, true) => (COLOR_3DLIGHT, COLOR_3DDKSHADOW),
        (true, false) => (COLOR_3DHILIGHT, COLOR_3DSHADOW),
        (false, true) => (COLOR_3DSHADOW, COLOR_3DHILIGHT),
        (false, false) => (COLOR_3DDKSHADOW, COLOR_3DLIGHT),
    };
    let (light, dark) = colors(outer);
    if soft {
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
    let soft = flags & BF_SOFT != 0;
    let layers = [(edge & 0x3, true), ((edge >> 2) & 0x3, false)];
    for (border, outer) in layers {
        if rect.is_empty() {
            break;
        }
        if border == 0 {
            continue;
        }
        let raised = border & 0x1 != 0;
        let (light, dark) = border_colors(raised, outer, soft);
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
        let face = sys_color_brush(COLOR_3DFACE).map_or(0, |brush| brush as usize);
        done &= brushed.rect(face, rect, PATCOPY);
    }
    (rect, done)
}

/// DrawEdge: the borders `edge` names drawn on the sides `flags` names (see the module notes),
/// the rectangle moved in past them when BF_ADJUST; TRUE, or FALSE for a DC gdi32 refuses.
/// BF_DIAGONAL goes to the stub routine.
///
/// # Safety
///
/// The caller's RECT, read and (with BF_ADJUST) written, as for the platform's.
#[unsafe(export_name = "f2k_export_DrawEdge")]
pub unsafe extern "system" fn draw_edge(dc: usize, rect: *mut Rect, edge: u32, flags: u32) -> u32 {
    if flags & BF_DIAGONAL != 0 {
        let args = [dc as u64, rect as u64, edge as u64, flags as u64];
        // SAFETY: the arguments as DrawEdge's kinds read them.
        return unsafe {
            crate::stub::stubbed(
                &crate::spec::DrawEdge,
                "diagonal edges not yet implemented",
                &args,
            )
        };
    }
    // SAFETY: the caller's RECT.
    let mut place = unsafe { Out::new(rect) };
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
    use crate::imports::host::DEBUG_PRINTS;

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

    /// BF_DIAGONAL goes to the stub routine: logged, FALSE.
    ///
    /// Pins: user32.DrawEdge
    #[test]
    fn a_diagonal_edge_is_a_stub() {
        reset_canvas();
        let (done, _) = edge(
            Rect::new(0, 0, 4, 4),
            EDGE_RAISED,
            BF_DIAGONAL | BF_TOP | BF_LEFT,
        );
        assert_eq!(done, 0);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        assert!(
            printed.iter().any(|line| line.contains("DrawEdge")),
            "{printed:?}"
        );
    }
}
