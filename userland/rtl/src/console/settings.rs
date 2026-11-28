//! Modes, the code page, the title and control events.

use super::api::{self, Word};
use super::screen::OUTPUT_MODE_MASK;
use super::server::{get_text, put_text, Call, Client};
use super::state::{filter_for, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT};
use super::{Kind, CONSOLE_CP, TITLE_UNITS};
use crate::status::STATUS_INVALID_PARAMETER;

/// Every input mode bit SetConsoleMode takes.
const INPUT_MODE_MASK: u32 = 0xFF;

impl<C: Client> Call<'_, C> {
    pub(super) fn get_mode<W: Word>(&mut self, message: &mut api::GetMode<W>) -> Result<(), u32> {
        message.mode = W::from_dword(match self.kind(message.handle)? {
            Kind::Input => self.console.input_mode(),
            Kind::Output => self.screen(message.handle)?.mode(),
        });
        Ok(())
    }

    pub(super) fn set_mode<W: Word>(&mut self, message: &mut api::SetMode<W>) -> Result<(), u32> {
        let mode = message.mode.dword();
        match self.kind(message.handle)? {
            Kind::Input => {
                if mode & !INPUT_MODE_MASK != 0
                    || mode & (ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT) == ENABLE_ECHO_INPUT
                {
                    return Err(STATUS_INVALID_PARAMETER);
                }
                self.console.input_mode = mode;
                self.console.input.set_filter(filter_for(mode));
            }
            Kind::Output => {
                if mode & !OUTPUT_MODE_MASK != 0 {
                    return Err(STATUS_INVALID_PARAMETER);
                }
                self.screen(message.handle)?.set_mode(mode);
            }
        }
        Ok(())
    }

    pub(super) fn get_cp<W: Word>(&mut self, message: &mut api::GetCp<W>) -> Result<(), u32> {
        message.code_page = W::from_dword(CONSOLE_CP);
        Ok(())
    }

    pub(super) fn verify_io_handle<W: Word>(
        &mut self,
        message: &mut api::VerifyIoHandle<W>,
    ) -> Result<(), u32> {
        let valid = match self.kind(message.handle) {
            Ok(Kind::Input) => true,
            Ok(Kind::Output) => self.screen(message.handle).is_ok(),
            Err(_) => false,
        };
        message.valid = W::from_usize(usize::from(valid));
        Ok(())
    }

    /// GetConsoleTitleW: as much of the title as fits with its terminator, answering the count
    /// copied; GetConsoleTitleA: the whole title and terminator, or nothing (0) when they do not
    /// fit. An empty title, or an empty buffer, is 0, nothing written (Windows 2000's capture).
    pub(super) fn get_title<W: Word>(&mut self, message: &mut api::GetTitle<W>) -> Result<(), u32> {
        let (buffer, size) = (message.buffer.get(), message.size.get());
        let unicode = message.unicode.is_set();
        let title = &self.console.title[..self.console.title_length];
        let length = if title.is_empty() || size == 0 {
            0
        } else if unicode {
            title.len().min(size - 1)
        } else if title.len() < size {
            title.len()
        } else {
            0
        };
        if length != 0 {
            put_text(self.client, buffer, &title[..length], unicode)?;
            let end = buffer.wrapping_add(length * if unicode { 2 } else { 1 });
            put_text(self.client, end, &[0], unicode)?;
        }
        message.returned = W::from_usize(length);
        Ok(())
    }

    /// The title is replaced only once the new one is read whole.
    pub(super) fn connect_ctrl<W: Word>(
        &mut self,
        message: &mut api::ConnectCtrl<W>,
    ) -> Result<(), u32> {
        self.client.connect_ctrl(message.routine.get())
    }

    pub(super) fn generate_ctrl_event<W: Word>(
        &mut self,
        message: &mut api::GenerateCtrlEvent<W>,
    ) -> Result<(), u32> {
        self.client
            .generate_ctrl_event(message.event.dword(), message.group.dword())
    }

    pub(super) fn set_title<W: Word>(&mut self, message: &mut api::SetTitle<W>) -> Result<(), u32> {
        let mut title = [0u16; TITLE_UNITS];
        let length = get_text(
            self.client,
            message.buffer.get(),
            message.length.get(),
            message.unicode.is_set(),
            &mut title,
        )?;
        self.console.title = title;
        self.console.title_length = length;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::console::handles::DUPLICATE_SAME_ACCESS;
    use crate::console::testkit::*;
    use crate::console::Api;
    use crate::status::STATUS_INVALID_HANDLE;
    use crate::testing::wide;

    impl Server {
        /// GET_TITLE into a '#'-filled buffer of `size` characters at BASE + 0x800: the answer,
        /// and the bytes of its first `size` + 2 characters.
        fn title(&mut self, size: usize, unicode: bool) -> (usize, Vec<u8>) {
            let width = if unicode { 2 } else { 1 };
            self.poke(0x800, &std::vec![b'#'; (size + 2) * width]);
            let (status, data) = self.call(
                Api::GetTitle,
                &[BASE + 0x800, size, 0xCC, usize::from(unicode)],
            );
            assert_eq!(status, 0);
            (
                data[2],
                self.client.memory[0x800..0x800 + (size + 2) * width].to_vec(),
            )
        }
    }

    /// The title, set and read back as Windows 2000's capture shows: W truncates to the buffer with
    /// its terminator; A answers the whole title or nothing; an empty title or buffer is 0, nothing
    /// written.
    #[test]
    fn the_title_round_trips() {
        let mut server = Server::new();
        assert_eq!(server.title(64, true).0, 0, "empty to start");
        server.poke_wide(0, "F2K title");
        assert_eq!(server.status(Api::SetTitle, &[BASE, 9, 1]), 0);
        assert_eq!(server.console.title(), wide("F2K title"));
        // A unit the fill left reads as two '#' bytes.
        let units = |text: &str| -> Vec<u8> {
            wide(text)
                .iter()
                .map(|&unit| {
                    if unit == u16::from(b'#') {
                        0x2323
                    } else {
                        unit
                    }
                })
                .flat_map(|unit| unit.to_le_bytes())
                .collect()
        };
        assert_eq!(server.title(10, true), (9, units("F2K title\0##")));
        assert_eq!(server.title(9, true), (8, units("F2K titl\0##")));
        assert_eq!(server.title(4, true), (3, units("F2K\0##")));
        assert_eq!(server.title(0, true), (0, units("##")));
        assert_eq!(server.title(10, false), (9, b"F2K title\0##".to_vec()));
        assert_eq!(server.title(9, false), (0, b"###########".to_vec()));
        assert_eq!(server.title(0, false), (0, b"##".to_vec()));
        // An A title is the console's code page's: 0x82 is e acute.
        server.poke(0x100, b"Caf\x82");
        assert_eq!(server.status(Api::SetTitle, &[BASE + 0x100, 4, 0]), 0);
        assert_eq!(server.console.title(), wide("Caf\u{e9}"));
        assert_eq!(server.title(5, false), (4, b"Caf\x82\0##".to_vec()));
        // An empty title: nothing written either way.
        assert_eq!(server.status(Api::SetTitle, &[BASE, 0, 1]), 0);
        assert_eq!(server.title(4, true), (0, units("######")));
        assert_eq!(server.title(4, false), (0, b"######".to_vec()));
        // A buffer that cannot be read leaves the title; one that cannot be written fails.
        server.poke_wide(0, "Short");
        assert_eq!(server.status(Api::SetTitle, &[BASE, 5, 1]), 0);
        assert_eq!(
            server.status(Api::SetTitle, &[0x8000_0000, 4, 1]),
            0xC000_0005
        );
        assert_eq!(server.console.title(), wide("Short"));
        assert_eq!(
            server.status(Api::GetTitle, &[0x1000, 8, 0, 1]),
            0xC000_00E8
        );
        // A title past the console's room keeps its first characters.
        server.poke(0, &[b'x'; MEMORY]);
        assert_eq!(
            server.status(Api::SetTitle, &[BASE, TITLE_UNITS + 100, 0]),
            0
        );
        assert_eq!(server.console.title(), &[u16::from(b'x'); TITLE_UNITS][..]);
    }

    #[test]
    fn modes_are_per_buffer_and_checked() {
        let mut server = Server::new();
        let mode = |server: &mut Server, handle| server.call(Api::GetMode, &[handle, 0]).1[1];
        assert_eq!(server.status(Api::SetMode, &[7, 0x1]), 0);
        assert_eq!(
            mode(&mut server, 0xB),
            0x1,
            "every handle on the screen buffer"
        );
        assert_eq!(mode(&mut server, 3), 0xE7, "the input buffer's own");
        assert_eq!(server.status(Api::SetMode, &[3, 0x3]), 0);
        assert_eq!(mode(&mut server, 3), 0x3);
        // The insert and quick-edit bits read back with the extended flags (the capture's 0xA0).
        assert_eq!(server.status(Api::SetMode, &[3, 0x20]), 0);
        assert_eq!(mode(&mut server, 3), 0xA0);
        assert_eq!(server.status(Api::SetMode, &[3, 0x41]), 0);
        assert_eq!(mode(&mut server, 3), 0xC1);
        assert_eq!(server.status(Api::SetMode, &[3, 0x1F]), 0);
        for (handle, bad) in [
            (7, 0x4),
            (7, 0x8000_0003),
            (3, 0x8000),
            (3, 0x100),
            (3, 0x4),
            (3, 0x5),
        ] {
            assert_eq!(
                server.status(Api::SetMode, &[handle, bad]),
                STATUS_INVALID_PARAMETER,
                "{handle:#x} {bad:#x}"
            );
        }
        assert_eq!((mode(&mut server, 7), mode(&mut server, 3)), (0x1, 0x1F));
        assert_eq!(
            server.status(Api::SetMode, &[0xF, 0]),
            STATUS_INVALID_HANDLE
        );
        // The stored mode is the one the renderer follows.
        assert_eq!(server.status(Api::SetMode, &[7, 0]), 0);
        server.poke(0, b"a\nb");
        server.call(Api::WriteConsole, &[7, BASE, 3, 0, 0]);
        assert_eq!(&server.console.screen.row_text(0)[..3], b"a\nb");
    }

    /// A handle's duplicate shares its buffer's mode.
    #[test]
    fn a_duplicate_shares_the_mode() {
        let mut server = Server::new();
        let (_, data) = server.call(Api::DupHandle, &[7, 0, 0, DUPLICATE_SAME_ACCESS as usize]);
        assert_eq!(server.status(Api::SetMode, &[data[4], 0x2]), 0);
        assert_eq!(server.call(Api::GetMode, &[7, 0]).1[1], 0x2);
    }
}
