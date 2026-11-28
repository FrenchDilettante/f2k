//! The console tests' server: a fresh console, a client over test memory, and the calls.

use std::boxed::Box;
use std::vec::Vec;

use super::input::{Append, InputRecord, KeyEventRecord, INPUT_RECORD_BYTES};
use super::screen::{ScreenBuffer, HEIGHT, WIDTH};
use super::{serve, Api, Client, Console, Handles, DATA_WORDS};
use crate::testing::wide;

/// A fresh console on the heap, copied from one in the image: a test thread's stack cannot hold
/// a few as values pass.
pub(super) fn fresh() -> Box<Console> {
    static FRESH: Console = Console::new();
    copied(&FRESH)
}

/// A copy of `console` on the heap, as [`fresh`] makes one.
pub(super) fn copied(console: &Console) -> Box<Console> {
    let mut copy = Box::<Console>::new_uninit();
    // SAFETY: a bitwise copy of a console (plain data, owning nothing, so the copy is a clone
    // of it), into the box's room for one.
    unsafe {
        core::ptr::copy_nonoverlapping(console, copy.as_mut_ptr(), 1);
        copy.assume_init()
    }
}

/// The grid's size, as COORD values.
pub(super) const W: i16 = WIDTH as i16;

pub(super) const H: i16 = HEIGHT as i16;

/// The client's memory: `MEMORY` bytes from `BASE`. An address at or above 0x8000_0000 is
/// refused as the kernel's probe refuses it, 0x1000 as an unmapped page.
pub(super) const BASE: usize = 0x40_0000;

pub(super) const MEMORY: usize = 0x1000;

/// A client that keeps what it shows.
pub(super) struct Kept {
    pub(super) memory: Vec<u8>,
    pub(super) shown: Vec<(usize, usize)>,
}

impl Default for Kept {
    fn default() -> Self {
        Kept {
            memory: std::vec![0; MEMORY],
            shown: Vec::new(),
        }
    }
}

impl Kept {
    fn range(&self, buffer: usize, count: usize) -> Result<core::ops::Range<usize>, u32> {
        match buffer {
            0x8000_0000.. => Err(crate::status::STATUS_ACCESS_VIOLATION),
            0x1000 => Err(0xC000_00E8),
            _ if buffer >= BASE && buffer + count <= BASE + MEMORY => {
                Ok(buffer - BASE..buffer - BASE + count)
            }
            _ => Err(crate::status::STATUS_ACCESS_VIOLATION),
        }
    }
}

impl Client for Kept {
    fn show(
        &mut self,
        screen: Option<&mut ScreenBuffer>,
        buffer: usize,
        count: usize,
        _logged: bool,
    ) -> Result<(), u32> {
        let range = self.range(buffer, count)?;
        self.shown.push((buffer, count));
        if let Some(screen) = screen {
            screen.render(&self.memory[range]);
        }
        Ok(())
    }

    fn read(&mut self, buffer: usize, into: &mut [u8]) -> Result<(), u32> {
        let range = self.range(buffer, into.len())?;
        into.copy_from_slice(&self.memory[range]);
        Ok(())
    }

    fn write(&mut self, buffer: usize, bytes: &[u8]) -> Result<(), u32> {
        let range = self.range(buffer, bytes.len())?;
        self.memory[range].copy_from_slice(bytes);
        Ok(())
    }

    fn input_wait_handle(&mut self) -> Result<u32, u32> {
        Ok(WAIT_HANDLE)
    }
}

/// The handle the test client hands out for the input-wait event.
pub(super) const WAIT_HANDLE: u32 = 0x44;

/// The server's state and a client: the test client, or a named program ([`Programs`]).
pub(super) struct Server<C = Kept> {
    pub(super) console: Box<Console>,
    pub(super) handles: Handles,
    pub(super) client: C,
}

impl Server {
    pub(super) fn new() -> Self {
        Server {
            console: fresh(),
            handles: Handles::standard(),
            client: Kept::default(),
        }
    }
}

impl<C: Client> Server<C> {
    /// The call's status and data words, sent `data` then zeros, the whole message area long.
    pub(super) fn call(
        &mut self,
        api: impl Into<u32>,
        data: &[usize],
    ) -> (u32, [usize; DATA_WORDS]) {
        let mut words = [0; DATA_WORDS];
        words[..data.len()].copy_from_slice(data);
        let status = serve(
            &mut self.console,
            &mut self.handles,
            &mut self.client,
            api.into(),
            &mut words,
            DATA_WORDS * core::mem::size_of::<usize>(),
        );
        (status, words)
    }
}

