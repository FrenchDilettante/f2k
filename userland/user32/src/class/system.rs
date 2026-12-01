//! user32's own classes: the controls', the dialog's and the menu's, registered once a process
//! (Windows 2000's user32 registers them in every process it connects).

#[cfg(not(test))]
use core::sync::atomic::{AtomicBool, Ordering};

use rtl::cstr::ascii_units;
use rtl::icon::RT_CURSOR;
use rtl::user::{CS_DBLCLKS, CS_HREDRAW, CS_PARENTDC, CS_SAVEBITS, CS_VREDRAW};

use super::*;
use crate::cursor::stock;

/// user32's module handle, under which the classes it registers sit: its base, the module the
/// window manager looks every process's classes up under after the process's own.
pub const USER32_MODULE: usize = 0x77E1_0000;

/// The dialog class's atom: the documented #32770.
pub const DIALOG_CLASS_ATOM: u16 = 0x8002;

/// Whether this process has registered user32's own classes.
#[cfg(not(test))]
static SYSTEM_CLASSES: AtomicBool = AtomicBool::new(false);

/// Whether user32's own classes are still to be registered: once per process.
#[cfg(not(test))]
fn system_classes_due() -> bool {
    !SYSTEM_CLASSES.swap(true, Ordering::AcqRel)
}

