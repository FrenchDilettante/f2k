//! The input buffer's APIs: line-mode and raw reads, and input records read and written.

use super::api::{self, Word};
use super::input::{InputRecord, INPUT_RECORD_BYTES, KEY_EVENT};
use super::server::{oem_byte, put_text, Call, Client};
use super::state::{ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT};
use super::Console;
use crate::codepage::{self, CodePage};
use crate::status::{STATUS_ALERTED, STATUS_PENDING};

/// The Enter's echo of a line-mode read's line: the line as edited, shown again from its first
/// cell, then CR LF, in one write to the screen. Through the client, so a read on a standard handle
/// logs the line on the serial line too, unless the console is redirected (a capture's file never
/// holds the echo). The edits before it reach the screen alone ([`Line::key`](super::Line::key)).
fn echo(console: &mut Console, client: &mut impl Client, logged: bool) {
    let logged = logged && !console.redirected;
    let Console { screen, line, .. } = console;
    line.echo_entered(screen, |screen, bytes| {
        client.print(Some(screen), bytes, logged)
    });
}

/// A line-mode read: the line built from the input buffer's keydowns (each as often as it repeats,
/// edited as [`line`](super::line) has it, other records dropped) up to the Enter's, which ends it
/// with CR LF (the records after it stay); echoed and recorded in the program's history when the
/// mode echoes. Then up to `count` characters to the client, the rest kept for the next read;
/// STATUS_PENDING while the line has no Enter (what was typed kept for the next read).
fn read_line(
    console: &mut Console,
    client: &mut impl Client,
    buffer: usize,
    count: usize,
    unicode: bool,
    logged: bool,
) -> Result<usize, u32> {
    let echoing = console.input_mode & ENABLE_ECHO_INPUT != 0;
    let Console {
        screen,
        input,
        line,
        histories,
        ..
    } = &mut *console;
    let entered = !line.is_complete();
    if entered && !line.is_begun() {
        line.begin(screen.cursor(), Some(histories.claim(client.program())));
    }
    while !line.is_complete() {
        let Some(record) = input.pop() else {
            return Err(STATUS_PENDING);
        };
        if !record.is_key_down() {
            continue;
        }
        for _ in 0..record.key.repeat_count.max(1) {
            let echo = if echoing { Some(&mut *screen) } else { None };
            if line.key(&record.key, histories, echo) {
                break;
            }
        }
    }
    if echoing && entered {
        echo(console, client, logged);
    }
    let line = &mut console.line;
    let pending = line.pending();
    let taken = pending.len().min(count);
    put_text(client, buffer, &pending[..taken], unicode)?;
    line.consume(taken);
    Ok(taken)
}

/// The most characters a raw read answers at once.
const RAW_UNITS: usize = 128;

/// A raw read (no line input): the first keydown carrying a character, the records before it
/// dropped; STATUS_PENDING (every record dropped) when there is none. With room, the following
/// keydowns' characters, other records dropped, until the input buffer is empty or the room used.
/// As Windows 2000's capture shows (xyz and Enter queued: 4 characters, x, a NUL, y, z): the first
/// character, a NUL, the following ones; the count leaves out the NUL, so the last one is past it.
fn read_raw(
    console: &mut Console,
    client: &mut impl Client,
    buffer: usize,
    count: usize,
    unicode: bool,
) -> Result<usize, u32> {
    let mut first = None;
    let mut repeats = 0;
    while first.is_none() {
        let record = console.input.pop().ok_or(STATUS_PENDING)?;
        if record.is_key_down() && record.key.char != 0 {
            first = Some(record.key.char);
            repeats = record.key.repeat_count.max(1) - 1;
        }
    }
    let first = first.unwrap_or_default();
    // The first character, the NUL after it, then the following ones.
    let mut text = [0u16; RAW_UNITS + 1];
    text[0] = first;
    let room = (count - 1).min(RAW_UNITS - 1);
    let mut following = 0;
    for _ in 0..repeats {
        if following < room {
            text[2 + following] = first;
            following += 1;
        }
    }
    while following < room {
        let Some(record) = console.input.pop() else {
            break;
        };
        if record.is_key_down() && record.key.char != 0 {
            for _ in 0..record.key.repeat_count.max(1) {
                if following < room {
                    text[2 + following] = record.key.char;
                    following += 1;
                }
            }
        }
    }
    let answered = 1 + following;
    put_text(client, buffer, &text[..answered], unicode)?;
    Ok(answered)
}

