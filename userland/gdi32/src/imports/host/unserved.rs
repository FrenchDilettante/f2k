//! The services the stand-ins do not serve: STATUS_NOT_IMPLEMENTED, the kernel's own tests drive
//! them.

use super::*;

// The bitmap services: none on the host (the kernel's tests drive the surfaces and blits).
pub unsafe extern "system" fn NtGdiCreateCompatibleDC(_: usize, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiCreateBitmap(
    _: *const rtl::dib::BitmapDesc,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiSelectBitmap(_: usize, _: usize, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtGdiBitBlt(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: usize,
    _: i32,
    _: i32,
    _: u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtGdiStretchBlt(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiCreatePatternBrushInternal(_: usize, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

// The region services: none on the host (the kernel's tests drive the algebra).

pub unsafe extern "system" fn NtGdiCreateRectRgn(
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiPolyPolyDraw(
    _: u32,
    _: *const u8,
    _: *const u32,
    _: u32,
    _: u32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

// The pens and shapes: none on the host (the kernel's tests drive the rasterizer).
pub unsafe extern "system" fn NtGdiCreatePen(_: i32, _: i32, _: u32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtGdiExtCreatePen(
    _: u32,
    _: u32,
    _: u32,
    _: u32,
    _: u32,
    _: u32,
    _: *const u32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiMoveTo(_: usize, _: i32, _: i32, _: *mut Point) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiScaleViewportExtEx(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: *mut Size,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiScaleWindowExtEx(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: *mut Size,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiLineTo(_: usize, _: i32, _: i32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiRectangle(_: usize, _: i32, _: i32, _: i32, _: i32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiEllipse(_: usize, _: i32, _: i32, _: i32, _: i32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiRoundRect(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiSetRectRgn(_: usize, _: i32, _: i32, _: i32, _: i32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiCombineRgn(
    _: usize,
    _: usize,
    _: usize,
    _: u32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiOffsetRgn(_: usize, _: i32, _: i32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiGetRgnBox(_: usize, _: *mut Rect, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiEqualRgn(_: usize, _: usize, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiPtInRegion(_: usize, _: i32, _: i32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiGetRegionData(_: usize, _: u32, _: *mut u8, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiFillRgn(_: usize, _: usize, _: usize, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiExtSelectClipRgn(
    _: usize,
    _: usize,
    _: u32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiIntersectClipRect(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiExcludeClipRect(
    _: usize,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: *mut u32,
) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiOffsetClipRgn(_: usize, _: i32, _: i32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiGetAppClipBox(_: usize, _: *mut Rect, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiGetRandomRgn(_: usize, _: usize, _: u32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiPtVisible(_: usize, _: i32, _: i32, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}

pub unsafe extern "system" fn NtGdiRectVisible(_: usize, _: *const Rect, _: *mut u32) -> u32 {
    served();
    STATUS_NOT_IMPLEMENTED
}
