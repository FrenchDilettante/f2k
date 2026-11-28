//! Writes to a screen buffer, its cursor and attribute, fills and scrolls.

use super::api::{self, Word};
use super::screen::{Cell, Fill, ScreenBuffer};
use super::server::{oem_byte, Call, Client};
use super::{buffer_info, Coord, SmallRect};
use crate::codepage::{self, CodePage};
use crate::status::{STATUS_INVALID_HANDLE, STATUS_INVALID_PARAMETER};

/// The attribute bits a cell holds: the colours, and the COMMON_LVB_ bits (every bit of the high
/// byte but 0x2000). Windows 2000's capture refuses 0xFFFF and keeps 0x0100 and 0x8000.
const VALID_ATTRIBUTES: u32 = 0xDFFF;

/// A Unicode write: `count` UTF-16 units at `buffer`, read a piece at a time, each shown as its
/// code-page byte; the status refusing the client's memory, what was read before it shown.
fn show_unicode(
    mut screen: Option<&mut ScreenBuffer>,
    client: &mut impl Client,
    buffer: usize,
    count: usize,
    logged: bool,
) -> Result<(), u32> {
    const PIECE: usize = 128;
    let mut done = 0;
    while done < count {
        let take = (count - done).min(PIECE);
        let mut units = [0u8; 2 * PIECE];
        client.read(buffer.wrapping_add(2 * done), &mut units[..2 * take])?;
        let mut bytes = [0u8; PIECE];
        for (at, byte) in bytes[..take].iter_mut().enumerate() {
            *byte = oem_byte(u16::from_le_bytes([units[2 * at], units[2 * at + 1]]));
        }
        client.print(screen.as_deref_mut(), &bytes[..take], logged);
        done += take;
    }
    Ok(())
}

