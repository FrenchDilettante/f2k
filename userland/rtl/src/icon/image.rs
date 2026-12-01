//! An icon's or cursor's image as user32 and win32k hand it to each other (F2K's
//! NtUserSetCursorIconData and NtUserGetIconInfo): Windows 2000's two bitmaps, the mask and the
//! color image, in one run of bytes.
//!
//! - An [`ImageHeader`]: the width and height, and whether there is a color image.
//! - The mask, monochrome: its rows from the top, each a whole number of dwords, bit 7 of a byte
//!   the leftmost pixel (a 1-bit top-down DIB's rows). A monochrome image (no color image) has a
//!   mask twice as high, as Windows 2000's monochrome icons and cursors do: the AND mask's rows,
//!   then the XOR mask's.
//! - A color image's pixels, from the top, 32 bits each, `0x00RRGGBB` little-endian (a 32-bit
//!   top-down DIB's rows).
//!
//! The image draws as Windows draws an icon: the screen ANDed with the mask (a 1 bit keeps the
//! pixel under it), then XORed with the color image, or with the XOR mask's white or black.
//!
//! An RT_ICON resource, an RT_CURSOR's after its hotspot, and an image of an .ico or .cur file are
//! a DIB ([`Dib`]): a BITMAPINFOHEADER whose height counts the XOR image and the AND mask, its
//! color table, the XOR image's rows, then the AND mask's, both from the bottom up, each row a
//! whole number of dwords.

use core::mem::size_of;

use super::{CursorBits, CURSOR_SIDE};
use crate::dib::{dword_stride, get_packed, nearest, rgb_of_quad, sample, set_packed, MONO_COLORS};
use crate::pod::Pod;

/// The widest and highest image F2K takes: 256 pixels, the most an icon directory can say.
pub const MAX_SIDE: i32 = 256;

/// The image's description, first in its bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageHeader {
    pub width: i32,
    pub height: i32,
    /// A boolean: a color image follows the mask (a monochrome image otherwise).
    pub color: u32,
    pub reserved: u32,
}

const _: () = assert!(size_of::<ImageHeader>() == 16);

// SAFETY: four 32-bit integers.
unsafe impl Pod for ImageHeader {}

/// The header's size, where the mask starts.
pub const HEADER_BYTES: usize = size_of::<ImageHeader>();

impl ImageHeader {
    pub const fn new(width: i32, height: i32, color: bool) -> ImageHeader {
        ImageHeader {
            width,
            height,
            color: color as u32,
            reserved: 0,
        }
    }

    pub fn is_color(&self) -> bool {
        self.color != 0
    }

    /// Whether it describes an image F2K takes: each side from 1 to [`MAX_SIDE`].
    pub fn valid(&self) -> bool {
        (1..=MAX_SIDE).contains(&self.width)
            && (1..=MAX_SIDE).contains(&self.height)
            && self.color <= 1
            && self.reserved == 0
    }

    /// The bytes of a row of the mask.
    pub fn mask_stride(&self) -> usize {
        dword_stride(self.width, 1) as usize
    }

    /// The mask's rows: the height, twice it for a monochrome image.
    pub fn mask_rows(&self) -> usize {
        self.height as usize * if self.is_color() { 1 } else { 2 }
    }

    pub fn mask_bytes(&self) -> usize {
        self.mask_stride() * self.mask_rows()
    }

    /// The color image's bytes: none for a monochrome image.
    pub fn color_bytes(&self) -> usize {
        if self.is_color() {
            4 * self.width as usize * self.height as usize
        } else {
            0
        }
    }

    /// The image's bytes, the header's among them.
    pub fn byte_len(&self) -> usize {
        HEADER_BYTES + self.mask_bytes() + self.color_bytes()
    }
}

/// An image's bytes, read.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub header: ImageHeader,
    mask: &'a [u8],
    color: &'a [u8],
}

