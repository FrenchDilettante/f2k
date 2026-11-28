//! A process's console handles, and the APIs over them.

use super::api::{self, Word};
use super::server::{Call, Client};
use super::OWN_BUFFER;
use crate::nt::access::{GENERIC_READ, GENERIC_WRITE};
use crate::status::{STATUS_INVALID_HANDLE, STATUS_INVALID_PARAMETER, STATUS_NO_MEMORY};

/// SetHandleInformation's one flag a console handle carries: whether a child inherits it.
pub const HANDLE_FLAG_INHERIT: u32 = 1;

/// DuplicateHandle's options and the access a console handle carries.
const DUPLICATE_CLOSE_SOURCE: u32 = 1;

pub(super) const DUPLICATE_SAME_ACCESS: u32 = 2;

/// What a console handle names: the console's input buffer or its screen buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input,
    Output,
}

/// The standard handles a fresh process starts with: stdin, stdout and stderr.
pub const STANDARD_HANDLES: [u32; 3] = [3, 7, 0xB];

/// A process's console handles: 32 slots, handle (index << 2) | 3 for slot `index`.
///
/// The handles a process starts with, and their duplicates, are its standard output: their writes
/// reach the serial line too ([`Client::show`]'s `logged`), the stand-in for the file the real
/// machine's capture redirects to. CONOUT$ opened by name shows on the screen alone, as on the
/// real machine.
///
/// Each handle carries its inheritance, as a kernel handle does: a child created with inheritance
/// takes the inheritable ones at their values ([`Handles::inherited`]). An output handle names one
/// of the console's screen buffers ([`Handles::buffer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handles {
    /// The open slots.
    open: u32,
    /// Of those, the ones naming the screen buffer (the rest name the input buffer).
    output: u32,
    /// Of those, the standard ones: the process's first handles and their duplicates.
    logged: u32,
    /// Of those, the inheritable ones.
    inheritable: u32,
    /// Each output handle's screen buffer, by slot: [`OWN_BUFFER`] or a made one's id.
    buffers: [u8; 32],
}

impl Handles {
    /// No handle open.
    pub const fn empty() -> Self {
        Handles {
            open: 0,
            output: 0,
            logged: 0,
            inheritable: 0,
            buffers: [OWN_BUFFER; 32],
        }
    }

    /// A fresh process's: stdin on the input buffer, stdout and stderr on the screen buffer, in
    /// that order, inheritable (a command interpreter's children share its console's).
    pub const fn standard() -> Self {
        let mut handles = Self::empty();
        let kinds = [Kind::Input, Kind::Output, Kind::Output];
        let mut index = 0;
        while index < kinds.len() {
            match handles.open(kinds[index], true) {
                Ok(handle) => assert!(handle == STANDARD_HANDLES[index]),
                Err(_) => panic!("an empty table has room"),
            }
            index += 1;
        }
        handles.logged = handles.open;
        handles
    }

    /// The same handles, none standard: a console's other than the boot's, whose writes the serial
    /// line does not carry (see [`Handles`]).
    pub const fn unlogged(self) -> Self {
        Handles { logged: 0, ..self }
    }

    /// Open a handle on `kind`'s buffer (the console's own screen buffer for output) in the lowest
    /// free slot, inheritable as `inherit` says; STATUS_NO_MEMORY when every slot is taken.
    pub const fn open(&mut self, kind: Kind, inherit: bool) -> Result<u32, u32> {
        self.open_on(kind, OWN_BUFFER, inherit)
    }

    /// Open a handle as [`Handles::open`] does, an output one on screen buffer `buffer`.
    pub const fn open_on(&mut self, kind: Kind, buffer: u8, inherit: bool) -> Result<u32, u32> {
        let free = (!self.open).trailing_zeros();
        if free == 32 {
            return Err(STATUS_NO_MEMORY);
        }
        self.open |= 1 << free;
        if matches!(kind, Kind::Output) {
            self.output |= 1 << free;
            self.buffers[free as usize] = buffer;
        }
        if inherit {
            self.inheritable |= 1 << free;
        }
        Ok((free << 2) | 3)
    }

