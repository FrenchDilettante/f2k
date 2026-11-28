//! The class registry's public ABI and constants (winuser.h), its failures, the names it takes,
//! and windows as the class logic sees them.

use rtl::pod::Pod;
use rtl::user::{
    CS_BYTEALIGNCLIENT,
    CS_BYTEALIGNWINDOW,
    CS_CLASSDC,
    CS_DBLCLKS,
    CS_GLOBALCLASS,
    CS_HREDRAW,
    CS_IME,
    CS_NOCLOSE,
    CS_OWNDC,
    CS_PARENTDC,
    CS_SAVEBITS,
    CS_VREDRAW,
};
use rtl::winerror::{
    ERROR_ACCESS_DENIED,
    ERROR_CANNOT_FIND_WND_CLASS,
    ERROR_CLASS_ALREADY_EXISTS,
    ERROR_CLASS_DOES_NOT_EXIST,
    ERROR_CLASS_HAS_WINDOWS,
    ERROR_INVALID_CURSOR_HANDLE,
    ERROR_INVALID_ICON_HANDLE,
    ERROR_INVALID_INDEX,
    ERROR_INVALID_PARAMETER,
    ERROR_OUTOFMEMORY,
};

use super::*;
use crate::nt::call::UserAddr;
use crate::status::*;

/// An atom: a global string atom in 0xC000..=0xFFFF, or an integer atom below that.
pub type Atom = u16;

/// A process, as the class registry keys its per-process lists: the process object's pool index.
pub type Owner = u16;

/// WNDCLASSEXW, the 32-bit form the services take: twelve 32-bit fields, 48 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WndClassExW {
    pub cb_size: u32,
    pub style: u32,
    pub wnd_proc: u32,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub instance: u32,
    pub icon: u32,
    pub cursor: u32,
    pub background: u32,
    pub menu_name: u32,
    pub class_name: u32,
    pub icon_sm: u32,
}

// SAFETY: twelve 32-bit fields, no padding, and every bit pattern of 48 bytes is a value.
unsafe impl Pod for WndClassExW {}

const _: () = assert!(core::mem::size_of::<WndClassExW>() == 48);

/// The union of the public CS_* bits: the style a class answers with (the byte-align bits are
/// stored on registration but no longer honored).
pub const CS_PUBLIC: u32 = CS_VREDRAW
    | CS_HREDRAW
    | CS_DBLCLKS
    | CS_OWNDC
    | CS_CLASSDC
    | CS_PARENTDC
    | CS_NOCLOSE
    | CS_SAVEBITS
    | CS_BYTEALIGNCLIENT
    | CS_BYTEALIGNWINDOW
    | CS_GLOBALCLASS
    | CS_IME;

/// The largest background handle that is a system color rather than a GDI brush: winuser.h's
/// COLOR_* indexes run 0..=28 and a system color's brush is the handle `color + 1`, so every
/// handle up to 28 is a system color, never deleted at the class's end.
pub const MAX_SYSTEM_COLOR_HANDLE: u32 = 28;

/// The window manager's own module handle: an application may not register a class under it. A
/// sentinel no image maps at (images map in the user half, below this).
pub const WINDOW_MANAGER_MODULE: u32 = 0xF000_0000;

/// user32's module handle, at its documented base: the module a null hInstance looks classes up
/// as, under which the classes user32 itself registers sit.
pub const CLIENT_MODULE: u32 = 0x77E1_0000;

/// Why a class operation failed: the Win32 error code (winerror.h) the decision reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// ERROR_ACCESS_DENIED (5): the window belongs to another process.
    AccessDenied,
    /// ERROR_OUTOFMEMORY (14): a record, an atom or a name buffer could not be made.
    OutOfMemory,
    /// ERROR_INVALID_PARAMETER (87).
    InvalidParameter,
    /// ERROR_INVALID_CURSOR_HANDLE (1402).
    InvalidCursorHandle,
    /// ERROR_CANNOT_FIND_WND_CLASS (1407).
    CannotFindWindowClass,
    /// ERROR_CLASS_ALREADY_EXISTS (1410).
    ClassAlreadyExists,
    /// ERROR_CLASS_DOES_NOT_EXIST (1411).
    ClassDoesNotExist,
    /// ERROR_CLASS_HAS_WINDOWS (1412).
    ClassHasWindows,
    /// ERROR_INVALID_INDEX (1413).
    InvalidIndex,
    /// ERROR_INVALID_ICON_HANDLE (1414).
    InvalidIconHandle,
}

