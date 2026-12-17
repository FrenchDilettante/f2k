//! The console's state: its modes, input buffer, line, screen buffers and title.

use super::input::{
    take_break,
    take_control_keys,
    Append,
    Filter,
    InputBuffer,
    KeyEventRecord,
    Lights,
    Producer,
};
use super::layout;
use super::line::{Histories, Line};
use super::screen::ScreenBuffer;
use super::{input, ConsoleScreenBufferInfo, Coord, SmallRect};
use crate::codepage::{self, CodePage};
use crate::status::STATUS_NO_MEMORY;

/// The console's code pages (input and output): the OEM one, 437, as a US Windows 2000 console's.
pub const CONSOLE_CP: u32 = 437;

/// The keyboard layout the console's producer walks: the one place to change it.
pub const LAYOUT: &layout::Layout = &layout::US;

/// The input mode's bits: processed, line-buffered and echoed input, and the three later systems
/// name ENABLE_INSERT_MODE, ENABLE_QUICK_EDIT_MODE and ENABLE_EXTENDED_FLAGS.
const ENABLE_PROCESSED_INPUT: u32 = 0x1;

pub(super) const ENABLE_LINE_INPUT: u32 = 0x2;

pub(super) const ENABLE_ECHO_INPUT: u32 = 0x4;

const INSERT_AND_QUICK_EDIT: u32 = 0x20 | 0x40;

const EXTENDED_FLAGS: u32 = 0x80;

/// A fresh console's modes, as Windows 2000's capture reports them: processed, line-buffered,
/// echoed input with the insert, quick-edit and extended-flags bits (0xE7); processed output that
/// wraps at the line's end (ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT).
pub const INPUT_MODE: u32 = 0xE7;

pub const OUTPUT_MODE: u32 = 0x1 | 0x2;

/// The control events (HandlerRoutine's dwCtrlType) a key or GenerateConsoleCtrlEvent raises.
pub const CTRL_C_EVENT: u32 = 0;

pub const CTRL_BREAK_EVENT: u32 = 1;

/// The control events the session's end sends each console process (see `user`): EWX_LOGOFF's and
/// every other action's. No program generates them.
pub const CTRL_LOGOFF_EVENT: u32 = 5;

pub const CTRL_SHUTDOWN_EVENT: u32 = 6;

/// The input buffer's filter for an input mode: processing input decides which control keys the
/// console takes.
pub(super) const fn filter_for(mode: u32) -> Filter {
    if mode & ENABLE_PROCESSED_INPUT != 0 {
        take_control_keys
    } else {
        take_break
    }
}

/// The most title characters the console keeps (a longer title its first ones).
pub const TITLE_UNITS: usize = 1024;

/// The console: its input buffer, the producer filling it, the input mode, the line a line-mode
/// read builds ([`line`](super::line)) and the command histories it recalls from, its screen
/// buffers and its title. Each mode is its buffer's, shared by every handle on it.
///
/// Of the console's own screen buffer and those CreateConsoleScreenBuffer makes ([`MadeBuffers`]),
/// one is active: the one the screen shows, CONOUT$ opens and a line read echoes to. It is always
/// in [`Console::screen`]: SetConsoleActiveScreenBuffer exchanges buffers' places, so whoever
/// shows the screen looks at that field alone.
#[derive(Debug, PartialEq, Eq)]
pub struct Console {
    /// The active screen buffer.
    pub screen: ScreenBuffer,
    /// The screen buffers made beside the console's own.
    made: MadeBuffers,
    pub input: InputBuffer,
    /// The keyboard's key-event producer, over [`LAYOUT`].
    pub producer: Producer,
    pub(super) input_mode: u32,
    pub(super) line: Line,
    /// Whether a line-mode read waits for its line (its last ask answered STATUS_PENDING).
    pub(super) line_read_waiting: bool,
    /// Whether a control key ended the waiting line-mode read (its next ask answered
    /// STATUS_ALERTED).
    pub(super) line_read_aborted: bool,
    /// The programs' command histories, by program name.
    pub histories: Histories,
    pub(super) title: [u16; TITLE_UNITS],
    pub(super) title_length: usize,
    /// Whether the standard handles stand for a file, their writes reaching the serial line alone
    /// ([`Console::redirect`]).
    pub(super) redirected: bool,
}

