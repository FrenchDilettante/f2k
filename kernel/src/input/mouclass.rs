//! The mouse class driver, Windows 2000's mouclass: the funnel every mouse port driver's records
//! go through on their way to win32k's raw input thread.
//!
//! A port driver (the i8042's mouse today; a USB mouse's `mouhid` later) hands its records to the
//! class service ([`CONNECT`]'s, the CONNECT_DATA a port driver is given): a run of
//! MOUSE_INPUT_DATA records laid out as `ntddmou.h` lays them out ([`MouseInputData`]), from its
//! DPC, at the dispatch level. The class keeps them in its queue, in order, 100 records deep
//! (mouclass's default MouseDataQueueSize), a record that finds the queue full lost and counted; it
//! wakes the reader, win32k's raw input thread, which takes them out ([`read`]) and runs each one
//! as a mouse event ([`MouseInputData::mouse_input`]), through the same entry SendInput's mouse
//! records take (`win32k::mouse::mouse_event`). Until a reader has opened the class ([`open`]), the
//! records are dropped: no window station, nothing to move.
//!
//! A port driver that found its mouse connects it first ([`connect`]), handing the class the
//! mouse's MOUSE_ATTRIBUTES ([`MouseAttributes`], as IOCTL_MOUSE_QUERY_ATTRIBUTES answers them):
//! that is how the system knows a mouse is present ([`attributes`]), as Windows 2000's win32k
//! knows it once its raw input thread opens a pointer class device and queries it. win32k reads
//! it for SM_MOUSEPRESENT, SM_CMOUSEBUTTONS and SM_MOUSEWHEELPRESENT, and for ShowCursor's
//! starting count (0 with a mouse, -1 without). The connection is published once, at bring-up,
//! before the port's interrupt connects, and never taken back (no PnP removal yet).
//!
//! It is an internal seam with Windows' record layout, not yet a `\Device\PointerClass0` device
//! object read with IRPs: that waits for the PnP manager.

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::user::{
    MouseInput,
    MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL,
};

/// MOUSE_INPUT_DATA's Flags: a relative move (LastX and LastY are motion), an absolute one (0-65535
/// across the screen).
pub const MOUSE_MOVE_RELATIVE: u16 = 0;
pub const MOUSE_MOVE_ABSOLUTE: u16 = 1;

/// MOUSE_INPUT_DATA's ButtonFlags: the buttons' transitions, and a wheel turn (ButtonData its
/// delta).
pub const MOUSE_LEFT_BUTTON_DOWN: u16 = 0x0001;
pub const MOUSE_LEFT_BUTTON_UP: u16 = 0x0002;
pub const MOUSE_RIGHT_BUTTON_DOWN: u16 = 0x0004;
pub const MOUSE_RIGHT_BUTTON_UP: u16 = 0x0008;
pub const MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
pub const MOUSE_MIDDLE_BUTTON_UP: u16 = 0x0020;
pub const MOUSE_WHEEL: u16 = 0x0400;

/// One notch of the wheel: WHEEL_DELTA.
pub const WHEEL_DELTA: i16 = 120;

/// How many records the class queue holds: mouclass's default MouseDataQueueSize.
pub const QUEUE_SIZE: usize = 100;

/// MOUSE_ATTRIBUTES' MouseIdentifier (`ntddmou.h`): an i8042 port's mouse, and one with a wheel.
pub const MOUSE_I8042_HARDWARE: u16 = 0x0002;
pub const WHEELMOUSE_I8042_HARDWARE: u16 = 0x0008;

/// What the class knows of a connected mouse: MOUSE_ATTRIBUTES' identifier and button count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseAttributes {
    /// MOUSE_I8042_HARDWARE, WHEELMOUSE_I8042_HARDWARE, ...
    pub identifier: u16,
    /// NumberOfButtons.
    pub buttons: u16,
}

impl MouseAttributes {
    /// An i8042 port's mouse as i8042prt describes it: a wheel mouse has 3 buttons (the wheel's
    /// press its middle one), any other the port's default, 2.
    pub const fn i8042(wheel: bool) -> MouseAttributes {
        if wheel {
            MouseAttributes {
                identifier: WHEELMOUSE_I8042_HARDWARE,
                buttons: 3,
            }
        } else {
            MouseAttributes {
                identifier: MOUSE_I8042_HARDWARE,
                buttons: 2,
            }
        }
    }

    /// Whether it has a wheel (SM_MOUSEWHEELPRESENT).
    pub const fn wheel(&self) -> bool {
        self.identifier == WHEELMOUSE_I8042_HARDWARE
    }

