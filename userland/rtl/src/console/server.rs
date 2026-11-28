//! The server: the client it serves, and one call's dispatch to its API.

use super::api::{Message, Word};
use super::screen::ScreenBuffer;
use super::{Api, Console, Handles, Kind, DATA_WORDS};
use crate::codepage::{self, CodePage};
use crate::pod::Pod;
// STATUS_ILLEGAL_FUNCTION: the answer to an API number no server serves (csrss's).
use crate::status::STATUS_ILLEGAL_FUNCTION;
use crate::status::{STATUS_INVALID_HANDLE, STATUS_INVALID_PARAMETER, STATUS_SUCCESS};

/// The calling client, as the server reaches it: the bytes it shows, and its memory.
pub trait Client {
    /// Show `count` bytes of the client's memory at `buffer` on `screen` (none for a redirected
    /// standard handle's write, [`Console::redirect`]), each piece handed to
    /// [`ScreenBuffer::render`] in order, and, `logged` (a standard handle's: [`Handles`]), to the
    /// serial line before it; the status refusing them (what was read before it shown).
    fn show(
        &mut self,
        screen: Option<&mut ScreenBuffer>,
        buffer: usize,
        count: usize,
        logged: bool,
    ) -> Result<(), u32>;
    /// Show `bytes` the server made (a Unicode write's, a read's echo; in the console's code page)
    /// as [`Client::show`] shows the client's.
    fn print(&mut self, screen: Option<&mut ScreenBuffer>, bytes: &[u8], _logged: bool) {
        if let Some(screen) = screen {
            screen.render(bytes);
        }
    }
    /// Read the client's memory at `buffer` into `into`; the status that refuses it.
    fn read(&mut self, buffer: usize, into: &mut [u8]) -> Result<(), u32>;
    /// Write `bytes` to the client's memory at `buffer`; the status that refuses it.
    fn write(&mut self, buffer: usize, bytes: &[u8]) -> Result<(), u32>;
    /// The client's handle to the console's input-wait event (made or opened for it); the status
    /// that refuses one.
    fn input_wait_handle(&mut self) -> Result<u32, u32>;
    /// Connect the client to the console's control events: for each, a thread of the process
    /// starts at `routine` (kernel32's CtrlRoutine), the event its argument. The status refusing
    /// it.
    fn connect_ctrl(&mut self, _routine: usize) -> Result<(), u32> {
        Ok(())
    }
    /// Raise `event` for the console's processes in process group `group` (all for group 0):
    /// STATUS_INVALID_PARAMETER, nothing raised, when none is in the group.
    fn generate_ctrl_event(&mut self, _event: u32, _group: u32) -> Result<(), u32> {
        Ok(())
    }

    /// The client's program name, in the console's code page: the key of the command history its
    /// line-mode reads recall from, as Windows 2000's console keys one by the name a process gives
    /// when it connects. Empty when the client has none.
    fn program(&self) -> &[u8] {
        &[]
    }
}

