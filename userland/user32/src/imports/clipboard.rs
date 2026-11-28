//! win32k's clipboard services.

use rtl::status::{checked, written, NtStatus};

use super::{raw, UserBuffer};

/// NtUserOpenClipboard: the clipboard open for the calling thread, with `window` (0 for none).
pub fn open_clipboard(window: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserOpenClipboard(window) })
}

/// NtUserCloseClipboard: the clipboard closed.
pub fn close_clipboard() -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserCloseClipboard() })
}

/// NtUserEmptyClipboard: the clipboard emptied.
pub fn empty_clipboard() -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserEmptyClipboard() })
}

/// NtUserConvertMemHandle: a data object of the `length` bytes at `data` (a locked global memory
/// block's): its handle.
pub fn convert_mem_handle(data: usize, length: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the bytes through its fault-tolerant copies, and writes the handle
    // into the local.
    written(|handle| unsafe { raw::NtUserConvertMemHandle(data, length as u32, handle) })
}

/// NtUserSetClipboardData: the data object `data` put under `format`.
pub fn set_clipboard_data(format: u32, data: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetClipboardData(format, data) })
}

/// NtUserGetClipboardData: `format`'s data object and its length (0 and 0 for none).
pub fn get_clipboard_data(format: u32) -> Result<(u32, usize), NtStatus> {
    let (mut data, mut length) = (0u32, 0u32);
    // SAFETY: the kernel writes the two locals.
    checked(unsafe { raw::NtUserGetClipboardData(format, &raw mut data, &raw mut length) })?;
    Ok((data, length as usize))
}

/// NtUserCreateLocalMemHandle: the data object `data`'s bytes into `buffer`.
pub fn create_local_mem_handle(data: u32, buffer: UserBuffer) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the buffer through its fault-tolerant copies (no memory this DLL
    // holds a reference into), and the length into the local.
    written(|needed| unsafe {
        raw::NtUserCreateLocalMemHandle(data, buffer.at, buffer.length, needed)
    })
    .map(|_: u32| ())
}

/// NtUserIsClipboardFormatAvailable: whether the clipboard has `format`.
pub fn is_clipboard_format_available(format: u32) -> Result<bool, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|available| unsafe { raw::NtUserIsClipboardFormatAvailable(format, available) })
        .map(|available: u32| available != 0)
}

/// NtUserCountClipboardFormats: how many formats the clipboard has.
pub fn count_clipboard_formats() -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|count| unsafe { raw::NtUserCountClipboardFormats(count) })
}

/// NtUserGetClipboardOwner: the clipboard's owner (0 for none).
pub fn clipboard_owner() -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|window| unsafe { raw::NtUserGetClipboardOwner(window) })
}

/// NtUserGetOpenClipboardWindow: the window the clipboard is open with (0 for none).
pub fn open_clipboard_window() -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|window| unsafe { raw::NtUserGetOpenClipboardWindow(window) })
}

/// NtUserRegisterWindowMessage: the atom of the NUL-terminated UTF-16 name at `name`.
pub fn register_window_message(name: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the name through its fault-tolerant copies, and writes the local.
    written(|atom| unsafe { raw::NtUserRegisterWindowMessage(name, atom) })
}

/// NtUserGetClipboardFormatName: the registered `format`'s name into `name` (its length in units
/// holding the NUL too, the name cut to fit): the units copied before the NUL.
pub fn clipboard_format_name(format: u32, name: UserBuffer) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the buffer through its fault-tolerant copies (no memory this DLL
    // holds a reference into), and the count into the local.
    written(|copied| unsafe {
        raw::NtUserGetClipboardFormatName(format, name.at, name.length / 2, copied)
    })
}