impl<C: Client> Call<'_, C> {
    pub(super) fn read_console<W: Word>(
        &mut self,
        message: &mut api::ReadConsole<W>,
    ) -> Result<(), u32> {
        self.input(message.handle)?;
        let (buffer, count) = (message.buffer.get(), message.count.get());
        let unicode = message.unicode.is_set();
        let read = if count == 0 {
            0
        } else if self.console.input_mode & ENABLE_LINE_INPUT != 0 {
            let console = &mut *self.console;
            if core::mem::take(&mut console.line_read_aborted) {
                message.read = W::from_usize(0);
                return Err(STATUS_ALERTED);
            }
            let logged = self.handles.logged(message.handle.dword());
            let read = read_line(console, self.client, buffer, count, unicode, logged);
            console.line_read_waiting = read == Err(STATUS_PENDING);
            read?
        } else {
            read_raw(self.console, self.client, buffer, count, unicode)?
        };
        message.read = W::from_usize(read);
        Ok(())
    }

    pub(super) fn flush_input_buffer<W: Word>(
        &mut self,
        message: &mut api::FlushInputBuffer<W>,
    ) -> Result<(), u32> {
        self.input(message.handle)?;
        self.console.input.flush();
        Ok(())
    }

    pub(super) fn get_input_count<W: Word>(
        &mut self,
        message: &mut api::GetInputCount<W>,
    ) -> Result<(), u32> {
        self.input(message.handle)?;
        message.count = W::from_usize(self.console.input.count());
        Ok(())
    }

    pub(super) fn peek_input<W: Word>(
        &mut self,
        message: &mut api::PeekInput<W>,
    ) -> Result<(), u32> {
        self.copy_input(&mut message.0, false)
    }

    pub(super) fn read_input<W: Word>(
        &mut self,
        message: &mut api::ReadInput<W>,
    ) -> Result<(), u32> {
        self.copy_input(&mut message.0, true)
    }

    /// PeekConsoleInput, and ReadConsoleInput (`remove`: the records copied are taken out,
    /// STATUS_PENDING while the buffer is empty).
    pub(super) fn copy_input<W: Word>(
        &mut self,
        message: &mut api::InputRecords<W>,
        remove: bool,
    ) -> Result<(), u32> {
        self.input(message.handle)?;
        let unicode = message.unicode.is_set();
        let input = &mut self.console.input;
        if remove && message.length.is_set() && input.count() == 0 {
            message.count = W::default();
            return Err(STATUS_PENDING);
        }
        // Copied before any is removed: a buffer refusing one leaves the input buffer as it was.
        let copied = message.length.get().min(input.count());
        for index in 0..copied {
            let Some(record) = input.get(index) else {
                break;
            };
            let mut bytes = record.bytes();
            if !unicode && record.event_type == KEY_EVENT {
                // An A call's AsciiChar: the character in the console's code page.
                bytes[14..16].copy_from_slice(&[oem_byte(record.key.char), 0]);
            }
            let at = message
                .records
                .get()
                .wrapping_add(index * INPUT_RECORD_BYTES);
            self.client.write(at, &bytes)?;
        }
        if remove {
            input.remove(copied);
        }
        message.count = W::from_usize(copied);
        Ok(())
    }

    pub(super) fn write_input<W: Word>(
        &mut self,
        message: &mut api::WriteInput<W>,
    ) -> Result<(), u32> {
        let message = &mut message.0;
        self.input(message.handle)?;
        let unicode = message.unicode.is_set();
        let mut written = 0;
        while written < message.length.get() {
            let mut bytes = [0u8; INPUT_RECORD_BYTES];
            let at = message
                .records
                .get()
                .wrapping_add(written * INPUT_RECORD_BYTES);
            self.client.read(at, &mut bytes)?;
            let mut record = InputRecord::from_bytes(&bytes);
            if !unicode && record.event_type == KEY_EVENT {
                // An A call's AsciiChar, in the console's code page.
                record.key.char = codepage::decode_byte(CodePage::Oem, bytes[14]);
            }
            if !self.console.input.push(record) {
                break;
            }
            written += 1;
        }
        message.count = W::from_usize(written);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::console::input::{self, KeyEventRecord};
    use crate::console::screen::ScreenBuffer;
    use crate::console::testkit::*;
    use crate::console::{Api, Handles, CTRL_C_EVENT};
    use crate::status::STATUS_INVALID_HANDLE;
    use crate::testing::wide;

    impl Server {
        /// The INPUT_RECORDs at BASE + `at`, `count` of them.
        fn records(&self, at: usize, count: usize) -> Vec<[u8; INPUT_RECORD_BYTES]> {
            self.client.memory[at..at + count * INPUT_RECORD_BYTES]
                .chunks_exact(INPUT_RECORD_BYTES)
                .map(|chunk| chunk.try_into().unwrap())
                .collect()
        }
    }

    /// The count, a peek that leaves the records, a read that takes them, and a flush, on input
    /// handles only.
    #[test]
    fn the_input_apis_serve_the_input_buffer() {
        let mut server = Server::new();
        assert_eq!(
            server.call(Api::GetInputCount, &[3, 0xCC]),
            (0, [3, 0, 0, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(
            server.call(Api::ReadInput, &[3, BASE, 4, 0xCC]),
            (STATUS_PENDING, [3, BASE, 4, 0, 0, 0, 0, 0, 0]),
            "an empty buffer: none, and the read waits"
        );
        assert_eq!(
            server.call(Api::PeekInput, &[3, BASE, 4, 0xCC]),
            (0, [3, BASE, 4, 0, 0, 0, 0, 0, 0]),
            "a peek never waits"
        );
        // a, b, c: down and up each.
        server.keys(&[0x1E, 0x9E, 0x30, 0xB0, 0x2E, 0xAE]);
        assert_eq!(server.call(Api::GetInputCount, &[3, 0]).1[1], 6);
        let (status, data) = server.call(Api::PeekInput, &[3, BASE, 2, 0]);
        assert_eq!((status, data[3]), (0, 2));
        let first = server.console.input.get(0).unwrap().bytes();
        assert_eq!(server.records(0, 2)[0], first);
        assert_eq!(
            &first[..16],
            &[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0x41, 0, 0x1E, 0, b'a', 0]
        );
        assert_eq!(
            server.call(Api::GetInputCount, &[3, 0]).1[1],
            6,
            "a peek takes none"
        );
        let (status, data) = server.call(Api::ReadInput, &[3, BASE + 0x100, 3, 0]);
        assert_eq!((status, data[3]), (0, 3));
        assert_eq!(server.records(0x100, 1)[0], first);
        assert_eq!(server.call(Api::GetInputCount, &[3, 0]).1[1], 3);
        assert_eq!(
            server.console.input.get(0).unwrap().key.virtual_key_code,
            u16::from(b'B'),
            "b's keyup is next"
        );
        assert_eq!(
            server.call(Api::ReadInput, &[3, BASE, 10, 0]).1[3],
            3,
            "what is there"
        );
        assert_eq!(server.call(Api::GetInputCount, &[3, 0]).1[1], 0);
        server.keys(&[0x1E, 0x9E]);
        assert_eq!(server.status(Api::FlushInputBuffer, &[3]), 0);
        assert_eq!(server.call(Api::GetInputCount, &[3, 0]).1[1], 0, "flushed");
        for api in [
            Api::GetInputCount,
            Api::PeekInput,
            Api::ReadInput,
            Api::FlushInputBuffer,
        ] {
            for handle in [7, 0xB, 0xF] {
                assert_eq!(
                    server.status(api, &[handle, BASE, 1, 0]),
                    STATUS_INVALID_HANDLE,
                    "{api:?} {handle:#x}"
                );
            }
        }
    }

    /// A buffer the client cannot name or write fails the call and leaves every record waiting.
    #[test]
    fn a_refused_buffer_takes_nothing() {
        let mut server = Server::new();
        server.keys(&[0x1E, 0x9E]);
        assert_eq!(
            server.status(Api::ReadInput, &[3, 0x8000_0000, 2, 0]),
            0xC000_0005
        );
        assert_eq!(
            server.status(Api::ReadInput, &[3, 0x1000, 2, 0]),
            0xC000_00E8
        );
        assert_eq!(
            server.status(
                Api::ReadInput,
                &[3, BASE + MEMORY - INPUT_RECORD_BYTES, 2, 0]
            ),
            0xC000_0005,
            "the second record falls outside"
        );
        assert_eq!(server.console.input.count(), 2);
        assert_eq!(server.call(Api::ReadInput, &[3, 0x8000_0000, 0, 0]).1[3], 0);
    }

    /// A key's keydown and keyup records carrying `char`.
    fn press(vk: u16, scan: u16, char: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        for down in [1u32, 0] {
            let record = InputRecord::key(KeyEventRecord {
                key_down: down,
                repeat_count: 1,
                virtual_key_code: vk,
                virtual_scan_code: scan,
                char,
                control_key_state: 0,
            });
            bytes.extend(record.bytes());
        }
        bytes
    }

    /// Line-mode reads over queued input, echo off, as Windows 2000's capture shows: a line and its
    /// CR LF, the Enter's keyup left; a short buffer gets the rest on the next read, before any new
    /// input.
    #[test]
    fn a_line_mode_read_takes_a_line() {
        for unicode in [true, false] {
            let mut server = Server::new();
            assert_eq!(server.status(Api::SetMode, &[3, 0x3]), 0);
            assert_eq!(server.queue("dir abc\r", unicode), 16);
            assert_eq!(server.events(), 16);
            assert_eq!(server.read(64, unicode), (0, wide("dir abc\r\n")));
            assert_eq!(server.events(), 1, "the Enter's keyup");
            assert_eq!(server.status(Api::FlushInputBuffer, &[3]), 0);
            assert_eq!(server.queue("abcdefgh\r", unicode), 18);
            assert_eq!(server.read(4, unicode), (0, wide("abcd")));
            assert_eq!(server.queue("zz\r", unicode), 6);
            assert_eq!(server.read(64, unicode), (0, wide("efgh\r\n")));
            assert_eq!(server.events(), 7);
            assert_eq!(server.read(64, unicode), (0, wide("zz\r\n")));
            assert_eq!(server.console.screen.cursor(), (0, 0), "nothing echoed");
        }
    }

    /// A line without its Enter waits, what was typed kept; a backspace takes back a character;
    /// with echo on, the keys show on the screen as they are taken.
    #[test]
    fn a_line_waits_for_its_enter_and_echoes() {
        let mut server = Server::new();
        assert_eq!(server.queue("ab", true), 4);
        assert_eq!(server.read(64, true).0, STATUS_PENDING);
        assert_eq!(server.events(), 0);
        assert_eq!(server.console.line().pending(), &wide("ab")[..]);
        assert!(!server.console.line().is_complete());
        assert_eq!(
            &server.console.screen.row_text(0)[..3],
            b"ab ",
            "echoed (a fresh console echoes)"
        );
        server.poke(0x400, &press(0x08, 0x0E, 0x08));
        assert_eq!(
            server.call(Api::WriteInput, &[3, BASE + 0x400, 2, 0, 1]).1[3],
            2
        );
        server.queue("c\r", true);
        assert_eq!(server.read(64, true), (0, wide("ac\r\n")));
        assert_eq!(&server.console.screen.row_text(0)[..3], b"ac ");
        assert_eq!(
            server.console.screen.cursor(),
            (1, 0),
            "the Enter echoed as CR LF"
        );
    }

    /// A control key ends a waiting line-mode read: its next ask is answered STATUS_ALERTED with
    /// no characters, its line dropped and its echo left, no ^C shown; the input-wait event shows
    /// input until then. With no read waiting, a control key ends nothing.
    #[test]
    fn a_control_key_ends_the_waiting_line_read() {
        // Each key's bytes up to its event's, the Ctrl key's alone before them.
        for (keys, split) in [(&CTRL_C_KEYS[..], 2), (&CTRL_BREAK_KEYS[..], 5)] {
            for unicode in [true, false] {
                let mut server = Server::new();
                assert_eq!(server.queue("abc", unicode), 6);
                assert_eq!(server.read(64, unicode).0, STATUS_PENDING);
                assert_eq!(server.control_keys(&keys[..1]), []);
                assert_eq!(server.read(64, unicode).0, STATUS_PENDING, "the Ctrl key");
                assert!(!server.console.input_waiting());
                assert_eq!(server.control_keys(&keys[..split]).len(), 1);
                assert!(server.console.input_waiting(), "the reader asks again");
                assert_eq!(server.console.line().pending(), &[]);
                assert_eq!(
                    server.console.input.count(),
                    0,
                    "the Ctrl key's second keydown"
                );
                let (status, data) = server.call(
                    Api::ReadConsole,
                    &[3, BASE + 0xC00, 64, 0xCC, usize::from(unicode)],
                );
                assert_eq!((status, data[3]), (STATUS_ALERTED, 0));
                assert!(!server.console.input_waiting());
                assert_eq!(&server.console.screen.row_text(0)[..4], b"abc ");
                assert_eq!(server.console.screen.cursor(), (0, 3));
                // The next read starts a line of its own.
                server.control_keys(&keys[split..]);
                server.status(Api::FlushInputBuffer, &[3]);
                server.queue("d\r", unicode);
                assert_eq!(server.read(64, unicode), (0, wide("d\r\n")));
            }
        }
        let mut server = Server::new();
        assert_eq!(server.control_keys(&CTRL_C_KEYS), [CTRL_C_EVENT]);
        server.queue("e\r", true);
        assert_eq!(server.read(64, true), (0, wide("e\r\n")));
    }

    /// A raw read, as Windows 2000's capture shows: the first character, a NUL, the following ones,
    /// counted without the last; a one-character read leaves the rest.
    #[test]
    fn a_raw_read_takes_what_was_typed() {
        for unicode in [true, false] {
            let mut server = Server::new();
            assert_eq!(server.status(Api::SetMode, &[3, 0x1]), 0);
            assert_eq!(server.read(64, unicode).0, STATUS_PENDING, "nothing typed");
            assert_eq!(server.queue("xyz\r", unicode), 8);
            assert_eq!(
                server.read(64, unicode),
                (0, std::vec![0x78, 0, 0x79, 0x7A])
            );
            assert_eq!(server.events(), 0);
            server.queue("pq", unicode);
            assert_eq!(server.read(1, unicode), (0, wide("p")));
            assert_eq!(server.events(), 3);
            assert_eq!(
                server.read(2, unicode),
                (0, wide("q")),
                "q, its NUL: one counted"
            );
            assert_eq!(server.events(), 0, "q's keyup taken, the room unused");
        }
    }

    /// WRITE_INPUT keeps the records as written (an A call's character converted from the
    /// console's code page), as many as fit; an A peek converts back.
    #[test]
    fn written_input_records_are_kept_as_written() {
        let mut server = Server::new();
        let record = InputRecord::key(KeyEventRecord {
            key_down: 1,
            repeat_count: 1,
            virtual_key_code: 0x45,
            virtual_scan_code: 0x12,
            char: 0x82,
            control_key_state: 0x10,
        });
        server.poke(0, &record.bytes());
        server.poke(INPUT_RECORD_BYTES, &record.bytes());
        assert_eq!(server.call(Api::WriteInput, &[3, BASE, 2, 0, 0]).1[3], 2);
        assert_eq!(
            server.console.input.get(0).unwrap().key.char,
            0xE9,
            "e acute"
        );
        assert_eq!(
            server.console.input.get(1),
            server.console.input.get(0),
            "no folding"
        );
        assert_eq!(
            server.call(Api::PeekInput, &[3, BASE + 0x100, 1, 0, 0]).1[3],
            1
        );
        assert_eq!(&server.client.memory[0x100 + 14..0x100 + 16], &[0x82, 0]);
        assert_eq!(
            server.call(Api::PeekInput, &[3, BASE + 0x100, 1, 0, 1]).1[3],
            1
        );
        assert_eq!(&server.client.memory[0x100 + 14..0x100 + 16], &[0xE9, 0]);
        // A full buffer takes what fits.
        for _ in 0..input::INPUT_BUFFER_RECORDS {
            server.call(Api::WriteInput, &[3, BASE, 1, 0, 1]);
        }
        assert_eq!(server.events(), input::INPUT_BUFFER_RECORDS);
        assert_eq!(
            server.call(Api::WriteInput, &[3, BASE, 1, 0xCC, 1]),
            (0, [3, BASE, 1, 0, 1, 0, 0, 0, 0])
        );
        assert_eq!(
            server.status(Api::WriteInput, &[7, BASE, 1, 0, 1]),
            STATUS_INVALID_HANDLE
        );
        assert_eq!(server.status(Api::FlushInputBuffer, &[3]), 0);
        assert_eq!(
            server.status(Api::WriteInput, &[3, 0x8000_0000, 1, 0, 1]),
            0xC000_0005
        );
    }

    /// A client that is a named program, and keeps what reaches the serial line.
    struct Program {
        kept: Kept,
        name: &'static [u8],
        logged: Vec<u8>,
    }

    impl Client for Program {
        fn show(
            &mut self,
            screen: Option<&mut ScreenBuffer>,
            buffer: usize,
            count: usize,
            logged: bool,
        ) -> Result<(), u32> {
            self.kept.show(screen, buffer, count, logged)
        }

        fn print(&mut self, screen: Option<&mut ScreenBuffer>, bytes: &[u8], logged: bool) {
            if logged {
                self.logged.extend_from_slice(bytes);
            }
            if let Some(screen) = screen {
                screen.render(bytes);
            }
        }

        fn read(&mut self, buffer: usize, into: &mut [u8]) -> Result<(), u32> {
            self.kept.read(buffer, into)
        }

        fn write(&mut self, buffer: usize, bytes: &[u8]) -> Result<(), u32> {
            self.kept.write(buffer, bytes)
        }

        fn input_wait_handle(&mut self) -> Result<u32, u32> {
            self.kept.input_wait_handle()
        }

        fn program(&self) -> &[u8] {
            self.name
        }
    }

    /// The server's state and a named program as its client.
    type Programs = Server<Program>;

    impl Programs {
        /// Queue the keys `presses` on `handle`, then read up to `count` characters from it: the
        /// text read (none while the read waits).
        fn read(&mut self, handle: usize, presses: &[Vec<u8>], count: usize) -> Option<String> {
            let bytes: Vec<u8> = presses.concat();
            self.client.kept.memory[0x400..0x400 + bytes.len()].copy_from_slice(&bytes);
            let records = bytes.len() / INPUT_RECORD_BYTES;
            let (status, data) = self.call(Api::WriteInput, &[handle, BASE + 0x400, records, 0, 1]);
            assert_eq!((status, data[3]), (0, records));
            let (status, data) = self.call(Api::ReadConsole, &[handle, BASE + 0xC00, count, 0, 1]);
            (status == 0).then(|| {
                let memory = &self.client.kept.memory[0xC00..];
                let units: Vec<u16> = (0..data[3])
                    .map(|at| u16::from_le_bytes([memory[2 * at], memory[2 * at + 1]]))
                    .collect();
                String::from_utf16(&units).unwrap()
            })
        }
    }

    /// Letters typed, one key each.
    fn typed(text: &str) -> Vec<Vec<u8>> {
        text.bytes()
            .map(|letter| {
                press(
                    u16::from(letter - 32),
                    SCAN_LETTERS[usize::from(letter - b'a')],
                    u16::from(letter),
                )
            })
            .collect()
    }

    /// Line-mode reads through the line editor: keys edit the line; the history is the calling
    /// program's; on a standard handle the Enter's echo logs the line once, however many reads
    /// take it.
    #[test]
    fn a_line_mode_read_edits_and_recalls_by_program() {
        let enter = || press(0x0D, 0x1C, 0x0D);
        let up = || press(0x26, 0x48, 0);
        let home = || press(0x24, 0x47, 0);
        let mut programs = Programs {
            console: fresh(),
            handles: Handles::standard(),
            client: Program {
                kept: Kept::default(),
                name: b"one",
                logged: Vec::new(),
            },
        };
        let mut keys = typed("bc");
        keys.extend([home(), typed("a").remove(0), enter()]);
        assert_eq!(programs.read(3, &keys, 64).as_deref(), Some("abc\r\n"));
        assert_eq!(programs.client.logged, b"abc\r\n");
        let conin = programs
            .call(Api::OpenConsole, &[0, 0xC000_0000, 0, 3, 0])
            .1[4];
        assert_eq!(
            programs.read(conin, &[up(), enter()], 64).as_deref(),
            Some("abc\r\n")
        );
        assert_eq!(
            programs.client.logged, b"abc\r\n",
            "a handle opened by name shows on the screen alone"
        );
        assert_eq!(programs.console.screen.row_text(1)[..4], *b"abc ");
        programs.client.name = b"two";
        assert_eq!(
            programs.read(3, &[up(), enter()], 64).as_deref(),
            Some("\r\n")
        );
        programs.client.name = b"ONE";
        assert_eq!(programs.read(3, &[up(), enter()], 2).as_deref(), Some("ab"));
        assert_eq!(programs.read(3, &[], 64).as_deref(), Some("c\r\n"));
        assert_eq!(programs.client.logged, b"abc\r\n\r\nabc\r\n", "echoed once");
        assert_eq!(programs.read(3, &typed("x"), 64), None, "no Enter yet");
        assert_eq!(
            programs
                .read(3, &[home(), typed("y").remove(0), enter()], 64)
                .as_deref(),
            Some("yx\r\n")
        );
        programs.console.redirect();
        let logged = programs.client.logged.len();
        let row = programs.console.screen.cursor().0;
        assert_eq!(
            programs
                .read(3, &[typed("z").remove(0), enter()], 64)
                .as_deref(),
            Some("z\r\n")
        );
        assert_eq!(
            (
                programs.client.logged.len(),
                programs.console.screen.row_text(row)[0]
            ),
            (logged, b'z'),
            "redirected: the echo on the screen alone"
        );
    }
}