impl Server {
    /// The status alone.
    pub(super) fn status(&mut self, api: impl Into<u32>, data: &[usize]) -> u32 {
        self.call(api, data).0
    }

    /// Put `bytes` in the client's memory at BASE + `at`.
    pub(super) fn poke(&mut self, at: usize, bytes: &[u8]) {
        self.client.memory[at..at + bytes.len()].copy_from_slice(bytes);
    }
}

impl Server {
    /// Put `text` in the client's memory at BASE + `at` as UTF-16 units.
    pub(super) fn poke_wide(&mut self, at: usize, text: &str) {
        let bytes: Vec<u8> = wide(text)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        self.poke(at, &bytes);
    }
}

impl Server {
    /// Feed keyboard bytes to the console; what became of each record they completed.
    pub(super) fn keys(&mut self, bytes: &[u8]) -> Vec<Append> {
        let mut outcomes = Vec::new();
        for &byte in bytes {
            self.console
                .key_byte(byte, &mut (), &mut |outcome, _| outcomes.push(outcome));
        }
        outcomes
    }
}

/// Set 1 scan codes of the letters, as the console fixture queues them.
pub(super) const SCAN_LETTERS: [u16; 26] = [
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
];

impl Server {
    /// Queue `text` through WRITE_INPUT (A when not `unicode`), a keydown and keyup per
    /// character as the console fixture's queue makes them; the count written.
    pub(super) fn queue(&mut self, text: &str, unicode: bool) -> usize {
        let mut bytes = Vec::new();
        for character in text.bytes() {
            let (vk, scan) = match character {
                b'a'..=b'z' => (
                    u16::from(character - 32),
                    SCAN_LETTERS[usize::from(character - b'a')],
                ),
                b' ' => (0x20, 0x39),
                _ => (0x0D, 0x1C),
            };
            for down in [1u32, 0] {
                let record = InputRecord::key(KeyEventRecord {
                    key_down: down,
                    repeat_count: 1,
                    virtual_key_code: vk,
                    virtual_scan_code: scan,
                    char: u16::from(character),
                    control_key_state: 0,
                });
                bytes.extend(record.bytes());
            }
        }
        self.poke(0x400, &bytes);
        let count = bytes.len() / INPUT_RECORD_BYTES;
        let (status, data) = self.call(
            Api::WriteInput,
            &[3, BASE + 0x400, count, 0xCC, usize::from(unicode)],
        );
        assert_eq!(status, 0);
        data[3]
    }

    /// READ_CONSOLE of `count` characters into BASE + 0xC00: the status, and the text read.
    pub(super) fn read(&mut self, count: usize, unicode: bool) -> (u32, Vec<u16>) {
        let (status, data) = self.call(
            Api::ReadConsole,
            &[3, BASE + 0xC00, count, 0xCC, usize::from(unicode)],
        );
        if status != 0 {
            return (status, Vec::new());
        }
        let read = data[3];
        let memory = &self.client.memory[0xC00..];
        let text = if unicode {
            (0..read)
                .map(|at| u16::from_le_bytes([memory[2 * at], memory[2 * at + 1]]))
                .collect()
        } else {
            memory[..read].iter().map(|&byte| u16::from(byte)).collect()
        };
        (status, text)
    }

    pub(super) fn events(&mut self) -> usize {
        self.call(Api::GetInputCount, &[3, 0]).1[1]
    }
}

/// The keyboard's bytes for Ctrl+C (Ctrl down, C down and up, Ctrl up) and Ctrl+Break (the
/// Break key's make and break come together, E0 46 E0 C6, as a keyboard sends Ctrl+Pause).
pub(super) const CTRL_C_KEYS: [u8; 4] = [0x1D, 0x2E, 0xAE, 0x9D];

pub(super) const CTRL_BREAK_KEYS: [u8; 6] = [0x1D, 0xE0, 0x46, 0xE0, 0xC6, 0x9D];

impl Server {
    /// Feed keyboard bytes to the console; the control events they raised.
    pub(super) fn control_keys(&mut self, bytes: &[u8]) -> Vec<u32> {
        bytes
            .iter()
            .filter_map(|&byte| self.console.key_byte(byte, &mut (), &mut |_, _| {}))
            .collect()
    }
}