    /// The slot a console handle names, open or not; none for a value no slot can be.
    fn slot(handle: u32) -> Option<u32> {
        let index = handle >> 2;
        (handle & 0x1000_0003 == 3 && index < 32).then_some(index)
    }

    /// What an open handle names; none for any other value.
    pub fn kind(&self, handle: u32) -> Option<Kind> {
        let slot = Self::slot(handle)?;
        if self.open & (1 << slot) == 0 {
            None
        } else if self.output & (1 << slot) != 0 {
            Some(Kind::Output)
        } else {
            Some(Kind::Input)
        }
    }

    /// The screen buffer an open output handle names: [`OWN_BUFFER`] or a made one's id; none for
    /// any other value.
    pub fn buffer(&self, handle: u32) -> Option<u8> {
        match self.kind(handle)? {
            Kind::Output => Some(self.buffers[(handle >> 2) as usize]),
            Kind::Input => None,
        }
    }

    /// Whether an open handle is one of the standard ones, whose writes the serial line carries.
    pub fn logged(&self, handle: u32) -> bool {
        self.kind(handle).is_some() && self.logged & (1 << (handle >> 2)) != 0
    }

    /// Close an open handle: STATUS_INVALID_HANDLE for any other value.
    pub fn close(&mut self, handle: u32) -> Result<(), u32> {
        self.kind(handle).ok_or(STATUS_INVALID_HANDLE)?;
        let bit = 1 << (handle >> 2);
        self.open &= !bit;
        self.output &= !bit;
        self.logged &= !bit;
        self.inheritable &= !bit;
        self.buffers[(handle >> 2) as usize] = OWN_BUFFER;
        Ok(())
    }

    /// Whether an open handle is inheritable; none for any other value.
    pub fn inheritable(&self, handle: u32) -> Option<bool> {
        self.kind(handle)?;
        Some(self.inheritable & (1 << (handle >> 2)) != 0)
    }

    /// Make an open handle inheritable or not: STATUS_INVALID_HANDLE for any other value.
    pub fn set_inheritable(&mut self, handle: u32, inherit: bool) -> Result<(), u32> {
        self.kind(handle).ok_or(STATUS_INVALID_HANDLE)?;
        let bit = 1 << (handle >> 2);
        if inherit {
            self.inheritable |= bit;
        } else {
            self.inheritable &= !bit;
        }
        Ok(())
    }

    /// What a child created with inheritance takes: the inheritable handles alone, each at its
    /// value, naming what it names, a standard one still standard.
    pub fn inherited(&self) -> Handles {
        let taken = self.inheritable & self.open;
        let mut buffers = [OWN_BUFFER; 32];
        for (slot, buffer) in buffers.iter_mut().enumerate() {
            if taken & (1 << slot) != 0 {
                *buffer = self.buffers[slot];
            }
        }
        Handles {
            open: taken,
            output: self.output & taken,
            logged: self.logged & taken,
            inheritable: taken,
            buffers,
        }
    }

    /// A new handle on what `handle` names, in the lowest free slot, inheritable as `inherit` says
    /// (the source closed for DUPLICATE_CLOSE_SOURCE). Access beyond read and write (without
    /// DUPLICATE_SAME_ACCESS) is STATUS_INVALID_PARAMETER; a full table STATUS_NO_MEMORY.
    pub fn duplicate(
        &mut self,
        handle: u32,
        access: u32,
        inherit: bool,
        options: u32,
    ) -> Result<u32, u32> {
        let kind = self.kind(handle).ok_or(STATUS_INVALID_HANDLE)?;
        if options & DUPLICATE_SAME_ACCESS == 0 && access & !(GENERIC_READ | GENERIC_WRITE) != 0 {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let buffer = self.buffer(handle).unwrap_or(OWN_BUFFER);
        let duplicate = self.open_on(kind, buffer, inherit)?;
        if self.logged(handle) {
            self.logged |= 1 << (duplicate >> 2);
        }
        if options & DUPLICATE_CLOSE_SOURCE != 0 {
            self.close(handle)?;
        }
        Ok(duplicate)
    }
}

impl<C: Client> Call<'_, C> {
    /// CONOUT$ opens the active screen buffer.
    pub(super) fn open_console<W: Word>(
        &mut self,
        message: &mut api::OpenConsole<W>,
    ) -> Result<(), u32> {
        let inherit = message.inherit.is_set();
        let handle = if message.output.is_set() {
            let id = self.console.active_buffer();
            let handle = self.handles.open_on(Kind::Output, id, inherit)?;
            self.console.reference(id);
            handle
        } else {
            self.handles.open(Kind::Input, inherit)?
        };
        message.handle = W::from_dword(handle);
        Ok(())
    }

