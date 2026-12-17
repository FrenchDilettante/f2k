//! win32k's DC services: opening and deleting, the stock objects, selection, the DC's attributes,
//! its saved states and its mapping.

use rtl::gdi::{Point, Size};
use rtl::status::{checked, written, NtStatus};

use super::{raw, Caller};

/// NtGdiOpenDCW: a DC of the display the NUL-terminated UTF-16 name at `device` names (none for
/// the primary display).
pub fn open_dc(device: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the name to its terminator through its fault-tolerant copies, and
    // writes the handle into the local.
    written(|dc| unsafe { raw::NtGdiOpenDCW(device.0 as *const u16, dc) })
}

/// NtGdiDeleteObjectApp: `object` deleted (a DC's handle closed; a stock object stays).
pub fn delete_object(object: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiDeleteObjectApp(object) })
}

/// NtGdiGetStockObject: stock object `index`'s handle.
pub fn stock_object(index: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|object| unsafe { raw::NtGdiGetStockObject(index, object) })
}

/// The kinds of objects a DC selects, each through its own service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    Brush,
    Pen,
    Font,
}

/// NtGdiSelectBrush, NtGdiSelectPen or NtGdiSelectFont, by `kind`: `object` selected into `dc`,
/// the object of its kind it replaces answered.
pub fn select(kind: Selected, dc: usize, object: usize) -> Result<u32, NtStatus> {
    let service: unsafe extern "system" fn(usize, usize, *mut u32) -> u32 = match kind {
        Selected::Brush => raw::NtGdiSelectBrush,
        Selected::Pen => raw::NtGdiSelectPen,
        Selected::Font => raw::NtGdiSelectFont,
    };
    // SAFETY: the service writes the previous object into the local.
    written(|previous| unsafe { service(dc, object, previous) })
}

/// NtGdiGetDCObject: the object of `kind` (OBJ_BRUSH, OBJ_PEN, OBJ_FONT) selected into `dc`.
pub fn dc_object(dc: usize, kind: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|object| unsafe { raw::NtGdiGetDCObject(dc, kind, object) })
}

/// NtGdiGetDCDword: `dc`'s attribute `index` (rtl::gdi's DC_ indexes).
pub fn dc_dword(dc: usize, index: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the value into the local.
    written(|value| unsafe { raw::NtGdiGetDCDword(dc, index, value) })
}

/// NtGdiGetAndSetDCDword: `dc`'s attribute `index` set to `value`, the value it had answered.
pub fn set_dc_dword(dc: usize, index: u32, value: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the previous value into the local.
    written(|previous| unsafe { raw::NtGdiGetAndSetDCDword(dc, index, value, previous) })
}

/// NtGdiGetDCPoint's index for the DC's own origin (screen coordinates: a window DC's area's top
/// left, (0, 0) for the screen's and a memory DC's): F2K's own index, as the kernel's point
/// service serves it (kernel/src/win32k/shape.rs).
pub const DCPT_DC_ORG: u32 = 5;

/// NtGdiGetDCPoint: `dc`'s point `which` (rtl::gdi's DCPT_ indexes, or DCPT_DC_ORG) into the
/// POINT at `point`.
pub fn dc_point(dc: usize, which: u32, point: Caller) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the POINT through its fault-tolerant copies.
    checked(unsafe { raw::NtGdiGetDCPoint(dc, which, point.0 as *mut Point) })
}

/// NtGdiSaveDC: `dc`'s state saved, its level answered.
pub fn save_dc(dc: usize) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the level into the local.
    written(|level| unsafe { raw::NtGdiSaveDC(dc, level) })
}

/// NtGdiRestoreDC: `dc`'s saved state `level` (negative: from the last) restored.
pub fn restore_dc(dc: usize, level: i32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiRestoreDC(dc, level) })
}

/// NtGdiComputeXformCoefficients: `dc`'s page transform made whole (MM_ISOTROPIC's adjustment)
/// after its extents were set.
pub fn compute_xform(dc: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiComputeXformCoefficients(dc) })
}

/// NtGdiScaleWindowExtEx (`window`) or NtGdiScaleViewportExtEx: the extents scaled, the previous
/// ones into the SIZE at `previous` (none: a null address); whether they were.
pub fn scale_ext(
    window: bool,
    dc: usize,
    x: (i32, i32),
    y: (i32, i32),
    previous: Caller,
) -> Result<bool, NtStatus> {
    let previous = previous.0 as *mut Size;
    let call = if window {
        raw::NtGdiScaleWindowExtEx
    } else {
        raw::NtGdiScaleViewportExtEx
    };
    // SAFETY: the kernel writes the SIZE through its fault-tolerant copies, the result into the
    // local.
    written(|result| unsafe { call(dc, x.0, x.1, y.0, y.1, previous, result) })
        .map(|result: u32| result != 0)
}

/// NtGdiTransformPoints: the `count` POINTs at `points` taken through `dc`'s mapping in place, in
/// the direction `mode` (rtl::gdi's XFP_ values).
pub fn transform_points(dc: usize, points: Caller, count: u32, mode: u32) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads and writes the POINTs through its fault-tolerant copies.
    checked(unsafe {
        raw::NtGdiTransformPoints(
            dc,
            points.0 as *const Point,
            points.0 as *mut Point,
            count,
            mode,
        )
    })
}
