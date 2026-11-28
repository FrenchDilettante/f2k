//! win32k's regions and a DC's clipping.

use rtl::status::{checked, written, NtStatus};

use super::{raw, Caller};

/// NtGdiCreateRectRgn: a region of the rectangle, its handle.
pub fn create_rect_rgn(left: i32, top: i32, right: i32, bottom: i32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|region| unsafe { raw::NtGdiCreateRectRgn(left, top, right, bottom, region) })
}

/// NtGdiPolyPolyDraw's I_POLYPOLYRGN: a region of the polygons whose point counts are at
/// `counts` (`count` of them), their points at `points`, under the fill `mode`; its handle.
pub fn create_poly_polygon_rgn(points: Caller, counts: &[u32], mode: u32) -> Result<u32, NtStatus> {
    /// NtGdiPolyPolyDraw's function that makes a region.
    const I_POLYPOLYRGN: u32 = 6;
    // SAFETY: the kernel reads the points through its fault-tolerant copies, the counts from the
    // slice, and writes the handle into the local.
    written(|region| unsafe {
        raw::NtGdiPolyPolyDraw(
            mode,
            points.0 as *const u8,
            counts.as_ptr(),
            counts.len() as u32,
            I_POLYPOLYRGN,
            region,
        )
    })
}

/// NtGdiSetRectRgn: `region` made the rectangle.
pub fn set_rect_rgn(
    region: usize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> Result<(), NtStatus> {
    // SAFETY: no memory changes hands.
    checked(unsafe { raw::NtGdiSetRectRgn(region, left, top, right, bottom) })
}

/// NtGdiCombineRgn: `dest` made `mode`'s combination of `first` and `second`; its complexity.
pub fn combine_rgn(dest: usize, first: usize, second: usize, mode: u32) -> Result<i32, NtStatus> {
    // SAFETY: the service writes the complexity into the local.
    written(|complexity| unsafe { raw::NtGdiCombineRgn(dest, first, second, mode, complexity) })
        .map(|complexity: u32| complexity as i32)
}

/// NtGdiOffsetRgn: `region` moved; its complexity.
pub fn offset_rgn(region: usize, x: i32, y: i32) -> Result<i32, NtStatus> {
    // SAFETY: the service writes the complexity into the local.
    written(|complexity| unsafe { raw::NtGdiOffsetRgn(region, x, y, complexity) })
        .map(|complexity: u32| complexity as i32)
}

/// NtGdiGetRgnBox: `region`'s complexity and box.
pub fn rgn_box(region: usize) -> Result<(i32, rtl::gdi::Rect), NtStatus> {
    let (mut complexity, mut rect) = (0u32, rtl::gdi::Rect::EMPTY);
    // SAFETY: the service writes the locals.
    checked(unsafe { raw::NtGdiGetRgnBox(region, &raw mut rect, &raw mut complexity) })?;
    Ok((complexity as i32, rect))
}

/// NtGdiEqualRgn: whether the two regions hold the same rectangles.
pub fn equal_rgn(first: usize, second: usize) -> Result<bool, NtStatus> {
    // SAFETY: the service writes the local.
    written(|equal| unsafe { raw::NtGdiEqualRgn(first, second, equal) })
        .map(|equal: u32| equal != 0)
}

/// NtGdiPtInRegion: whether the point lies in `region`.
pub fn pt_in_region(region: usize, x: i32, y: i32) -> Result<bool, NtStatus> {
    // SAFETY: the service writes the local.
    written(|inside| unsafe { raw::NtGdiPtInRegion(region, x, y, inside) })
        .map(|inside: u32| inside != 0)
}

/// NtGdiGetRegionData: `region`'s RGNDATA into the `count` bytes at `buffer` (none: its size
/// alone); its size.
pub fn region_data(region: usize, count: u32, buffer: Caller) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes at most `count` bytes at `buffer` through its fault-tolerant
    // copies, and the size into the local.
    written(|size| unsafe { raw::NtGdiGetRegionData(region, count, buffer.0 as *mut u8, size) })
}

