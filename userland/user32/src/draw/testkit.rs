//! The drawing tests' shared helpers: the canvas DC, its pictures by the default scheme's colors,
//! and the check that a call left the DC's brushes as it found them.

use std::string::String;
use std::vec::Vec;

use super::*;
use crate::imports::host::canvas::*;

pub(super) const DC: usize = CANVAS_DC;

/// The default scheme's 3D colors, the paper, and what the tests paint with, as characters.
/// COLOR_3DLIGHT and COLOR_3DFACE are one color in it ('L').
pub(super) const LEGEND: [(u32, char); 7] = [
    (PAPER, '.'),
    (0x00FF_FFFF, 'H'),
    (0x0080_8080, 'S'),
    (0x0040_4040, 'D'),
    (0x00C8_D0D4, 'L'),
    (0x0000_00FF, 'R'),
    (0x0000_0000, 'K'),
];

pub(super) fn picture(area: Rect) -> Vec<String> {
    canvas(|canvas| canvas.picture(area, &LEGEND))
}

/// The canvas DC's own brush is the white stock one, and no brush the call made is left.
pub(super) fn left_as_found() {
    canvas(|canvas| {
        assert_eq!(canvas.brush, stock_handle(WHITE_BRUSH).unwrap() as usize);
        assert!(canvas.brushes.is_empty(), "{:?}", canvas.brushes);
    });
}
