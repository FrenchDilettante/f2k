//! Character cells on the framebuffer: the text screen's seam ([`CellMemory`]) over a graphics
//! mode's pixels. A cell is a glyph of the kernel's 8x16 font (`crate::win32k::font`, code page
//! 437's repertoire, as the text page's) in its attribute's two colours, the text screen's
//! sixteen ([`PALETTE`]); the grid is the text page's, [`COLUMNS`] by `ROWS`, from the screen's
//! top left. The stop screen draws through it once a graphics mode hides the text page, as Windows
//! 2000's boot video driver takes the screen back for its blue screen; a framebuffer console would
//! draw through it too.

use super::{Framebuffer, PixelMemory};
use crate::hw::vga::{CellMemory, COLUMNS};
use crate::win32k::font;

/// The text screen's sixteen colours as `0xRRGGBB`, by an attribute's colour nibble: the VGA
/// palette's, blue `0x0000AA` and bright white `0xFFFFFF` among them.
pub const PALETTE: [u32; 16] = [
    0x00_0000, 0x00_00AA, 0x00_AA00, 0x00_AAAA, 0xAA_0000, 0xAA_00AA, 0xAA_5500, 0xAA_AAAA,
    0x55_5555, 0x55_55FF, 0x55_FF55, 0x55_FFFF, 0xFF_5555, 0xFF_55FF, 0xFF_FF55, 0xFF_FFFF,
];

/// A cell's width and height in pixels: the font's.
const WIDTH: usize = font::WIDTH as usize;
const HEIGHT: usize = font::HEIGHT as usize;

/// The cells over a framebuffer: storing one draws its glyph, the foreground (the attribute's low
/// nibble) where the glyph's bits are set, the background (its high nibble) elsewhere.
pub struct FramebufferCells<'a, M: PixelMemory>(pub &'a mut Framebuffer<M>);

impl<M: PixelMemory> CellMemory for FramebufferCells<'_, M> {
    fn store(&mut self, index: usize, word: u16) {
        let (x, y) = (index % COLUMNS * WIDTH, index / COLUMNS * HEIGHT);
        let foreground = PALETTE[usize::from(word >> 8) & 0xF];
        let background = PALETTE[usize::from(word >> 12) & 0xF];
        for (row, bits) in font::glyph(word as u8).iter().enumerate() {
            for column in 0..WIDTH {
                let lit = bits & (0x80 >> column) != 0;
                let rgb = if lit { foreground } else { background };
                self.0.put_pixel(x + column, y + row, rgb);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hw::vbe::Geometry;

    /// Pixel memory: a word per pixel.
    struct Pixels(Vec<u32>);

    impl PixelMemory for Pixels {
        fn store(&mut self, offset: usize, value: u32) {
            self.0[offset / 4] = value;
        }

        fn load(&mut self, offset: usize) -> u32 {
            self.0[offset / 4]
        }
    }

    /// A 640x480 framebuffer, every pixel black.
    fn framebuffer() -> Framebuffer<Pixels> {
        let geometry = Geometry::packed(640, 480);
        Framebuffer::new(Pixels(std::vec![0; 640 * 480]), geometry)
    }

    /// The colours a cell's pixels hold.
    fn colours(framebuffer: &mut Framebuffer<Pixels>, row: usize, column: usize) -> Vec<u32> {
        let mut seen = Vec::new();
        for y in row * HEIGHT..(row + 1) * HEIGHT {
            for x in column * WIDTH..(column + 1) * WIDTH {
                let rgb = framebuffer.get_pixel(x, y).unwrap();
                if !seen.contains(&rgb) {
                    seen.push(rgb);
                }
            }
        }
        seen.sort_unstable();
        seen
    }

    /// A letter in white on blue lands in its cell, in those two colours only; a blank is all
    /// background; the cells beside it are untouched.
    #[test]
    fn a_cell_is_its_glyph_in_its_attribute_s_colours() {
        let mut framebuffer = framebuffer();
        let mut cells = FramebufferCells(&mut framebuffer);
        cells.store(COLUMNS + 2, 0x1F00 | u16::from(b'A'));
        cells.store(COLUMNS + 3, 0x1F00 | u16::from(b' '));
        assert_eq!(colours(&mut framebuffer, 1, 2), [0x00_00AA, 0xFF_FFFF]);
        assert_eq!(colours(&mut framebuffer, 1, 3), [0x00_00AA]);
        assert_eq!(colours(&mut framebuffer, 1, 1), [0]);
        assert_eq!(colours(&mut framebuffer, 0, 2), [0]);
    }
}
