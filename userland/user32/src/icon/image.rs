//! Icons' and cursors' images in user32: rtl::icon::image's bytes in a block of the process heap
//! ([`Owned`]), made from a resource's DIB, from bitmaps (CreateIconIndirect) or planes
//! (CreateIcon, CreateCursor), read back from a record ([`of_record`]), turned into the two bitmaps
//! GetIconInfo answers ([`bitmaps`]), and the records made of them ([`make`]).

use rtl::dib::{get_packed, word_stride, BitmapInfoHeader, HEADER_SIZE};
use rtl::icon::image::{write_image, Dib, Image, ImageHeader};
use rtl::icon::{CursorData, RT_ICON};
use rtl::pod::Pod;
use rtl::user::NO_PARAM_CREATE_EMPTY_CURSOR;
use rtl::winerror::ERROR_INVALID_CURSOR_HANDLE;

use crate::imports::{self, HeapBlock};
use crate::{failed, failed_with};

/// An image's bytes, ours.
pub struct Owned(HeapBlock);

impl Owned {
    /// Room for a `width` by `height` image (a color one when `color`), written by `fill`
    /// ([`write_image`]'s, a stretch's); none when the heap has no room or `fill` writes none.
    pub fn new(
        width: i32,
        height: i32,
        color: bool,
        fill: impl FnOnce(&mut [u8]) -> Option<()>,
    ) -> Option<Owned> {
        let header = ImageHeader::new(width, height, color);
        if !header.valid() {
            return None;
        }
        let mut block = HeapBlock::new(header.byte_len())?;
        fill(block.bytes_mut())?;
        Some(Owned(block))
    }

    pub fn bytes(&self) -> &[u8] {
        self.0.bytes()
    }

    /// The image the bytes hold (always one: they were written as one).
    pub fn image(&self) -> Image<'_> {
        Image::parse(self.bytes()).expect("an image's bytes")
    }

    /// The image stretched to `width` by `height`, monochrome or not as it is unless `mono`.
    pub fn stretched(&self, width: i32, height: i32, mono: bool) -> Option<Owned> {
        let image = self.image();
        let color = image.header.is_color() && !mono;
        Owned::new(width, height, color, |out| {
            image.stretch_into(width, height, color, out)
        })
    }
}

/// A resource's DIB as an image of `width` by `height` (0: the DIB's own), monochrome for a
/// monochrome DIB or when `mono` asks.
pub fn of_dib(dib: &Dib, width: i32, height: i32, mono: bool) -> Option<Owned> {
    let width = if width > 0 { width } else { dib.width };
    let height = if height > 0 { height } else { dib.height };
    let color = !(dib.is_mono() || mono);
    Owned::new(width, height, color, |out| {
        dib.stretch_into(width, height, color, out)
    })
}

/// The image of planes as CreateIcon and CreateCursor take them (each a bitmap's rows from the
/// top, each a whole number of words): the AND plane, monochrome, and the XOR plane of `bpp` bits
/// a pixel (1: a monochrome image); none for planes too short or a depth F2K does not read.
pub fn of_planes(width: i32, height: i32, bpp: u32, and: &[u8], xor: &[u8]) -> Option<Owned> {
    let and_stride = word_stride(width, 1) as usize;
    let xor_stride = word_stride(width, bpp) as usize;
    let rows = height as usize;
    if and.len() < and_stride * rows || xor.len() < xor_stride * rows {
        return None;
    }
    let pixel = |x: i32, y: i32| -> (bool, u32) {
        let at = y as usize;
        let and = get_packed(&and[at * and_stride..], x as usize, 1) != 0;
        let value = get_packed(&xor[at * xor_stride..], x as usize, bpp);
        let rgb = match bpp {
            1 => value * 0xFF_FFFF,
            4 => rtl::dib::VGA_COLORS[value as usize & 0xF],
            8 => rtl::dib::default_color_8(value as usize & 0xFF),
            16 => {
                let channel = |shift: u32| ((value >> shift) & 0x1F) * 255 / 31;
                channel(10) << 16 | channel(5) << 8 | channel(0)
            }
            _ => value & 0xFF_FFFF,
        };
        (and, rgb)
    };
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    Owned::new(width, height, bpp != 1, |out| {
        write_image(width, height, bpp != 1, out, pixel)
    })
}

/// A new record of the process's, filled in with `data` and `image`: its handle; none with the
/// last error.
pub fn make(data: &CursorData, image: Option<&Owned>) -> Option<usize> {
    let made = failed_with(
        imports::call_no_param(NO_PARAM_CREATE_EMPTY_CURSOR),
        imports::dos_error,
    )? as usize;
    let bytes = image.map(Owned::bytes);
    failed_with(
        imports::set_cursor_icon_data(made, data, bytes),
        imports::dos_error,
    )?;
    Some(made)
}