impl<'a> Image<'a> {
    /// The image `bytes` hold; none for bytes too short for their header's image, or a header that
    /// is none ([`ImageHeader::valid`]).
    pub fn parse(bytes: &'a [u8]) -> Option<Image<'a>> {
        let header = ImageHeader::from_bytes(bytes.get(..HEADER_BYTES)?)?;
        if !header.valid() || bytes.len() < header.byte_len() {
            return None;
        }
        let (mask, color) = bytes[HEADER_BYTES..header.byte_len()].split_at(header.mask_bytes());
        Some(Image {
            header,
            mask,
            color,
        })
    }

    pub fn width(&self) -> i32 {
        self.header.width
    }

    pub fn height(&self) -> i32 {
        self.header.height
    }

    /// The mask's rows (the AND mask's, then a monochrome image's XOR mask's).
    pub fn mask(&self) -> &'a [u8] {
        self.mask
    }

    /// The color image's rows; none for a monochrome image.
    pub fn color(&self) -> Option<&'a [u8]> {
        self.header.is_color().then_some(self.color)
    }

    /// The bit of the mask's row `row` at column `x`.
    fn mask_bit(&self, x: i32, row: usize) -> bool {
        let stride = self.header.mask_stride();
        let at = row * stride;
        get_packed(&self.mask[at..at + stride], x as usize, 1) != 0
    }

    /// The AND mask's bit of the pixel (`x`, `y`): set, the screen under it shows.
    pub fn and(&self, x: i32, y: i32) -> bool {
        self.mask_bit(x, y as usize)
    }

    /// What XORs the screen at the pixel (`x`, `y`), as `0x00RRGGBB`: the color image's pixel, or
    /// the XOR mask's white or black.
    pub fn xor(&self, x: i32, y: i32) -> u32 {
        if !self.header.is_color() {
            let bit = self.mask_bit(x, self.height() as usize + y as usize);
            return if bit { 0xFF_FFFF } else { 0 };
        }
        let at = 4 * (y as usize * self.width() as usize + x as usize);
        let pixel = &self.color[at..at + 4];
        rgb_of_quad([pixel[0], pixel[1], pixel[2], pixel[3]])
    }

    /// The image as the pointer draws it ([`CursorBits`]): its top left 32 by 32, the XOR bit set
    /// where its color is light (the pointer draws black and white), the rest transparent.
    pub fn pointer_bits(&self) -> CursorBits {
        let mut bits = CursorBits::CLEAR;
        let side = CURSOR_SIDE as i32;
        for y in 0..self.height().min(side) {
            let (mut and, mut xor) = (u32::MAX, 0u32);
            for x in 0..self.width().min(side) {
                let bit = 1u32 << (31 - x);
                if !self.and(x, y) {
                    and &= !bit;
                }
                if light(self.xor(x, y)) {
                    xor |= bit;
                }
            }
            bits.and[y as usize] = and;
            bits.xor[y as usize] = xor;
        }
        bits
    }

    /// The image stretched to `width` by `height` (each pixel the one under its center, as
    /// StretchBlt's COLORONCOLOR samples), monochrome when `color` is false (each color light or
    /// dark), into `out`, which holds that image's bytes ([`ImageHeader::byte_len`]); none when it
    /// does not, or the size is none.
    pub fn stretch_into(&self, width: i32, height: i32, color: bool, out: &mut [u8]) -> Option<()> {
        let (w, h) = (self.width(), self.height());
        write_image(width, height, color, out, |x, y| {
            let (sx, sy) = (sample(x, width, w), sample(y, height, h));
            (self.and(sx, sy), self.xor(sx, sy))
        })
    }
}

/// Whether a color is light: nearer white than black (a monochrome image's XOR bit for it).
pub fn light(rgb: u32) -> bool {
    nearest(&MONO_COLORS, rgb) == 1
}

