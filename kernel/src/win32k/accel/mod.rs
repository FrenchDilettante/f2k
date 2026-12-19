//! Keyboard accelerators: the accelerator tables behind HACCELs, the translation of a keyboard
//! message into the command it stands for, and the services user32's accelerator calls come
//! through.
//!
//! A table is a record in the table pool ([`Accelerators`], a slot pool: [`crate::slots`]), named
//! by an id with a uniqueness count ([`TableId`]), with a handle into the user handle table
//! ([`super::handle`]). It holds its entries (rtl::accel's ACCEL, a character entry's key a UTF-16
//! unit) and belongs to the process that made it, which takes it at its end. The pool grows a
//! chunk of the nonpaged pool at a time and keeps its peak; only memory bounds it. An id a table
//! was destroyed under, or one naming no slot at all, finds nothing.
//!
//! A table has as many entries as its maker gives it, as Windows 2000's, a variable-size object of
//! win32k's heap, has: the record holds up to [`table::INLINE`] of them itself, and a longer
//! table's live in a block of the nonpaged pool sized to them, taken when the table is made and
//! given back when it is destroyed (by DestroyAcceleratorTable or at its process's end), so a
//! process leaves no page behind it. Only memory bounds a table.
//!
//! LoadAccelerators answers the same table for every load of one resource, until as many
//! DestroyAcceleratorTable calls as loads have gone (Windows documents DestroyAcceleratorTable's
//! answer as nonzero only then; the load section's capture shows the same handle four times).
//! Windows 2000's user32 keeps that cache of loaded tables itself, a list in the process; F2K keeps
//! it with the table, its resource (the module and the resource data's address, which names the
//! resource in the module) and its load count in the record, behind the window manager's lock, so
//! user32 has no process-wide list to lock.
//!
//! A made table holds its entries as the caller gave them, a last-entry flag (0x80) in an entry's
//! fVirt included: the copy reads them back with the flag dropped, and the translation walks them
//! only up to the first flag ([`walked`]).
//!
//! TranslateAccelerator ([`find_command`], [`translate`]) matches the message against the table
//! (rtl::accel's [`find`](rtl::accel::find), the modifiers from the thread's key state) and sends
//! the window WM_COMMAND, its wParam's high word 1, its low word the command. When the window's
//! menu holds an item of that command, WM_INITMENU and WM_INITMENUPOPUP are sent first, as if the
//! menu were being opened, and a grayed or disabled item, or a disabled window, gets no WM_COMMAND:
//! the accelerator is still translated. The messages go through the session
//! ([`super::queue::QueueSession`]), queued for the window's thread as every message the window
//! manager sends is; so a WM_INITMENUPOPUP handler that enables the item comes too late for this
//! translation (the item's state is read when the decision runs), which Windows 2000's synchronous
//! send would see.
//!
//! The modifiers are the thread's key state's ([`modifiers`], [`super::input`]). Seam recorded:
//! the window menu (the system menu), whose commands are sent as WM_SYSCOMMAND: there is none
//! yet.
//!
//! The services (F2K's argument lists, see [`crate::win32k`]; Windows 2000's numbers):
//!
//! - NtUserCreateAcceleratorTable (0x1148): a table of the caller's ACCEL entries; with a resource
//!   (LoadAccelerators's), the table already loaded from it, its load count up;
//! - NtUserCopyAcceleratorTable (0x1146): a table's entry count, or its entries;
//! - NtUserDestroyAcceleratorTable (0x1155): a table's load count down, the table destroyed with
//!   its last;
//! - NtUserTranslateAccelerator (0x1223): a keyboard message translated for a window.
//!
//! A failure names the Win32 error code of the decision ([`Failure`]'s variants), which the
//! service answers in a FACILITY_NTWIN32 status ([`Failure::status`]) for user32 to report as is:
//! ERROR_INVALID_WINDOW_HANDLE for a window naming nothing, ERROR_INVALID_ACCEL_HANDLE for a table
//! naming nothing.

mod services;
mod table;

use rtl::accel::{Accel, Modifiers, ACCEL_LAST};
use rtl::menu::{MF_DISABLED, MF_GRAYED};
use rtl::user::{WM_COMMAND, WM_INITMENU, WM_INITMENUPOPUP, WS_DISABLED};
use rtl::winerror::{
    ERROR_INVALID_ACCEL_HANDLE,
    ERROR_INVALID_PARAMETER,
    ERROR_INVALID_WINDOW_HANDLE,
    ERROR_NOT_ENOUGH_MEMORY,
    ERROR_NO_MORE_USER_HANDLES,
};
pub use services::{
    copy_accelerator_table,
    create_accelerator_table,
    destroy_accelerator_table,
    translate_accelerator,
};
pub use table::{Accelerators, TableId};
#[cfg(target_arch = "x86")]
pub use table::Source;

use super::menu::ItemRef;
use super::window::{Message, Payload, Session, WindowId, WindowManager};
use crate::sched::thread::ThreadId;
use crate::status::*;

/// Why an accelerator operation failed: the Win32 error code (winerror.h) the decision reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// ERROR_NOT_ENOUGH_MEMORY (8): the pool could not grow.
    NotEnoughMemory,
    /// ERROR_INVALID_PARAMETER (87): no entries, or more than the table was made for.
    InvalidParameter,
    /// ERROR_INVALID_WINDOW_HANDLE (1400).
    InvalidWindowHandle,
    /// ERROR_INVALID_ACCEL_HANDLE (1403).
    InvalidAccelHandle,
    /// ERROR_NO_MORE_USER_HANDLES (1158): the process holds its quota's worth of USER objects, or
    /// the user handle table is at its ceiling.
    NoMoreUserHandles,
}