impl Console {
    /// A fresh console: the default modes, a blank screen buffer, empty input and an empty title
    /// until its first program names it ([`Console::name`]). Too large for a kernel stack, it is
    /// evaluated at compile time, where it is kept (the kernel's server is a static).
    #[allow(clippy::large_unopt_stack_frames)]
    pub const fn new() -> Self {
        Console {
            screen: ScreenBuffer::new(),
            made: MadeBuffers::new(),
            input: InputBuffer::with_filter(filter_for(INPUT_MODE)),
            producer: Producer::new(LAYOUT),
            input_mode: INPUT_MODE,
            line: Line::new(),
            line_read_waiting: false,
            line_read_aborted: false,
            histories: Histories::new(),
            title: [0; TITLE_UNITS],
            title_length: 0,
            redirected: false,
        }
    }

    /// Make the standard handles stand for a file, as a capture's `>> output.txt 2>&1` does: their
    /// writes reach the serial line, the file's stand-in, and leave the screen buffer (its cursor
    /// too) as it was. The screen buffer then holds what the program writes by name (CONOUT$) and
    /// a line read's echo, as the real machine's console does during its capture.
    pub fn redirect(&mut self) {
        self.redirected = true;
    }

    /// The input mode as GetConsoleMode reads it: the insert or quick-edit bit reads with the
    /// extended-flags bit too (Windows 2000's capture: 0x20 set reads back 0xA0).
    pub fn input_mode(&self) -> u32 {
        let mode = self.input_mode;
        if mode & INSERT_AND_QUICK_EDIT != 0 {
            mode | EXTENDED_FLAGS
        } else {
            mode
        }
    }

    /// The line a line-mode read is building.
    pub fn line(&self) -> &Line {
        &self.line
    }

    /// Whether input waits for a reader, as the input-wait event shows. A line-mode read a control
    /// key ended counts: its waiter must ask again to be answered.
    pub fn input_waiting(&self) -> bool {
        self.input.count() != 0 || self.line_read_aborted
    }

    /// Take one keyboard byte: each record the producer completes is appended to the input buffer,
    /// and `appended` hears the outcome and the record as it now stands (a kept one as the buffer
    /// holds it, repeat count included; any other as the producer made it). The answer is the
    /// control event the key raised, if any (see the module notes): CTRL_C_EVENT for a Ctrl+C
    /// keydown the input mode leaves to the console, CTRL_BREAK_EVENT for a Break keydown.
    pub fn key_byte(
        &mut self,
        byte: u8,
        lights: &mut impl Lights,
        appended: &mut impl FnMut(Append, KeyEventRecord),
    ) -> Option<u32> {
        let mut raised = None;
        let Console {
            input, producer, ..
        } = self;
        producer.event(byte, lights, &mut |key| {
            let outcome = input.append(key);
            let record = match (outcome, input.last()) {
                (Append::Stored | Append::Coalesced, Some(last)) => last.key,
                _ => key,
            };
            if outcome == Append::Filtered && key.key_down != 0 {
                raised = Some(if input::is_break(&key) {
                    CTRL_BREAK_EVENT
                } else {
                    CTRL_C_EVENT
                });
            }
            appended(outcome, record);
        });
        if raised.is_some() {
            self.end_line_read();
        }
        raised
    }

    /// Take one key event record, as a transport-independent producer submits it (a HID driver's,
    /// say, instead of the console's byte producer): the record goes to the input buffer under
    /// its filter, and a control key's keydown the input mode holds back raises its event
    /// (CTRL_C_EVENT for a Ctrl+C keydown, CTRL_BREAK_EVENT for a Break keydown) and ends a
    /// waiting line-mode read, as [`Console::key_byte`] does. The answer: how the buffer took
    /// the record, and the control event raised, if any.
    pub fn key_event(&mut self, key: KeyEventRecord) -> (Append, Option<u32>) {
        let outcome = self.input.append(key);
        let raised = if outcome == Append::Filtered && key.key_down != 0 {
            Some(if input::is_break(&key) {
                CTRL_BREAK_EVENT
            } else {
                CTRL_C_EVENT
            })
        } else {
            None
        };
        if raised.is_some() {
            self.end_line_read();
        }
        (outcome, raised)
    }

    /// A control key's work on a waiting line-mode read: it ends, its next ask answered
    /// STATUS_ALERTED, its line dropped (its echo stays). The records since its last ask go too:
    /// Windows 2000's waiting read takes each key as it arrives (a Ctrl keydown before the C that
    /// raises the event), where F2K's takes them at its next ask.
    fn end_line_read(&mut self) {
        if core::mem::take(&mut self.line_read_waiting) {
            self.line_read_aborted = true;
            self.line = Line::new();
            self.input.flush();
        }
    }

