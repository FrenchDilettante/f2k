//! DlgDirList, DlgDirSelectEx and GetListBoxInfo.

use rtl::edge::{InStr, InWStr, OutBuf};
use rtl::user::WM_SETREDRAW;
use rtl::winerror::ERROR_INVALID_PARAMETER;

use super::consts::{
    DDL_DIRECTORY,
    DDL_DRIVES,
    DDL_EXCLUSIVE,
    DDL_POSTMSGS,
    ERROR_LISTBOX_ID_NOT_FOUND,
    FILE_ATTRIBUTE_DIRECTORY,
    FILE_BITS,
    LB_DIR,
    LB_ERR,
    LB_GETCURSEL,
    LB_GETLISTBOXINFO,
    LB_GETTEXT,
    LB_GETTEXTLEN,
    LB_RESETCONTENT,
};
use super::dir::{terminated, until_nul};
use super::state::is_list_box;
use crate::imports;
use crate::{answered, message, procedure, window};

/// The units of a path's directory part and its file part: split after the last backslash or colon.
fn split_path(path: &[u16]) -> (&[u16], &[u16]) {
    match path
        .iter()
        .rposition(|&unit| unit == u16::from(b'\\') || unit == u16::from(b':'))
    {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => (&[], path),
    }
}

/// Whether `units` hold a wildcard.
fn has_wildcard(units: &[u16]) -> bool {
    units
        .iter()
        .any(|&unit| unit == u16::from(b'*') || unit == u16::from(b'?'))
}

/// The messages DlgDirList and DlgDirSelectEx send their control: a list box's, or a combo box's
/// (DlgDirListComboBox, DlgDirSelectComboBoxEx).
pub struct DirMessages {
    reset: u32,
    dir: u32,
    get_selection: u32,
    get_text_length: u32,
    get_text: u32,
}

/// A list box's: LB_RESETCONTENT, LB_DIR, LB_GETCURSEL, LB_GETTEXTLEN, LB_GETTEXT.
pub const LIST_DIR_MESSAGES: DirMessages = DirMessages {
    reset: LB_RESETCONTENT,
    dir: LB_DIR,
    get_selection: LB_GETCURSEL,
    get_text_length: LB_GETTEXTLEN,
    get_text: LB_GETTEXT,
};

/// A combo box's: CB_RESETCONTENT, CB_DIR, CB_GETCURSEL, CB_GETLBTEXTLEN, CB_GETLBTEXT.
pub const COMBO_DIR_MESSAGES: DirMessages = DirMessages {
    reset: crate::combobox::CB_RESETCONTENT,
    dir: crate::combobox::CB_DIR,
    get_selection: crate::combobox::CB_GETCURSEL,
    get_text_length: crate::combobox::CB_GETLBTEXTLEN,
    get_text: crate::combobox::CB_GETLBTEXT,
};