    pub(super) fn get_input_wait_handle<W: Word>(
        &mut self,
        message: &mut api::GetInputWaitHandle<W>,
    ) -> Result<(), u32> {
        message.handle = W::from_dword(self.client.input_wait_handle()?);
        Ok(())
    }

    /// A made screen buffer goes with its last handle (see
    /// [`Console::release`](super::Console::release)).
    pub(super) fn close_handle<W: Word>(
        &mut self,
        message: &mut api::CloseHandle<W>,
    ) -> Result<(), u32> {
        let handle = message.handle.dword();
        let buffer = self.handles.buffer(handle);
        self.handles.close(handle)?;
        if let Some(id) = buffer {
            self.console.release(id);
        }
        Ok(())
    }

    pub(super) fn dup_handle<W: Word>(
        &mut self,
        message: &mut api::DupHandle<W>,
    ) -> Result<(), u32> {
        let buffer = self.handles.buffer(message.handle.dword());
        let options = message.options.dword();
        let duplicate = self.handles.duplicate(
            message.handle.dword(),
            message.access.dword(),
            message.inherit.is_set(),
            options,
        )?;
        // The source closed for DUPLICATE_CLOSE_SOURCE: as many handles on the buffer as before.
        if let Some(id) = buffer.filter(|_| options & DUPLICATE_CLOSE_SOURCE == 0) {
            self.console.reference(id);
        }
        message.duplicate = W::from_dword(duplicate);
        Ok(())
    }

    pub(super) fn set_handle_information<W: Word>(
        &mut self,
        message: &mut api::SetHandleInformation<W>,
    ) -> Result<(), u32> {
        if message.mask.dword() & HANDLE_FLAG_INHERIT != 0 {
            let inherit = message.flags.dword() & HANDLE_FLAG_INHERIT != 0;
            self.handles
                .set_inheritable(message.handle.dword(), inherit)
        } else {
            self.kind(message.handle).map(drop)
        }
    }

