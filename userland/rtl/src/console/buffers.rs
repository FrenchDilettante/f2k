//! Reads of a screen buffer's cells, and the buffers CreateConsoleScreenBuffer makes.

use super::api::{self, Word};
use super::server::{Call, Client};
use super::{Coord, Kind};
use crate::codepage::{self, CodePage};
use crate::status::{STATUS_INVALID_HANDLE, STATUS_INVALID_PARAMETER};

/// The one kind of buffer CreateConsoleScreenBuffer makes in F2K (no CONSOLE_GRAPHICS_BUFFER).
pub const CONSOLE_TEXTMODE_BUFFER: u32 = 1;

/// The most cells a read of the screen buffer hands the client at once.
const CELL_PIECE: usize = 128;

impl<C: Client> Call<'_, C> {
    /// The characters from `origin`, a piece at a time: UTF-16 units, or (not `unicode`) the
    /// cells' code-page bytes. A start outside the buffer, or a count of 0, reads nothing and
    /// succeeds (Windows 2000's capture).
    pub(super) fn read_output_character<W: Word>(
        &mut self,
        message: &mut api::ReadOutputCharacter<W>,
    ) -> Result<(), u32> {
        let id = self
            .handles
            .buffer(message.handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)?;
        let screen = self.console.buffer(id).ok_or(STATUS_INVALID_HANDLE)?;
        let at = Coord::from_word(message.origin.dword());
        let cells = screen.run(at.x.into(), at.y.into(), message.count.get());
        let width = if message.unicode.is_set() { 2 } else { 1 };
        let mut bytes = [0u8; 2 * CELL_PIECE];
        for (index, piece) in cells.chunks(CELL_PIECE).enumerate() {
            for (at, cell) in piece.iter().enumerate() {
                if width == 2 {
                    let unit = codepage::decode_byte(CodePage::Oem, cell.character);
                    bytes[2 * at..2 * at + 2].copy_from_slice(&unit.to_le_bytes());
                } else {
                    bytes[at] = cell.character;
                }
            }
            let address = message
                .buffer
                .get()
                .wrapping_add(index * CELL_PIECE * width);
            self.client.write(address, &bytes[..piece.len() * width])?;
        }
        message.read = W::from_usize(cells.len());
        Ok(())
    }

    /// The attribute words from `origin`, a piece at a time, as
    /// [`read_output_character`](Self::read_output_character) reads characters.
    pub(super) fn read_output_attribute<W: Word>(
        &mut self,
        message: &mut api::ReadOutputAttribute<W>,
    ) -> Result<(), u32> {
        let id = self
            .handles
            .buffer(message.handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)?;
        let screen = self.console.buffer(id).ok_or(STATUS_INVALID_HANDLE)?;
        let at = Coord::from_word(message.origin.dword());
        let cells = screen.run(at.x.into(), at.y.into(), message.count.get());
        let mut bytes = [0u8; 2 * CELL_PIECE];
        for (index, piece) in cells.chunks(CELL_PIECE).enumerate() {
            for (at, cell) in piece.iter().enumerate() {
                bytes[2 * at..2 * at + 2].copy_from_slice(&cell.attribute.to_le_bytes());
            }
            let address = message.buffer.get().wrapping_add(index * CELL_PIECE * 2);
            self.client.write(address, &bytes[..2 * piece.len()])?;
        }
        message.read = W::from_usize(cells.len());
        Ok(())
    }

    /// CreateConsoleScreenBuffer: CONSOLE_TEXTMODE_BUFFER alone (anything else
    /// STATUS_INVALID_PARAMETER); the new buffer goes again when no handle can be had on it.
    pub(super) fn create_screen_buffer<W: Word>(
        &mut self,
        message: &mut api::CreateScreenBuffer<W>,
    ) -> Result<(), u32> {
        if message.flags.dword() != CONSOLE_TEXTMODE_BUFFER {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let id = self.console.make_buffer()?;
        match self
            .handles
            .open_on(Kind::Output, id, message.inherit.is_set())
        {
            Ok(handle) => {
                self.console.reference(id);
                message.handle = W::from_dword(handle);
                Ok(())
            }
            Err(status) => {
                self.console.release(id);
                Err(status)
            }
        }
    }

    /// SetConsoleActiveScreenBuffer: a handle naming no screen buffer is STATUS_INVALID_HANDLE.
    pub(super) fn set_active_screen_buffer<W: Word>(
        &mut self,
        message: &mut api::SetActiveScreenBuffer<W>,
    ) -> Result<(), u32> {
        let id = self
            .handles
            .buffer(message.handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)?;
        if !self.console.set_active_buffer(id) {
            return Err(STATUS_INVALID_HANDLE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::console::screen::HEIGHT;
    use crate::console::testkit::*;
    use crate::console::{Api, ConsoleScreenBufferInfo, SmallRect, MADE_BUFFERS, OWN_BUFFER};
    use crate::status::STATUS_NO_MEMORY;

    /// Reading the screen back, as Windows 2000's capture shows: `count` cells across rows' ends,
    /// up to the buffer's end, the count read; nothing (and success) from a start outside the
    /// buffer or for a count of 0; memory past the count untouched; characters as UTF-16 units or
    /// code-page bytes, attributes as words.
    #[test]
    fn reads_of_the_screen_buffer() {
        let mut server = Server::new();
        let at = |x: i16, y: i16| Coord { x, y }.word() as usize;
        server.call(
            Api::FillOutput,
            &[7, 0, b'a' as usize, 3, at(W - 3, 1), 0, 1],
        );
        server.call(Api::FillOutput, &[7, 0, 0x82, 3, at(0, 2), 0, 0]);
        server.call(Api::FillOutput, &[7, 1, 0x011E, 2, at(W - 1, 1), 0, 0]);
        server.poke(0, &[b'#'; 32]);
        assert_eq!(
            server.call(
                Api::ReadOutputCharacter,
                &[7, BASE, 6, at(W - 3, 1), 0xCC, 1]
            ),
            (0, [7, BASE, 6, at(W - 3, 1), 6, 1, 0, 0, 0])
        );
        let units: Vec<u16> = server.client.memory[..14]
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(units, [0x61, 0x61, 0x61, 0xE9, 0xE9, 0xE9, 0x2323]);
        assert_eq!(
            server
                .call(Api::ReadOutputCharacter, &[7, BASE, 4, at(W - 1, 1), 0, 0])
                .1[4],
            4
        );
        assert_eq!(
            &server.client.memory[..5],
            b"a\x82\x82\x82a",
            "the rest untouched"
        );
        assert_eq!(
            server
                .call(Api::ReadOutputAttribute, &[7, BASE, 3, at(W - 1, 1), 0])
                .1[4],
            3
        );
        assert_eq!(
            &server.client.memory[..8],
            &[0x1E, 0x01, 0x1E, 0x01, 0x07, 0x00, 0xE9, 0x00]
        );
        assert_eq!(
            server
                .call(
                    Api::ReadOutputAttribute,
                    &[7, BASE, 10, at(W - 3, H - 1), 0]
                )
                .1[4],
            3,
            "as far as the buffer's end"
        );
        server.poke(0, &[b'#'; 32]);
        for (api, count, x, y) in [
            (Api::ReadOutputCharacter, 0, 0, 0),
            (Api::ReadOutputCharacter, 5, W, 0),
            (Api::ReadOutputCharacter, 5, 0, H),
            (Api::ReadOutputCharacter, 5, -1, 0),
            (Api::ReadOutputAttribute, 5, 0, -1),
        ] {
            assert_eq!(
                server.call(api, &[7, BASE, count, at(x, y), 0xCC, 1]).1[4],
                0,
                "{api:?} {count} at {x},{y}"
            );
        }
        assert_eq!(&server.client.memory[..32], &[b'#'; 32], "untouched");
        for handle in [3, 0xF, 0x1234] {
            for api in [Api::ReadOutputCharacter, Api::ReadOutputAttribute] {
                assert_eq!(
                    server.status(api, &[handle, BASE, 1, 0, 0, 1]),
                    STATUS_INVALID_HANDLE
                );
            }
        }
        assert_eq!(
            server.status(Api::ReadOutputAttribute, &[7, 0x8000_0000, 1, 0, 0]),
            crate::status::STATUS_ACCESS_VIOLATION
        );
    }

    /// The info words of the buffer `handle` names.
    fn info_of(server: &mut Server, handle: usize) -> ConsoleScreenBufferInfo {
        let (status, data) = server.call(Api::GetScreenBufferInfo, &[handle]);
        assert_eq!(status, 0, "{handle:#x}");
        ConsoleScreenBufferInfo::from_words([1, 2, 3, 4, 5, 6].map(|index| data[index] as u32))
    }

    /// The characters at the start of row 0 of the buffer `handle` names.
    fn row_start(server: &mut Server, handle: usize, count: usize) -> Vec<u8> {
        let origin = Coord { x: 0, y: 0 }.word() as usize;
        let (status, data) = server.call(
            Api::ReadOutputCharacter,
            &[handle, BASE + 256, count, origin, 0, 0],
        );
        assert_eq!(status, 0);
        server.client.memory[256..256 + data[4]].to_vec()
    }

    /// CreateConsoleScreenBuffer and SetConsoleActiveScreenBuffer, as the newcon capture shows: a
    /// made buffer is the window's size, home, in the active attribute; writes to it while inactive
    /// stay in it; made active, the screen shows it and CONOUT$ opens it; the console's own comes
    /// back as it was; a made buffer goes with its last handle.
    #[test]
    fn made_screen_buffers_and_the_active_one() {
        let mut server = Server::new();
        server.call(Api::SetTextAttribute, &[7, 0x1E]);
        server.poke(0, b"own");
        server.call(Api::WriteConsole, &[7, BASE, 3, 0, 0]);
        assert_eq!(
            server.status(Api::CreateScreenBuffer, &[0xC000_0000, 3, 0, 2, 0]),
            STATUS_INVALID_PARAMETER,
            "CONSOLE_GRAPHICS_BUFFER"
        );
        let (status, data) = server.call(Api::CreateScreenBuffer, &[0xC000_0000, 3, 0, 1, 0]);
        assert_eq!((status, data[4]), (0, 0xF));
        let made = data[4];
        assert_eq!(
            info_of(&mut server, made),
            ConsoleScreenBufferInfo {
                size: Coord { x: W, y: 25 },
                cursor_position: Coord { x: 0, y: 0 },
                attributes: 0x1E,
                window: SmallRect {
                    left: 0,
                    top: 0,
                    right: W - 1,
                    bottom: 24
                },
                maximum_window_size: Coord { x: W, y: 25 },
            }
        );
        assert_eq!(server.call(Api::GetMode, &[made, 0]).1[1], 3);
        server.poke(0, b"inactive text");
        assert_eq!(server.status(Api::WriteConsole, &[made, BASE, 13, 0, 0]), 0);
        assert_eq!(row_start(&mut server, made, 14), b"inactive text ");
        assert_eq!(
            &server.console.screen.row_text(0)[..4],
            b"own ",
            "the active one"
        );
        server.console.screen.take_damage();
        // Made active: the screen shows it whole, CONOUT$ opens it.
        assert_eq!(server.status(Api::SetActiveScreenBuffer, &[made]), 0);
        assert_eq!(&server.console.screen.row_text(0)[..8], b"inactive");
        assert_eq!(server.console.screen.take_damage(), Some(0..25));
        let conout = server.call(Api::OpenConsole, &[1, 0xC000_0000, 0, 3, 0]).1[4];
        assert_eq!(row_start(&mut server, conout, 8), b"inactive");
        assert_eq!(
            row_start(&mut server, 7, 4),
            b"own ",
            "the standard handle's"
        );
        assert_eq!(info_of(&mut server, 7).size, Coord { x: W, y: H });
        // A handle naming no screen buffer is refused.
        for handle in [0, 3, 0xFFFF_FFFF, 0x7F] {
            assert_eq!(
                server.status(Api::SetActiveScreenBuffer, &[handle]),
                STATUS_INVALID_HANDLE,
                "{handle:#x}"
            );
        }
        assert_eq!(server.status(Api::SetActiveScreenBuffer, &[7]), 0);
        assert_eq!(&server.console.screen.row_text(0)[..4], b"own ");
        assert_eq!(server.console.screen.rows(), HEIGHT);
        let reopened = server.call(Api::OpenConsole, &[1, 0xC000_0000, 0, 3, 0]).1[4];
        assert_eq!(row_start(&mut server, reopened, 4), b"own ");
        // The made buffer outlives one of its two handles, and goes with the other.
        let duplicate = server.call(Api::DupHandle, &[made, 0, 0, 2, 0]).1[4];
        assert_eq!(server.status(Api::CloseHandle, &[made]), 0);
        assert_eq!(server.status(Api::CloseHandle, &[conout]), 0);
        assert_eq!(row_start(&mut server, duplicate, 8), b"inactive");
        let id = server.handles.buffer(duplicate as u32).unwrap();
        assert_ne!(id, OWN_BUFFER);
        assert_eq!(server.status(Api::CloseHandle, &[duplicate]), 0);
        assert!(server.console.buffer(id).is_none());
        // The slots fill, then free again.
        let made: Vec<usize> = (0..MADE_BUFFERS)
            .map(|_| {
                server
                    .call(Api::CreateScreenBuffer, &[0xC000_0000, 3, 0, 1, 0])
                    .1[4]
            })
            .collect();
        assert_eq!(
            server.status(Api::CreateScreenBuffer, &[0xC000_0000, 3, 0, 1, 0]),
            STATUS_NO_MEMORY
        );
        // Active with no handle left, a made buffer stays until another is made active.
        assert_eq!(server.status(Api::SetActiveScreenBuffer, &[made[0]]), 0);
        assert_eq!(server.status(Api::CloseHandle, &[made[0]]), 0);
        assert_eq!(server.console.screen.rows(), 25);
        assert_eq!(server.status(Api::SetActiveScreenBuffer, &[7]), 0);
        let (status, data) = server.call(Api::CreateScreenBuffer, &[0xC000_0000, 3, 0, 1, 0]);
        assert_eq!(
            (status, data[4]),
            (0, made[0]),
            "the slot and the handle free again"
        );
    }
}
