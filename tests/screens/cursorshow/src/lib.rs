//! cursorshow: the stock cursors drawn on the screen by win32k's pointer, over a pattern of its
//! window's, step by step. The program (src/main.rs) makes the calls; this library holds its
//! places, its pattern, its steps and the lines it prints, host-tested.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// The screen's size (the tests' mode), which the window covers.
pub const SCREEN: (i32, i32) = (640, 480);

/// The stock cursors, by their IDC_ names and ids, in the order the program shows them.
pub const CURSORS: [(&str, u16); 15] = [
    ("IDC_ARROW", 32512),
    ("IDC_IBEAM", 32513),
    ("IDC_WAIT", 32514),
    ("IDC_CROSS", 32515),
    ("IDC_UPARROW", 32516),
    ("IDC_SIZEALL", 32646),
    ("IDC_SIZENWSE", 32642),
    ("IDC_SIZENESW", 32643),
    ("IDC_SIZEWE", 32644),
    ("IDC_SIZENS", 32645),
    ("IDC_NO", 32648),
    ("IDC_HAND", 32649),
    ("IDC_APPSTARTING", 32650),
    ("IDC_HELP", 32651),
    ("IDC_ICON", 32641),
];

/// Where the cursor shows each shape: its hotspot's place.
pub const SPOT: (i32, i32) = (300, 200);
/// Where it moves once the rectangle is drawn under it.
pub const AWAY: (i32, i32) = (420, 300);
/// The rectangle drawn under the arrow at [`SPOT`] (left, top, right, bottom), crossing its image
/// (the arrow's tip at the spot, its image down and right of it).
pub const FILL: (i32, i32, i32, i32) = (280, 180, 316, 222);
/// The rectangle's color (a COLORREF): orange.
pub const FILL_COLOR: u32 = 0x0000_80FF;

/// The pattern's vertical stripes: their width, and their colors (COLORREFs) in turn.
pub const STRIPE: i32 = 5;
pub const STRIPES: [u32; 7] = [
    0x0000_00C0,
    0x0000_C000,
    0x00C0_0000,
    0x00C0_C0C0,
    0x0000_C0C0,
    0x00C0_00C0,
    0x0040_4040,
];
/// Its horizontal lines, one pixel high, every [`LINE_STEP`] pixels, over the stripes.
pub const LINE_STEP: i32 = 3;
pub const LINE_COLOR: u32 = 0x00FF_FFFF;

/// The stripe at `index`: its rectangle and color.
pub fn stripe(index: i32) -> ((i32, i32, i32, i32), u32) {
    let left = index * STRIPE;
    let color = STRIPES[index as usize % STRIPES.len()];
    ((left, 0, left + STRIPE, SCREEN.1), color)
}

/// The horizontal line at `index`: its rectangle.
pub fn line(index: i32) -> (i32, i32, i32, i32) {
    let top = index * LINE_STEP;
    (0, top, SCREEN.0, top + 1)
}

/// How many stripes and lines cover the screen.
pub const STRIPE_COUNT: i32 = SCREEN.0 / STRIPE;
pub const LINE_COUNT: i32 = SCREEN.1 / LINE_STEP;

/// What the program does at each key press after the first screen, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The cursor `CURSORS[i]` set at [`SPOT`] (the first also shows the cursor).
    Shape(usize),
    /// The arrow set again and [`FILL`] drawn under it.
    Fill,
    /// The cursor moved to [`AWAY`].
    Away,
    /// The cursor hidden (ShowCursor(FALSE)).
    Hide,
    /// The window destroyed: the program ends.
    Close,
}

/// The step at the key press `index` (0 the first after the pattern's screen).
pub fn step(index: usize) -> Step {
    match index.checked_sub(CURSORS.len()) {
        None => Step::Shape(index),
        Some(0) => Step::Fill,
        Some(1) => Step::Away,
        Some(2) => Step::Hide,
        Some(_) => Step::Close,
    }
}

/// The line printed once the pattern shows, the cursor hidden.
pub const READY: &str = "cursorshow: ready";
/// The lines printed after the steps that leave something to look at.
pub const FILLED: &str = "cursorshow: filled";
pub const MOVED: &str = "cursorshow: moved";
pub const HIDDEN: &str = "cursorshow: hidden";
/// The exit code when the window cannot be made.
pub const NO_WINDOW: u32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_go_through_every_cursor_then_the_rectangle() {
        assert_eq!(step(0), Step::Shape(0));
        assert_eq!(step(14), Step::Shape(14));
        assert_eq!(step(15), Step::Fill);
        assert_eq!(step(16), Step::Away);
        assert_eq!(step(17), Step::Hide);
        assert_eq!(step(18), Step::Close);
    }

    #[test]
    fn the_pattern_covers_the_screen() {
        assert_eq!(stripe(STRIPE_COUNT - 1).0 .2, SCREEN.0);
        assert_eq!(stripe(7).1, STRIPES[0]);
        assert!(line(LINE_COUNT - 1).3 <= SCREEN.1);
    }

    #[test]
    fn the_rectangle_crosses_the_arrow_at_the_spot_and_misses_the_away_place() {
        let (left, top, right, bottom) = FILL;
        assert!(left < SPOT.0 && SPOT.0 < right && top < SPOT.1 && SPOT.1 < bottom);
        assert!(
            right < SPOT.0 + 32 && bottom < SPOT.1 + 32,
            "part of the image is outside"
        );
        assert!(AWAY.0 - 32 > right && AWAY.1 - 32 > bottom);
    }
}