impl Failure {
    /// The Win32 error code (winerror.h) the decision reports.
    pub const fn code(self) -> u32 {
        match self {
            Failure::AccessDenied => ERROR_ACCESS_DENIED,
            Failure::OutOfMemory => ERROR_OUTOFMEMORY,
            Failure::InvalidParameter => ERROR_INVALID_PARAMETER,
            Failure::InvalidCursorHandle => ERROR_INVALID_CURSOR_HANDLE,
            Failure::CannotFindWindowClass => ERROR_CANNOT_FIND_WND_CLASS,
            Failure::ClassAlreadyExists => ERROR_CLASS_ALREADY_EXISTS,
            Failure::ClassDoesNotExist => ERROR_CLASS_DOES_NOT_EXIST,
            Failure::ClassHasWindows => ERROR_CLASS_HAS_WINDOWS,
            Failure::InvalidIndex => ERROR_INVALID_INDEX,
            Failure::InvalidIconHandle => ERROR_INVALID_ICON_HANDLE,
        }
    }

    /// The NTSTATUS the service answers: the Win32 error itself ([`Failure::code`]) in a
    /// FACILITY_NTWIN32 status, which user32 hands to GetLastError as is.
    pub const fn status(self) -> NtStatus {
        NtStatus::from_win32(self.code())
    }
}

/// A class name as the caller's WNDCLASSEXW holds it: `lpszClassName` is a pointer to a
/// NUL-terminated UTF-16 string when its high word is nonzero, an integer atom (the low word)
/// otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassName {
    Text(UserAddr),
    Atom(Atom),
}

impl ClassName {
    /// The raw `lpszClassName` value.
    pub fn of(raw: u32) -> Self {
        if raw & !0xFFFF == 0 {
            ClassName::Atom(raw as u16)
        } else {
            ClassName::Text(UserAddr(raw))
        }
    }
}

/// A name as the registry works with it: the string's units (without the terminator), or an
/// integer atom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name<'a> {
    Text(&'a [u16]),
    Atom(Atom),
}

impl Name<'_> {
    /// The atom the name resolves to for a lookup: a "#ddddd" string's integer atom (0 for an
    /// invalid one, "#0" or "#49152", which names no class), another string's global atom (0 when
    /// the table has none), or the integer atom itself.
    pub(super) fn atom(&self, atoms: &Atoms) -> Atom {
        match self {
            Name::Text(units) => match crate::atom::integer_atom(units) {
                Some(atom) => atom.unwrap_or(0),
                None => atoms.find(units),
            },
            Name::Atom(atom) => *atom,
        }
    }
}

/// A menu name as the caller passes it in WNDCLASSEXW: a string pointer, an integer id, or null.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuArg<'a> {
    None,
    Text(&'a [u16]),
    Id(u16),
}

/// A window as the class-change services see it: its class, owning process and desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub class: ClassId,
    pub owner: Owner,
    pub desktop: u32,
}

/// A window as the icon-change notification sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowView {
    pub class: ClassId,
    /// The window asks to be queried for its drag icon: its small icon is destroyed.
    pub query_drag_icon: bool,
    /// The window has a small-icon property of its own: its title is not redrawn.
    pub has_own_icon_sm: bool,
}

/// What the icon-change notification does to one window of the changed class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowNotice {
    pub destroy_sm_icon: bool,
    pub redraw_title: bool,
}

/// A class's fields as GetClassInfo answers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassInfo {
    pub atom: Atom,
    pub style: u32,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub instance: u32,
    pub icon: u32,
    pub cursor: u32,
    pub icon_sm: u32,
    pub background: u32,
    pub menu_name: MenuName,
    /// The menu name as GetClassInfo answers it ([`Registry::menu_value`]).
    pub menu_value: u32,
    pub wnd_proc: u32,
    /// The procedure takes the narrow forms of the messages.
    pub ansi_proc: bool,
    /// The narrow form of the procedure a narrow caller's windows take, 0 for none.
    pub wnd_proc_ansi: u32,
}

/// The result of a cursor/icon class change: the old handle, and the failure an invalid handle
/// recorded (the field is set to none either way).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorSet {
    pub old: u32,
    pub failure: Option<Failure>,
}
