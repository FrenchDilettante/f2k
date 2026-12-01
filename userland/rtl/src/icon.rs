//! Icons' and cursors' shared shapes: what win32k's cursor and icon services and user32's
//! LoadIcon agree on. A group icon resource's directory, the public GRPICONDIR and GRPICONDIRENTRY
//! ([`GroupEntry`]), the pick LookupIconIdFromDirectoryEx makes among its images ([`best_entry`]),
//! an RT_ICON image's header, the public BITMAPINFOHEADER ([`image_size`]), and what F2K's
//! NtUserSetCursorIconData hands the window manager about an image ([`CursorData`]) and a
//! cursor's bits ([`CursorBits`]): from a module's RT_GROUP_CURSOR and RT_CURSOR resources
//! ([`best_cursor`], [`CursorBits::of_resource`]) or CreateCursor's planes
//! ([`CursorBits::of_planes`]).

use core::mem::size_of;

use crate::pod::Pod;

/// The resource types: a cursor's image, an icon's image, a group icon's directory.
pub const RT_CURSOR: u16 = 1;
pub const RT_ICON: u16 = 3;
pub const RT_GROUP_CURSOR: u16 = 12;
pub const RT_GROUP_ICON: u16 = 14;

/// The size LoadIcon asks for, SM_CXICON by SM_CYICON (Windows 2000's 32 by 32), which LoadCursor's
/// SM_CXCURSOR by SM_CYCURSOR is too.
pub const ICON_SIZE: i32 = 32;

/// The stock cursors the window manager starts with: the arrow (over the desktop) and the
/// hourglass (every queue's first).
pub const IDC_ARROW: u16 = 32512;
pub const IDC_WAIT: u16 = 32514;

/// The stock cursors' resource ids (winuser.h's IDC_*), in the order the boot makes them.
pub const STOCK_CURSORS: [u16; 16] = [
    32512, // IDC_ARROW
    32513, // IDC_IBEAM
    32514, // IDC_WAIT
    32515, // IDC_CROSS
    32516, // IDC_UPARROW
    32640, // IDC_SIZE
    32641, // IDC_ICON
    32642, // IDC_SIZENWSE
    32643, // IDC_SIZENESW
    32644, // IDC_SIZEWE
    32645, // IDC_SIZENS
    32646, // IDC_SIZEALL
    32648, // IDC_NO
    32649, // IDC_HAND
    32650, // IDC_APPSTARTING
    32651, // IDC_HELP
];

/// The stock icons' resource ids (winuser.h's IDI_*: IDI_APPLICATION, IDI_HAND, IDI_QUESTION,
/// IDI_EXCLAMATION, IDI_ASTERISK, IDI_WINLOGO; IDI_ERROR, IDI_WARNING and IDI_INFORMATION are
/// IDI_HAND's, IDI_EXCLAMATION's and IDI_ASTERISK's), in the order the boot makes them.
pub const STOCK_ICONS: [u16; 6] = [32512, 32513, 32514, 32515, 32516, 32517];

/// GRPICONDIRENTRY (14 bytes, packed): one image of a group icon, its RT_ICON resource's id last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupEntry {
    /// The image's width and height in pixels (0 stands for 256), its colors (0 for 256 or more).
    pub width: u8,
    pub height: u8,
    pub colors: u8,
    pub planes: u16,
    pub bit_count: u16,
    pub bytes: u32,
    /// nID: its RT_ICON resource's number.
    pub id: u16,
}

impl GroupEntry {
    /// The entries a group icon's data lists (after GRPICONDIR's three words: idReserved, idType,
    /// idCount), as far as the data holds them.
    pub fn entries(data: &[u8]) -> impl Iterator<Item = GroupEntry> + '_ {
        let count = data
            .get(4..6)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
        let (entries, _) = data.get(6..).unwrap_or(&[]).as_chunks::<14>();
        entries.iter().take(count).map(|b| GroupEntry {
            width: b[0],
            height: b[1],
            colors: b[2],
            planes: u16::from_le_bytes([b[4], b[5]]),
            bit_count: u16::from_le_bytes([b[6], b[7]]),
            bytes: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            id: u16::from_le_bytes([b[12], b[13]]),
        })
    }

    /// The image's width and height, 0 read as 256.
    pub fn size(&self) -> (i32, i32) {
        let side = |v: u8| if v == 0 { 256 } else { i32::from(v) };
        (side(self.width), side(self.height))
    }

    /// Its bits per pixel: the planes times the bit count when the entry gives them, else what its
    /// color count needs.
    pub fn bits(&self) -> u32 {
        let bits = u32::from(self.planes.max(1)) * u32::from(self.bit_count);
        if bits != 0 {
            return bits;
        }
        match self.colors {
            0 => 8,
            c if c <= 2 => 1,
            c if c <= 16 => 4,
            _ => 8,
        }
    }
}

