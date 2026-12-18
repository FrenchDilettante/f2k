//! The host tests' imports: stand-ins with the imports' shapes, recording what they were given.
//! The ones every system DLL shares (the last error, DbgPrint, the heap, the code page's
//! conversions, the status mapping, the memory probe) are rtl's ([`rtl::host`]).
//!
//! win32k's services are served by the stand-ins' own window manager ([`Wm`]): classes, windows,
//! the calling thread's queue (sent and posted messages, WM_QUIT), update regions, DCs and the
//! display, with the kernel's rules and statuses as far as the tests reach them. The tests' window
//! procedures and callbacks are host functions named by small numbers ([`procedure`],
//! [`monitor_procedure`]), as a 32-bit program's addresses name them.

pub(crate) use rtl::host::items;
pub use rtl::host::{
    process_heap,
    DbgPrint,
    GetLastError,
    Probed,
    RtlAllocateHeap,
    RtlFreeHeap,
    RtlMultiByteToUnicodeN,
    RtlNtStatusToDosError,
    RtlUnicodeToMultiByteN,
    SetLastError,
    DEBUG_PRINTS,
    LAST_ERROR,
};

mod clipboard;
pub use clipboard::*;
mod files;
pub use files::*;
mod local;
pub use local::*;
mod prop;
pub use prop::*;

/// gdi32's stand-ins: a DC drawing into a canvas the tests read pixel by pixel.
pub mod canvas;
pub use canvas::{
    call_draw_state_procedure,
    call_gray_string_procedure,
    BitBlt,
    CreateBitmap,
    CreateCompatibleBitmap,
    CreateCompatibleDC,
    CreateDIBSection,
    CreateDIBitmap,
    CreateFontIndirectW,
    CreateSolidBrush,
    DeleteObject,
    ExtTextOutW,
    GetBkMode,
    GetCurrentObject,
    GetDIBits,
    GetObjectW,
    GetStockObject,
    GetTextColor,
    GetTextExtentPointW,
    GetTextMetricsW,
    GetViewportOrgEx,
    PatBlt,
    SelectObject,
    SetBkColor,
    SetBkMode,
    SetStretchBltMode,
    SetTextColor,
    SetViewportOrgEx,
    StretchDIBits,
    STRETCHED,
};

mod caret;
mod cursor;
mod input;
mod menus;
mod messages;
mod paint;
mod scroll;
mod system;
mod tree;
mod windows;
mod wm;

pub use caret::*;
pub use cursor::*;
pub use input::*;
pub use menus::*;
pub use messages::*;
pub use paint::*;
pub use scroll::*;
pub use system::*;
pub use tree::*;
pub use windows::*;
pub use wm::*;
