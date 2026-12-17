//! The DC's clipping, visibility, mapping and saved-state services.

use super::select::{restore_state, save_state};
use super::*;

/// NtGdiExtSelectClipRgn(Dc, Region, Mode, Complexity): see [`Dc::select_clip`]; the region (a
/// null handle: none) is read as it is now, a copy kept (the caller may delete it).
pub fn ext_select_clip_rgn(
    call: &mut NtCall,
    dc: Handle,
    region: Handle,
    mode: u32,
    out: UserPtr<u32>,
) -> NtResult {
    dc_of(call, dc)?;
    let source = if region.raw() == 0 {
        None
    } else {
        Some(super::region::copy_of(call, region)?)
    };
    let rects = source.as_ref().map(OwnedRegion::rects);
    let complexity = update_dc(call, dc, |dc| dc.select_clip(rects, mode))??;
    out.write(complexity as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiIntersectClipRect(Dc, Left, Top, Right, Bottom, Complexity): see
/// [`Dc::intersect_clip`].
pub fn intersect_clip_rect(
    call: &mut NtCall,
    dc: Handle,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    out: UserPtr<u32>,
) -> NtResult {
    let rect = Rect::new(left, top, right, bottom);
    let complexity = update_dc(call, dc, |dc| dc.intersect_clip(rect))??;
    out.write(complexity as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiExcludeClipRect(Dc, Left, Top, Right, Bottom, Complexity): see [`Dc::exclude_clip`].
pub fn exclude_clip_rect(
    call: &mut NtCall,
    dc: Handle,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    out: UserPtr<u32>,
) -> NtResult {
    let rect = Rect::new(left, top, right, bottom);
    let complexity = update_dc(call, dc, |dc| dc.exclude_clip(rect))??;
    out.write(complexity as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiOffsetClipRgn(Dc, X, Y, Complexity): see [`Dc::offset_clip`].
pub fn offset_clip_rgn(
    call: &mut NtCall,
    dc: Handle,
    x: i32,
    y: i32,
    out: UserPtr<u32>,
) -> NtResult {
    let complexity = update_dc(call, dc, |dc| dc.offset_clip(x, y))??;
    out.write(complexity as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetAppClipBox(Dc, Box, Complexity): see [`Dc::clip_box`].
pub fn get_app_clip_box(
    call: &mut NtCall,
    dc: Handle,
    rect: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let (complexity, bounds) = update_dc(call, dc, |dc| dc.clip_box())?;
    rect.cast::<Rect>().write(bounds)?;
    out.write(complexity as u32)?;
    Ok(STATUS_SUCCESS)
}

/// GetRandomRgn's CLIPRGN: the clipping region.
pub const CLIPRGN: u32 = 1;

/// NtGdiGetRandomRgn(Dc, Region, Which, Result): with [`CLIPRGN`], the region made a copy of the
/// clipping region (device coordinates) and 1 answered, or 0 without one (the region untouched);
/// STATUS_INVALID_PARAMETER for another region kind.
pub fn get_random_rgn(
    call: &mut NtCall,
    dc: Handle,
    region: Handle,
    which: u32,
    out: UserPtr<u32>,
) -> NtResult {
    if which != CLIPRGN {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let clip = update_dc(call, dc, |dc| dc.clip_copy())??;
    let answer = match clip {
        Some(clip) => {
            super::region::assign(call, region, &clip)?;
            1
        }
        None => {
            super::region::copy_of(call, region)?;
            0
        }
    };
    out.write(answer)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiPtVisible(Dc, X, Y, Visible): see [`Dc::point_visible`].
pub fn pt_visible(call: &mut NtCall, dc: Handle, x: i32, y: i32, out: UserPtr<u32>) -> NtResult {
    let visible = update_dc(call, dc, |dc| dc.point_visible(x, y))?;
    out.write(visible as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiRectVisible(Dc, Rect, Visible): see [`Dc::rect_visible`].
pub fn rect_visible(call: &mut NtCall, dc: Handle, rect: UserAddr, out: UserPtr<u32>) -> NtResult {
    let rect = rect.cast::<Rect>().read()?;
    let visible = update_dc(call, dc, |dc| dc.rect_visible(rect))?;
    out.write(visible as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiSaveDC(Dc, Level): the DC's state saved (see the module notes), its level (how many are
/// saved now) into `out`; STATUS_NO_MEMORY when the pool has no room for its regions,
/// STATUS_INSUFFICIENT_RESOURCES when the DCs' pool is full.
pub fn save_dc(call: &mut NtCall, dc: Handle, out: UserPtr<u32>) -> NtResult {
    let level = save_state(call, dc)?;
    out.write(level)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiRestoreDC(Dc, Level): the saved state `level` names ([`restore_level`]) restored, the ones
/// saved after it dropped; STATUS_INVALID_PARAMETER for a level that names none.
pub fn restore_dc(call: &mut NtCall, dc: Handle, level: i32) -> NtResult {
    restore_state(call, dc, level)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiComputeXformCoefficients(Dc): the page transform made whole after gdi32 set an extent's
/// two coordinates one at a time: MM_ISOTROPIC's adjustment ([`Mapping::fix_isotropic`]).
pub fn compute_xform_coefficients(call: &mut NtCall, dc: Handle) -> NtResult {
    update_dc(call, dc, |dc| dc.mapping.fix_isotropic(Device::display()))?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiScaleViewportExtEx and NtGdiScaleWindowExtEx's work: the extents scaled
/// ([`Mapping::scale_viewport_ext`], [`Mapping::scale_window_ext`]), 1 or 0 into `out` (a failure
/// sets no error, as the mapmode capture's). The previous extents go into the SIZE at `previous`
/// (unless null): the viewport's always, the window's unless the scale fails in a mode that takes
/// it, as the capture's ScaleWindowExtEx(0/1) leaves its SIZE unwritten.
#[allow(clippy::too_many_arguments)]
fn scale_ext(
    call: &mut NtCall,
    dc: Handle,
    window: bool,
    x_num: i32,
    x_den: i32,
    y_num: i32,
    y_den: i32,
    previous: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let (old, scalable, scaled) = update_dc(call, dc, |dc| {
        let mapping = &mut dc.mapping;
        let old = if window {
            mapping.window_ext
        } else {
            mapping.viewport_ext
        };
        let scalable = mapping.scalable();
        let scaled = if window {
            mapping.scale_window_ext(x_num, x_den, y_num, y_den, Device::display())
        } else {
            mapping.scale_viewport_ext(x_num, x_den, y_num, y_den, Device::display())
        };
        (old, scalable, scaled)
    })?;
    if !previous.is_null() && (scaled || !window || !scalable) {
        previous.cast::<Size>().write(Size {
            cx: old.0,
            cy: old.1,
        })?;
    }
    out.write(scaled as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiScaleViewportExtEx(Dc, XNum, XDenom, YNum, YDenom, Previous, Result): see [`scale_ext`].
#[allow(clippy::too_many_arguments)]
pub fn scale_viewport_ext_ex(
    call: &mut NtCall,
    dc: Handle,
    x_num: i32,
    x_den: i32,
    y_num: i32,
    y_den: i32,
    previous: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    scale_ext(call, dc, false, x_num, x_den, y_num, y_den, previous, out)
}

/// NtGdiScaleWindowExtEx(Dc, XNum, XDenom, YNum, YDenom, Previous, Result): see [`scale_ext`].
#[allow(clippy::too_many_arguments)]
pub fn scale_window_ext_ex(
    call: &mut NtCall,
    dc: Handle,
    x_num: i32,
    x_den: i32,
    y_num: i32,
    y_den: i32,
    previous: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    scale_ext(call, dc, true, x_num, x_den, y_num, y_den, previous, out)
}

/// NtGdiTransformPoints(Dc, In, Out, Count, Mode): the `count` POINTs at `points_in` taken through
/// the DC's mapping, logical to device (XFP_LPTODP, LPtoDP's) or back (XFP_DPTOLP, DPtoLP's), into
/// the POINTs at `points_out` (the same memory, for gdi32's calls); STATUS_INVALID_PARAMETER for
/// another mode.
pub fn transform_points(
    call: &mut NtCall,
    dc: Handle,
    points_in: UserAddr,
    points_out: UserAddr,
    count: u32,
    mode: u32,
) -> NtResult {
    if !matches!(mode, XFP_LPTODP | XFP_DPTOLP) {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let (_reference, state) = dc_of(call, dc)?;
    let mapping = state.mapping;
    let mut chunk = [Point::default(); CHUNK];
    let mut done = 0u32;
    while done < count {
        let length = (count - done).min(CHUNK as u32) as usize;
        points_in
            .offset(8 * done)
            .read(&mut chunk.as_bytes_mut()[..8 * length])?;
        for point in &mut chunk[..length] {
            let (x, y) = if mode == XFP_LPTODP {
                mapping.to_device(point.x, point.y)
            } else {
                mapping.to_logical(point.x, point.y)
            };
            *point = Point { x, y };
        }
        points_out
            .offset(8 * done)
            .write(&chunk.as_bytes()[..8 * length])?;
        done += length as u32;
    }
    Ok(STATUS_SUCCESS)
}
#[cfg(test)]
mod tests {
    use super::*;

    /// The window origin moves the logical coordinates (the regions capture's FillRgn through
    /// the window origin -1,-1 paints one pixel right and down), not the brush origin.
    #[test]
    fn the_window_origin_moves_the_logical_coordinates() {
        let mut dc = Dc::window(640, 480, Rect::new(100, 50, 300, 250));
        assert_eq!(dc.set_attribute(DC_WINDOW_ORG_X, -1i32 as u32), Some(0));
        assert_eq!(dc.set_attribute(DC_WINDOW_ORG_Y, -1i32 as u32), Some(0));
        assert_eq!(dc.attribute(DC_WINDOW_ORG_X), Some(-1i32 as u32));
        assert_eq!(dc.screen_point(0, 0), (101, 51));
        assert_eq!(
            dc.screen_rect(Rect::new(0, 0, 6, 3)),
            Rect::new(101, 51, 107, 54)
        );
        assert_eq!(dc.pattern_origin(), (100, 50));
    }

    /// A 16x12 memory DC, as the regions capture's canvas.
    fn canvas() -> Dc {
        let mut dc = Dc::memory();
        dc.select_bitmap(0x7_0010, None, 16, 12);
        dc
    }

    /// The final region's rectangles.
    fn final_rects(dc: &Dc) -> std::vec::Vec<Rect> {
        dc.final_region().rects_for_tests().to_vec()
    }

    /// The clipping region's rectangles (device coordinates), none without one.
    fn clip_rects(dc: &Dc) -> Option<std::vec::Vec<Rect>> {
        dc.clip_copy()
            .unwrap()
            .map(|region| region.rects().to_vec())
    }

    /// The regions capture's `clip` section: SelectClipRgn of a rectangle, IntersectClipRect
    /// (COMPLEXREGION whatever is left), ExcludeClipRect's hole, PtVisible and RectVisible,
    /// OffsetClipRgn, and SelectClipRgn(NULL) back to the canvas.
    #[test]
    fn the_capture_clip_section() {
        let mut dc = canvas();
        assert_eq!(clip_rects(&dc), None);
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(0, 0, 16, 12)));
        assert!(dc.point_visible(15, 11));
        assert!(!dc.point_visible(16, 0));
        assert!(!dc.point_visible(-1, 0));
        assert!(dc.rect_visible(Rect::new(14, 10, 20, 20)));
        assert!(!dc.rect_visible(Rect::new(16, 0, 20, 4)));

        let a = [Rect::new(2, 2, 10, 8)];
        assert_eq!(dc.select_clip(Some(&a), RGN_COPY), Ok(SIMPLEREGION));
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(2, 2, 10, 8)));
        assert_eq!(clip_rects(&dc), Some(a.to_vec()));

        assert_eq!(dc.intersect_clip(Rect::new(4, 0, 16, 6)), Ok(COMPLEXREGION));
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(4, 2, 10, 6)));

        assert_eq!(dc.exclude_clip(Rect::new(6, 3, 8, 5)), Ok(COMPLEXREGION));
        assert_eq!(dc.clip_box(), (COMPLEXREGION, Rect::new(4, 2, 10, 6)));
        let holed = [
            Rect::new(4, 2, 10, 3),
            Rect::new(4, 3, 6, 5),
            Rect::new(8, 3, 10, 5),
            Rect::new(4, 5, 10, 6),
        ];
        assert_eq!(clip_rects(&dc), Some(holed.to_vec()));
        assert_eq!(final_rects(&dc), holed.to_vec());
        assert!(!dc.point_visible(6, 3));
        assert!(dc.point_visible(5, 3));
        assert!(dc.point_visible(9, 5));
        assert!(!dc.rect_visible(Rect::new(6, 3, 8, 5)));
        assert!(dc.rect_visible(Rect::new(5, 3, 7, 4)));
        assert!(!dc.rect_visible(Rect::new(0, 0, 4, 12)));

        assert_eq!(dc.offset_clip(2, 3), Ok(COMPLEXREGION));
        assert_eq!(dc.clip_box(), (COMPLEXREGION, Rect::new(6, 5, 12, 9)));

        assert_eq!(dc.select_clip(None, RGN_COPY), Ok(SIMPLEREGION));
        assert_eq!(clip_rects(&dc), None);
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(0, 0, 16, 12)));
        assert_eq!(dc.offset_clip(1, 1), Ok(SIMPLEREGION));
        assert_eq!(clip_rects(&dc), None, "nothing to move");
        dc.release_regions();
    }

    /// The regions capture's `extclip` section: each mode over a clipping region; NULL in a mode
    /// that is not RGN_COPY fails, the clipping as it was; with no clipping region a mode works on
    /// the canvas; the window origin moves IntersectClipRect's rectangle, not GetClipRgn's.
    #[test]
    fn the_capture_extclip_section() {
        let mut dc = canvas();
        let (a, b) = ([Rect::new(2, 2, 10, 8)], [Rect::new(6, 5, 14, 11)]);
        let modes = [
            (RGN_AND, SIMPLEREGION, Rect::new(6, 5, 10, 8)),
            (RGN_OR, COMPLEXREGION, Rect::new(2, 2, 14, 11)),
            (RGN_XOR, COMPLEXREGION, Rect::new(2, 2, 14, 11)),
            (RGN_DIFF, COMPLEXREGION, Rect::new(2, 2, 10, 8)),
            (RGN_COPY, SIMPLEREGION, Rect::new(6, 5, 14, 11)),
        ];
        for (mode, complexity, bounds) in modes {
            dc.select_clip(Some(&a), RGN_COPY).unwrap();
            assert_eq!(
                dc.select_clip(Some(&b), mode),
                Ok(complexity),
                "mode {mode}"
            );
            assert_eq!(dc.clip_box(), (complexity, bounds), "mode {mode}");
        }
        dc.select_clip(Some(&a), RGN_COPY).unwrap();
        assert_eq!(dc.select_clip(None, RGN_AND), Err(STATUS_INVALID_PARAMETER));
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(2, 2, 10, 8)));

        let none = |dc: &mut Dc, mode| {
            dc.select_clip(None, RGN_COPY).unwrap();
            dc.select_clip(Some(&b), mode).unwrap();
            dc.clip_box()
        };
        assert_eq!(
            none(&mut dc, RGN_AND),
            (SIMPLEREGION, Rect::new(6, 5, 14, 11))
        );
        assert_eq!(
            none(&mut dc, RGN_OR),
            (SIMPLEREGION, Rect::new(0, 0, 16, 12))
        );
        assert_eq!(
            none(&mut dc, RGN_DIFF),
            (COMPLEXREGION, Rect::new(0, 0, 16, 12))
        );
        assert_eq!(
            final_rects(&dc),
            [
                Rect::new(0, 0, 16, 5),
                Rect::new(0, 5, 6, 11),
                Rect::new(14, 5, 16, 11),
                Rect::new(0, 11, 16, 12),
            ]
        );

        dc.select_clip(None, RGN_COPY).unwrap();
        assert_eq!(dc.exclude_clip(Rect::new(4, 4, 8, 8)), Ok(COMPLEXREGION));
        assert_eq!(dc.clip_box(), (COMPLEXREGION, Rect::new(0, 0, 16, 12)));

        dc.select_clip(None, RGN_COPY).unwrap();
        dc.set_attribute(DC_WINDOW_ORG_X, 2);
        dc.set_attribute(DC_WINDOW_ORG_Y, 1);
        assert_eq!(dc.intersect_clip(Rect::new(2, 1, 6, 4)), Ok(COMPLEXREGION));
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(2, 1, 6, 4)));
        assert_eq!(clip_rects(&dc), Some(std::vec![Rect::new(0, 0, 4, 3)]));
        assert_eq!(final_rects(&dc), [Rect::new(0, 0, 4, 3)]);
        dc.release_regions();
    }

    /// A window DC's clipping region is in device coordinates, from its origin: the final region
    /// is it moved onto the screen, within the visible region.
    #[test]
    fn a_window_dcs_clipping_region_is_from_its_origin() {
        let mut dc = Dc::window(640, 480, Rect::new(600, 30, 700, 80));
        assert_eq!(dc.extent, (100, 50));
        assert_eq!(
            dc.select_clip(Some(&[Rect::new(30, 10, 60, 20)]), RGN_COPY),
            Ok(SIMPLEREGION)
        );
        assert_eq!(
            final_rects(&dc),
            [Rect::new(630, 40, 640, 50)],
            "cut to the screen"
        );
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(30, 10, 40, 20)));
        assert!(dc.point_visible(35, 15));
        assert!(!dc.point_visible(45, 15), "off the screen");
        dc.release_regions();
    }

    /// The mapmode capture's `drawing`: a doubling mapping scales a blit's rectangle, a flipped
    /// one negates its height from the far corner; the clipping calls' logical rectangles go
    /// through it, GetClipBox's box comes back through it, and OffsetClipRgn's offset scales.
    #[test]
    fn the_mapping_moves_every_coordinate() {
        let mut dc = canvas();
        dc.set_attribute(DC_MAP_MODE, rtl::gdi::MM_ANISOTROPIC);
        assert!(dc.mapping.set_window_ext(8, 6, Device::display()));
        assert!(dc.mapping.set_viewport_ext(16, 12, Device::display()));
        assert_eq!(dc.screen_span(1, 1, 3, 2), (2, 2, 6, 4));
        assert_eq!(
            dc.screen_rect(Rect::new(1, 1, 6, 5)),
            Rect::new(2, 2, 12, 10)
        );
        assert_eq!(dc.intersect_clip(Rect::new(1, 1, 4, 3)), Ok(COMPLEXREGION));
        assert_eq!(clip_rects(&dc), Some(std::vec![Rect::new(2, 2, 8, 6)]));
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(1, 1, 4, 3)));
        assert!(dc.point_visible(1, 1));
        assert!(!dc.point_visible(4, 1));
        assert_eq!(dc.offset_clip(1, 0), Ok(SIMPLEREGION));
        assert_eq!(clip_rects(&dc), Some(std::vec![Rect::new(4, 2, 10, 6)]));

        assert!(dc.mapping.set_viewport_ext(16, -12, Device::display()));
        dc.set_attribute(DC_VIEWPORT_ORG_Y, 12);
        assert_eq!(dc.screen_span(1, 1, 3, 2), (2, 10, 6, -4));
        assert_eq!(
            dc.screen_rect(Rect::new(1, 1, 4, 3)),
            Rect::new(2, 6, 8, 10),
            "an ordered rectangle stays one"
        );
        assert_eq!(dc.clip_box(), (SIMPLEREGION, Rect::new(2, 3, 5, 5)));
        dc.release_regions();
    }

    /// The mapping's attributes: the mode sets its extents; an extent's coordinate is taken only
    /// in a mode that takes extents, never 0.
    #[test]
    fn the_mapping_attributes() {
        let mut dc = Dc::memory();
        assert_eq!(dc.attribute(DC_MAP_MODE), Some(rtl::gdi::MM_TEXT));
        assert_eq!(
            dc.set_attribute(DC_WINDOW_EXT_X, 5),
            None,
            "MM_TEXT's are fixed"
        );
        assert_eq!(dc.set_attribute(DC_MAP_MODE, 9), None);
        assert_eq!(
            dc.set_attribute(DC_MAP_MODE, rtl::gdi::MM_ANISOTROPIC),
            Some(rtl::gdi::MM_TEXT)
        );
        assert_eq!(dc.set_attribute(DC_WINDOW_EXT_X, 5), Some(1));
        assert_eq!(dc.set_attribute(DC_VIEWPORT_EXT_Y, 0), None);
        assert_eq!(dc.set_attribute(DC_VIEWPORT_EXT_Y, -7i32 as u32), Some(1));
        assert_eq!(dc.attribute(DC_VIEWPORT_EXT_Y), Some(-7i32 as u32));
        assert_eq!(dc.set_attribute(DC_VIEWPORT_ORG_X, 3), Some(0));
        assert_eq!(dc.mapping.viewport_org, (3, 0));
        assert_eq!(dc.mapping.window_ext, (5, 1));
        dc.release_regions();
    }

    /// SaveDC's copy carries every attribute and a copy of the clipping region of its own; a
    /// restore takes them all back (a memory DC its visible region too, its bitmap's).
    #[test]
    fn a_saved_state_restores_the_whole_dc() {
        let mut dc = canvas();
        dc.select_clip(Some(&[Rect::new(2, 2, 10, 8)]), RGN_COPY)
            .unwrap();
        dc.set_attribute(DC_MAP_MODE, rtl::gdi::MM_ANISOTROPIC);
        dc.set_attribute(DC_WINDOW_ORG_X, 5);
        dc.set_attribute(DC_TEXT_COLOR, 0xFF);
        dc.set_attribute(DC_ROP2, 7);
        dc.current = (3, 4);
        let saved = dc.saved_copy().unwrap();
        assert_eq!(clip_rects(&saved), clip_rects(&dc));

        dc.select_clip(None, RGN_COPY).unwrap();
        dc.set_attribute(DC_MAP_MODE, rtl::gdi::MM_LOMETRIC);
        dc.set_attribute(DC_TEXT_COLOR, 0xFF00);
        dc.select_bitmap(0x7_0020, None, 2, 2);
        dc.current = (0, 0);
        assert_eq!(dc.final_region().bounds(), Rect::new(0, 0, 2, 2));

        dc.restore_from(saved);
        assert_eq!(dc.mapping.mode, rtl::gdi::MM_ANISOTROPIC);
        assert_eq!(dc.mapping.window_org, (5, 0));
        assert_eq!((dc.text_color, dc.rop2, dc.current), (0xFF, 7, (3, 4)));
        assert_eq!(dc.bitmap, 0x7_0010);
        assert_eq!(clip_rects(&dc), Some(std::vec![Rect::new(2, 2, 10, 8)]));
        assert_eq!(final_rects(&dc), [Rect::new(2, 2, 10, 8)]);
        dc.release_regions();

        // A window's DC keeps its visible region, which is the window's now.
        let mut window = Dc::window(640, 480, Rect::new(10, 20, 110, 70));
        let saved = window.saved_copy().unwrap();
        let painted = OwnedRegion::of_rects(&[Rect::new(10, 20, 20, 30)]).unwrap();
        assert!(window.set_vis(painted));
        window.restore_from(saved);
        assert_eq!(final_rects(&window), [Rect::new(10, 20, 20, 30)]);
        window.release_regions();
    }

    /// BeginPaint's visible region: the window's area cut to the update region (client
    /// coordinates), its pieces kept apart.
    #[test]
    fn a_paint_dcs_visible_region_is_the_update_region() {
        let mut dc = Dc::window(640, 480, Rect::new(10, 20, 110, 70));
        let update =
            OwnedRegion::of_rects(&[Rect::new(0, 0, 10, 10), Rect::new(50, 0, 60, 10)]).unwrap();
        let vis = paint_vis(&dc, &update).unwrap();
        assert!(dc.set_vis(vis));
        assert_eq!(
            final_rects(&dc),
            [Rect::new(10, 20, 20, 30), Rect::new(60, 20, 70, 30)]
        );
        assert_eq!(dc.clip_box(), (COMPLEXREGION, Rect::new(0, 0, 60, 10)));
        let state = DcState::of(&dc).unwrap();
        assert_eq!(state.clip().bounds(), Rect::new(10, 20, 70, 30));
        assert_eq!(
            state.final_region().bounds(),
            Rect::EMPTY,
            "the copy carries no region"
        );
        dc.release_regions();
    }
}