/// The image of a group icon LookupIconIdFromDirectoryEx picks for a `cx` by `cy` icon on a
/// display of `display_bits` bits per pixel: the closest in size (the sum of the differences of
/// the sides), among those the deepest that the display shows as it is (no more bits than it
/// has), else the shallowest deeper one; the first of equals. None for a directory of no images.
///
/// Windows 2000 documents the pick as the best fit for the size and the display's colors; the
/// order of the two tests and the ties are assumptions.
pub fn best_entry(data: &[u8], cx: i32, cy: i32, display_bits: u32) -> Option<GroupEntry> {
    let score = |entry: &GroupEntry| {
        let (w, h) = entry.size();
        let distance = (w - cx).unsigned_abs() + (h - cy).unsigned_abs();
        let bits = entry.bits();
        let depth = if bits <= display_bits {
            display_bits - bits
        } else {
            0x100 + bits
        };
        (distance, depth)
    };
    let mut best: Option<GroupEntry> = None;
    for entry in GroupEntry::entries(data) {
        if best.is_none_or(|b| score(&entry) < score(&b)) {
            best = Some(entry);
        }
    }
    best
}

/// An RT_ICON image's size, from its BITMAPINFOHEADER: biWidth by half biHeight (the height
/// counts the color image and the mask); none for data too short for the header.
pub fn image_size(data: &[u8]) -> Option<(i32, i32)> {
    let word = |at: usize| {
        data.get(at..at + 4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let header = word(0)?;
    if header < 12 {
        return None;
    }
    Some((word(4)?, word(8)? / 2))
}

/// What NtUserSetCursorIconData (F2K's argument list) hands the window manager about a cursor or
/// icon: its kind, its size and hot spot, and what it was loaded from (the module and the
/// resource, the group's data address, which names it in the module, for a shared one; none for
/// one made from bits).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorData {
    /// A boolean: an icon (a cursor otherwise).
    pub is_icon: u32,
    pub width: i32,
    pub height: i32,
    pub hotspot_x: i32,
    pub hotspot_y: i32,
    pub bits_per_pixel: u32,
    pub module: u32,
    pub resource: u32,
    /// A boolean: LR_SHARED, the one image of its resource and size that LoadIcon answers.
    pub shared: u32,
}

const _: () = assert!(size_of::<CursorData>() == 36);

// SAFETY: nine 32-bit integers.
unsafe impl Pod for CursorData {}

/// The side of a cursor's bits, SM_CXCURSOR and SM_CYCURSOR: 32 pixels.
pub const CURSOR_SIDE: usize = 32;

/// A cursor's monochrome image as the window manager's pointer draws it: its AND and XOR masks, a
/// row each to a `u32` from the top, bit 31 the leftmost pixel. Each pixel is the screen's ANDed
/// with the AND mask, then XORed with the XOR mask: AND 0 XOR 0 black, AND 0 XOR 1 white, AND 1
/// XOR 0 the screen as it is, AND 1 XOR 1 the screen inverted. Past an image smaller than 32 by
/// 32, transparent (AND 1, XOR 0).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorBits {
    pub and: [u32; CURSOR_SIDE],
    pub xor: [u32; CURSOR_SIDE],
}

// SAFETY: 64 32-bit integers.
unsafe impl Pod for CursorBits {}

impl CursorBits {
    /// A transparent image.
    pub const CLEAR: CursorBits = CursorBits {
        and: [u32::MAX; CURSOR_SIDE],
        xor: [0; CURSOR_SIDE],
    };