/// Serve one API call over the console and a process's handles: the data after the header
/// (`length` bytes of it the call's) decoded as API `number`'s message, answered, and written back
/// as left; the status, the message's ReturnValue. An unknown number is STATUS_ILLEGAL_FUNCTION, a
/// length short of its message STATUS_INVALID_PARAMETER.
pub fn serve<W: Word>(
    console: &mut Console,
    handles: &mut Handles,
    client: &mut impl Client,
    number: u32,
    data: &mut [W; DATA_WORDS],
    length: usize,
) -> u32 {
    let Ok(api) = Api::try_from(number) else {
        return STATUS_ILLEGAL_FUNCTION;
    };
    let mut call = Call {
        console,
        handles,
        client,
    };
    let message = Exchange { data, length };
    let answer = match api {
        Api::WriteConsole => message.serve(&mut call, Call::write_console),
        Api::ReadConsole => message.serve(&mut call, Call::read_console),
        Api::GetMode => message.serve(&mut call, Call::get_mode),
        Api::SetMode => message.serve(&mut call, Call::set_mode),
        Api::GetCp => message.serve(&mut call, Call::get_cp),
        Api::VerifyIoHandle => message.serve(&mut call, Call::verify_io_handle),
        Api::FlushInputBuffer => message.serve(&mut call, Call::flush_input_buffer),
        Api::GetInputCount => message.serve(&mut call, Call::get_input_count),
        Api::PeekInput => message.serve(&mut call, Call::peek_input),
        Api::ReadInput => message.serve(&mut call, Call::read_input),
        Api::WriteInput => message.serve(&mut call, Call::write_input),
        Api::OpenConsole => message.serve(&mut call, Call::open_console),
        Api::GetInputWaitHandle => message.serve(&mut call, Call::get_input_wait_handle),
        Api::CloseHandle => message.serve(&mut call, Call::close_handle),
        Api::DupHandle => message.serve(&mut call, Call::dup_handle),
        Api::SetHandleInformation => message.serve(&mut call, Call::set_handle_information),
        Api::GetHandleInformation => message.serve(&mut call, Call::get_handle_information),
        Api::GetCursorPosition => message.serve(&mut call, Call::get_cursor_position),
        Api::SetCursorPosition => message.serve(&mut call, Call::set_cursor_position),
        Api::GetScreenBufferInfo => message.serve(&mut call, Call::get_screen_buffer_info),
        Api::SetTextAttribute => message.serve(&mut call, Call::set_text_attribute),
        Api::FillOutput => message.serve(&mut call, Call::fill_output),
        Api::ScrollRegion => message.serve(&mut call, Call::scroll_region),
        Api::ReadOutputCharacter => message.serve(&mut call, Call::read_output_character),
        Api::ReadOutputAttribute => message.serve(&mut call, Call::read_output_attribute),
        Api::GetTitle => message.serve(&mut call, Call::get_title),
        Api::SetTitle => message.serve(&mut call, Call::set_title),
        Api::ConnectCtrl => message.serve(&mut call, Call::connect_ctrl),
        Api::GenerateCtrlEvent => message.serve(&mut call, Call::generate_ctrl_event),
        Api::CreateScreenBuffer => message.serve(&mut call, Call::create_screen_buffer),
        Api::SetActiveScreenBuffer => message.serve(&mut call, Call::set_active_screen_buffer),
        // The server's own, over its consoles and their processes: the kernel serves them before
        // a console is looked at.
        Api::AllocConsole | Api::FreeConsole | Api::GetConsoleWindow => {
            Err(STATUS_ILLEGAL_FUNCTION)
        }
    };
    match answer {
        Ok(()) => STATUS_SUCCESS,
        Err(status) => status,
    }
}

/// A call's data words, as long as the call names them.
struct Exchange<'a, W> {
    data: &'a mut [W; DATA_WORDS],
    length: usize,
}

impl<W: Word> Exchange<'_, W> {
    /// The message decoded from the data, served by `serve` for `call` and written back as left
    /// (on a refusal too: a read refused STATUS_PENDING answers its count of 0);
    /// STATUS_INVALID_PARAMETER, nothing served, when the data is shorter than the message.
    fn serve<C, M: Message<Word = W>>(
        self,
        call: &mut C,
        serve: impl FnOnce(&mut C, &mut M) -> Result<(), u32>,
    ) -> Result<(), u32> {
        let size = core::mem::size_of::<M>();
        if self.length < size {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let bytes = &mut self.data.as_bytes_mut()[..size];
        let mut message = M::zeroed();
        message.as_bytes_mut().copy_from_slice(bytes);
        let answer = serve(call, &mut message);
        bytes.copy_from_slice(message.as_bytes());
        answer
    }
}

/// A character as the console's code page holds it: its OEM byte, best fit, else `?`.
pub(super) fn oem_byte(unit: u16) -> u8 {
    codepage::encode_unit(CodePage::Oem, unit, true).unwrap_or(b'?')
}

/// Characters to the client's `buffer`, a piece at a time: UTF-16 units, or (not `unicode`)
/// code-page bytes.
pub(super) fn put_text(
    client: &mut impl Client,
    buffer: usize,
    text: &[u16],
    unicode: bool,
) -> Result<(), u32> {
    const PIECE: usize = 128;
    let width = if unicode { 2 } else { 1 };
    for (index, piece) in text.chunks(PIECE).enumerate() {
        let mut bytes = [0u8; 2 * PIECE];
        for (at, &unit) in piece.iter().enumerate() {
            if unicode {
                bytes[2 * at..2 * at + 2].copy_from_slice(&unit.to_le_bytes());
            } else {
                bytes[at] = oem_byte(unit);
            }
        }
        client.write(
            buffer.wrapping_add(index * PIECE * width),
            &bytes[..piece.len() * width],
        )?;
    }
    Ok(())
}