/// DlgDirList's core over the wide `path`: the current directory changed to its directory part,
/// the list `list_id` of `dialog` filled (LB_DIR of the file part for files, then the directories
/// and the drives, as `attributes` asks), the static `static_id` given the current directory.
/// Answers the result and the file part to write back (uppercased; "*.*" for none); none when the
/// directory cannot be entered (result 0, SetCurrentDirectory's error left).
fn dlg_dir_list(
    messages: &DirMessages,
    dialog: usize,
    path: &[u16],
    list_id: i32,
    static_id: i32,
    attributes: u32,
) -> (i32, Option<[u16; 264]>) {
    let star_dot_star = [u16::from(b'*'), u16::from(b'.'), u16::from(b'*')];
    let (directory, file) = split_path(path);
    if !directory.is_empty() {
        // "C:\": the root itself; "dir\": the directory without its backslash.
        let trimmed = if directory.len() > 1
            && directory.last() == Some(&u16::from(b'\\'))
            && directory[directory.len() - 2] != u16::from(b':')
        {
            &directory[..directory.len() - 1]
        } else {
            directory
        };
        let Some(enter) = terminated::<264>(trimmed) else {
            imports::set_last_error(ERROR_INVALID_PARAMETER);
            return (0, None);
        };
        if !imports::set_current_directory(&enter[..=trimmed.len()]) {
            return (0, None);
        }
    }
    let mut file_part = if file.is_empty() {
        terminated::<264>(&star_dot_star)
    } else {
        terminated::<264>(file)
    };
    // A file part naming a directory (no wildcard) is entered, its files listed.
    if let Some(name) = file_part {
        let length = until_nul(&name).len();
        if !has_wildcard(until_nul(&name))
            && imports::file_attributes(&name[..=length])
                .is_some_and(|found| found & FILE_ATTRIBUTE_DIRECTORY != 0)
            && imports::set_current_directory(&name[..=length])
        {
            file_part = terminated::<264>(&star_dot_star);
        }
    }
    let Some(mut file_part) = file_part else {
        imports::set_last_error(ERROR_INVALID_PARAMETER);
        return (0, None);
    };
    let length = until_nul(&file_part).len();
    // SAFETY: the local buffer, terminated within it.
    unsafe { crate::string::char_upper_buff_w(file_part.as_mut_ptr(), length as u32) };
    if list_id != 0 {
        let list = crate::dialog::get_dlg_item(dialog, list_id);
        if list == 0 {
            imports::set_last_error(ERROR_LISTBOX_ID_NOT_FOUND);
            return (1, Some(file_part));
        }
        let send = |message: u32, wparam: u32, lparam: i32| {
            message::send(list, message, wparam, lparam).unwrap_or(0)
        };
        send(messages.reset, 0, 0);
        send(WM_SETREDRAW, 0, 0);
        let exclusive = attributes & DDL_EXCLUSIVE != 0;
        if !exclusive || attributes & FILE_BITS != 0 {
            send(
                messages.dir,
                attributes & !(DDL_DIRECTORY | DDL_DRIVES | DDL_POSTMSGS),
                file_part.as_ptr() as usize as i32,
            );
        }
        let star = terminated::<4>(&star_dot_star).unwrap_or_default();
        if attributes & DDL_DIRECTORY != 0 {
            send(
                messages.dir,
                DDL_DIRECTORY | DDL_EXCLUSIVE,
                star.as_ptr() as usize as i32,
            );
        }
        if attributes & DDL_DRIVES != 0 {
            send(
                messages.dir,
                DDL_DRIVES | DDL_EXCLUSIVE,
                star.as_ptr() as usize as i32,
            );
        }
        send(WM_SETREDRAW, 1, 0);
    }
    if static_id != 0 {
        let mut current = [0u16; 264];
        let length = imports::current_directory(&mut current[..263]);
        if length > 0 && length < 263 {
            crate::dialog::set_dlg_item_text_w(dialog, static_id, current.as_ptr());
        }
    }
    (1, Some(file_part))
}

/// DlgDirListW (see [`dlg_dir_list`]), the file part written back into `path`; TRUE, or FALSE with
/// the last error when the directory cannot be entered (a missing list box: TRUE with
/// ERROR_LISTBOX_ID_NOT_FOUND).
///
/// # Safety
///
/// `path` is the caller's NUL-terminated buffer, writable over its length, or null.
#[unsafe(export_name = "f2k_export_DlgDirListW")]
pub unsafe extern "system" fn dlg_dir_list_w(
    dialog: usize,
    path: *mut u16,
    list_id: i32,
    static_id: i32,
    attributes: u32,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe {
        dlg_dir_list_with_w(
            &LIST_DIR_MESSAGES,
            dialog,
            path,
            list_id,
            static_id,
            attributes,
        )
    }
}