impl Failure {
    /// The Win32 error code (winerror.h) the decision reports.
    pub const fn code(self) -> u32 {
        match self {
            Failure::NotEnoughMemory => ERROR_NOT_ENOUGH_MEMORY,
            Failure::InvalidParameter => ERROR_INVALID_PARAMETER,
            Failure::InvalidWindowHandle => ERROR_INVALID_WINDOW_HANDLE,
            Failure::InvalidAccelHandle => ERROR_INVALID_ACCEL_HANDLE,
            Failure::NoMoreUserHandles => ERROR_NO_MORE_USER_HANDLES,
        }
    }

    /// The NTSTATUS the service answers: the Win32 error itself ([`Failure::code`]) in a
    /// FACILITY_NTWIN32 status, which user32 hands to GetLastError as is.
    pub const fn status(self) -> NtStatus {
        NtStatus::from_win32(self.code())
    }
}

/// The modifiers down for a translation on the thread `thread`: its key state's Shift, Ctrl and
/// Alt, as of its last key message read or as SetKeyboardState set them.
pub fn modifiers(manager: &WindowManager, thread: ThreadId) -> Modifiers {
    manager.windows.thread(thread).keys.modifiers()
}

/// The entries a translation walks: those up to the first carrying the last-entry flag, that one
/// included (the flag ends the walk).
fn walked(entries: &[Accel]) -> &[Accel] {
    let end = entries
        .iter()
        .position(|entry| entry.virt & ACCEL_LAST as u8 != 0)
        .map_or(entries.len(), |at| at + 1);
    &entries[..end]
}

/// TranslateAccelerator's match: the message `message` (its wParam `key`) on the thread `thread`,
/// matched against the table `table` for the window `window`; the window and the matched entry's
/// command, none when nothing matched. A null window translates nothing; a table naming nothing is
/// ERROR_INVALID_ACCEL_HANDLE, checked first (the translate section's capture: a null table is
/// 1403, a null window answers FALSE with no error).
pub fn find_command(
    manager: &WindowManager,
    thread: ThreadId,
    window: u32,
    table: u32,
    message: u32,
    key: u32,
) -> Result<Option<(WindowId, u32)>, Failure> {
    let table = manager.accels.table_of(&manager.windows.handles, table)?;
    if window == 0 {
        return Ok(None);
    }
    let target = manager
        .windows
        .window_from_handle(window)
        .ok_or(Failure::InvalidWindowHandle)?;
    let modifiers = modifiers(manager, thread);
    Ok(rtl::accel::find(
        walked(manager.accels.entries(table)),
        message,
        key,
        modifiers,
    )
    .map(|entry| (target, u32::from(entry.cmd))))
}

/// TranslateAccelerator's decision once an entry matched ([`find_command`]): the command `command`
/// sent to the window `target`, its menu's messages first when it holds an item of the command.
pub fn translate(s: &mut dyn Session, target: WindowId, command: u32) {
    let send = |s: &mut dyn Session, message: u32, wparam: u32, lparam: i32| {
        s.send(
            target,
            &mut Message {
                message,
                wparam,
                lparam,
                payload: Payload::None,
            },
        );
    };

    // The window's menu, when it holds an item of the command: opened, as far as its messages go.
    let mut enabled = true;
    let windows = s.windows();
    let bar = windows.window_menu(target);
    if !windows.window_is_child(target) && bar != 0 {
        if let Ok(bar_id) = windows.menu_of(bar) {
            if let Some((holder, position)) = windows.menus.find(bar_id, ItemRef::Command(command))
            {
                let state = windows
                    .menus
                    .query_item(holder, ItemRef::Position(position as u32))
                    .map_or(0, |item| item.state);
                enabled = state & (MF_GRAYED | MF_DISABLED) == 0;
                let popup = (holder != bar_id).then(|| {
                    let index = windows.menus.position_in(bar_id, holder).unwrap_or(0);
                    (windows.menus.handle_of(holder), index)
                });
                send(s, WM_INITMENU, bar, 0);
                if let Some((popup, index)) = popup {
                    send(s, WM_INITMENUPOPUP, popup, index as i32);
                }
            }
        }
    }
    let windows = s.windows();
    if enabled && windows.is_live(target) && windows.window_style(target) & WS_DISABLED == 0 {
        send(s, WM_COMMAND, (1 << 16) | command, 0);
    }
}

#[cfg(test)]
mod tests {
    use rtl::user::WM_KEYDOWN;

    use super::*;

    /// The walk over a table's entries stops at the first carrying the last-entry flag, that one
    /// included; with no flag it covers every entry.
    #[test]
    fn the_walk_stops_at_the_last_entry_flag() {
        let entries = [
            Accel {
                virt: 0x81,
                pad: 0,
                key: 0x75, // VK_F6
                cmd: 421,
            },
            Accel {
                virt: 0x01,
                pad: 0,
                key: 0x76, // VK_F7
                cmd: 422,
            },
        ];
        assert_eq!(walked(&entries).len(), 1);
        assert_eq!(
            rtl::accel::find(walked(&entries), WM_KEYDOWN, 0x75, Modifiers::default())
                .map(|entry| entry.cmd),
            Some(421)
        );
        assert_eq!(
            rtl::accel::find(walked(&entries), WM_KEYDOWN, 0x76, Modifiers::default()),
            None,
            "F7 is past the flag"
        );
        let unflagged: std::vec::Vec<Accel> = entries
            .iter()
            .map(|entry| Accel {
                virt: entry.virt & 0x7F,
                ..*entry
            })
            .collect();
        assert_eq!(walked(&unflagged).len(), 2);
    }
}