/// `count` characters (UTF-16 units, or code-page bytes) from the client's `buffer` into `into`,
/// as many as it has room for.
pub(super) fn get_text(
    client: &mut impl Client,
    buffer: usize,
    count: usize,
    unicode: bool,
    into: &mut [u16],
) -> Result<usize, u32> {
    const PIECE: usize = 128;
    let count = count.min(into.len());
    let width = if unicode { 2 } else { 1 };
    let mut done = 0;
    while done < count {
        let take = (count - done).min(PIECE);
        let mut bytes = [0u8; 2 * PIECE];
        client.read(
            buffer.wrapping_add(done * width),
            &mut bytes[..take * width],
        )?;
        for (at, unit) in into[done..done + take].iter_mut().enumerate() {
            *unit = if unicode {
                u16::from_le_bytes([bytes[2 * at], bytes[2 * at + 1]])
            } else {
                codepage::decode_byte(CodePage::Oem, bytes[at])
            };
        }
        done += take;
    }
    Ok(count)
}

/// One call being served: the console, the caller's handles, and the client. Each API is a method
/// over its message, answering in place.
pub(super) struct Call<'a, C> {
    pub(super) console: &'a mut Console,
    pub(super) handles: &'a mut Handles,
    pub(super) client: &'a mut C,
}

impl<C: Client> Call<'_, C> {
    /// What the handle names; STATUS_INVALID_HANDLE when it names nothing.
    pub(super) fn kind(&self, handle: impl Word) -> Result<Kind, u32> {
        self.handles
            .kind(handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)
    }

    /// The screen buffer the handle names; STATUS_INVALID_HANDLE for none (an input handle, a made
    /// buffer gone).
    pub(super) fn screen(&mut self, handle: impl Word) -> Result<&mut ScreenBuffer, u32> {
        let id = self
            .handles
            .buffer(handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)?;
        self.console.buffer(id).ok_or(STATUS_INVALID_HANDLE)
    }

    /// STATUS_INVALID_HANDLE unless the handle names the input buffer.
    pub(super) fn input(&self, handle: impl Word) -> Result<(), u32> {
        match self.kind(handle) {
            Ok(Kind::Input) => Ok(()),
            _ => Err(STATUS_INVALID_HANDLE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::testkit::*;
    use crate::status::STATUS_PENDING;

    #[test]
    fn modes_code_pages_and_reads() {
        let mut server = Server::new();
        assert_eq!(server.call(Api::GetMode, &[3]).1[1], 0xE7);
        assert_eq!(server.call(Api::GetMode, &[7]).1[1], 0x3);
        assert_eq!(server.call(Api::GetMode, &[0xF]).0, STATUS_INVALID_HANDLE);
        assert_eq!(server.call(Api::GetCp, &[0]).1[1], 437);
        assert_eq!(server.call(Api::GetCp, &[1]).1[1], 437);
        assert_eq!(
            server.call(Api::ReadConsole, &[3, 0x40_0000, 8, 0xCC, 1]).0,
            STATUS_PENDING,
            "nothing typed: the read waits"
        );
        assert_eq!(
            server.call(Api::ReadConsole, &[3, 0x40_0000, 0, 0xCC, 1]),
            (0, [3, 0x40_0000, 0, 0, 1, 0, 0, 0, 0]),
            "no room: nothing, at once"
        );
        assert_eq!(
            server.call(Api::ReadConsole, &[7, 0x40_0000, 8, 0, 1]).0,
            STATUS_INVALID_HANDLE
        );
        assert_eq!(server.call(Api::FlushInputBuffer, &[3]).0, 0);
        assert_eq!(
            server.call(Api::FlushInputBuffer, &[7]).0,
            STATUS_INVALID_HANDLE
        );
        assert_eq!(
            server.call(Api::VerifyIoHandle, &[0xB]),
            (0, [0xB, 1, 0, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(
            server.call(Api::VerifyIoHandle, &[0xF]),
            (0, [0xF, 0, 0, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(server.call(0x0002_0063u32, &[7]).0, STATUS_ILLEGAL_FUNCTION);
        assert_eq!(
            serve(
                &mut server.console,
                &mut server.handles,
                &mut server.client,
                Api::GetMode.into(),
                &mut [7usize, 0, 0, 0, 0, 0, 0, 0, 0],
                core::mem::size_of::<usize>(),
            ),
            STATUS_INVALID_PARAMETER
        );
    }
}