    /// The title's characters.
    pub fn title(&self) -> &[u16] {
        &self.title[..self.title_length]
    }

    /// Name a new console after its program's image path, as Windows 2000's CreateProcess does
    /// when STARTUPINFO gives no lpTitle (MSDN). `path` is in the console's code page; a longer one
    /// keeps its first characters.
    pub fn name(&mut self, path: &[u8]) {
        let length = path.len().min(TITLE_UNITS);
        for (unit, &byte) in self.title.iter_mut().zip(&path[..length]) {
            *unit = codepage::decode_byte(CodePage::Oem, byte);
        }
        self.title_length = length;
    }

    /// Make the console over in place (too large to be made elsewhere and moved), as Windows
    /// 2000's console server makes a new one (AllocConsole, CREATE_NEW_CONSOLE): its screen buffer
    /// `width` x `height` cells (the default size for one that does not fit:
    /// [`ScreenBuffer::reset`]) blank in `attribute`, which written cells take; the default modes;
    /// empty input, line and histories; `title`'s first [`TITLE_UNITS`] characters; standard
    /// handles writing to the screen (see [`Console::redirect`]).
    pub fn make_fresh(&mut self, title: &[u16], width: usize, height: usize, attribute: u16) {
        self.screen.reset(width, height, attribute);
        self.input.flush();
        self.input.set_filter(filter_for(INPUT_MODE));
        self.producer = Producer::new(LAYOUT);
        self.input_mode = INPUT_MODE;
        self.line = Line::new();
        self.line_read_waiting = false;
        self.line_read_aborted = false;
        self.histories.forget_all();
        let length = title.len().min(TITLE_UNITS);
        self.title[..length].copy_from_slice(&title[..length]);
        self.title_length = length;
        self.redirected = false;
        self.made.forget_all();
    }

    /// [`buffer_info`] of the active screen buffer.
    pub fn screen_buffer_info(&self) -> ConsoleScreenBufferInfo {
        buffer_info(&self.screen)
    }

    /// The screen buffer `id` names ([`Handles::buffer`](super::Handles::buffer)); none for a made
    /// one gone.
    pub fn buffer(&mut self, id: u8) -> Option<&mut ScreenBuffer> {
        let slot = self.made.slot(id)?;
        Some(if slot == self.made.active {
            &mut self.screen
        } else {
            // A made buffer in its place; the console's own in the active made buffer's.
            let place = slot.or(self.made.active)?;
            &mut self.made.parked[place]
        })
    }

    /// The id of the active screen buffer, the one CONOUT$ opens.
    pub fn active_buffer(&self) -> u8 {
        self.made
            .active
            .map_or(OWN_BUFFER, |slot| self.made.id(slot))
    }

    /// Make a screen buffer as CreateConsoleScreenBuffer does ([`ScreenBuffer::remake`]: the
    /// window's size, the active buffer's attribute): its id, no handle counted yet
    /// ([`Console::reference`] counts the first); STATUS_NO_MEMORY when [`MADE_BUFFERS`] exist.
    pub fn make_buffer(&mut self) -> Result<u8, u32> {
        let slot = self
            .made
            .live
            .iter()
            .position(Option::is_none)
            .ok_or(STATUS_NO_MEMORY)?;
        let id = self.made.next_id;
        self.made.next_id = match id.wrapping_add(1) {
            OWN_BUFFER => OWN_BUFFER + 1,
            next => next,
        };
        let attribute = self.screen.attribute();
        // A free slot is never the active one: its place holds no other buffer.
        self.made.parked[slot].remake(attribute);
        self.made.live[slot] = Some(Made { id, handles: 0 });
        Ok(id)
    }

    /// One more handle on screen buffer `id`, counted when it is a made one.
    pub fn reference(&mut self, id: u8) {
        if let Some(Some(slot)) = self.made.slot(id) {
            if let Some(made) = &mut self.made.live[slot] {
                made.handles += 1;
            }
        }
    }

    /// One handle fewer on screen buffer `id`: a made one goes with its last counted handle, or,
    /// if active, when another is made active.
    pub fn release(&mut self, id: u8) {
        if let Some(Some(slot)) = self.made.slot(id) {
            if let Some(made) = &mut self.made.live[slot] {
                made.handles = made.handles.saturating_sub(1);
            }
            self.made.free_unused(slot);
        }
    }