#[cfg(test)]
std::thread_local! {
    /// A host test that wants user32's own classes asks for them here; the others' window
    /// managers hold only their own.
    pub static SYSTEM_CLASSES_WANTED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

#[cfg(test)]
fn system_classes_due() -> bool {
    SYSTEM_CLASSES_WANTED.with(|wanted| wanted.replace(false))
}

/// user32's own classes registered in the calling process, once: the Button, Static, ScrollBar,
/// ListBox, ComboBox and Edit controls, the combo box's list (ComboLBox), the dialog class (#32770)
/// and the menu class (#32768), as Windows 2000's user32 registers them in every process it
/// connects. Each names its procedure's two forms, so a window takes the form of the call that
/// created it (CreateWindowExA's is no Unicode window). They are registered when the process first
/// creates a window, not when user32 loads, so a console program that loads user32 makes no
/// connection to the window manager; the last error is left as it was.
pub fn register_system_classes() {
    if !system_classes_due() {
        return;
    }
    let arrow = stock(32512, RT_CURSOR);
    let classes: [(usize, u32, usize, usize, i32); 8] = [
        (
            BUTTON_NAME.as_ptr() as usize,
            CS_DBLCLKS | CS_PARENTDC | CS_VREDRAW | CS_HREDRAW,
            procedures::button().0,
            procedures::button().1,
            crate::button::BUTTON_EXTRA,
        ),
        (
            STATIC_NAME.as_ptr() as usize,
            CS_DBLCLKS | CS_PARENTDC,
            procedures::static_control().0,
            procedures::static_control().1,
            crate::static_control::STATIC_EXTRA,
        ),
        (
            SCROLLBAR_NAME.as_ptr() as usize,
            CS_DBLCLKS | CS_PARENTDC | CS_VREDRAW | CS_HREDRAW,
            procedures::scroll_bar().0,
            procedures::scroll_bar().1,
            crate::scrollbar::SCROLLBAR_EXTRA,
        ),
        (
            LISTBOX_NAME.as_ptr() as usize,
            CS_DBLCLKS,
            procedures::list_box().0,
            procedures::list_box().1,
            crate::listbox::LISTBOX_EXTRA,
        ),
        (
            COMBOBOX_NAME.as_ptr() as usize,
            CS_DBLCLKS | CS_PARENTDC | CS_VREDRAW | CS_HREDRAW,
            procedures::combo_box().0,
            procedures::combo_box().1,
            crate::combobox::COMBOBOX_EXTRA,
        ),
        (
            COMBOLBOX_NAME.as_ptr() as usize,
            CS_DBLCLKS | CS_SAVEBITS,
            procedures::combo_list().0,
            procedures::combo_list().1,
            crate::listbox::LISTBOX_EXTRA,
        ),
        (
            usize::from(DIALOG_CLASS_ATOM),
            CS_DBLCLKS | CS_SAVEBITS,
            procedures::dialog().0,
            procedures::dialog().1,
            crate::dialog::DLGWINDOWEXTRA,
        ),
        (
            usize::from(crate::menubar::MENU_CLASS_ATOM),
            CS_DBLCLKS | CS_SAVEBITS,
            procedures::menu().0,
            procedures::menu().1,
            crate::menubar::MENU_EXTRA,
        ),
    ];
    for (name, style, wide, narrow, extra) in classes {
        let class = WndClassEx {
            cb_size: core::mem::size_of::<WndClassEx>() as u32,
            style,
            wnd_proc: wide,
            cb_wnd_extra: extra,
            instance: USER32_MODULE,
            cursor: arrow,
            class_name: name,
            ..WndClassEx::default()
        };
        let atom = imports::register_class(&class, name, REGISTER_WIN40_COMPAT, narrow as u32);
        if name == SCROLLBAR_NAME.as_ptr() as usize {
            if let Ok(atom) = atom {
                crate::scrollbar::SCROLLBAR_ATOM
                    .store(u32::from(atom), core::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    // The Edit control, with the I-beam cursor.
    let edit = WndClassEx {
        cb_size: core::mem::size_of::<WndClassEx>() as u32,
        style: CS_DBLCLKS | CS_PARENTDC,
        wnd_proc: procedures::edit().0,
        instance: USER32_MODULE,
        cursor: stock(IDC_IBEAM, RT_CURSOR),
        class_name: EDIT_NAME.as_ptr() as usize,
        ..WndClassEx::default()
    };
    let _ = imports::register_class(
        &edit,
        edit.class_name,
        REGISTER_WIN40_COMPAT,
        procedures::edit().1 as u32,
    );
}

/// The I-beam cursor's IDC_ id, the Edit class's.
const IDC_IBEAM: u16 = 32513;

/// The system classes Windows 2000 has (user32's and win32k's, as the platform documents them)
/// that F2K does not register yet: each one's name, and what it is, as a log line names it.
const MISSING_SYSTEM_CLASSES: [(&str, &str); 5] = [
    ("MDIClient", "the MDIClient class"),
    ("Message", "the Message class (message-only windows)"),
    ("DDEMLEvent", "the DDEMLEvent class"),
    ("#32771", "the task switch window class (#32771)"),
    ("#32772", "the icon title class (#32772)"),
];

/// The system class Windows 2000 has and F2K does not register yet that `class` names (an atom,
/// or the address of its wide name, matched as class names are, ignoring case): its name and what
/// it is, as a log line names them; none for any other class.
///
/// # Safety
///
/// A name's address is a NUL-terminated UTF-16 string the call may read (one the creation's
/// service has read).
pub unsafe fn missing_system_class(class: usize) -> Option<(&'static str, &'static str)> {
    let named = |name: &str| {
        MISSING_SYSTEM_CLASSES
            .iter()
            .find(|(missing, _)| *missing == name)
            .copied()
    };
    if class >> 16 == 0 {
        // The integer atoms of the numbered classes (#32771 is 0x8003).
        return match class {
            0x8003 => named("#32771"),
            0x8004 => named("#32772"),
            _ => None,
        };
    }
    // SAFETY: the caller's contract.
    let units = unsafe { rtl::edge::InWStr::new(class as *const u16) }.units();
    MISSING_SYSTEM_CLASSES
        .iter()
        .find(|(name, _)| {
            name.len() == units.len()
                && name.bytes().enumerate().all(|(index, byte)| {
                    let unit = units.get(index);
                    unit < 0x80 && (unit as u8).eq_ignore_ascii_case(&byte)
                })
        })
        .copied()
}

/// The names of the controls' classes, NUL-terminated.
const BUTTON_NAME: [u16; 7] = ascii_units::<7>("Button");
const STATIC_NAME: [u16; 7] = ascii_units::<7>("Static");
const EDIT_NAME: [u16; 5] = ascii_units::<5>("Edit");
const SCROLLBAR_NAME: [u16; 10] = ascii_units::<10>("ScrollBar");
const LISTBOX_NAME: [u16; 8] = ascii_units::<8>("ListBox");
const COMBOBOX_NAME: [u16; 9] = ascii_units::<9>("ComboBox");
const COMBOLBOX_NAME: [u16; 10] = ascii_units::<10>("ComboLBox");

/// The entry points user32's classes are registered with: the procedures' addresses on the target,
/// the stand-ins' numbers for them in the host tests (whose procedure calls go through a table).
#[cfg(not(test))]
mod procedures {
    pub fn button() -> (usize, usize) {
        (
            crate::button::button_proc_w as *const () as usize,
            crate::button::button_proc_a as *const () as usize,
        )
    }

    pub fn static_control() -> (usize, usize) {
        (
            crate::static_control::static_proc_w as *const () as usize,
            crate::static_control::static_proc_a as *const () as usize,
        )
    }

    pub fn dialog() -> (usize, usize) {
        (
            crate::dialog::def_dlg_proc_w as *const () as usize,
            crate::dialog::def_dlg_proc_a as *const () as usize,
        )
    }

    pub fn edit() -> (usize, usize) {
        (
            crate::edit::edit_proc_w as *const () as usize,
            crate::edit::edit_proc_a as *const () as usize,
        )
    }

    pub fn scroll_bar() -> (usize, usize) {
        (
            crate::scrollbar::scroll_bar_proc_w as *const () as usize,
            crate::scrollbar::scroll_bar_proc_a as *const () as usize,
        )
    }

    pub fn menu() -> (usize, usize) {
        (
            crate::menubar::menu_proc_w as *const () as usize,
            crate::menubar::menu_proc_a as *const () as usize,
        )
    }

    pub fn list_box() -> (usize, usize) {
        (
            crate::listbox::list_box_proc_w as *const () as usize,
            crate::listbox::list_box_proc_a as *const () as usize,
        )
    }

    pub fn combo_box() -> (usize, usize) {
        (
            crate::combobox::combo_box_proc_w as *const () as usize,
            crate::combobox::combo_box_proc_a as *const () as usize,
        )
    }

    pub fn combo_list() -> (usize, usize) {
        (
            crate::combobox::combo_list_proc_w as *const () as usize,
            crate::combobox::combo_list_proc_a as *const () as usize,
        )
    }
}

#[cfg(test)]
mod procedures {
    use crate::imports::host::procedure;

    fn button_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::button::button_proc_w(window as usize, message, wparam, lparam)
    }

    fn button_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::button::button_proc_a(window as usize, message, wparam, lparam)
    }

    fn static_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::static_control::static_proc_w(window as usize, message, wparam, lparam)
    }

    fn static_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::static_control::static_proc_a(window as usize, message, wparam, lparam)
    }

    fn dialog_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::dialog::def_dlg_proc_w(window as usize, message, wparam, lparam)
    }

    fn dialog_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::dialog::def_dlg_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn button() -> (usize, usize) {
        (procedure(button_w) as usize, procedure(button_a) as usize)
    }

    pub fn static_control() -> (usize, usize) {
        (procedure(static_w) as usize, procedure(static_a) as usize)
    }

    pub fn dialog() -> (usize, usize) {
        (procedure(dialog_w) as usize, procedure(dialog_a) as usize)
    }

    fn menu_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::menubar::menu_proc_w(window as usize, message, wparam, lparam)
    }

    fn menu_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::menubar::menu_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn menu() -> (usize, usize) {
        (procedure(menu_w) as usize, procedure(menu_a) as usize)
    }

    fn edit_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::edit::edit_proc_w(window as usize, message, wparam, lparam)
    }

    fn edit_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::edit::edit_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn edit() -> (usize, usize) {
        (procedure(edit_w) as usize, procedure(edit_a) as usize)
    }

    fn scroll_bar_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::scrollbar::scroll_bar_proc_w(window as usize, message, wparam, lparam)
    }

    fn scroll_bar_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::scrollbar::scroll_bar_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn scroll_bar() -> (usize, usize) {
        (
            procedure(scroll_bar_w) as usize,
            procedure(scroll_bar_a) as usize,
        )
    }

    fn list_box_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::listbox::list_box_proc_w(window as usize, message, wparam, lparam)
    }

    fn list_box_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::listbox::list_box_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn list_box() -> (usize, usize) {
        (
            procedure(list_box_w) as usize,
            procedure(list_box_a) as usize,
        )
    }

    fn combo_box_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::combobox::combo_box_proc_w(window as usize, message, wparam, lparam)
    }

    fn combo_box_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::combobox::combo_box_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn combo_box() -> (usize, usize) {
        (
            procedure(combo_box_w) as usize,
            procedure(combo_box_a) as usize,
        )
    }

    fn combo_list_w(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::combobox::combo_list_proc_w(window as usize, message, wparam, lparam)
    }

    fn combo_list_a(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::combobox::combo_list_proc_a(window as usize, message, wparam, lparam)
    }

    pub fn combo_list() -> (usize, usize) {
        (
            procedure(combo_list_w) as usize,
            procedure(combo_list_a) as usize,
        )
    }
}