/// The image of `width` by `height` whose pixel (`x`, `y`) `pixel` answers (its AND bit and what
/// XORs the screen), a color image or a monochrome one, written into `out` (exactly its bytes);
/// none for a size that is none or `out` of another length.
pub fn write_image(
    width: i32,
    height: i32,
    color: bool,
    out: &mut [u8],
    mut pixel: impl FnMut(i32, i32) -> (bool, u32),
) -> Option<()> {
    let header = ImageHeader::new(width, height, color);
    if !header.valid() || out.len() != header.byte_len() {
        return None;
    }
    out.fill(0);
    out[..HEADER_BYTES].copy_from_slice(header.as_bytes());
    let stride = header.mask_stride();
    let (mask, pixels) = out[HEADER_BYTES..].split_at_mut(header.mask_bytes());
    for y in 0..height {
        for x in 0..width {
            let (and, xor) = pixel(x, y);
            let row = y as usize * stride;
            set_packed(&mut mask[row..row + stride], x as usize, 1, and as u32);
            if color {
                let at = 4 * (y as usize * width as usize + x as usize);
                pixels[at..at + 4].copy_from_slice(&xor.to_le_bytes());
            } else {
                let row = (height + y) as usize * stride;
                set_packed(
                    &mut mask[row..row + stride],
                    x as usize,
                    1,
                    light(xor) as u32,
                );
            }
        }
    }
    Some(())
}

/// An image's DIB, as an RT_ICON resource holds it (see the module notes).
#[derive(Clone, Copy, Debug)]
pub struct Dib<'a> {
    pub width: i32,
    /// The image's height: half the header's.
    pub height: i32,
    pub bpp: u32,
    table: &'a [u8],
    xor: &'a [u8],
    and: &'a [u8],
}

