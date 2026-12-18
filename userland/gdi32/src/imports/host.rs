//! The host tests' imports: stand-ins with the imports' shapes, recording what they were given.
//! The services keep one screen DC's state ([`HOST_DC`], its handle [`DC`]) with the kernel's
//! rules, and record the text they are asked to draw. The ones every system DLL shares (the last
//! error, DbgPrint, the heap, the code page's conversions, the memory probe) are rtl's
//! ([`rtl::host`]).

use std::cell::{Cell, RefCell};

use rtl::display::{SM_CXSCREEN, SM_CYSCREEN};
use rtl::gdi::*;
use rtl::host::items;
pub use rtl::host::{
    process_heap,
    DbgPrint,
    Probed,
    RtlAllocateHeap,
    RtlFreeHeap,
    RtlMultiByteToUnicodeN,
    RtlUnicodeToMultiByteN,
    SetLastError,
    DEBUG_PRINTS,
    LAST_ERROR,
};
use rtl::status::{
    STATUS_INVALID_HANDLE,
    STATUS_INVALID_PARAMETER,
    STATUS_NOT_IMPLEMENTED,
    STATUS_OBJECT_TYPE_MISMATCH,
};

use super::{ObjectAttributes, UnicodeString};

mod dc;
pub use dc::*;
mod fonts;
pub use fonts::*;
mod text;
pub use text::*;
mod unserved;
pub use unserved::*;

/// The one DC the stand-ins know.
pub const DC: usize = 0x7C;
/// A handle that names nothing.
pub const BAD: usize = 0x80;
/// The stand-ins' screen, the DC's clipping region and the size GetSystemMetrics answers: its
/// pixels other than (100, 100) are white.
pub const SCREEN_WIDTH: i32 = 640;
pub const SCREEN_HEIGHT: i32 = 480;

/// The tests' serialization lock. The DLL keeps some state process-wide — the DCs' layouts, the
/// arc directions, the bitmaps' dimensions: one table per process, as the real DLL keeps — so a
/// test that touches it holds this lock across its whole reset-act-assert sequence: one test's
/// reset must not clear another's table mid-test. Everything else the stand-ins keep is
/// thread-local, so the tests that touch no process-wide table still run in parallel.
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The lock held across one test's whole sequence. A panicking test's poison is ignored: the next
/// test's reset starts from a clean table either way.
pub fn serialize() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One NtGdiExtTextOutW call, as the stand-in read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextCall {
    pub dc: usize,
    pub x: i32,
    pub y: i32,
    pub options: u32,
    pub rect: Option<Rect>,
    pub units: std::vec::Vec<u16>,
    pub dx: Option<std::vec::Vec<i32>>,
}

/// The DC's state, as the kernel keeps it: its attributes and selected objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostDc {
    pub text_color: u32,
    pub bk_color: u32,
    pub bk_mode: u32,
    pub brush: u32,
    pub pen: u32,
    pub font: u32,
    /// The pixel at (100, 100), the one the stand-in's screen has.
    pub pixel: u32,
    pub open: bool,
    /// The DC's origin on the screen: (0, 0) for the screen's and a memory DC's, a window's
    /// area's top left for a window DC's.
    pub origin: (i32, i32),
    /// The mapping, its attributes taken as set (the kernel's rules are its own tests').
    pub map_mode: u32,
    pub window_org: (i32, i32),
    pub window_ext: (i32, i32),
    pub viewport_org: (i32, i32),
    pub viewport_ext: (i32, i32),
    /// How many states are saved, and how many isotropic adjustments were asked for.
    pub saves: u32,
    pub fixes: u32,
    /// The current position (MoveToEx's).
    pub current: (i32, i32),
    /// The text layout's attributes, as set.
    pub text_align: u32,
    pub char_extra: u32,
    pub break_extra: u32,
    pub break_count: u32,
    /// The selected font's face kind: a raster-style one (the stock System face's), or a face
    /// with outlines.
    pub raster_face: bool,
}