    /// The attributes packed in a word: the identifier high, the buttons low (never 0: a
    /// connected mouse has buttons).
    const fn packed(self) -> u32 {
        (self.identifier as u32) << 16 | self.buttons as u32
    }

    const fn unpacked(word: u32) -> Option<MouseAttributes> {
        if word == 0 {
            return None;
        }
        Some(MouseAttributes {
            identifier: (word >> 16) as u16,
            buttons: word as u16,
        })
    }
}

/// The connected mouse's attributes, packed ([`MouseAttributes::packed`]); 0 while none is.
static CONNECTED: AtomicU32 = AtomicU32::new(0);

/// A port driver's mouse connected to the class (once, at bring-up, before its interrupt connects):
/// from now on the system has a mouse with these attributes. One mouse is kept: a second
/// connection replaces the first's attributes.
pub fn connect(attributes: MouseAttributes) {
    CONNECTED.store(attributes.packed(), Ordering::Release);
}

/// The connected mouse's attributes; none when no port driver found a mouse (SM_MOUSEPRESENT 0).
pub fn attributes() -> Option<MouseAttributes> {
    MouseAttributes::unpacked(CONNECTED.load(Ordering::Acquire))
}

/// MOUSE_INPUT_DATA (`ntddmou.h`): 24 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseInputData {
    /// The unit: n of `\Device\PointerPortn`.
    pub unit_id: u16,
    /// MOUSE_MOVE_RELATIVE or MOUSE_MOVE_ABSOLUTE.
    pub flags: u16,
    /// The MOUSE_*_BUTTON_* transitions and MOUSE_WHEEL.
    pub button_flags: u16,
    /// The wheel's delta (MOUSE_WHEEL), in WHEEL_DELTA units, as a signed short.
    pub button_data: u16,
    /// The buttons' raw state, as the device reports it.
    pub raw_buttons: u32,
    /// The motion (or place): x, and y growing downward.
    pub last_x: i32,
    pub last_y: i32,
    pub extra_information: u32,
}

const _: () = assert!(core::mem::size_of::<MouseInputData>() == 24);

/// The button transitions and the mouse event flags they become (the raw input thread's mapping:
/// each MOUSE_* bit is the MOUSEEVENTF_* bit shifted down by one).
const BUTTONS: [(u16, u32); 7] = [
    (MOUSE_LEFT_BUTTON_DOWN, MOUSEEVENTF_LEFTDOWN),
    (MOUSE_LEFT_BUTTON_UP, MOUSEEVENTF_LEFTUP),
    (MOUSE_RIGHT_BUTTON_DOWN, MOUSEEVENTF_RIGHTDOWN),
    (MOUSE_RIGHT_BUTTON_UP, MOUSEEVENTF_RIGHTUP),
    (MOUSE_MIDDLE_BUTTON_DOWN, MOUSEEVENTF_MIDDLEDOWN),
    (MOUSE_MIDDLE_BUTTON_UP, MOUSEEVENTF_MIDDLEUP),
    (MOUSE_WHEEL, MOUSEEVENTF_WHEEL),
];

impl MouseInputData {
    /// The mouse event the raw input thread runs for the record, as SendInput's MOUSEINPUT would
    /// carry it: a move when the record moves (an absolute one keeps its 0-65535 place), its
    /// buttons' transitions, the wheel's delta in mouseData, the extra information.
    pub fn mouse_input(&self) -> MouseInput {
        let absolute = self.flags & MOUSE_MOVE_ABSOLUTE != 0;
        let mut flags = BUTTONS
            .iter()
            .filter(|&&(bit, _)| self.button_flags & bit != 0)
            .fold(0, |flags, &(_, event)| flags | event);
        if absolute {
            flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
        } else if self.last_x != 0 || self.last_y != 0 {
            flags |= MOUSEEVENTF_MOVE;
        }
        let data = if self.button_flags & MOUSE_WHEEL != 0 {
            i32::from(self.button_data as i16) as u32
        } else {
            0
        };
        MouseInput {
            dx: self.last_x,
            dy: self.last_y,
            data,
            flags,
            time: 0,
            extra_info: self.extra_information,
        }
    }
}

/// The class queue: the records in arrival order, the losses, and whether a reader has opened the
/// class.
pub struct ClassQueue {
    records: [MouseInputData; QUEUE_SIZE],
    /// The oldest record's slot, and how many are kept.
    head: usize,
    count: usize,
    lost: u32,
    open: bool,
}