impl<'a> Dib<'a> {
    /// The DIB `data` holds; none for one too short, of a header F2K does not read (no
    /// BITMAPINFOHEADER, a compression), a depth other than 1, 4, 8, 16, 24 or 32 bits, or a size
    /// that is none.
    pub fn parse(data: &'a [u8]) -> Option<Dib<'a>> {
        let long = |at: usize| {
            data.get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let header = long(0)? as usize;
        let (width, height) = (long(4)? as i32, long(8)? as i32 / 2);
        let bpp = u32::from(u16::from_le_bytes(data.get(14..16)?.try_into().ok()?));
        let compression = long(16)?;
        if header < 40
            || compression != 0
            || !(1..=MAX_SIDE).contains(&width)
            || !(1..=MAX_SIDE).contains(&height)
            || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32)
        {
            return None;
        }
        let colors = match (long(32)?, bpp) {
            (0, 1 | 4 | 8) => 1usize << bpp,
            (used, 1 | 4 | 8) => used as usize,
            _ => 0,
        };
        let table = data.get(header..header + 4 * colors)?;
        let xor_at = header + 4 * colors;
        let xor_bytes = dword_stride(width, bpp) as usize * height as usize;
        let and_bytes = dword_stride(width, 1) as usize * height as usize;
        let xor = data.get(xor_at..xor_at + xor_bytes)?;
        // A resource cut short of its AND mask (some are) is opaque where the mask is missing.
        let and = data.get(xor_at + xor_bytes..).unwrap_or(&[]);
        Some(Dib {
            width,
            height,
            bpp,
            table,
            xor,
            and: &and[..and.len().min(and_bytes)],
        })
    }

    /// Whether it is monochrome: one bit a pixel, which makes a monochrome icon or cursor.
    pub fn is_mono(&self) -> bool {
        self.bpp == 1
    }

    /// The AND mask's bit of the pixel (`x`, `y`), from the top.
    pub fn and(&self, x: i32, y: i32) -> bool {
        let stride = dword_stride(self.width, 1) as usize;
        let at = (self.height - 1 - y) as usize * stride;
        self.and
            .get(at..at + stride)
            .is_some_and(|row| get_packed(row, x as usize, 1) != 0)
    }

    /// The XOR image's color at the pixel (`x`, `y`), from the top, as `0x00RRGGBB`.
    pub fn xor(&self, x: i32, y: i32) -> u32 {
        let stride = dword_stride(self.width, self.bpp) as usize;
        let at = (self.height - 1 - y) as usize * stride;
        let row = &self.xor[at..at + stride];
        let value = get_packed(row, x as usize, self.bpp);
        match self.bpp {
            1 | 4 | 8 => {
                let at = 4 * value as usize;
                self.table
                    .get(at..at + 4)
                    .map_or(0, |q| rgb_of_quad([q[0], q[1], q[2], q[3]]))
            }
            16 => {
                let channel = |shift: u32| ((value >> shift) & 0x1F) * 255 / 31;
                channel(10) << 16 | channel(5) << 8 | channel(0)
            }
            _ => value & 0xFF_FFFF,
        }
    }

    /// The image stretched to `width` by `height` (see [`Image::stretch_into`]), a color one when
    /// `color` is, into `out`.
    pub fn stretch_into(&self, width: i32, height: i32, color: bool, out: &mut [u8]) -> Option<()> {
        write_image(width, height, color, out, |x, y| {
            let sx = sample(x, width, self.width);
            let sy = sample(y, height, self.height);
            (self.and(sx, sy), self.xor(sx, sy))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// A 2 by 2 icon resource of 4 bits: the colors 1, 2 / 3, 4 of the VGA's from the top, the top
    /// left transparent.
    fn dib() -> Vec<u8> {
        let mut data = std::vec![0u8; 40];
        data[0] = 40;
        data[4] = 2;
        data[8] = 4;
        data[12] = 1;
        data[14] = 4;
        for rgb in crate::dib::VGA_COLORS {
            data.extend_from_slice(&crate::dib::quad_of_rgb(rgb));
        }
        // XOR rows, bottom first: 3 4, then 1 2.
        data.extend_from_slice(&[0x34, 0, 0, 0, 0x12, 0, 0, 0]);
        // AND rows, bottom first: opaque, then the left transparent.
        data.extend_from_slice(&[0x00, 0, 0, 0, 0x80, 0, 0, 0]);
        data
    }

    fn made(width: i32, height: i32, color: bool, f: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut out = std::vec![0u8; ImageHeader::new(width, height, color).byte_len()];
        f(&mut out);
        out
    }

    /// A DIB's pixels read from the top, through its table, its mask with them.
    #[test]
    fn a_dib_reads_from_the_top() {
        let data = dib();
        let d = Dib::parse(&data).unwrap();
        assert_eq!((d.width, d.height, d.bpp), (2, 2, 4));
        assert!(d.and(0, 0) && !d.and(1, 0) && !d.and(0, 1));
        assert_eq!(d.xor(1, 0), 0x008000);
        assert_eq!(d.xor(1, 1), 0x000080);
        assert!(Dib::parse(&data[..50]).is_none());
        assert!(Dib::parse(&[0u8; 64]).is_none(), "64 zero bytes");
    }

    /// A DIB made an image at its size and doubled; the image's bytes read back the same.
    #[test]
    fn images_stretch_and_read_back() {
        let data = dib();
        let d = Dib::parse(&data).unwrap();
        let bytes = made(2, 2, true, |out| d.stretch_into(2, 2, true, out).unwrap());
        let image = Image::parse(&bytes).unwrap();
        assert!(image.and(0, 0) && !image.and(1, 1));
        assert_eq!(image.xor(0, 1), 0x808000);
        let big = made(4, 4, true, |out| {
            image.stretch_into(4, 4, true, out).unwrap()
        });
        let big = Image::parse(&big).unwrap();
        assert_eq!(big.xor(3, 3), 0x000080);
        assert!(big.and(1, 1) && !big.and(2, 1));
        let mono = made(2, 2, false, |out| {
            image.stretch_into(2, 2, false, out).unwrap()
        });
        let mono = Image::parse(&mono).unwrap();
        assert_eq!(mono.header.mask_rows(), 4);
        assert_eq!(mono.color(), None);
        assert_eq!(mono.xor(1, 0), 0, "dark green is dark");
        assert!(Image::parse(&bytes[..20]).is_none());
    }

    /// The pointer's bits: the AND mask as it is, light colors white, past the image transparent.
    #[test]
    fn the_pointer_sees_black_and_white() {
        let bytes = made(2, 1, true, |out| {
            write_image(2, 1, true, out, |x, _| (x == 0, 0xFF_FFFF)).unwrap()
        });
        let bits = Image::parse(&bytes).unwrap().pointer_bits();
        assert_eq!(bits.and[0], 0xBFFF_FFFF);
        assert_eq!(bits.xor[0], 0xC000_0000);
        assert_eq!(bits.and[1], u32::MAX);
    }
}