impl<C: Client> Call<'_, C> {
    pub(super) fn write_console<W: Word>(
        &mut self,
        message: &mut api::WriteConsole<W>,
    ) -> Result<(), u32> {
        self.screen(message.handle)?;
        let (buffer, count) = (message.buffer.get(), message.count.get());
        if count != 0 {
            let logged = self.handles.logged(message.handle.dword());
            let redirected = logged && self.console.redirected;
            // A redirected standard handle's write is the file's alone.
            let id = self.handles.buffer(message.handle.dword());
            let mut screen = if redirected {
                None
            } else {
                Some(
                    id.and_then(|id| self.console.buffer(id))
                        .ok_or(STATUS_INVALID_HANDLE)?,
                )
            };
            if let Some(screen) = screen.as_deref_mut() {
                screen.begin_write();
            }
            let shown = if message.unicode.is_set() {
                show_unicode(screen.as_deref_mut(), self.client, buffer, count, logged)
            } else {
                self.client
                    .show(screen.as_deref_mut(), buffer, count, logged)
            };
            if let Some(screen) = screen {
                screen.end_write();
            }
            shown?;
        }
        message.written = message.count;
        Ok(())
    }

    pub(super) fn get_cursor_position<W: Word>(
        &mut self,
        message: &mut api::GetCursorPosition<W>,
    ) -> Result<(), u32> {
        let at = buffer_info(self.screen(message.handle)?).cursor_position;
        message.position = W::from_dword(at.word());
        Ok(())
    }

    pub(super) fn set_cursor_position<W: Word>(
        &mut self,
        message: &mut api::SetCursorPosition<W>,
    ) -> Result<(), u32> {
        let screen = self.screen(message.handle)?;
        let at = Coord::from_word(message.position.dword());
        if at.x < 0 || at.y < 0 || !screen.set_cursor(at.y as usize, at.x as usize) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        Ok(())
    }

    pub(super) fn get_screen_buffer_info<W: Word>(
        &mut self,
        message: &mut api::GetScreenBufferInfo<W>,
    ) -> Result<(), u32> {
        message.info = buffer_info(self.screen(message.handle)?)
            .words()
            .map(W::from_dword);
        Ok(())
    }

    pub(super) fn set_text_attribute<W: Word>(
        &mut self,
        message: &mut api::SetTextAttribute<W>,
    ) -> Result<(), u32> {
        let screen = self.screen(message.handle)?;
        let attribute = message.attributes.dword();
        if attribute & !VALID_ATTRIBUTES != 0 {
            return Err(STATUS_INVALID_PARAMETER);
        }
        screen.set_attribute(attribute as u16);
        Ok(())
    }

    /// A start outside the buffer writes nothing and succeeds, as does a count of 0 (Windows
    /// 2000's capture).
    pub(super) fn fill_output<W: Word>(
        &mut self,
        message: &mut api::FillOutput<W>,
    ) -> Result<(), u32> {
        self.screen(message.handle)?;
        let value = message.value.dword();
        let fill = match message.element.get() {
            // The cell keeps a character's OEM byte, a byte of the console's code page already.
            0 if message.unicode.is_set() => Fill::Character(oem_byte(value as u16)),
            0 => Fill::Character(value as u8),
            1 => Fill::Attribute(value as u16),
            _ => return Err(STATUS_INVALID_PARAMETER),
        };
        let at = Coord::from_word(message.origin.dword());
        let count = message.count.get();
        let written = self
            .screen(message.handle)?
            .fill(at.x.into(), at.y.into(), count, fill);
        message.written = W::from_usize(written);
        Ok(())
    }

    pub(super) fn scroll_region<W: Word>(
        &mut self,
        message: &mut api::ScrollRegion<W>,
    ) -> Result<(), u32> {
        self.screen(message.handle)?;
        let source = SmallRect::from_words(
            message.source_top_left.dword(),
            message.source_bottom_right.dword(),
        );
        let to = Coord::from_word(message.destination.dword());
        let char_info = message.fill.dword();
        let character = if message.unicode.is_set() {
            oem_byte(char_info as u16)
        } else {
            // An A call's character goes through the code page twice, as Windows 2000's capture
            // shows (0x82, e-acute, fills with 0xE9, theta): into its UTF-16 unit, then that unit's
            // low byte (AsciiChar over UnicodeChar) as a code-page character again.
            codepage::decode_byte(CodePage::Oem, char_info as u8) as u8
        };
        let fill = Cell {
            character,
            attribute: (char_info >> 16) as u16,
        };
        let clip = (message.clipped.dword() != 0).then(|| {
            SmallRect::from_words(
                message.clip_top_left.dword(),
                message.clip_bottom_right.dword(),
            )
        });
        self.screen(message.handle)?
            .scroll(source, clip, to.x.into(), to.y.into(), fill);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::handles::DUPLICATE_SAME_ACCESS;
    use crate::console::screen::{HEIGHT, WIDTH, WINDOW_HEIGHT};
    use crate::console::testkit::*;
    use crate::console::{Api, ConsoleScreenBufferInfo};

    #[test]
    fn writes_go_to_the_screen_on_output_handles_only() {
        let mut server = Server::new();
        assert_eq!(
            server.call(Api::WriteConsole, &[7, 0x40_0000, 15, 0xCC, 0]),
            (0, [7, 0x40_0000, 15, 15, 0, 0, 0, 0, 0])
        );
        assert_eq!(
            server
                .call(Api::WriteConsole, &[0xB, 0x40_0000, 0, 0xCC, 0])
                .1[3],
            0
        );
        for handle in [3, 0xF, 4, 0] {
            assert_eq!(
                server
                    .call(Api::WriteConsole, &[handle, 0x40_0000, 1, 0, 0])
                    .0,
                STATUS_INVALID_HANDLE
            );
        }
        assert_eq!(
            server.client.shown,
            [(0x40_0000, 15)],
            "an empty write shows nothing"
        );
        assert_eq!(
            server.call(Api::WriteConsole, &[7, 0x8000_0000, 4, 0, 0]).0,
            0xC000_0005
        );
        assert_eq!(
            server.call(Api::WriteConsole, &[7, 0x1000, 4, 0, 0]).0,
            0xC000_00E8
        );
        assert_eq!(
            crate::status::dos_error(0xC000_0005),
            998,
            "the bare/badptr fixture's kernel address"
        );
        assert_eq!(
            crate::status::dos_error(0xC000_00E8),
            1784,
            "and its unmapped user address"
        );
    }

    /// Writes reach the screen buffer through the renderer, in the output mode the buffer holds.
    #[test]
    fn writes_render_into_the_screen_buffer() {
        let mut server = Server::new();
        server.poke(0, b"Hello\r\nworld");
        assert_eq!(
            server.call(Api::WriteConsole, &[7, BASE, 12, 0, 0]),
            (0, [7, BASE, 12, 12, 0, 0, 0, 0, 0])
        );
        assert_eq!(&server.console.screen.row_text(0)[..6], b"Hello ");
        assert_eq!(&server.console.screen.row_text(1)[..6], b"world ");
        assert_eq!(server.console.screen.cursor(), (1, 5));
        // A refused buffer shows nothing.
        assert_eq!(
            server.status(Api::WriteConsole, &[0xB, 0x8000_0000, 4, 0, 0]),
            0xC000_0005
        );
        assert_eq!(server.console.screen.cursor(), (1, 5));
    }

    #[test]
    fn the_cursor_position_round_trips_inside_the_buffer() {
        let mut server = Server::new();
        let at = Coord { x: W - 1, y: H - 1 }.word() as usize;
        assert_eq!(server.status(Api::SetCursorPosition, &[7, at]), 0);
        assert_eq!(server.call(Api::GetCursorPosition, &[0xB, 0]).1[1], at);
        assert_eq!(server.console.screen.cursor(), (HEIGHT - 1, WIDTH - 1));
        for outside in [
            Coord { x: W, y: 0 },
            Coord { x: 0, y: H },
            Coord { x: -1, y: 0 },
        ] {
            assert_eq!(
                server.status(Api::SetCursorPosition, &[7, outside.word() as usize]),
                STATUS_INVALID_PARAMETER,
                "{outside:?}"
            );
        }
        assert_eq!(
            server.console.screen.cursor(),
            (HEIGHT - 1, WIDTH - 1),
            "a refused move moves nothing"
        );
        for api in [Api::GetCursorPosition, Api::SetCursorPosition] {
            assert_eq!(server.status(api, &[3, 0]), STATUS_INVALID_HANDLE);
            assert_eq!(server.status(api, &[0xF, 0]), STATUS_INVALID_HANDLE);
        }
    }

    #[test]
    fn the_screen_buffer_info_describes_the_buffer() {
        let mut server = Server::new();
        server.console.screen.set_cursor(3, 12);
        let (status, data) = server.call(Api::GetScreenBufferInfo, &[7]);
        assert_eq!(status, 0);
        let mut words = [0u32; 6];
        for (word, &value) in words.iter_mut().zip(&data[1..7]) {
            *word = value as u32;
        }
        let info = ConsoleScreenBufferInfo::from_words(words);
        assert_eq!(
            info,
            ConsoleScreenBufferInfo {
                size: Coord { x: W, y: H },
                cursor_position: Coord { x: 12, y: 3 },
                attributes: 0x07,
                window: SmallRect {
                    left: 0,
                    top: 0,
                    right: W - 1,
                    bottom: WINDOW_HEIGHT as i16 - 1
                },
                maximum_window_size: Coord {
                    x: W,
                    y: WINDOW_HEIGHT as i16
                },
            }
        );
        assert_eq!((W, H), (80, 300), "Windows 2000's default buffer");
        assert_eq!(
            server.status(Api::GetScreenBufferInfo, &[3]),
            STATUS_INVALID_HANDLE
        );
        // The window follows the cursor down the buffer.
        server.console.screen.set_cursor(100, 0);
        let (_, data) = server.call(Api::GetScreenBufferInfo, &[7]);
        let words = [1, 2, 3, 4, 5, 6].map(|index| data[index] as u32);
        let info = ConsoleScreenBufferInfo::from_words(words);
        assert_eq!((info.window.top, info.window.bottom), (76, 100));
    }

    /// Windows 2000's capture: the colours and the COMMON_LVB_ bits are kept (0x0100, 0x8000, and
    /// in the cells written), any other bit refused (0xFFFF), the attribute as it was.
    #[test]
    fn the_text_attribute_takes_colours_and_the_lvb_bits() {
        let mut server = Server::new();
        let attribute =
            |server: &mut Server| server.call(Api::GetScreenBufferInfo, &[7]).1[3] & 0xFFFF;
        assert_eq!(server.status(Api::SetTextAttribute, &[7, 0x1E]), 0);
        assert_eq!(server.console.screen.attribute(), 0x1E);
        assert_eq!(attribute(&mut server), 0x1E);
        for value in [0x0000, 0x00FF, 0x0100, 0x8000, 0xDFFF] {
            assert_eq!(
                server.status(Api::SetTextAttribute, &[7, value]),
                0,
                "{value:#x}"
            );
            assert_eq!(attribute(&mut server), value);
        }
        server.status(Api::SetTextAttribute, &[7, 0x8000]);
        for value in [0xFFFF, 0x2000, 0x1_0000] {
            assert_eq!(
                server.status(Api::SetTextAttribute, &[7, value]),
                STATUS_INVALID_PARAMETER,
                "{value:#x}"
            );
        }
        assert_eq!(server.console.screen.attribute(), 0x8000);
        assert_eq!(
            server.status(Api::SetTextAttribute, &[3, 0x07]),
            STATUS_INVALID_HANDLE
        );
        server.poke(0, b"x");
        server.call(Api::WriteConsole, &[7, BASE, 1, 0, 0]);
        assert_eq!(server.console.screen.cell(0, 0).attribute, 0x8000);
    }

    #[test]
    fn fills_write_characters_or_attributes_and_count_them() {
        let mut server = Server::new();
        let at = |x: i16, y: i16| Coord { x, y }.word() as usize;
        assert_eq!(
            server.call(
                Api::FillOutput,
                &[7, 0, b'#' as usize, 5, at(W - 2, 0), 0xCC]
            ),
            (0, [7, 0, b'#' as usize, 5, at(W - 2, 0), 5, 0, 0, 0])
        );
        let screen = &server.console.screen;
        assert_eq!(&screen.row_text(0)[WIDTH - 2..], b"##");
        assert_eq!(&screen.row_text(1)[..4], b"### ");
        assert_eq!(
            server
                .call(Api::FillOutput, &[7, 1, 0x4F, 3, at(W - 1, 0), 0])
                .1[5],
            3
        );
        let screen = &server.console.screen;
        assert_eq!(
            (
                screen.cell(0, WIDTH - 1),
                screen.cell(1, 1),
                screen.cell(1, 2)
            ),
            (
                Cell {
                    character: b'#',
                    attribute: 0x4F
                },
                Cell {
                    character: b'#',
                    attribute: 0x4F
                },
                Cell {
                    character: b'#',
                    attribute: 0x07
                }
            )
        );
        assert_eq!(
            server
                .call(
                    Api::FillOutput,
                    &[7, 0, b'+' as usize, 9999, at(W - 3, H - 1), 0]
                )
                .1[5],
            3,
            "clipped at the buffer's end"
        );
        assert_eq!(
            server.call(Api::FillOutput, &[7, 0, b'!' as usize, 4, at(W, 0), 0xCC]),
            (0, [7, 0, b'!' as usize, 4, at(W, 0), 0, 0, 0, 0]),
            "outside the buffer: nothing, and success"
        );
        assert_eq!(
            server
                .call(Api::FillOutput, &[7, 0, b'!' as usize, 4, at(-1, 3), 0])
                .1[5],
            0
        );
        assert_eq!(
            server.status(Api::FillOutput, &[7, 2, 0, 1, at(0, 0), 0]),
            STATUS_INVALID_PARAMETER
        );
        assert_eq!(
            server.status(Api::FillOutput, &[3, 0, 0, 1, at(0, 0), 0]),
            STATUS_INVALID_HANDLE
        );
    }

    /// Windows 2000's capture: a W fill's character narrows to the code page (U+00E9 to 0x82,
    /// U+2500 to 0xC4), an A fill's byte is the code page's already; an attribute fill keeps its
    /// whole word.
    #[test]
    fn fills_through_the_code_page() {
        let mut server = Server::new();
        let at = |x: i16, y: i16| Coord { x, y }.word() as usize;
        for (row, value, unicode, character) in [
            (0, 0x00E9, 1, 0x82),
            (1, 0x82, 0, 0x82),
            (2, 0x2500, 1, 0xC4),
            (3, 0xC4, 0, 0xC4),
        ] {
            assert_eq!(
                server
                    .call(Api::FillOutput, &[7, 0, value, 3, at(0, row), 0, unicode])
                    .1[5],
                3
            );
            assert_eq!(
                server.console.screen.cell(row as usize, 2).character,
                character
            );
        }
        server.call(Api::FillOutput, &[7, 1, 0x8F1F, 2, at(0, 0), 0, 0]);
        assert_eq!(server.console.screen.cell(0, 1).attribute, 0x8F1F);
    }

    /// A redirected console: the standard handles' writes (A, W, a duplicate's) reach the client's
    /// log alone, the screen buffer and cursor untouched; CONOUT$ still writes to the screen.
    #[test]
    fn redirected_standard_handles_leave_the_screen_alone() {
        let mut server = Server::new();
        server.console.redirect();
        server.poke(0, b"ab");
        server.poke_wide(0x10, "cd");
        let before = server.console.screen.clone();
        assert_eq!(server.status(Api::WriteConsole, &[7, BASE, 2, 0, 0]), 0);
        assert_eq!(
            server.status(Api::WriteConsole, &[0xB, BASE + 0x10, 2, 0, 1]),
            0
        );
        let (_, data) = server.call(
            Api::DupHandle,
            &[7, 0, 0, DUPLICATE_SAME_ACCESS as usize, 0],
        );
        assert_eq!(
            server.status(Api::WriteConsole, &[data[4], BASE, 2, 0, 0]),
            0
        );
        assert_eq!(server.console.screen, before);
        assert_eq!(
            server.client.shown,
            [(BASE, 2), (BASE, 2)],
            "the A writes' bytes"
        );
        let (_, data) = server.call(Api::OpenConsole, &[1, 0, 0, 0, 0]);
        server.call(Api::WriteConsole, &[data[4], BASE, 2, 0, 0]);
        assert_eq!(&server.console.screen.row_text(0)[..3], b"ab ");
        assert_eq!(server.console.screen.cursor(), (0, 2));
    }

    #[test]
    fn a_scroll_region_moves_cells_and_fills_the_rest() {
        let mut server = Server::new();
        let words = |left: i16, top: i16, right: i16, bottom: i16| {
            (
                Coord { x: left, y: top }.word() as usize,
                Coord {
                    x: right,
                    y: bottom,
                }
                .word() as usize,
            )
        };
        server.poke(0, b"top\nmid\nend");
        server.call(Api::WriteConsole, &[7, BASE, 11, 0, 0]);
        // Rows 1-2 up one, the row they leave filled.
        let (from, to) = words(0, 1, W - 1, 2);
        let blank = b' ' as usize | 0x2A << 16;
        assert_eq!(
            server.status(Api::ScrollRegion, &[7, from, to, 0, blank, 0, 0, 0, 1]),
            0
        );
        let screen = &server.console.screen;
        assert_eq!(&screen.row_text(0)[..4], b"mid ");
        assert_eq!(&screen.row_text(1)[..4], b"end ");
        assert!(screen.row(2).iter().all(|&cell| cell == Cell::blank(0x2A)));
        // A CHAR_INFO fill, and a clip that keeps row 0.
        let (from, to) = words(0, 0, 2, 1);
        let (clip_from, clip_to) = words(0, 1, W - 1, H - 1);
        let fill = b'.' as usize | 0x1F << 16;
        let at = Coord { x: 0, y: 1 }.word() as usize;
        assert_eq!(
            server.status(
                Api::ScrollRegion,
                &[7, from, to, at, fill, 1, clip_from, clip_to, 1]
            ),
            0
        );
        let screen = &server.console.screen;
        assert_eq!(&screen.row_text(0)[..4], b"mid ", "outside the clip");
        assert_eq!(&screen.row_text(1)[..4], b"mid ");
        assert_eq!(&screen.row_text(2)[..4], b"end ");
        // A source wholly outside, an inverted clip: nothing, and success.
        let before = copied(&server.console);
        let (from, to) = words(100, 0, 120, 5);
        assert_eq!(
            server.status(Api::ScrollRegion, &[7, from, to, 0, fill, 0, 0, 0, 1]),
            0
        );
        let (from, to) = words(0, 0, 10, 3);
        let (clip_from, clip_to) = words(5, 0, 0, 3);
        assert_eq!(
            server.status(
                Api::ScrollRegion,
                &[7, from, to, at, fill, 1, clip_from, clip_to, 1]
            ),
            0
        );
        assert_eq!(server.console, before);
        assert_eq!(
            server.status(Api::ScrollRegion, &[3, 0, 0, 0, 0, 0, 0, 0, 0]),
            STATUS_INVALID_HANDLE
        );
    }

    /// The fill's character through the code page, as Windows 2000's capture shows: a W call's
    /// U+00E9 is e-acute (0x82), an A call's 0x82 goes through the code page twice and fills with
    /// theta (0xE9), an A call's '.' is itself; the fill's attribute is its whole word.
    #[test]
    fn a_scroll_fill_through_the_code_page() {
        let mut server = Server::new();
        let rect = |x: i16, y: i16| Coord { x, y }.word() as usize;
        let down = Coord { x: 0, y: 1 }.word() as usize;
        for (fill, unicode, character) in [
            (0x00E9, 1, 0x82),
            (0x82, 0, 0xE9),
            (b'.' as usize, 0, b'.'),
            (0x2500, 1, 0xC4),
        ] {
            assert_eq!(
                server.status(
                    Api::ScrollRegion,
                    &[
                        7,
                        rect(0, 0),
                        rect(3, 0),
                        down,
                        fill | 0x4E << 16,
                        0,
                        0,
                        0,
                        unicode
                    ]
                ),
                0
            );
            assert_eq!(
                server.console.screen.cell(0, 2),
                Cell {
                    character,
                    attribute: 0x4E
                },
                "{fill:#x} {unicode}"
            );
        }
    }
}