impl ClassQueue {
    pub const fn new() -> Self {
        ClassQueue {
            records: [MouseInputData {
                unit_id: 0,
                flags: 0,
                button_flags: 0,
                button_data: 0,
                raw_buttons: 0,
                last_x: 0,
                last_y: 0,
                extra_information: 0,
            }; QUEUE_SIZE],
            head: 0,
            count: 0,
            lost: 0,
            open: false,
        }
    }

    /// A reader has opened the class: records are kept from now on.
    pub fn open(&mut self) {
        self.open = true;
    }

    /// The class service's work on `records`: kept in order while a reader has the class open, a
    /// record that finds the queue full lost and counted; all of them consumed. Whether the reader
    /// is to be woken.
    pub fn service(&mut self, records: &[MouseInputData]) -> bool {
        if !self.open {
            return false;
        }
        for &record in records {
            if self.count == QUEUE_SIZE {
                self.lost = self.lost.wrapping_add(1);
                continue;
            }
            self.records[(self.head + self.count) % QUEUE_SIZE] = record;
            self.count += 1;
        }
        !records.is_empty()
    }

    /// The oldest record, taken out.
    pub fn pop(&mut self) -> Option<MouseInputData> {
        if self.count == 0 {
            return None;
        }
        let record = self.records[self.head];
        self.head = (self.head + 1) % QUEUE_SIZE;
        self.count -= 1;
        Some(record)
    }

    /// Records lost to a full queue so far.
    pub fn lost(&self) -> u32 {
        self.lost
    }
}

impl Default for ClassQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::level::{self, At, Dispatch, LevelCell};

    /// The class service a port driver calls from its DPC: `(dispatch, records)`, how many it
    /// consumed (mouclass's MouseClassServiceCallback).
    pub type ClassService = fn(&mut At<Dispatch>, &[MouseInputData]) -> usize;

    /// What a port driver is handed to reach the class (CONNECT_DATA's ClassService).
    pub struct ConnectData {
        pub class_service: ClassService,
    }

    /// The class's CONNECT_DATA.
    pub const CONNECT: ConnectData = ConnectData { class_service };

    /// The class's state: its queue and its reader's wake, the dispatch level's (the port
    /// drivers' DPCs put, the raw input thread takes, each raised there).
    struct Class {
        queue: ClassQueue,
        /// What wakes the reader, once one has opened the class.
        wake: Option<fn(&mut At<Dispatch>)>,
        /// The queue's lost count last reported.
        reported_lost: u32,
    }

    static CLASS: LevelCell<Dispatch, Class> = LevelCell::new(Class {
        queue: ClassQueue::new(),
        wake: None,
        reported_lost: 0,
    });

    /// The class service (see the module's description): the records kept, the reader woken.
    fn class_service(dispatch: &mut At<Dispatch>, records: &[MouseInputData]) -> usize {
        #[cfg(feature = "test-hooks")]
        if crate::boot::testhook::is(crate::boot::testhook::Hook::MouseSmoke) {
            for record in records {
                crate::klog!(
                    Debug,
                    "mouse",
                    "mouse: record flags={:#06x} buttons={:#06x} data={} raw={:#x} x={} y={}",
                    record.flags,
                    record.button_flags,
                    record.button_data as i16,
                    record.raw_buttons,
                    record.last_x,
                    record.last_y
                );
            }
        }
        let wake = {
            let mut class = CLASS.get(dispatch);
            let kept = class.queue.service(records);
            let lost = class.queue.lost();
            if lost != class.reported_lost {
                crate::klog!(
                    Debug,
                    "mouse",
                    "mouse: {} record(s) lost to a full class queue",
                    lost.wrapping_sub(class.reported_lost)
                );
                class.reported_lost = lost;
            }
            kept.then_some(class.wake).flatten()
        };
        if let Some(wake) = wake {
            wake(dispatch);
        }
        records.len()
    }

    /// Open the class for its reader, win32k's raw input thread: records are kept from now on, and
    /// `wake` (run at the dispatch level, the class's lock not held) wakes it for each run.
    pub fn open(wake: fn(&mut At<Dispatch>)) {
        level::raised::<Dispatch, _>(|dispatch| {
            let mut class = CLASS.get(dispatch);
            class.queue.open();
            class.wake = Some(wake);
        });
    }

    /// The reader's read: the oldest record kept, if any.
    pub fn read() -> Option<MouseInputData> {
        level::raised::<Dispatch, _>(|dispatch| CLASS.get(dispatch).queue.pop())
    }
}

#[cfg(target_arch = "x86")]
pub use target::{open, read, CONNECT};

#[cfg(test)]
mod tests {
    use super::*;