    /// Make screen buffer `id` active: the screen shows it whole, CONOUT$ opens it. False, nothing
    /// changed, for a made one gone. The made buffer it replaces goes if no counted handle is left.
    pub fn set_active_buffer(&mut self, id: u8) -> bool {
        let Some(target) = self.made.slot(id) else {
            return false;
        };
        if target == self.made.active {
            return true;
        }
        // The console's own buffer back in its place, then the target's swapped in.
        if let Some(slot) = self.made.active.take() {
            self.screen.exchange(&mut self.made.parked[slot]);
            self.made.free_unused(slot);
        }
        if let Some(slot) = target {
            self.screen.exchange(&mut self.made.parked[slot]);
            self.made.active = Some(slot);
        }
        self.screen.touch_window();
        true
    }
}

/// The id of the console's own screen buffer (see [`Handles::buffer`](super::Handles::buffer)).
pub const OWN_BUFFER: u8 = 0;

/// The most screen buffers CreateConsoleScreenBuffer keeps at once. Each is a whole grid in the
/// console's state, so F2K keeps few, where Windows 2000's console makes them while memory lasts.
pub const MADE_BUFFERS: usize = 2;

/// A made screen buffer's id, and the handles on it the server counted (opened, duplicated and
/// closed; not a child's inherited copies, nor those a process leaves open at its end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Made {
    id: u8,
    handles: u32,
}

/// The made screen buffers, a slot each. A slot's place holds its buffer while inactive, and the
/// console's own while its buffer is active (in [`Console::screen`]).
#[derive(Debug, PartialEq, Eq)]
struct MadeBuffers {
    parked: [ScreenBuffer; MADE_BUFFERS],
    /// Each slot's buffer; none for a free slot.
    live: [Option<Made>; MADE_BUFFERS],
    /// The active made buffer's slot; none while the console's own is active.
    active: Option<usize>,
    /// The next made buffer's id: a gone buffer's id stays unused a while, so a handle left on it
    /// names nothing rather than its slot's next buffer.
    next_id: u8,
}

impl MadeBuffers {
    const fn new() -> Self {
        MadeBuffers {
            parked: [const { ScreenBuffer::new() }; MADE_BUFFERS],
            live: [None; MADE_BUFFERS],
            active: None,
            next_id: OWN_BUFFER + 1,
        }
    }

    /// Where buffer `id` is kept: `Some(None)` for the console's own, its slot for a made one; none
    /// for a made one gone.
    fn slot(&self, id: u8) -> Option<Option<usize>> {
        if id == OWN_BUFFER {
            return Some(None);
        }
        self.live
            .iter()
            .position(|made| made.is_some_and(|made| made.id == id))
            .map(Some)
    }

    /// Every made buffer gone, the console's own active: a console made over. The grids are left
    /// as they are, each blanked when its slot is made again.
    fn forget_all(&mut self) {
        self.live = [None; MADE_BUFFERS];
        self.active = None;
    }

    /// A live slot's id.
    fn id(&self, slot: usize) -> u8 {
        self.live[slot].map_or(OWN_BUFFER, |made| made.id)
    }

    /// Free `slot` when no counted handle is left on its buffer and it is not active.
    fn free_unused(&mut self, slot: usize) {
        if self.active != Some(slot) && self.live[slot].is_some_and(|made| made.handles == 0) {
            self.live[slot] = None;
        }
    }
}