/// NtGdiFillRgn: `region` painted with `brush` on `dc`; whether it painted (the null brush does
/// not).
pub fn fill_rgn(dc: usize, region: usize, brush: usize) -> Result<bool, NtStatus> {
    // SAFETY: the service writes the local.
    written(|painted| unsafe { raw::NtGdiFillRgn(dc, region, brush, painted) })
        .map(|painted: u32| painted != 0)
}

/// NtGdiFlush: no work; the dispatcher runs the GDI batch before any win32k service.
pub fn flush() {
    // SAFETY: no memory changes hands.
    unsafe { raw::NtGdiFlush() };
}

/// NtGdiExtSelectClipRgn: `dc`'s clipping region made `mode`'s combination of it and `region`
/// (zero: none); the final region's complexity.
pub fn ext_select_clip_rgn(dc: usize, region: usize, mode: u32) -> Result<i32, NtStatus> {
    // SAFETY: the service writes the local.
    written(|complexity| unsafe { raw::NtGdiExtSelectClipRgn(dc, region, mode, complexity) })
        .map(|complexity: u32| complexity as i32)
}

/// NtGdiIntersectClipRect: `dc`'s clipping region cut to the logical rectangle; its complexity.
pub fn intersect_clip_rect(dc: usize, rect: rtl::gdi::Rect) -> Result<i32, NtStatus> {
    let (left, top, right, bottom) = (rect.left, rect.top, rect.right, rect.bottom);
    // SAFETY: the service writes the local.
    written(|complexity| unsafe {
        raw::NtGdiIntersectClipRect(dc, left, top, right, bottom, complexity)
    })
    .map(|complexity: u32| complexity as i32)
}

/// NtGdiExcludeClipRect: the logical rectangle taken out of `dc`'s clipping region; the final
/// region's complexity.
pub fn exclude_clip_rect(dc: usize, rect: rtl::gdi::Rect) -> Result<i32, NtStatus> {
    let (left, top, right, bottom) = (rect.left, rect.top, rect.right, rect.bottom);
    // SAFETY: the service writes the local.
    written(|complexity| unsafe {
        raw::NtGdiExcludeClipRect(dc, left, top, right, bottom, complexity)
    })
    .map(|complexity: u32| complexity as i32)
}

/// NtGdiOffsetClipRgn: `dc`'s clipping region moved; the final region's complexity.
pub fn offset_clip_rgn(dc: usize, x: i32, y: i32) -> Result<i32, NtStatus> {
    // SAFETY: the service writes the local.
    written(|complexity| unsafe { raw::NtGdiOffsetClipRgn(dc, x, y, complexity) })
        .map(|complexity: u32| complexity as i32)
}

/// NtGdiGetAppClipBox: `dc`'s final region's complexity and box (logical coordinates).
pub fn clip_box(dc: usize) -> Result<(i32, rtl::gdi::Rect), NtStatus> {
    let (mut complexity, mut rect) = (0u32, rtl::gdi::Rect::EMPTY);
    // SAFETY: the service writes the locals.
    checked(unsafe { raw::NtGdiGetAppClipBox(dc, &raw mut rect, &raw mut complexity) })?;
    Ok((complexity as i32, rect))
}

/// NtGdiGetRandomRgn: `region` made a copy of `dc`'s region of kind `which`; 1, or 0 when the DC
/// has none.
pub fn random_rgn(dc: usize, region: usize, which: u32) -> Result<i32, NtStatus> {
    // SAFETY: the service writes the local.
    written(|result| unsafe { raw::NtGdiGetRandomRgn(dc, region, which, result) })
        .map(|result: u32| result as i32)
}

/// NtGdiPtVisible: whether the logical point is inside `dc`'s final region.
pub fn pt_visible(dc: usize, x: i32, y: i32) -> Result<bool, NtStatus> {
    // SAFETY: the service writes the local.
    written(|visible| unsafe { raw::NtGdiPtVisible(dc, x, y, visible) })
        .map(|visible: u32| visible != 0)
}

/// NtGdiRectVisible: whether any of the logical rectangle is inside `dc`'s final region.
pub fn rect_visible(dc: usize, rect: &rtl::gdi::Rect) -> Result<bool, NtStatus> {
    // SAFETY: the service reads the caller's rectangle and writes the local.
    written(|visible| unsafe { raw::NtGdiRectVisible(dc, rect, visible) })
        .map(|visible: u32| visible != 0)
}