/// What the cursor or icon `handle` holds and its image: its own, a stock icon's art (a record of
/// the module 0 and an IDI_ id: a stock icon, a copy of one), or a transparent one of its size for
/// a record without; none with ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor or icon.
pub fn of_record(handle: usize) -> Option<(CursorData, Owned)> {
    let (data, bytes) = failed_with(imports::get_icon_image(handle), |_| {
        ERROR_INVALID_CURSOR_HANDLE
    })?;
    if let Some(bytes) = bytes.filter(|b| Image::parse(b.bytes()).is_some()) {
        return Some((data, Owned(bytes)));
    }
    let (width, height) = (data.width.max(1), data.height.max(1));
    let is_icon = data.is_icon != 0;
    if is_icon && data.module == 0 && super::art::is_stock(data.resource) {
        let art = |out: &mut [u8]| super::art::write(data.resource, width, height, out);
        return Owned::new(width, height, true, art).map(|image| (data, image));
    }
    let blank = |out: &mut [u8]| write_image(width, height, is_icon, out, |_, _| (true, 0));
    Owned::new(width, height, is_icon, blank).map(|image| (data, image))
}

/// A BITMAPINFO of a top-down DIB of `width` by `height` at `bpp` bits (1: black and white).
pub fn dib_info(width: i32, height: i32, bpp: u16) -> [u8; 48] {
    let header = BitmapInfoHeader {
        size: HEADER_SIZE,
        width,
        height: -height,
        planes: 1,
        bit_count: bpp,
        ..BitmapInfoHeader::default()
    };
    let mut info = [0u8; 48];
    info[..40].copy_from_slice(header.as_bytes());
    info[44..47].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    info
}

/// GetIconInfo's bitmaps of `image`, new ones the caller deletes: the mask, monochrome (twice as
/// high for a monochrome image), and the color image, of the screen's format (none for a
/// monochrome image); none when gdi32 could make them.
pub fn bitmaps(image: &Image) -> Option<(usize, Option<usize>)> {
    let header = image.header;
    let rows = header.mask_rows();
    let (dword, word) = (header.mask_stride(), word_stride(header.width, 1) as usize);
    let mut words = HeapBlock::new(word * rows)?;
    for (to, from) in words
        .bytes_mut()
        .chunks_mut(word)
        .zip(image.mask().chunks(dword))
    {
        to.copy_from_slice(&from[..word]);
    }
    let mask = imports::create_bitmap(header.width, rows as i32, 1, Some(words.bytes()))?;
    let Some(pixels) = image.color() else {
        return Some((mask, None));
    };
    let screen = imports::get_dc(0).ok()? as usize;
    let info = dib_info(header.width, header.height, 32);
    let color = imports::create_di_bitmap(screen, &info[..40], pixels);
    imports::delete_dc(screen);
    match color {
        Some(color) => Some((mask, Some(color))),
        None => {
            imports::delete_object(mask);
            None
        }
    }
}

/// The image of a mask bitmap and a color one (CreateIconIndirect's; no color bitmap: a monochrome
/// image, the mask twice as high), read through GetDIBits; none for a mask naming no bitmap.
pub fn of_bitmaps(mask: usize, color: usize) -> Option<Owned> {
    let (width, mask_height) = imports::bitmap_size(mask)?;
    let colored = (color != 0).then(|| imports::bitmap_size(color)).flatten();
    let height = match colored {
        Some((_, height)) => height.min(mask_height),
        None => mask_height / 2,
    };
    let rows = if colored.is_some() {
        height
    } else {
        2 * height
    };
    let dc = imports::create_compatible_dc(0)?;
    let made = Owned::new(width, height, colored.is_some(), |out| {
        let header = ImageHeader::new(width, height, colored.is_some());
        out[..16].copy_from_slice(header.as_bytes());
        let (masked, pixels) = out[16..].split_at_mut(header.mask_bytes());
        let mut info = dib_info(width, rows, 1);
        imports::get_di_bits(dc, mask, rows as u32, masked, &mut info);
        if colored.is_some() {
            let mut info = dib_info(width, height, 32);
            imports::get_di_bits(dc, color, height as u32, pixels, &mut info);
        }
        Some(())
    });
    imports::delete_dc(dc);
    made
}

/// The handle of a module's icon resource image `id` as a DIB; none with the last error.
pub fn resource_dib(module: usize, id: u16) -> Option<&'static [u8]> {
    let found = imports::find_resource(module, RT_ICON, id, 0)?;
    imports::resource_data(module, found)
}

/// None with ERROR_INVALID_CURSOR_HANDLE.
pub fn no_cursor<T>() -> Option<T> {
    failed(ERROR_INVALID_CURSOR_HANDLE)
}
