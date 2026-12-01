//! The monochrome mask DrawState's effects and GrayString draw through, as Windows 2000's do: an
//! image drawn black on white into a monochrome memory bitmap, maybe dithered, then painted into
//! the caller's DC with a brush where the mask is black, the rest of the DC left as it was.
//!
//! - The mask is a memory DC with a monochrome bitmap of the image's size, filled white
//!   (WHITENESS), the caller's DC's font selected, its text black on a white background, its
//!   background mode TRANSPARENT.
//! - Dithering (DSS_UNION, GrayString) ORs the gray brush's checkerboard over it (DPo): every other
//!   pixel of the image turns white.
//! - Painting BitBlts it into the caller's DC with the brush selected there by PSDPxax (0xB8074A:
//!   the pattern where the source is black, the destination where it is white), the DC's text color
//!   black and its background white for the call (a monochrome source's 0 bits are the text color,
//!   its 1 bits the background), its colors and brush put back after.

use rtl::gdi::{HALFTONE_BRUSH, TRANSPARENT, WHITENESS};

use crate::imports;

/// PSDPxax: ((D ^ P) & S) ^ P, the pattern where the source is black.
const PSDPXAX: u32 = 0x00B8_074A;
/// DPo: D | P.
const DPO: u32 = 0x00FA_0089;

/// A mask of the image's size, made for a caller's DC.
pub struct Mask {
    pub dc: usize,
    bitmap: usize,
    old: Option<usize>,
    pub width: i32,
    pub height: i32,
}

impl Mask {
    /// A white mask `width` by `height`, in `caller`'s font; none when gdi32 could make none.
    pub fn new(caller: usize, width: i32, height: i32) -> Option<Mask> {
        let dc = imports::create_compatible_dc(caller)?;
        let Some(bitmap) = imports::create_bitmap(width.max(1), height.max(1), 1, None) else {
            imports::delete_dc(dc);
            return None;
        };
        let old = imports::select_object(dc, bitmap);
        let font = imports::current_font(caller);
        if font != 0 {
            imports::select_object(dc, font);
        }
        imports::set_text_color(dc, 0x0000_0000);
        imports::set_bk_color(dc, 0x00FF_FFFF);
        imports::set_bk_mode(dc, TRANSPARENT);
        imports::pat_blt(dc, 0, 0, width, height, WHITENESS);
        Some(Mask {
            dc,
            bitmap,
            old,
            width,
            height,
        })
    }

    /// Every other pixel of the image turned white (the gray brush's checkerboard ORed over it).
    pub fn dither(&self) {
        let previous = imports::select_object(self.dc, HALFTONE_BRUSH as usize);
        imports::pat_blt(self.dc, 0, 0, self.width, self.height, DPO);
        if let Some(previous) = previous {
            imports::select_object(self.dc, previous);
        }
    }

    /// The image painted into `dc` at (`x`, `y`) with `brush` where the mask is black; whether it
    /// was.
    pub fn paint(&self, dc: usize, (x, y): (i32, i32), brush: usize) -> bool {
        let Some(previous) = imports::select_object(dc, brush) else {
            return false;
        };
        let text = imports::set_text_color(dc, 0x0000_0000);
        let background = imports::set_bk_color(dc, 0x00FF_FFFF);
        let size = (self.width, self.height);
        let done = imports::bit_blt(dc, (x, y), size, self.dc, (0, 0), PSDPXAX);
        imports::set_bk_color(dc, background);
        imports::set_text_color(dc, text);
        imports::select_object(dc, previous);
        done
    }
}

impl Drop for Mask {
    fn drop(&mut self) {
        if let Some(old) = self.old {
            imports::select_object(self.dc, old);
        }
        imports::delete_object(self.bitmap);
        imports::delete_dc(self.dc);
    }
}
