//! The input class drivers: the funnels between the input port drivers and win32k's raw input
//! thread, as Windows 2000's mouclass (and, later, kbdclass) are.
//!
//! - [`mouclass`]: the mouse's MOUSE_INPUT_DATA records, from any port driver to win32k.

pub mod mouclass;