    /// CreateCursor's image: `width` by `height` pixels, its AND plane then its XOR plane (each a
    /// monochrome bitmap from the top row down, each row a whole number of 16-bit words, as
    /// CreateCursor's planes are laid out), as far as 32 by 32 holds and the planes reach; none
    /// for a size not above zero.
    pub fn of_planes(width: i32, height: i32, and: &[u8], xor: &[u8]) -> Option<CursorBits> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let stride = (width as usize).div_ceil(16) * 2;
        let mut bits = CursorBits::CLEAR;
        for y in 0..(height as usize).min(CURSOR_SIDE) {
            let row = |plane: &[u8]| -> u32 {
                let at = y * stride;
                let mut word = [0u8; 4];
                for (i, byte) in word.iter_mut().enumerate().take(stride.min(4)) {
                    *byte = plane.get(at + i).copied().unwrap_or(0);
                }
                u32::from_be_bytes(word)
            };
            let keep = keep_mask(width);
            bits.and[y] = row(and) & keep | !keep;
            bits.xor[y] = row(xor) & keep;
        }
        Some(bits)
    }

    /// An RT_CURSOR resource's image: its hotspot (the resource's two words before the bitmap)
    /// and its bits, from its BITMAPINFOHEADER (biHeight counting the XOR image and the AND mask),
    /// its color table, its XOR image and its AND mask, both from the bottom row up, each row a
    /// whole number of 32-bit words. A monochrome image's XOR bits are its own; a color one's are
    /// set where the color is light (the pointer draws black and white). None for data too short
    /// or a depth other than 1, 4, 8, 24 or 32 bits.
    pub fn of_resource(data: &[u8]) -> Option<((i32, i32), CursorBits)> {
        let word = |at: usize| {
            data.get(at..at + 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
        };
        let hotspot = (i32::from(word(0)?), i32::from(word(2)?));
        let header = data.get(4..)?;
        let (width, height) = image_size(header)?;
        let long = |at: usize| {
            header
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let size = long(0)? as usize;
        let depth = word(4 + 14)?;
        let colors = match (long(32)?, depth) {
            (0, 1 | 4 | 8) => 1usize << depth,
            (used, _) => used as usize,
        };
        if width <= 0 || height <= 0 || !matches!(depth, 1 | 4 | 8 | 24 | 32) {
            return None;
        }
        let table = header.get(size..size + 4 * colors)?;
        let xor_stride = (width as usize * usize::from(depth)).div_ceil(32) * 4;
        let and_stride = (width as usize).div_ceil(32) * 4;
        let xor_at = size + 4 * colors;
        let and_at = xor_at + xor_stride * height as usize;
        let mut bits = CursorBits::CLEAR;
        let keep = keep_mask(width);
        for y in 0..(height as usize).min(CURSOR_SIDE) {
            let from_bottom = height as usize - 1 - y;
            let and_row = header.get(and_at + from_bottom * and_stride..)?;
            let xor_row = header.get(xor_at + from_bottom * xor_stride..)?;
            let mut and = 0u32;
            let mut xor = 0u32;
            for x in 0..(width as usize).min(CURSOR_SIDE) {
                let bit = 1u32 << (31 - x);
                if and_row.get(x / 8)? & (0x80 >> (x % 8)) != 0 {
                    and |= bit;
                }
                if light(xor_row, x, depth, table)? {
                    xor |= bit;
                }
            }
            bits.and[y] = and & keep | !keep;
            bits.xor[y] = xor & keep;
        }
        Some((hotspot, bits))
    }
}

/// The bits of a row's first `width` pixels (all 32 past 32).
fn keep_mask(width: i32) -> u32 {
    if width >= 32 {
        u32::MAX
    } else {
        !(u32::MAX >> width)
    }
}

/// Whether the pixel `x` of a bitmap row `row` of `depth` bits a pixel, through the color table
/// `table` (RGBQUADs) where the depth has one, is light: its red, green and blue sum past half.
fn light(row: &[u8], x: usize, depth: u16, table: &[u8]) -> Option<bool> {
    let rgb = match depth {
        1 | 4 | 8 => {
            let depth = usize::from(depth);
            let byte = row.get(x * depth / 8)?;
            let shift = 8 - depth - (x * depth % 8);
            let index = usize::from(byte >> shift) & ((1 << depth) - 1);
            table.get(4 * index..4 * index + 3)?
        }
        _ => {
            let bytes = usize::from(depth / 8);
            row.get(x * bytes..x * bytes + 3)?
        }
    };
    Some(rgb.iter().map(|&c| u32::from(c)).sum::<u32>() > 3 * 0x7F)
}

/// The image of a group cursor (an RT_GROUP_CURSOR resource's directory, NEWHEADER then 14-byte
/// CURSORDIRENTRYs: wWidth, wHeight counting the mask, wPlanes, wBitCount, dwBytesInRes,
/// wNameOrdinal) LoadCursor takes for a 32 by 32 cursor: the closest in size, the first of
/// equals; its RT_CURSOR resource's number. None for a directory of no images.
pub fn best_cursor(data: &[u8]) -> Option<u16> {
    let count = data
        .get(4..6)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let (entries, _) = data.get(6..).unwrap_or(&[]).as_chunks::<14>();
    let side = CURSOR_SIDE as i32;
    entries
        .iter()
        .take(count)
        .map(|b| {
            let width = i32::from(u16::from_le_bytes([b[0], b[1]]));
            let height = i32::from(u16::from_le_bytes([b[2], b[3]])) / 2;
            let distance = (width - side).unsigned_abs() + (height - side).unsigned_abs();
            (distance, u16::from_le_bytes([b[12], b[13]]))
        })
        .reduce(|best, entry| if entry.0 < best.0 { entry } else { best })
        .map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn directory(images: &[(u8, u8, u8, u16, u16)]) -> Vec<u8> {
        let mut data = std::vec![0, 0, 1, 0];
        data.extend_from_slice(&(images.len() as u16).to_le_bytes());
        for &(w, h, colors, bits, id) in images {
            data.extend_from_slice(&[w, h, colors, 0]);
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&bits.to_le_bytes());
            data.extend_from_slice(&744u32.to_le_bytes());
            data.extend_from_slice(&id.to_le_bytes());
        }
        data
    }

    /// The closest size first, then the deepest color the display shows.
    #[test]
    fn the_pick_is_the_closest_size_then_the_display_depth() {
        let data = directory(&[
            (16, 16, 16, 4, 1),
            (32, 32, 16, 4, 2),
            (32, 32, 0, 8, 3),
            (48, 48, 0, 8, 4),
        ]);
        assert_eq!(best_entry(&data, 32, 32, 8).map(|e| e.id), Some(3));
        assert_eq!(best_entry(&data, 32, 32, 4).map(|e| e.id), Some(2));
        assert_eq!(best_entry(&data, 16, 16, 32).map(|e| e.id), Some(1));
        assert_eq!(best_entry(&directory(&[]), 32, 32, 8), None);
        let deep = directory(&[(32, 32, 0, 32, 5), (32, 32, 0, 8, 6)]);
        assert_eq!(best_entry(&deep, 32, 32, 16).map(|e| e.id), Some(6));
    }

    /// A BITMAPINFOHEADER's height counts the mask.
    #[test]
    fn image_sizes_halve_the_height() {
        let mut header = std::vec![0u8; 40];
        header[0] = 40;
        header[4] = 32;
        header[8] = 64;
        assert_eq!(image_size(&header), Some((32, 32)));
        assert_eq!(image_size(&header[..8]), None);
    }

    /// CreateCursor's planes: rows of whole words, from the top; past the image transparent.
    #[test]
    fn planes_fill_the_top_left_of_the_image() {
        let and = [0x0Fu8, 0xFF, 0xFF, 0xFF];
        let xor = [0xF0u8, 0x00, 0x00, 0x00];
        let bits = CursorBits::of_planes(16, 2, &and, &xor).unwrap();
        assert_eq!(bits.and[0], 0x0FFF_FFFF);
        assert_eq!(bits.xor[0], 0xF000_0000);
        assert_eq!(bits.and[1], 0xFFFF_FFFF);
        assert_eq!(bits.and[2], u32::MAX, "below the image");
        assert_eq!(CursorBits::of_planes(0, 2, &and, &xor), None);
        let wide = [0x00u8; 128];
        let bits = CursorBits::of_planes(32, 32, &wide, &[0xFF; 128]).unwrap();
        assert_eq!((bits.and[31], bits.xor[31]), (0, u32::MAX));
    }

    /// An RT_CURSOR resource, monochrome, 32 by 32: the hotspot first, the XOR image and the AND
    /// mask from the bottom row up.
    #[test]
    fn a_cursor_resource_gives_its_hotspot_and_bits() {
        let mut data = std::vec![5, 0, 7, 0];
        let mut header = std::vec![0u8; 40];
        header[0] = 40;
        header[4] = 32;
        header[8] = 64;
        header[12] = 1;
        header[14] = 1;
        data.extend_from_slice(&header);
        data.extend_from_slice(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0]);
        let mut xor = std::vec![0u8; 128];
        xor[124] = 0x80; // the bottom row's first: the top row's
        let mut and = std::vec![0xFFu8; 128];
        and[124] = 0x7F;
        data.extend_from_slice(&xor);
        data.extend_from_slice(&and);
        let ((x, y), bits) = CursorBits::of_resource(&data).unwrap();
        assert_eq!((x, y), (5, 7));
        assert_eq!(bits.xor[0], 0x8000_0000);
        assert_eq!(bits.and[0], 0x7FFF_FFFF);
        assert_eq!(bits.and[1], u32::MAX);
        assert_eq!(CursorBits::of_resource(&data[..60]), None);
    }

    /// A group cursor's pick: the entry closest to 32 by 32 (its height counts the mask).
    #[test]
    fn the_group_cursor_pick_is_the_closest_size() {
        let mut data = std::vec![0, 0, 2, 0, 2, 0];
        for (w, h, id) in [(16u16, 32u16, 1u16), (32, 64, 2)] {
            data.extend_from_slice(&w.to_le_bytes());
            data.extend_from_slice(&h.to_le_bytes());
            data.extend_from_slice(&[1, 0, 1, 0, 0, 1, 0, 0]);
            data.extend_from_slice(&id.to_le_bytes());
        }
        assert_eq!(best_cursor(&data), Some(2));
        assert_eq!(best_cursor(&data[..6]), None);
    }
}
