//! win32k's pixels, brushes, pens, lines and shapes.

use rtl::gdi::Point;
use rtl::status::{checked, written, NtStatus};

use super::{raw, Caller};

/// NtGdiSetPixel: the pixel at (`x`, `y`) of `dc` set to `color`, the color set answered
/// (CLR_INVALID outside the DC's clipping region).
pub fn set_pixel(dc: usize, x: i32, y: i32, color: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the color into the local.
    written(|set| unsafe { raw::NtGdiSetPixel(dc, x, y, color, set) })
}

/// NtGdiGetPixel: the color of the pixel at (`x`, `y`) of `dc` (CLR_INVALID outside the DC's
/// clipping region).
pub fn get_pixel(dc: usize, x: i32, y: i32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the color into the local.
    written(|color| unsafe { raw::NtGdiGetPixel(dc, x, y, color) })
}

/// NtGdiCreateSolidBrush: a brush object of `color`, its handle.
pub fn create_solid_brush(color: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|brush| unsafe { raw::NtGdiCreateSolidBrush(color, brush) })
}

/// NtGdiPatBlt: the rectangle at (`x`, `y`), `width` by `height`, of `dc` painted with its brush
/// by the raster operation `rop`.
pub fn pat_blt(
    dc: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    rop: u32,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiPatBlt(dc, x, y, width, height, rop) })
}

/// NtGdiCreatePen: a pen of `style`, `width` and `color`, its handle.
pub fn create_pen(style: i32, width: i32, color: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|pen| unsafe { raw::NtGdiCreatePen(style, width, color, pen) })
}

/// NtGdiExtCreatePen: an extended pen of `style` and `width`, its brush's fields, and `count` user
/// style entries at `entries`; its handle.
pub fn ext_create_pen(
    style: u32,
    width: u32,
    brush: rtl::dib::LogBrush,
    count: u32,
    entries: Caller,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the entries through its fault-tolerant copies, and writes the
    // handle into the local.
    written(|pen| unsafe {
        raw::NtGdiExtCreatePen(
            style,
            width,
            brush.style,
            brush.color,
            brush.hatch,
            count,
            entries.0 as *const u32,
            pen,
        )
    })
}

/// NtGdiMoveTo: `dc`'s current position moved to (`x`, `y`), the one it had into the POINT at
/// `previous` (none: a null address).
pub fn move_to(dc: usize, x: i32, y: i32, previous: Caller) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the POINT through its fault-tolerant copies.
    checked(unsafe { raw::NtGdiMoveTo(dc, x, y, previous.0 as *mut Point) })
}

/// NtGdiLineTo: a line from `dc`'s current position to (`x`, `y`), its new current position.
pub fn line_to(dc: usize, x: i32, y: i32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtGdiLineTo(dc, x, y) })
}

/// NtGdiRectangle, NtGdiEllipse and NtGdiRoundRect (`corner` its corners' ellipse's size): the
/// shape drawn in the box.
pub fn shape(
    kind: ShapeKind,
    dc: usize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> Result<(), NtStatus> {
    let status = match kind {
        // SAFETY: no pointers.
        ShapeKind::Rectangle => unsafe { raw::NtGdiRectangle(dc, left, top, right, bottom) },
        // SAFETY: no pointers.
        ShapeKind::Ellipse => unsafe { raw::NtGdiEllipse(dc, left, top, right, bottom) },
        // SAFETY: no pointers.
        ShapeKind::RoundRect(width, height) => unsafe {
            raw::NtGdiRoundRect(dc, left, top, right, bottom, width, height)
        },
    };
    checked(status)
}

/// The shapes a box makes, as [`shape`] draws them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    RoundRect(i32, i32),
}

/// NtGdiPolyPolyDraw's I_POLYPOLYGON or I_POLYPOLYLINE (`function`): the figures whose point
/// counts are `counts` drawn into `dc`, their points at `points`.
pub fn poly_poly_draw(
    dc: usize,
    points: Caller,
    counts: &[u32],
    function: u32,
) -> Result<(), NtStatus> {
    let mut result = 0u32;
    // SAFETY: the kernel reads the points through its fault-tolerant copies, the counts from the
    // slice, and writes the result into the local.
    checked(unsafe {
        raw::NtGdiPolyPolyDraw(
            dc as u32,
            points.0 as *const u8,
            counts.as_ptr(),
            counts.len() as u32,
            function,
            &raw mut result,
        )
    })
}