    pub(super) fn get_handle_information<W: Word>(
        &mut self,
        message: &mut api::GetHandleInformation<W>,
    ) -> Result<(), u32> {
        let inheritable = self
            .handles
            .inheritable(message.handle.dword())
            .ok_or(STATUS_INVALID_HANDLE)?;
        message.flags = W::from_dword(if inheritable { HANDLE_FLAG_INHERIT } else { 0 });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::testkit::*;
    use crate::console::Api;

    #[test]
    fn a_fresh_process_has_the_standard_handles() {
        let handles = Handles::standard();
        let mut opened = Handles::empty();
        assert_eq!(
            [Kind::Input, Kind::Output, Kind::Output].map(|kind| opened.open(kind, true)),
            [Ok(3), Ok(7), Ok(0xB)],
            "allocated in the lowest free slots"
        );
        for handle in [3, 7, 0xB] {
            assert_eq!(opened.kind(handle), handles.kind(handle), "{handle:#x}");
        }
        assert!([3, 7, 0xB].iter().all(|&handle| handles.logged(handle)));
        assert!(
            !opened.logged(7),
            "a handle opened later is not a standard one"
        );
        assert_eq!(handles.kind(3), Some(Kind::Input));
        assert_eq!(handles.kind(7), Some(Kind::Output));
        assert_eq!(handles.kind(0xB), Some(Kind::Output));
        for handle in [0xF, 0, 4, 1, 0xFFFF_FFFF, 0x1000_0007, 0x7F, 0x83] {
            assert_eq!(handles.kind(handle), None, "{handle:#x}");
        }
        assert_eq!(
            STANDARD_HANDLES.map(|handle| handles.kind(handle).is_some()),
            [true; 3]
        );
    }

    #[test]
    fn handles_duplicate_into_the_lowest_free_slot_and_close() {
        let mut server = Server::new();
        let (status, data) =
            server.call(Api::DupHandle, &[7, 0, 0, DUPLICATE_SAME_ACCESS as usize]);
        assert_eq!((status, data[4]), (0, 0xF));
        assert_eq!(server.handles.kind(0xF), Some(Kind::Output));
        assert_eq!(server.call(Api::CloseHandle, &[7]).0, 0);
        assert_eq!(server.call(Api::CloseHandle, &[7]).0, STATUS_INVALID_HANDLE);
        assert_eq!(
            server.call(Api::WriteConsole, &[7, 0x40_0000, 1, 0, 0]).0,
            STATUS_INVALID_HANDLE
        );
        // The freed slot is the next one taken; the source goes when asked.
        assert_eq!(
            server
                .handles
                .duplicate(3, GENERIC_READ, false, DUPLICATE_CLOSE_SOURCE),
            Ok(7)
        );
        assert_eq!(
            (server.handles.kind(7), server.handles.kind(3)),
            (Some(Kind::Input), None)
        );
        assert_eq!(
            server.handles.duplicate(0xB, 0x1F_0000, false, 0),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(
            server.handles.duplicate(3, 0, false, 0),
            Err(STATUS_INVALID_HANDLE)
        );
        while server
            .handles
            .duplicate(0xB, 0, false, DUPLICATE_SAME_ACCESS)
            .is_ok()
        {}
        assert_eq!(
            server
                .handles
                .duplicate(0xB, 0, false, DUPLICATE_SAME_ACCESS),
            Err(STATUS_NO_MEMORY)
        );
        assert_eq!(server.handles.kind((31 << 2) | 3), Some(Kind::Output));
    }

    /// Each handle carries its inheritance: the standard ones inheritable, an open or a duplicate
    /// as asked, changed through the server; a child takes the inheritable ones alone, at their
    /// values, each naming what it names.
    #[test]
    fn handles_carry_their_inheritance() {
        let mut server = Server::new();
        assert_eq!(
            [3, 7, 0xB].map(|handle| server.handles.inheritable(handle)),
            [Some(true); 3]
        );
        let (status, data) = server.call(Api::OpenConsole, &[1, 0, 0, 0, 0]);
        assert_eq!((status, data[4]), (0, 0xF));
        assert_eq!(server.handles.inheritable(0xF), Some(false));
        let (status, data) = server.call(
            Api::DupHandle,
            &[3, 0, 1, DUPLICATE_SAME_ACCESS as usize, 0],
        );
        assert_eq!((status, data[4]), (0, 0x13));
        assert_eq!(server.handles.inheritable(0x13), Some(true));
        // The mask decides what changes; the inheritance alone is a console handle's.
        assert_eq!(server.call(Api::SetHandleInformation, &[7, 2, 0]).0, 0);
        assert_eq!(server.handles.inheritable(7), Some(true));
        assert_eq!(server.call(Api::SetHandleInformation, &[7, 1, 0]).0, 0);
        assert_eq!(server.handles.inheritable(7), Some(false));
        assert_eq!(server.call(Api::SetHandleInformation, &[0xF, 3, 3]).0, 0);
        assert_eq!(server.handles.inheritable(0xF), Some(true));
        assert_eq!(
            server.call(Api::SetHandleInformation, &[0x17, 1, 1]).0,
            STATUS_INVALID_HANDLE
        );
        assert_eq!(
            server.call(Api::SetHandleInformation, &[0x17, 0, 0]).0,
            STATUS_INVALID_HANDLE
        );
        // Asked back: the inheritance alone, never a protection from close.
        let (status, data) = server.call(Api::GetHandleInformation, &[0xF, 0]);
        assert_eq!((status, data[1]), (0, 1));
        let (status, data) = server.call(Api::GetHandleInformation, &[7, 0]);
        assert_eq!((status, data[1]), (0, 0));
        assert_eq!(
            server.call(Api::GetHandleInformation, &[0x17, 0]).0,
            STATUS_INVALID_HANDLE
        );
        let child = server.handles.inherited();
        assert_eq!(
            [3, 7, 0xB, 0xF, 0x13].map(|handle| child.kind(handle)),
            [
                Some(Kind::Input),
                None,
                Some(Kind::Output),
                Some(Kind::Output),
                Some(Kind::Input)
            ]
        );
        assert!(child.logged(3) && child.logged(0x13) && !child.logged(0xF));
        assert_eq!(child.inheritable(0xF), Some(true));
        assert_eq!(server.handles.close(0xF), Ok(()));
        assert_eq!(server.handles.inheritable(0xF), None);
        let mut reopened = server.handles;
        assert_eq!(reopened.open(Kind::Output, false), Ok(0xF));
        assert_eq!(
            reopened.inheritable(0xF),
            Some(false),
            "a closed slot keeps no inheritance"
        );
    }

    #[test]
    fn handles_open_in_the_lowest_free_slot() {
        let mut handles = Handles::empty();
        assert_eq!(handles.kind(3), None);
        assert_eq!(handles.open(Kind::Output, false), Ok(3));
        assert_eq!(handles.open(Kind::Input, false), Ok(7));
        assert_eq!(handles.close(3), Ok(()));
        assert_eq!(
            handles.open(Kind::Input, false),
            Ok(3),
            "the freed slot first"
        );
        assert_eq!(
            handles.kind(3),
            Some(Kind::Input),
            "the new kind, not the old"
        );
        while handles.open(Kind::Output, false).is_ok() {}
        assert_eq!(handles.open(Kind::Input, false), Err(STATUS_NO_MEMORY));
        assert_eq!(handles.kind((31 << 2) | 3), Some(Kind::Output));
    }

    /// CONIN$ and CONOUT$ open new handles on the input and screen buffers; the input-wait handle
    /// is the client's.
    #[test]
    fn the_console_opens_by_name_and_hands_its_wait_handle() {
        let mut server = Server::new();
        let (status, data) = server.call(Api::OpenConsole, &[0, 0xC000_0000, 0, 3, 0]);
        assert_eq!((status, data[4]), (0, 0xF));
        assert_eq!(server.handles.kind(0xF), Some(Kind::Input));
        assert_eq!(
            server.call(Api::OpenConsole, &[1, 0xC000_0000, 0, 3, 0]).1[4],
            0x13
        );
        assert_eq!(server.handles.kind(0x13), Some(Kind::Output));
        // Only the standard handles, and their duplicates, write to the serial line too.
        assert!(!server.handles.logged(0x13));
        assert!(server.handles.logged(7) && server.handles.logged(0xB));
        let duplicate = server
            .handles
            .duplicate(7, 0, false, DUPLICATE_SAME_ACCESS)
            .unwrap();
        assert!(server.handles.logged(duplicate));
        let duplicate = server
            .handles
            .duplicate(0x13, 0, false, DUPLICATE_SAME_ACCESS)
            .unwrap();
        assert!(!server.handles.logged(duplicate));
        assert_eq!(
            server.call(Api::GetInputWaitHandle, &[0]),
            (0, [WAIT_HANDLE as usize, 0, 0, 0, 0, 0, 0, 0, 0])
        );
        assert!(!server.console.input_waiting());
        server.queue("a", true);
        assert!(server.console.input_waiting());
    }
}