    /// An i8042 mouse's attributes as i8042prt reports them, and their round trip through the
    /// published word.
    #[test]
    fn an_i8042_mouse_has_two_buttons_or_three_with_a_wheel() {
        let wheel = MouseAttributes::i8042(true);
        assert_eq!(
            (wheel.identifier, wheel.buttons, wheel.wheel()),
            (8, 3, true)
        );
        let plain = MouseAttributes::i8042(false);
        assert_eq!(
            (plain.identifier, plain.buttons, plain.wheel()),
            (2, 2, false)
        );
        for attributes in [wheel, plain] {
            assert_eq!(
                MouseAttributes::unpacked(attributes.packed()),
                Some(attributes)
            );
        }
        assert_eq!(MouseAttributes::unpacked(0), None);
    }

    fn record(button_flags: u16, button_data: u16, x: i32, y: i32) -> MouseInputData {
        MouseInputData {
            button_flags,
            button_data,
            last_x: x,
            last_y: y,
            ..MouseInputData::default()
        }
    }

    /// The layout is `ntddmou.h`'s: the fields at their offsets.
    #[test]
    fn the_record_is_laid_out_as_ntddmou_lays_it_out() {
        assert_eq!(core::mem::offset_of!(MouseInputData, unit_id), 0);
        assert_eq!(core::mem::offset_of!(MouseInputData, flags), 2);
        assert_eq!(core::mem::offset_of!(MouseInputData, button_flags), 4);
        assert_eq!(core::mem::offset_of!(MouseInputData, button_data), 6);
        assert_eq!(core::mem::offset_of!(MouseInputData, raw_buttons), 8);
        assert_eq!(core::mem::offset_of!(MouseInputData, last_x), 12);
        assert_eq!(core::mem::offset_of!(MouseInputData, last_y), 16);
        assert_eq!(core::mem::offset_of!(MouseInputData, extra_information), 20);
    }

    /// A record becomes the mouse event SendInput would carry: a move only when it moves, each
    /// button transition its MOUSEEVENTF_ flag, the wheel's signed delta in mouseData.
    #[test]
    fn a_record_becomes_the_mouse_event_sendinput_would_carry() {
        let moved = record(0, 0, 5, -3).mouse_input();
        assert_eq!(
            (moved.dx, moved.dy, moved.flags, moved.data),
            (5, -3, MOUSEEVENTF_MOVE, 0)
        );
        let pressed = record(MOUSE_LEFT_BUTTON_DOWN | MOUSE_RIGHT_BUTTON_UP, 0, 0, 0).mouse_input();
        assert_eq!(pressed.flags, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_RIGHTUP);
        let middle = record(MOUSE_MIDDLE_BUTTON_DOWN | MOUSE_MIDDLE_BUTTON_UP, 0, 1, 0);
        assert_eq!(
            middle.mouse_input().flags,
            MOUSEEVENTF_MIDDLEDOWN | MOUSEEVENTF_MIDDLEUP | MOUSEEVENTF_MOVE
        );
        let back = record(MOUSE_WHEEL, (-WHEEL_DELTA) as u16, 0, 0).mouse_input();
        assert_eq!((back.flags, back.data as i32), (MOUSEEVENTF_WHEEL, -120));
        let absolute = MouseInputData {
            flags: MOUSE_MOVE_ABSOLUTE,
            last_x: 32768,
            last_y: 0,
            ..MouseInputData::default()
        };
        assert_eq!(
            absolute.mouse_input().flags,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE
        );
    }

    /// The queue: nothing kept until a reader opens the class; then the records in order, a
    /// record finding it full lost and counted.
    #[test]
    fn the_class_queue_keeps_order_once_open_and_counts_losses() {
        let mut queue = ClassQueue::new();
        assert!(!queue.service(&[record(0, 0, 1, 1)]), "no reader: dropped");
        assert_eq!(queue.pop(), None);
        queue.open();
        let run: std::vec::Vec<MouseInputData> = (0..QUEUE_SIZE as i32 + 2)
            .map(|x| record(0, 0, x, 0))
            .collect();
        assert!(queue.service(&run));
        assert_eq!(queue.lost(), 2);
        assert_eq!(queue.pop().map(|r| r.last_x), Some(0));
        assert!(queue.service(&[record(0, 0, -7, 0)]));
        let rest: std::vec::Vec<i32> = core::iter::from_fn(|| queue.pop())
            .map(|r| r.last_x)
            .collect();
        assert_eq!(rest.len(), QUEUE_SIZE);
        assert_eq!((rest[0], rest[QUEUE_SIZE - 1]), (1, -7));
    }
}
