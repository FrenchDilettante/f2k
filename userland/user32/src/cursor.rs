//! The cursors: the stock cursors LoadCursor answers.
//!
//! The stock cursors are the system's records in win32k (made at its boot, as Windows 2000 loads
//! them from user32's resources): LoadCursor with no module finds the one of its IDC_ id there
//! (NtUserFindExistingCursorIcon on the module 0), and a class names it to the kernel as any other
//! cursor. A module's cursors are a seam: LoadCursor loads none yet.

use rtl::icon::{ICON_SIZE, RT_CURSOR};
// ERROR_RESOURCE_TYPE_NOT_FOUND: LoadCursor's answer for a stock cursor id there is none of.
use rtl::winerror::ERROR_RESOURCE_TYPE_NOT_FOUND;

use crate::{failed, imports, spec, NameA};

/// The system's stock cursor or icon (`kind` RT_CURSOR or RT_ICON) of the IDC_ or IDI_ id `id`:
/// its handle, NULL with ERROR_RESOURCE_TYPE_NOT_FOUND for an id that names none.
pub fn stock(id: u16, kind: u16) -> usize {
    match imports::find_existing_cursor_icon(0, usize::from(id), ICON_SIZE, ICON_SIZE, kind) {
        Ok(0) => failed(ERROR_RESOURCE_TYPE_NOT_FOUND),
        Ok(handle) => Some(handle),
        Err(status) => failed(imports::dos_error(status)),
    }
    .unwrap_or(0)
}

/// LoadCursorA: a stock cursor (no module, an IDC_ id); see [`load_cursor`].
///
/// # Safety
///
/// `name` is a resource id or a NUL-terminated string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadCursorA")]
pub unsafe extern "system" fn load_cursor_a(instance: usize, name: *const u8) -> usize {
    // SAFETY: the caller's contract.
    let id = match unsafe { NameA::new(name) } {
        NameA::Id(id) => Some(id),
        NameA::Text(_) => None,
    };
    load_cursor(&spec::LoadCursorA, instance, name as usize, id)
}

/// LoadCursorW: a stock cursor (no module, an IDC_ id); see [`load_cursor`].
#[unsafe(export_name = "f2k_export_LoadCursorW")]
pub extern "system" fn load_cursor_w(instance: usize, name: *const u16) -> usize {
    let raw = name as usize;
    let id = (raw >> 16 == 0).then_some(raw as u16);
    load_cursor(&spec::LoadCursorW, instance, raw, id)
}

/// LoadCursor's core: with no module, the stock cursor the id names (the same handle from either
/// form), NULL with ERROR_RESOURCE_TYPE_NOT_FOUND for an id that names none (as the guiwin capture
/// shows); a module's cursor, or one by name, goes to the stub routine (LoadCursor reads no
/// cursor resource yet).
fn load_cursor(entry: &rtl::stub::Entry, instance: usize, raw: usize, id: Option<u16>) -> usize {
    match (instance, id) {
        (0, Some(id)) => stock(id, RT_CURSOR),
        _ => {
            let reason = "cursors from a module's resources: no cursor resource is read yet";
            // SAFETY: the arguments as the export's kinds read them: a handle and an address,
            // neither read as memory.
            unsafe { crate::stub::stubbed(entry, reason, &[instance as u64, raw as u64]) as usize }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::LAST_ERROR;

    const UNSET: u32 = 0xF2F2_F2F2;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
    }

    /// The stock cursors: the system's, the same handle from either form; another id is 1813; a
    /// module's cursor is a stub.
    ///
    /// Pins: user32.LoadCursorA, user32.LoadCursorW
    #[test]
    fn the_stock_cursors_are_the_systems() {
        arm();
        // SAFETY: a resource id.
        let arrow = unsafe { load_cursor_a(0, 32512 as *const u8) };
        assert_ne!(arrow, 0);
        assert_eq!(load_cursor_w(0, 32512 as *const u16), arrow);
        assert_eq!(last_error(), UNSET);
        // SAFETY: a resource id.
        assert_eq!(unsafe { load_cursor_a(0, 32767 as *const u8) }, 0);
        assert_eq!(last_error(), ERROR_RESOURCE_TYPE_NOT_FOUND);
        assert_eq!(load_cursor_w(0x40_0000, 1 as *const u16), 0);
        assert_eq!(last_error(), rtl::winerror::ERROR_CALL_NOT_IMPLEMENTED);
    }
}
