//! Window classes: the atom-named class registry, and the services of user32's RegisterClass,
//! GetClassInfo, UnregisterClass and SetClassLong/SetClassWord families.
//!
//! A window class is a record in the class pool ([`Registry`]), named by an atom: a global string
//! atom in 0xC000..=0xFFFF for a string name, or the integer atom the caller gave. Records are
//! named by generation-tagged ids ([`ClassId`]), the object manager's pattern, and sit in lists:
//! a process's private and public class lists (head-inserted, so a newer registration shadows an
//! older one in the same list) and the system class list. A lookup runs five passes
//! ([`Registry::class_ptr`]): the caller's private list, its public list, both again under the
//! user32 module (the classes user32 itself registers), then the system list. A private class of
//! another module is invisible, and only the high word of the module handle is compared.
//!
//! Registering copies the caller's [`WndClassExW`] fields into the record by value, the menu name
//! and the ANSI class name into the record's own buffers (an empty menu-name string becomes none;
//! an integer menu id is kept as a value); the class-extra area is zeroed, never copied. Icon and
//! cursor handles are validated against the handle table and locked into the record; one naming
//! no cursor fails a 4.0-compatible caller and is silently dropped for an older one.
//!
//! The services (F2K's argument lists, see [`crate::win32k`]; Windows 2000's numbers):
//!
//! - NtUserRegisterClassExWOW (0x11D5): register, the class-name atom as the answer (a caller
//!   asking for a system class or a server-side procedure is refused: only the window manager
//!   registers those, on its own boot path);
//! - NtUserUnregisterClass (0x1229): unregister, refused while the class still has windows;
//! - NtUserGetClassInfo (0x1178): the class's fields back into a WNDCLASSEXW;
//! - NtUserGetClassName (0x1179): the name of a window's class;
//! - NtUserSetClassLong (0x11E7) and NtUserSetClassWord (0x11E8): the class-data changes.
//!
//! A failure carries the Win32 error code of the decision (winerror.h, [`Failure::code`]); the
//! service answers it in a FACILITY_NTWIN32 status ([`Failure::status`]), which user32's body
//! hands to GetLastError as is.
//!
//! The registry sits in the window manager, behind one lock with the window registry
//! ([`super::window::WindowManager`]): a class change reaches windows (the icon-change notice
//! visits [`super::window::Windows::class_views`]), and a window's creation reaches classes. The
//! cursor and icon records are the class registry's table ([`super::icon`]), which a class's
//! handles are validated against. Seam: the icon-change notice changes nothing yet, the window
//! records caching no small icon and drawing no caption.

// Parts of the registry have no caller yet: the SetClassLongPtr form, the pinned atoms, the
// process-end teardown.
#![allow(dead_code)]

mod atoms;
mod data;
mod icons;
mod info;
mod pool;
mod reference;
mod register;
mod registry;
mod services;
mod teardown;
#[cfg(test)]
mod testkit;
mod types;

pub use self::atoms::*;
pub use self::pool::*;
pub use self::register::*;
pub use self::registry::*;
pub use self::services::*;
pub use self::types::*;
pub use super::icon::{CursorId, CursorTable};
