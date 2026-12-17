//! The DC's text and pixel services.

use super::*;

/// NtGdiExtTextOutW(Dc, X, Y, Options, Rect, String, Count, Dx): see the module notes. The
/// rectangle and the string (and the advances) are read from the caller a chunk at a time, each
/// drawn before the next is read; the text laid out as the DC's text attributes say
/// ([`super::layout`]: its alignment, from the current position under TA_UPDATECP, which it then
/// moves; its character extra and justification, without `Dx`), a text aligned other than to its
/// left measured first.
#[allow(clippy::too_many_arguments)]
pub fn ext_text_out_w(
    call: &mut NtCall,
    dc: Handle,
    x: i32,
    y: i32,
    options: u32,
    rect: UserAddr,
    string: UserAddr,
    count: u32,
    dx: UserAddr,
) -> NtResult {
    let handle = dc;
    let (_reference, dc) = dc_of(call, dc)?;
    let realization = super::fonts::realize_selected(call, &dc);
    let rect = if rect.is_null() {
        None
    } else {
        Some(dc.screen_rect(rect.cast::<Rect>().read()?))
    };
    let face = layout::FontLayout::of(&realization).unwrap_or(layout::FontLayout {
        ascent: 0,
        height: 0,
        break_char: 0x20,
    });
    let update = dc.text_align & TA_UPDATECP != 0;
    let at = if update { dc.current } else { (x, y) };
    let spacing = if dx.is_null() {
        layout::Spacing::of(&dc, face.break_char)
    } else {
        layout::Spacing::NONE
    };
    let mut width = 0i32;
    if update || dc.text_align & TA_CENTER != 0 {
        let mut spacing = spacing;
        layout::runs(
            string,
            count,
            dx,
            &realization,
            false,
            &mut spacing,
            |_, advances| {
                width = layout::widened(width, advances);
                Ok(())
            },
        )?;
    }
    let (x, y) = layout::aligned(
        dc.text_align,
        dc.screen_point(at.0, at.1),
        width,
        face.ascent,
        face.height,
    );
    let text = TextOut::new(
        dc.clip(),
        dc.text_color,
        dc.bk_color,
        dc.bk_mode == OPAQUE,
        y,
        options,
        rect,
    );
    with_surface(&dc, |surface| text.fill_background(surface));
    let mut pen = x;
    let mut spacing = spacing;
    layout::runs(
        string,
        count,
        dx,
        &realization,
        false,
        &mut spacing,
        |units, advances| {
            let advances = Some(advances);
            pen = match realization {
                Realization::BuiltIn { .. } => {
                    with_surface(&dc, |surface| text.draw(surface, pen, units, advances))
                        .unwrap_or_else(|| advanced(pen, units.len(), advances))
                }
                Realization::TrueType { key, .. } => with_surface(&dc, |surface| {
                    super::fonts::draw_text(Some(surface), &text, key, pen, units, advances)
                })
                .unwrap_or_else(|| {
                    super::fonts::draw_text::<dyn Surface>(None, &text, key, pen, units, advances)
                }),
            };
            Ok(())
        },
    )?;
    if update {
        let moved = layout::moved_position(dc.text_align, dc.mapping, at, width);
        update_dc(call, handle, |dc| dc.current = moved)?;
    }
    Ok(STATUS_SUCCESS)
}

/// NtGdiEngTextOut: the text engine's entry, ExtTextOutW's drawing ([`ext_text_out_w`]).
#[allow(clippy::too_many_arguments)]
pub fn eng_text_out(
    call: &mut NtCall,
    dc: Handle,
    x: i32,
    y: i32,
    options: u32,
    rect: UserAddr,
    string: UserAddr,
    count: u32,
    dx: UserAddr,
) -> NtResult {
    ext_text_out_w(call, dc, x, y, options, rect, string, count, dx)
}

/// NtGdiGetTextMetricsW(Dc, Metric): the font's TEXTMETRICW.
pub fn get_text_metrics_w(call: &mut NtCall, dc: Handle, metric: UserAddr) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let answer = match super::fonts::realize_selected(call, &dc) {
        Realization::BuiltIn { .. } => font::text_metric(),
        Realization::TrueType { key, char_set, .. } => {
            super::fonts::text_metric(key, char_set).ok_or(STATUS_INVALID_HANDLE)?
        }
    };
    metric.cast::<TextMetricW>().write(answer)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetTextExtent(Dc, String, Count, Size, Flags): the SIZE of `count` units at `string`
/// (each read: a string the caller cannot read is a fault) in the DC's font, laid out with the
/// DC's character extra and justification ([`super::layout`]): the characters' advances side by
/// side, and the cell's height (in a TrueType font, no units no height). With GTEEFL_INDICES the
/// units are glyph indices over an outline face, the characters' codes over a raster-style face
/// or the built-in font (measured as characters).
pub fn get_text_extent(
    call: &mut NtCall,
    dc: Handle,
    string: UserAddr,
    count: u32,
    size: UserAddr,
    flags: u32,
) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let realization = super::fonts::realize_selected(call, &dc);
    let raster = match &realization {
        Realization::BuiltIn { .. } => None,
        Realization::TrueType { key, .. } => Some(key.raster),
    };
    let indices = layout::extent_indices(raster, flags);
    let cx = layout::text_width(&dc, &realization, string, count, indices)?;
    let cy = layout::extent_height(&realization, count)?;
    size.cast::<Size>().write(Size { cx, cy })?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiSetPixel(Dc, X, Y, Color, Set): the pixel set, the COLORREF set (or CLR_INVALID) into
/// `out`.
pub fn set_pixel(
    call: &mut NtCall,
    dc: Handle,
    x: i32,
    y: i32,
    color: u32,
    out: UserPtr<u32>,
) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let (x, y) = dc.screen_point(x, y);
    let set = with_surface(&dc, |surface| {
        set_pixel_on(Some(surface), dc.clip(), x, y, color)
    })
    .unwrap_or(CLR_INVALID);
    out.write(set)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetPixel(Dc, X, Y, Color): the pixel's COLORREF (or CLR_INVALID) into `out`.
pub fn get_pixel(call: &mut NtCall, dc: Handle, x: i32, y: i32, out: UserPtr<u32>) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let (x, y) = dc.screen_point(x, y);
    let color = with_surface(&dc, |surface| get_pixel_on(Some(surface), dc.clip(), x, y))
        .unwrap_or(CLR_INVALID);
    out.write(color)?;
    Ok(STATUS_SUCCESS)
}