/// DlgDirListW's (or DlgDirListComboBoxW's, by `messages`) core over the caller's wide path.
///
/// # Safety
///
/// As DlgDirListW's.
pub unsafe fn dlg_dir_list_with_w(
    messages: &DirMessages,
    dialog: usize,
    path: *mut u16,
    list_id: i32,
    static_id: i32,
    attributes: u32,
) -> i32 {
    if path.is_null() {
        return dlg_dir_list(messages, dialog, &[], list_id, static_id, attributes).0;
    }
    // SAFETY: the caller's terminated buffer (the contract).
    let text = unsafe { InWStr::new(path) }.units();
    let mut whole = [0u16; 1024];
    if text.len() > whole.len() {
        imports::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    text.copy_to(&mut whole[..text.len()]);
    let (answer, written) = dlg_dir_list(
        messages,
        dialog,
        &whole[..text.len()],
        list_id,
        static_id,
        attributes,
    );
    if let Some(file) = written {
        let file = until_nul(&file);
        let room = file.len().min(text.len());
        // SAFETY: the caller's buffer, writable over its old length (the file part is no longer).
        let mut out = unsafe { OutBuf::new(path, room + 1) };
        out.put(&file[..room]);
        out.set(room, 0);
    }
    answer
}

/// DlgDirListA: DlgDirListW's over the narrow path, the file part written back narrow.
///
/// # Safety
///
/// As DlgDirListW's, narrow.
#[unsafe(export_name = "f2k_export_DlgDirListA")]
pub unsafe extern "system" fn dlg_dir_list_a(
    dialog: usize,
    path: *mut u8,
    list_id: i32,
    static_id: i32,
    attributes: u32,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe {
        dlg_dir_list_with_a(
            &LIST_DIR_MESSAGES,
            dialog,
            path,
            list_id,
            static_id,
            attributes,
        )
    }
}

/// DlgDirListA's (or DlgDirListComboBoxA's, by `messages`) core over the caller's narrow path.
///
/// # Safety
///
/// As DlgDirListA's.
pub unsafe fn dlg_dir_list_with_a(
    messages: &DirMessages,
    dialog: usize,
    path: *mut u8,
    list_id: i32,
    static_id: i32,
    attributes: u32,
) -> i32 {
    if path.is_null() {
        return dlg_dir_list(messages, dialog, &[], list_id, static_id, attributes).0;
    }
    // SAFETY: the caller's terminated buffer (the contract).
    let text = unsafe { InStr::new(path) };
    let room = text.bytes().len();
    let Some((answer, written)) = crate::with_wide(text.bytes(), |units| {
        dlg_dir_list(messages, dialog, units, list_id, static_id, attributes)
    }) else {
        return 0;
    };
    if let Some(file) = written {
        // SAFETY: the caller's buffer, writable over its old length and its terminator.
        let mut out = unsafe { OutBuf::new(path, room + 1) };
        procedure::put_narrow(&mut out, until_nul(&file));
    }
    answer
}

/// DlgDirSelectEx's core: the selected entry of the list `list_id` of `dialog` as a path into
/// `out`, cut to fit ("[name]" as "name\", "[-x-]" as "x:", a file without an extension with a dot
/// after it); whether it is a directory or a drive. Nothing selected: `out` untouched, FALSE.
fn dlg_dir_select(messages: &DirMessages, dialog: usize, out: &mut [u16], list_id: i32) -> i32 {
    let list = crate::dialog::get_dlg_item(dialog, list_id);
    if list == 0 || out.is_empty() {
        return 0;
    }
    let selected = message::send(list, messages.get_selection, 0, 0).unwrap_or(LB_ERR);
    if selected < 0 {
        return 0;
    }
    let length =
        message::send(list, messages.get_text_length, selected as u32, 0).unwrap_or(LB_ERR);
    if !(0..260).contains(&length) {
        return 0;
    }
    let mut text = [0u16; 264];
    message::send(
        list,
        messages.get_text,
        selected as u32,
        text.as_mut_ptr() as usize as i32,
    );
    let text = until_nul(&text);
    let mut path = [0u16; 266];
    let (length, directory) = if text.first() == Some(&u16::from(b'[')) && text.len() >= 2 {
        let inner = &text[1..text.len() - usize::from(text.last() == Some(&u16::from(b']')))];
        if inner.len() == 3 && inner[0] == u16::from(b'-') && inner[2] == u16::from(b'-') {
            path[0] = inner[1];
            path[1] = u16::from(b':');
            (2, true)
        } else {
            path[..inner.len()].copy_from_slice(inner);
            path[inner.len()] = u16::from(b'\\');
            (inner.len() + 1, true)
        }
    } else {
        path[..text.len()].copy_from_slice(text);
        if text.contains(&u16::from(b'.')) {
            (text.len(), false)
        } else {
            path[text.len()] = u16::from(b'.');
            (text.len() + 1, false)
        }
    };
    let length = length.min(out.len() - 1);
    out[..length].copy_from_slice(&path[..length]);
    out[length] = 0;
    directory as i32
}

/// DlgDirSelectExW: [`dlg_dir_select`] into the caller's buffer of `count` units.
///
/// # Safety
///
/// `buffer` holds `count` writable units.
#[unsafe(export_name = "f2k_export_DlgDirSelectExW")]
pub unsafe extern "system" fn dlg_dir_select_ex_w(
    dialog: usize,
    buffer: *mut u16,
    count: i32,
    list_id: i32,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { dlg_dir_select_with_w(&LIST_DIR_MESSAGES, dialog, buffer, count, list_id) }
}

/// DlgDirSelectExW's (or DlgDirSelectComboBoxExW's, by `messages`) core.
///
/// # Safety
///
/// As DlgDirSelectExW's.
pub unsafe fn dlg_dir_select_with_w(
    messages: &DirMessages,
    dialog: usize,
    buffer: *mut u16,
    count: i32,
    list_id: i32,
) -> i32 {
    if buffer.is_null() || count <= 0 {
        return 0;
    }
    let mut path = [0u16; 266];
    let room = (count as usize).min(path.len());
    // A copy of the caller's buffer: nothing selected leaves it as it was.
    let answer = dlg_dir_select(messages, dialog, &mut path[..room], list_id);
    let length = until_nul(&path[..room]).len();
    if length > 0 || answer != 0 {
        // SAFETY: the caller's buffer of `count` units (the contract).
        let mut out = unsafe { OutBuf::new(buffer, count as usize) };
        out.put(&path[..length]);
        out.set(length, 0);
    }
    answer
}

/// DlgDirSelectExA: DlgDirSelectExW's into a wide buffer, written back narrow whatever it holds
/// (nothing selected: the empty string).
///
/// # Safety
///
/// `buffer` holds `count` writable bytes.
#[unsafe(export_name = "f2k_export_DlgDirSelectExA")]
pub unsafe extern "system" fn dlg_dir_select_ex_a(
    dialog: usize,
    buffer: *mut u8,
    count: i32,
    list_id: i32,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { dlg_dir_select_with_a(&LIST_DIR_MESSAGES, dialog, buffer, count, list_id) }
}

/// DlgDirSelectExA's (or DlgDirSelectComboBoxExA's, by `messages`) core.
///
/// # Safety
///
/// As DlgDirSelectExA's.
pub unsafe fn dlg_dir_select_with_a(
    messages: &DirMessages,
    dialog: usize,
    buffer: *mut u8,
    count: i32,
    list_id: i32,
) -> i32 {
    if buffer.is_null() || count <= 0 {
        return 0;
    }
    let mut path = [0u16; 266];
    let room = (count as usize).min(path.len());
    let answer = dlg_dir_select(messages, dialog, &mut path[..room], list_id);
    // SAFETY: the caller's buffer of `count` bytes (the contract).
    let mut out = unsafe { OutBuf::new(buffer, count as usize) };
    procedure::put_narrow(&mut out, until_nul(&path[..room]));
    answer
}

/// GetListBoxInfo: LB_GETLISTBOXINFO's answer; 0 with 1400 for no window, with
/// ERROR_INVALID_PARAMETER for a window that is no list box.
#[unsafe(export_name = "f2k_export_GetListBoxInfo")]
pub extern "system" fn get_list_box_info(window: usize) -> u32 {
    if answered(window::window_info(window)).is_none() {
        return 0;
    }
    if !is_list_box(window) {
        imports::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    message::send(window, LB_GETLISTBOXINFO, 0, 0).unwrap_or(0) as u32
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// A directory's entry is "name\", a drive's "x:", a file without an extension gets a dot.
    #[test]
    fn paths_split_at_the_last_separator() {
        let path = wide("f2klbdir\\*.txt");
        let (directory, file) = split_path(&path);
        assert_eq!(directory, &wide("f2klbdir\\")[..]);
        assert_eq!(file, &wide("*.txt")[..]);
        let star = wide("*");
        let (directory, file) = split_path(&star);
        assert!(directory.is_empty());
        assert_eq!(file, &wide("*")[..]);
        assert!(has_wildcard(&wide("a?c")) && !has_wildcard(&wide("abc")));
    }
}