impl HostDc {
    pub fn new() -> Self {
        HostDc {
            text_color: DEFAULT_TEXT_COLOR,
            bk_color: DEFAULT_BK_COLOR,
            bk_mode: DEFAULT_BK_MODE,
            brush: stock_handle(WHITE_BRUSH).unwrap(),
            pen: stock_handle(BLACK_PEN).unwrap(),
            font: stock_handle(SYSTEM_FONT).unwrap(),
            pixel: 0x00A5_6E3A,
            open: true,
            origin: (0, 0),
            map_mode: MM_TEXT,
            window_org: (0, 0),
            window_ext: (1, 1),
            viewport_org: (0, 0),
            viewport_ext: (1, 1),
            saves: 0,
            fixes: 0,
            current: (0, 0),
            text_align: 0,
            char_extra: 0,
            break_extra: 0,
            break_count: 0,
            raster_face: true,
        }
    }
}

std::thread_local! {
    /// The DC's state.
    pub static HOST_DC: RefCell<HostDc> = RefCell::new(HostDc::new());
    /// The display names NtGdiOpenDCW was given (none for a null name), in order.
    pub static OPENED: RefCell<std::vec::Vec<Option<std::vec::Vec<u16>>>> = const { RefCell::new(std::vec::Vec::new()) };
    /// The text NtGdiExtTextOutW and NtGdiGetTextExtent were asked about, in order.
    pub static TEXT: RefCell<std::vec::Vec<TextCall>> = const { RefCell::new(std::vec::Vec::new()) };
    /// How many win32k services were called.
    pub static SERVICES: Cell<u32> = const { Cell::new(0) };
    /// The brush objects NtGdiCreateSolidBrush made and NtGdiDeleteObjectApp has not deleted:
    /// their handles and colors.
    pub static BRUSHES: RefCell<std::vec::Vec<(u32, u32)>> = const { RefCell::new(std::vec::Vec::new()) };
    /// The fills NtGdiPatBlt was asked for, in order.
    pub static FILLS: RefCell<std::vec::Vec<Fill>> = const { RefCell::new(std::vec::Vec::new()) };
    /// The pixels NtGdiSetPixel was asked to set, in order.
    pub static PIXELS: RefCell<std::vec::Vec<(i32, i32, u32)>> = const { RefCell::new(std::vec::Vec::new()) };
    /// The polyline draws NtGdiPolyPolyDraw was asked for, in order: the DC, the points, the
    /// counts and the function.
    pub static DRAWS: RefCell<std::vec::Vec<(usize, std::vec::Vec<Point>, std::vec::Vec<u32>, u32)>> = const { RefCell::new(std::vec::Vec::new()) };
}

/// One NtGdiPatBlt call, as the stand-in read it, with the brush the DC had selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fill {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub rop: u32,
    pub brush: u32,
}

/// The first brush object's handle (the brush kind's bits over a handle-table handle): each
/// next one 4 past the one before.
pub const FIRST_BRUSH: u32 = 0x0002_0400;

/// Whether `handle` names a live brush object.
fn is_brush_object(handle: u32) -> bool {
    BRUSHES.with(|brushes| brushes.borrow().iter().any(|&(brush, _)| brush == handle))
}

fn served() {
    SERVICES.with(|count| count.set(count.get() + 1));
}

/// Run `f` on the DC `dc` names; STATUS_INVALID_HANDLE for another handle or a deleted DC.
fn with_dc(dc: usize, f: impl FnOnce(&mut HostDc) -> u32) -> u32 {
    served();
    HOST_DC.with(|state| {
        let mut state = state.borrow_mut();
        if dc != DC || !state.open {
            return STATUS_INVALID_HANDLE;
        }
        f(&mut state)
    })
}

/// Write `value` through the caller's out-pointer, then succeed.
fn answer(out: *mut u32, value: u32) -> u32 {
    // SAFETY: the tests' own out-pointer.
    unsafe { out.write(value) };
    0
}

/// GetSystemMetrics: the screen's width (SM_CXSCREEN) and height (SM_CYSCREEN), 0 for another
/// index.
pub unsafe extern "system" fn GetSystemMetrics(index: i32) -> i32 {
    match index {
        SM_CXSCREEN => SCREEN_WIDTH,
        SM_CYSCREEN => SCREEN_HEIGHT,
        _ => 0,
    }
}
