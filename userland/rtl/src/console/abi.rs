//! The public structures a console call fills: COORD, SMALL_RECT and
//! CONSOLE_SCREEN_BUFFER_INFO.

/// COORD: a cell's column (X) and row (Y). As a dword, X is the low word.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coord {
    pub x: i16,
    pub y: i16,
}

impl Coord {
    pub const fn from_word(word: u32) -> Self {
        Coord {
            x: word as u16 as i16,
            y: (word >> 16) as u16 as i16,
        }
    }

    pub const fn word(self) -> u32 {
        self.x as u16 as u32 | (self.y as u16 as u32) << 16
    }
}

/// SMALL_RECT: an inclusive rectangle of cells.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmallRect {
    pub left: i16,
    pub top: i16,
    pub right: i16,
    pub bottom: i16,
}

impl SmallRect {
    /// The rectangle from its two dwords: left | top << 16, right | bottom << 16.
    pub const fn from_words(top_left: u32, bottom_right: u32) -> Self {
        let (from, to) = (Coord::from_word(top_left), Coord::from_word(bottom_right));
        SmallRect {
            left: from.x,
            top: from.y,
            right: to.x,
            bottom: to.y,
        }
    }
}

/// CONSOLE_SCREEN_BUFFER_INFO: the buffer's size, the cursor, the current attributes, the window
/// onto the buffer and the largest window the buffer allows.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsoleScreenBufferInfo {
    pub size: Coord,
    pub cursor_position: Coord,
    pub attributes: u16,
    pub window: SmallRect,
    pub maximum_window_size: Coord,
}

const _: () = assert!(core::mem::size_of::<ConsoleScreenBufferInfo>() == 22);

impl ConsoleScreenBufferInfo {
    /// The structure's bytes as dwords (the last one's high half zero), as the server answers it.
    pub const fn words(&self) -> [u32; 6] {
        let halves = [
            self.size.x as u16,
            self.size.y as u16,
            self.cursor_position.x as u16,
            self.cursor_position.y as u16,
            self.attributes,
            self.window.left as u16,
            self.window.top as u16,
            self.window.right as u16,
            self.window.bottom as u16,
            self.maximum_window_size.x as u16,
            self.maximum_window_size.y as u16,
            0,
        ];
        let mut words = [0; 6];
        let mut index = 0;
        while index < 6 {
            words[index] = halves[2 * index] as u32 | (halves[2 * index + 1] as u32) << 16;
            index += 1;
        }
        words
    }

    /// The structure from its dwords.
    pub fn from_words(words: [u32; 6]) -> Self {
        let half = |index: usize| (words[index / 2] >> (16 * (index % 2))) as u16;
        ConsoleScreenBufferInfo {
            size: Coord::from_word(words[0]),
            cursor_position: Coord::from_word(words[1]),
            attributes: half(4),
            window: SmallRect {
                left: half(5) as i16,
                top: half(6) as i16,
                right: half(7) as i16,
                bottom: half(8) as i16,
            },
            maximum_window_size: Coord {
                x: half(9) as i16,
                y: half(10) as i16,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dwords are the structure's bytes: a client copying them over the structure reads the
    /// same fields.
    #[test]
    fn the_info_words_are_the_structures_bytes() {
        let info = ConsoleScreenBufferInfo {
            size: Coord { x: 132, y: 300 },
            cursor_position: Coord { x: -2, y: 7 },
            attributes: 0x1E,
            window: SmallRect {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
            },
            maximum_window_size: Coord { x: 5, y: 6 },
        };
        let words = info.words();
        let mut bytes = [0u8; 24];
        for (chunk, word) in bytes.chunks_exact_mut(4).zip(words) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        // SAFETY: a plain repr(C) structure of integers, read from 22 initialized bytes.
        let read: ConsoleScreenBufferInfo =
            unsafe { core::ptr::read_unaligned(bytes.as_ptr().cast()) };
        assert_eq!(read, info);
        assert_eq!(words[5] >> 16, 0);
        assert_eq!(ConsoleScreenBufferInfo::from_words(words), info);
        assert_eq!(Coord::from_word(0xFFFF_0005), Coord { x: 5, y: -1 });
    }
}