/// GetConsoleScreenBufferInfo of `screen`: its size, the cursor, the attribute written cells take,
/// the window, and the largest window (the buffer's width by the rows the screen shows, or by its
/// own rows when fewer).
pub fn buffer_info(screen: &ScreenBuffer) -> ConsoleScreenBufferInfo {
    let (row, column) = screen.cursor();
    let window = screen.window();
    let (width, height) = screen.size();
    let window_width = screen.window_width();
    ConsoleScreenBufferInfo {
        size: Coord {
            x: width as i16,
            y: height as i16,
        },
        cursor_position: Coord {
            x: column as i16,
            y: row as i16,
        },
        attributes: screen.attribute(),
        window: SmallRect {
            left: 0,
            top: window.start as i16,
            right: window_width as i16 - 1,
            bottom: window.end as i16 - 1,
        },
        maximum_window_size: Coord {
            x: window_width as i16,
            y: screen.window_height() as i16,
        },
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::console::testkit::*;
    use crate::console::Api;

    /// The keyboard's records reach the input buffer, a held key's repeats folded into one.
    #[test]
    fn key_bytes_fill_the_input_buffer() {
        let mut server = Server::new();
        assert_eq!(
            server.keys(&[0x1E, 0x1E, 0x9E, 0xE0, 0x2A]),
            [Append::Stored, Append::Coalesced, Append::Stored]
        );
        let mut reported = Vec::new();
        server
            .console
            .key_byte(0x1E, &mut (), &mut |outcome, record| {
                reported.push((outcome, record.repeat_count))
            });
        server
            .console
            .key_byte(0x1E, &mut (), &mut |outcome, record| {
                reported.push((outcome, record.repeat_count))
            });
        assert_eq!(
            reported,
            [(Append::Stored, 1), (Append::Coalesced, 2)],
            "the record as the buffer holds it"
        );
        assert_eq!(server.console.input.count(), 3);
    }

    /// The console takes Ctrl+C's keydown while its mode processes input, and the Break key
    /// always: each raises its event and leaves no record (the Ctrl key's records and C's keyup
    /// stay); unprocessed, Ctrl+C is a key like any other.
    #[test]
    fn control_keys_raise_events_instead_of_records() {
        let mut server = Server::new();
        assert_eq!(server.control_keys(&CTRL_C_KEYS), [CTRL_C_EVENT]);
        let vks = |server: &Server| {
            (0..server.console.input.count())
                .map(|at| {
                    let key = server.console.input.get(at).unwrap().key;
                    (key.key_down, key.virtual_key_code)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(vks(&server), [(1, 0x11), (0, 0x43), (0, 0x11)]);
        server.console.input.flush();
        assert_eq!(server.control_keys(&CTRL_BREAK_KEYS), [CTRL_BREAK_EVENT]);
        assert_eq!(
            vks(&server),
            [(1, 0x11), (0, 0x11)],
            "nothing of the Break key"
        );
        server.console.input.flush();
        assert_eq!(server.status(Api::SetMode, &[3, 0x0]), 0);
        assert_eq!(server.control_keys(&CTRL_C_KEYS), []);
        assert_eq!(server.console.input.get(1).unwrap().key.char, 0x03);
        server.console.input.flush();
        assert_eq!(server.control_keys(&CTRL_BREAK_KEYS), [CTRL_BREAK_EVENT]);
        assert_eq!(vks(&server), [(1, 0x11), (0, 0x11)]);
    }

    /// A transport-independent producer's records go through the same seam: appended under
    /// the filter, a Ctrl+C keydown taken by the console and raising CTRL_C_EVENT and ending a
    /// waiting line-mode read (its next ask STATUS_ALERTED), a Break keydown raising
    /// CTRL_BREAK_EVENT.
    #[test]
    fn key_events_raise_events_and_end_the_waiting_line_read() {
        use crate::status::{STATUS_ALERTED, STATUS_PENDING};
        let record = |down: u32, vk: u16, ch: u16| KeyEventRecord {
            key_down: down,
            repeat_count: 1,
            virtual_key_code: vk,
            virtual_scan_code: vk,
            char: ch,
            control_key_state: 0,
        };
        let mut server = Server::new();
        // A line read waiting: "abc" queued, the read pending.
        assert_eq!(server.queue("abc", true), 6);
        assert_eq!(server.read(64, true).0, STATUS_PENDING);
        // Ctrl down, then Ctrl+C's keydown: stored, then filtered with the event raised.
        assert_eq!(
            server.console.key_event(record(1, 0x11, 0)),
            (Append::Stored, None)
        );
        assert_eq!(
            server.console.key_event(record(1, 0x43, 0x03)),
            (Append::Filtered, Some(CTRL_C_EVENT))
        );
        assert!(
            server.console.input_waiting(),
            "the aborted read's reader asks again"
        );
        let (status, data) = server.call(Api::ReadConsole, &[3, BASE + 0xC00, 64, 0xCC, 1]);
        assert_eq!((status, data[3]), (STATUS_ALERTED, 0));
        // The Break key's keydown raises CTRL_BREAK_EVENT the same way.
        assert_eq!(
            server.console.key_event(record(1, 0x03, 0)),
            (Append::Filtered, Some(CTRL_BREAK_EVENT))
        );
    }
}
