//! The DC's body and state: [`Dc`] and its saved states ([`DcState`]).

use super::*;

/// A DC's body: its target (the screen, the one there is) and its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dc {
    /// Where the logical (0, 0) lands on the screen: the screen's own, or a window's area's top
    /// left. It is the brush origin too.
    pub origin: (i32, i32),
    /// The DC's extent from its origin: the screen's, a window's area's, or a memory DC's
    /// bitmap's. With no clipping region, the region the clipping calls start from.
    pub extent: (i32, i32),
    /// The visible region, in the surface's coordinates (see the clipping notes): its extent on
    /// the screen (or the bitmap), BeginPaint's cut to the update region. Its own block.
    pub(super) vis: Region,
    /// The meta region and the clipping region (SetMetaRgn's and SelectClipRgn's), in device
    /// coordinates (from the DC's origin), each its own block; none without one. F2K serves no
    /// SetMetaRgn: the meta region is always none.
    meta: Option<Region>,
    clip_rgn: Option<Region>,
    /// The final region every drawing is clipped to, in the surface's coordinates: the visible
    /// region within the meta and clipping regions; none when there is neither, the visible
    /// region itself. Its own block.
    rao: Option<Region>,
    /// The text color, the background color (COLORREFs, as set) and the background mode.
    pub text_color: u32,
    pub bk_color: u32,
    pub bk_mode: u32,
    /// The objects selected, by kind: their handles (the stock pen; a stock font's, or a font
    /// object's).
    pub brush: u32,
    pub pen: u32,
    pub font: u32,
    /// What the selected brush paints.
    pub brush_fill: Fill,
    /// The selected pen, a copy of it.
    pub pen_state: super::pen::Pen,
    /// The current position (MoveToEx's, LineTo's), logical.
    pub current: (i32, i32),
    /// The mix mode (SetROP2's) and the polygon fill mode (SetPolyFillMode's), as set: any value
    /// is taken.
    pub rop2: u32,
    pub fill_mode: u32,
    /// The text layout ([`super::layout`]): the alignment (SetTextAlign's value, as set), the
    /// extra pixels after each character (SetTextCharacterExtra's), and the justification's extra
    /// pixels spread over its break count (SetTextJustification's).
    pub text_align: u32,
    pub char_extra: i32,
    pub break_extra: i32,
    pub break_count: i32,
    /// The font object selected, beside its handle: none for a stock font.
    pub font_object: Option<crate::ob::ObjectId>,
    /// Whether it is a memory DC (CreateCompatibleDC's): it draws on its selected bitmap, whose
    /// extent its clipping region is, rather than on the screen.
    pub memory: bool,
    /// The bitmap selected (a memory DC's: the default bitmap's handle, or a bitmap object's), and
    /// beside it the bitmap object (none for the default bitmap).
    pub bitmap: u32,
    pub bitmap_object: Option<crate::ob::ObjectId>,
    /// The stretch mode (SetStretchBltMode's value, as set: any value is taken).
    pub stretch_mode: u32,
    /// The brush origin, from the DC's origin (SetBrushOrgEx's, in device units: the window
    /// origin does not move it).
    pub brush_org: (i32, i32),
    /// The page transform: the mapping mode, the window's and the viewport's origins and extents
    /// ([`super::mapping`]), from the logical coordinates to the device's (from the DC's origin).
    pub mapping: Mapping,
    /// SaveDC's states: how many are saved, and the last one saved, a DC object of its own (the
    /// DC's reference on it; each saved state holds the one saved before it), as Windows 2000's
    /// SaveDC keeps a copy of the DC; none saved, none.
    pub saves: u32,
    pub saved: Option<crate::ob::ObjectId>,
    /// A saved state's: the DC it was saved from (none for a live DC). Its bitmap counts as that
    /// DC's selection, no other DC's.
    pub saved_by: Option<crate::ob::ObjectId>,
}

impl Dc {
    /// A record holding no DC (a pool's fresh record).
    pub const fn none() -> Self {
        Dc {
            origin: (0, 0),
            extent: (0, 0),
            vis: Region::none(),
            meta: None,
            clip_rgn: None,
            rao: None,
            text_color: 0,
            bk_color: 0,
            bk_mode: 0,
            brush: 0,
            pen: 0,
            font: 0,
            brush_fill: Fill::Null,
            pen_state: super::pen::Pen::none(),
            current: (0, 0),
            rop2: 0,
            fill_mode: 0,
            text_align: 0,
            char_extra: 0,
            break_extra: 0,
            break_count: 0,
            font_object: None,
            memory: false,
            bitmap: 0,
            bitmap_object: None,
            stretch_mode: 0,
            brush_org: (0, 0),
            mapping: Mapping::TEXT,
            saves: 0,
            saved: None,
            saved_by: None,
        }
    }

    /// A DC of a `width` by `height` screen, as a DC starts: black text on a white background,
    /// OPAQUE, the white brush, the black pen and the system font selected (the platform's
    /// defaults).
    pub fn screen(width: i32, height: i32) -> Self {
        let stock = |index| stock_handle(index).expect("a stock object");
        Dc {
            origin: (0, 0),
            extent: (width, height),
            vis: Region::rect(ordered(0, 0, width, height)),
            meta: None,
            clip_rgn: None,
            rao: None,
            text_color: DEFAULT_TEXT_COLOR,
            bk_color: DEFAULT_BK_COLOR,
            bk_mode: DEFAULT_BK_MODE,
            brush: stock(WHITE_BRUSH),
            pen: stock(BLACK_PEN),
            font: stock(SYSTEM_FONT),
            brush_fill: Fill::of_global(GlobalBrush::Stock(WHITE_BRUSH)),
            pen_state: super::pen::Pen::stock(BLACK_PEN),
            current: (0, 0),
            rop2: DEFAULT_ROP2,
            fill_mode: DEFAULT_POLY_FILL_MODE,
            text_align: TA_LEFT | TA_TOP | TA_NOUPDATECP,
            char_extra: 0,
            break_extra: 0,
            break_count: 0,
            font_object: None,
            memory: false,
            bitmap: DEFAULT_BITMAP,
            bitmap_object: None,
            stretch_mode: DEFAULT_STRETCH_MODE,
            brush_org: (0, 0),
            mapping: Mapping::TEXT,
            saves: 0,
            saved: None,
            saved_by: None,
        }
    }

    /// A memory DC, as CreateCompatibleDC makes one: a screen DC's defaults, holding the default
    /// bitmap (1 by 1), its clipping region that bitmap's extent.
    pub fn memory() -> Self {
        Dc {
            memory: true,
            ..Dc::screen(1, 1)
        }
    }

    /// Select the bitmap `handle` (its object `object`, none for the default bitmap) of `width`
    /// by `height` into a memory DC, its clipping region its extent; the bitmap it replaces
    /// answered.
    pub fn select_bitmap(
        &mut self,
        handle: u32,
        object: Option<crate::ob::ObjectId>,
        width: i32,
        height: i32,
    ) -> u32 {
        self.bitmap_object = object;
        self.extent = (width, height);
        self.set_vis(OwnedRegion::rect(Rect::new(0, 0, width, height)));
        core::mem::replace(&mut self.bitmap, handle)
    }

    /// The brush origin on the surface: the DC's origin and its brush origin.
    pub fn pattern_origin(&self) -> (i32, i32) {
        (
            self.brush_org.0.saturating_add(self.origin.0),
            self.brush_org.1.saturating_add(self.origin.1),
        )
    }

    /// A DC of the area `area` (screen coordinates: a window's client area or rectangle) of a
    /// `width` by `height` screen, as a screen DC starts but for its origin, the area's top left,
    /// and its clipping region, the area on the screen.
    pub fn window(width: i32, height: i32, area: Rect) -> Self {
        let mut dc = Dc::screen(width, height);
        dc.origin = (area.left, area.top);
        dc.extent = (area.width(), area.height());
        let visible = Rect::new(0, 0, width, height).intersect(area);
        dc.set_vis(OwnedRegion::rect(visible));
        dc
    }

    /// The device point of the logical point (`x`, `y`), from the DC's origin: the page
    /// transform's ([`Mapping::to_device`]), the one every coordinate a service takes goes through.
    pub fn device_point(&self, x: i32, y: i32) -> (i32, i32) {
        self.mapping.to_device(x, y)
    }

    /// The surface's point (the screen's, or the bitmap's) for the logical point (`x`, `y`): its
    /// device point, from the DC's origin.
    pub fn screen_point(&self, x: i32, y: i32) -> (i32, i32) {
        let (x, y) = self.device_point(x, y);
        (
            x.saturating_add(self.origin.0),
            y.saturating_add(self.origin.1),
        )
    }

    /// The surface's rectangle for the logical rectangle `rect`: its corners' points, swapped in
    /// a direction the mapping flips (so an ordered rectangle stays one; MM_TEXT's is the
    /// rectangle moved).
    pub fn screen_rect(&self, rect: Rect) -> Rect {
        let (mut left, mut top) = self.screen_point(rect.left, rect.top);
        let (mut right, mut bottom) = self.screen_point(rect.right, rect.bottom);
        let (flip_x, flip_y) = self.mapping.flips();
        if flip_x {
            core::mem::swap(&mut left, &mut right);
        }
        if flip_y {
            core::mem::swap(&mut top, &mut bottom);
        }
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The surface's point and extent for a logical point and extent (a blit's): the point's, and
    /// the far corner's less it, its sign as the mapping makes it (a flipping mapping negates it).
    pub fn screen_span(&self, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
        let (left, top) = self.screen_point(x, y);
        let (right, bottom) = self.screen_point(x.saturating_add(width), y.saturating_add(height));
        (
            left,
            top,
            right.saturating_sub(left),
            bottom.saturating_sub(top),
        )
    }

    /// A logical distance in device units (no origin): a round rectangle's corner, OffsetClipRgn's
    /// offset.
    pub fn device_distance(&self, dx: i32, dy: i32) -> (i32, i32) {
        self.mapping.distance_to_device(dx, dy)
    }

    /// The attribute at `index` (the DC_ indexes); none for another index.
    pub fn attribute(&self, index: u32) -> Option<u32> {
        match index {
            DC_TEXT_COLOR => Some(self.text_color),
            DC_BK_COLOR => Some(self.bk_color),
            DC_BK_MODE => Some(self.bk_mode),
            DC_STRETCH_MODE => Some(self.stretch_mode),
            DC_BRUSH_ORG_X => Some(self.brush_org.0 as u32),
            DC_BRUSH_ORG_Y => Some(self.brush_org.1 as u32),
            DC_WINDOW_ORG_X => Some(self.mapping.window_org.0 as u32),
            DC_WINDOW_ORG_Y => Some(self.mapping.window_org.1 as u32),
            DC_VIEWPORT_ORG_X => Some(self.mapping.viewport_org.0 as u32),
            DC_VIEWPORT_ORG_Y => Some(self.mapping.viewport_org.1 as u32),
            DC_WINDOW_EXT_X => Some(self.mapping.window_ext.0 as u32),
            DC_WINDOW_EXT_Y => Some(self.mapping.window_ext.1 as u32),
            DC_VIEWPORT_EXT_X => Some(self.mapping.viewport_ext.0 as u32),
            DC_VIEWPORT_EXT_Y => Some(self.mapping.viewport_ext.1 as u32),
            DC_MAP_MODE => Some(self.mapping.mode),
            DC_ROP2 => Some(self.rop2),
            DC_POLY_FILL_MODE => Some(self.fill_mode),
            DC_TEXT_ALIGN => Some(self.text_align),
            DC_CHAR_EXTRA => Some(self.char_extra as u32),
            DC_BREAK_EXTRA => Some(self.break_extra as u32),
            DC_BREAK_COUNT => Some(self.break_count as u32),
            DC_OBJECT_TYPE => Some(if self.memory {
                rtl::dib::OBJ_MEMDC
            } else {
                OBJ_DC
            }),
            _ => None,
        }
    }

    /// The object of `kind` (OBJ_BRUSH, OBJ_PEN or OBJ_FONT) selected; none for another kind.
    pub fn object(&self, kind: u32) -> Option<u32> {
        match kind {
            OBJ_BRUSH => Some(self.brush),
            OBJ_PEN => Some(self.pen),
            OBJ_FONT => Some(self.font),
            rtl::dib::OBJ_BITMAP => Some(self.bitmap),
            _ => None,
        }
    }

    /// Set the attribute at `index` to `value`, answering the value it had; none, the DC
    /// untouched, for another index or a background mode that is neither TRANSPARENT nor OPAQUE.
    pub fn set_attribute(&mut self, index: u32, value: u32) -> Option<u32> {
        let field = match index {
            DC_TEXT_COLOR => &mut self.text_color,
            DC_BK_COLOR => &mut self.bk_color,
            DC_BK_MODE if matches!(value, TRANSPARENT | OPAQUE) => &mut self.bk_mode,
            DC_STRETCH_MODE => &mut self.stretch_mode,
            DC_ROP2 => &mut self.rop2,
            DC_POLY_FILL_MODE => &mut self.fill_mode,
            DC_TEXT_ALIGN => &mut self.text_align,
            DC_CHAR_EXTRA => {
                return Some(core::mem::replace(&mut self.char_extra, value as i32) as u32)
            }
            DC_BREAK_EXTRA => {
                return Some(core::mem::replace(&mut self.break_extra, value as i32) as u32)
            }
            DC_BREAK_COUNT => {
                return Some(core::mem::replace(&mut self.break_count, value as i32) as u32)
            }
            DC_BRUSH_ORG_X => {
                return Some(core::mem::replace(&mut self.brush_org.0, value as i32) as u32)
            }
            DC_BRUSH_ORG_Y => {
                return Some(core::mem::replace(&mut self.brush_org.1, value as i32) as u32)
            }
            DC_WINDOW_ORG_X => {
                return Some(
                    core::mem::replace(&mut self.mapping.window_org.0, value as i32) as u32,
                )
            }
            DC_WINDOW_ORG_Y => {
                return Some(
                    core::mem::replace(&mut self.mapping.window_org.1, value as i32) as u32,
                )
            }
            DC_VIEWPORT_ORG_X => {
                return Some(
                    core::mem::replace(&mut self.mapping.viewport_org.0, value as i32) as u32,
                )
            }
            DC_VIEWPORT_ORG_Y => {
                return Some(
                    core::mem::replace(&mut self.mapping.viewport_org.1, value as i32) as u32,
                )
            }
            DC_WINDOW_EXT_X | DC_WINDOW_EXT_Y | DC_VIEWPORT_EXT_X | DC_VIEWPORT_EXT_Y => {
                let window = matches!(index, DC_WINDOW_EXT_X | DC_WINDOW_EXT_Y);
                let y = matches!(index, DC_WINDOW_EXT_Y | DC_VIEWPORT_EXT_Y);
                return self
                    .mapping
                    .set_ext_coordinate(window, y, value as i32)
                    .map(|previous| previous as u32);
            }
            DC_MAP_MODE => return self.mapping.set_mode(value, Device::display()),
            _ => return None,
        };
        Some(core::mem::replace(field, value))
    }

    /// Select the stock object `handle` names, when it is of `kind` (OBJ_BRUSH, OBJ_PEN or
    /// OBJ_FONT), answering the one of its kind it replaces; none, the DC untouched, for a handle
    /// that names no stock object of that kind.
    pub fn select(&mut self, kind: u32, handle: u32) -> Option<u32> {
        let (index, found) = stock_object(handle)?;
        if found != kind {
            return None;
        }
        if kind == OBJ_BRUSH {
            return Some(self.select_brush(handle, Fill::of_global(GlobalBrush::Stock(index))));
        }
        let slot = match kind {
            OBJ_PEN => {
                self.pen_state = super::pen::Pen::stock(index);
                &mut self.pen
            }
            OBJ_FONT => {
                self.font_object = None;
                &mut self.font
            }
            _ => return None,
        };
        Some(core::mem::replace(slot, handle))
    }

    /// Select the brush `handle`, which paints `fill`, answering the brush it replaces.
    pub fn select_brush(&mut self, handle: u32, fill: Fill) -> u32 {
        self.brush_fill = fill;
        core::mem::replace(&mut self.brush, handle)
    }

    /// Select the pen `handle`, which draws as `pen`, answering the pen it replaces.
    pub fn select_pen(&mut self, handle: u32, pen: super::pen::Pen) -> u32 {
        self.pen_state = pen;
        core::mem::replace(&mut self.pen, handle)
    }

    /// Select the font object `id`, whose handle is `handle`, answering the font it replaces (a
    /// stock font's handle or a font object's).
    pub fn select_font_object(&mut self, handle: u32, id: crate::ob::ObjectId) -> u32 {
        self.font_object = Some(id);
        core::mem::replace(&mut self.font, handle)
    }
}

// --- Clipping ------------------------------------------------------------------------------------

/// What a clipping call answers when the pool has no room for the region it makes (the DC's
/// clipping as it was).
pub const NO_ROOM: NtStatus = STATUS_NO_MEMORY;

impl Dc {
    /// The DC's extent as a region's rectangle, in device coordinates.
    fn device_extent(&self) -> Rect {
        Rect::new(0, 0, self.extent.0, self.extent.1)
    }

    /// The final region's body: the composed one, or the visible region.
    fn final_body(&self) -> &Region {
        self.rao.as_ref().unwrap_or(&self.vis)
    }

    /// The rectangles of one of the DC's own regions.
    pub(super) fn rects_of(region: &Region) -> &[Rect] {
        // SAFETY: a DC's regions are its own blocks, read through the body that owns them (the
        // directory's, in its hold, or a test's): a DC handed out of the directory carries none
        // ([`DcState`]).
        unsafe { region.rects() }
    }

    /// The final region every drawing is clipped to (the surface's coordinates).
    pub fn final_region(&self) -> Clip<'_> {
        let body = self.final_body();
        Clip::new(Dc::rects_of(body), body.bounds)
    }

    /// A copy of the final region, its holder's own; none when the pool has no room.
    pub fn final_copy(&self) -> Option<OwnedRegion> {
        OwnedRegion::of_rects(Dc::rects_of(self.final_body()))
    }

    /// The clipping region's copy (device coordinates); none without one, or when the pool has
    /// no room (`Err`).
    pub fn clip_copy(&self) -> Result<Option<OwnedRegion>, NtStatus> {
        self.clip_rgn
            .as_ref()
            .map(|region| OwnedRegion::of_rects(Dc::rects_of(region)).ok_or(NO_ROOM))
            .transpose()
    }

    /// Give back the DC's regions' blocks, the DC left with empty ones: its deletion.
    pub fn release_regions(&mut self) {
        for region in [
            Some(core::mem::replace(&mut self.vis, Region::none())),
            self.meta.take(),
            self.clip_rgn.take(),
            self.rao.take(),
        ]
        .into_iter()
        .flatten()
        {
            super::region::release_storage(&region);
        }
    }

    /// Make `vis` the visible region (the old one's block given back) and compose the final
    /// region again.
    pub fn set_vis(&mut self, vis: OwnedRegion) -> bool {
        let old = core::mem::replace(&mut self.vis, vis.into_inner());
        super::region::release_storage(&old);
        self.compose()
    }

    /// Make `clip` the clipping region (device coordinates; none: no clipping region), the old
    /// one's block given back, and compose the final region again; the final region's complexity,
    /// or [`NO_ROOM`] (the clipping as it was).
    fn set_clip(&mut self, clip: Option<OwnedRegion>) -> Result<i32, NtStatus> {
        let old = core::mem::replace(&mut self.clip_rgn, clip.map(OwnedRegion::into_inner));
        if !self.compose() {
            let new = core::mem::replace(&mut self.clip_rgn, old);
            if let Some(new) = new {
                super::region::release_storage(&new);
            }
            self.compose();
            return Err(NO_ROOM);
        }
        if let Some(old) = old {
            super::region::release_storage(&old);
        }
        Ok(self.final_body().complexity())
    }

    /// The final region composed again: the visible region within the meta region and the
    /// clipping region (each moved from device coordinates to the surface's); false when the pool
    /// has no room, the final region then empty, so nothing is drawn outside the clipping asked.
    fn compose(&mut self) -> bool {
        if let Some(old) = self.rao.take() {
            super::region::release_storage(&old);
        }
        let mut answer: Option<OwnedRegion> = None;
        for limit in [self.meta.as_ref(), self.clip_rgn.as_ref()]
            .into_iter()
            .flatten()
        {
            let base = match &answer {
                Some(region) => region.rects(),
                None => Dc::rects_of(&self.vis),
            };
            let moved = OwnedRegion::moved(Dc::rects_of(limit), self.origin.0, self.origin.1);
            let Some(next) =
                moved.and_then(|moved| OwnedRegion::combined(base, moved.rects(), |a, b| a && b))
            else {
                self.rao = Some(Region::none());
                return false;
            };
            answer = Some(next);
        }
        self.rao = answer.map(OwnedRegion::into_inner);
        true
    }

    /// The device rectangle of the logical rectangle `rect`, its edges put in order.
    fn device_rect(&self, rect: Rect) -> Rect {
        let (left, top) = self.device_point(rect.left, rect.top);
        let (right, bottom) = self.device_point(rect.right, rect.bottom);
        Rect::new(
            left.min(right),
            top.min(bottom),
            left.max(right),
            top.max(bottom),
        )
    }

    /// ExtSelectClipRgn: the clipping region made what `mode` makes of it (with none, of the DC's
    /// extent) and `region` (device coordinates); RGN_COPY makes it a copy of `region`, or none
    /// for no region. The final region's complexity; STATUS_INVALID_PARAMETER for another mode or
    /// for no region in another mode (the clipping as it was).
    pub fn select_clip(&mut self, region: Option<&[Rect]>, mode: u32) -> Result<i32, NtStatus> {
        let keep = super::region::keeps(mode).ok_or(STATUS_INVALID_PARAMETER)?;
        let new = match region {
            None if mode == RGN_COPY => None,
            None => return Err(STATUS_INVALID_PARAMETER),
            Some(rects) if mode == RGN_COPY => Some(OwnedRegion::of_rects(rects).ok_or(NO_ROOM)?),
            Some(rects) => Some(self.combined_clip(rects, keep)?),
        };
        self.set_clip(new)
    }

    /// The clipping region (the DC's extent for none) combined with `rects` by `keep`.
    fn combined_clip(
        &self,
        rects: &[Rect],
        keep: fn(bool, bool) -> bool,
    ) -> Result<OwnedRegion, NtStatus> {
        let extent = self.device_extent();
        let current = match &self.clip_rgn {
            Some(region) => Dc::rects_of(region),
            None if extent.is_empty() => &[],
            None => core::slice::from_ref(&extent),
        };
        OwnedRegion::combined(current, rects, keep).ok_or(NO_ROOM)
    }

    /// IntersectClipRect: the clipping region (the DC's extent for none) cut to the logical
    /// rectangle `rect`. Windows 2000 answers COMPLEXREGION for what is left whatever its shape
    /// (the regions capture's IntersectClipRect of a rectangle within a rectangle), NULLREGION
    /// when nothing is.
    pub fn intersect_clip(&mut self, rect: Rect) -> Result<i32, NtStatus> {
        let rect = self.device_rect(rect);
        let cut: &[Rect] = if rect.is_empty() {
            &[]
        } else {
            core::slice::from_ref(&rect)
        };
        let new = self.combined_clip(cut, |a, b| a && b)?;
        let complexity = self.set_clip(Some(new))?;
        Ok(if complexity == NULLREGION {
            NULLREGION
        } else {
            COMPLEXREGION
        })
    }

    /// ExcludeClipRect: the logical rectangle `rect` taken out of the clipping region (the DC's
    /// extent for none); the final region's complexity.
    pub fn exclude_clip(&mut self, rect: Rect) -> Result<i32, NtStatus> {
        let rect = self.device_rect(rect);
        let cut: &[Rect] = if rect.is_empty() {
            &[]
        } else {
            core::slice::from_ref(&rect)
        };
        let new = self.combined_clip(cut, |a, b| a && !b)?;
        self.set_clip(Some(new))
    }

    /// OffsetClipRgn: the clipping region moved by (`dx`, `dy`) (logical units, scaled to device
    /// ones by the mapping); without one, nothing moves. The final region's complexity.
    pub fn offset_clip(&mut self, dx: i32, dy: i32) -> Result<i32, NtStatus> {
        let Some(clip) = &self.clip_rgn else {
            return Ok(self.final_body().complexity());
        };
        let (dx, dy) = self.device_distance(dx, dy);
        let moved = OwnedRegion::moved(Dc::rects_of(clip), dx, dy).ok_or(NO_ROOM)?;
        self.set_clip(Some(moved))
    }

    /// GetClipBox: the final region's complexity and box, in logical coordinates (its corners taken
    /// back through the mapping, put in order; the empty rectangle for an empty region).
    pub fn clip_box(&self) -> (i32, Rect) {
        let body = self.final_body();
        if body.count() == 0 {
            return (NULLREGION, Rect::EMPTY);
        }
        let device = body
            .bounds
            .saturating_offset_back(self.origin.0, self.origin.1);
        let (left, top) = self.mapping.to_logical(device.left, device.top);
        let (right, bottom) = self.mapping.to_logical(device.right, device.bottom);
        (
            body.complexity(),
            Rect::new(
                left.min(right),
                top.min(bottom),
                left.max(right),
                top.max(bottom),
            ),
        )
    }

    /// PtVisible: whether the logical point is inside the final region.
    pub fn point_visible(&self, x: i32, y: i32) -> bool {
        let (x, y) = self.screen_point(x, y);
        self.final_region().contains(x, y)
    }

    /// RectVisible: whether any pixel of the logical rectangle (its edges put in order) is inside
    /// the final region.
    pub fn rect_visible(&self, rect: Rect) -> bool {
        self.final_region().touches(self.screen_rect(rect))
    }
}

// --- SaveDC and RestoreDC -----------------------------------------------------------------------

impl Dc {
    /// SaveDC's copy of the DC: every attribute and object as it is, its regions copied into
    /// blocks of its own (the final region composed again); none when the pool has no room.
    pub fn saved_copy(&self) -> Option<Dc> {
        fn copied(region: Option<&Region>) -> Option<Option<OwnedRegion>> {
            match region {
                None => Some(None),
                Some(region) => OwnedRegion::of_rects(Dc::rects_of(region)).map(Some),
            }
        }
        let vis = copied(Some(&self.vis))??;
        let meta = copied(self.meta.as_ref())?;
        let clip = copied(self.clip_rgn.as_ref())?;
        let mut saved = Dc {
            vis: vis.into_inner(),
            meta: meta.map(OwnedRegion::into_inner),
            clip_rgn: clip.map(OwnedRegion::into_inner),
            rao: None,
            ..*self
        };
        if !saved.compose() {
            saved.release_regions();
            return None;
        }
        Some(saved)
    }

    /// RestoreDC's step: the DC made the saved state `saved` (whose regions it takes over), but for
    /// a screen's or a window's DC its visible region, origin and extent, which are the window's
    /// now (a memory DC's are its bitmap's, restored with it); its own regions given back. The
    /// saved states' chain is the caller's to set.
    pub fn restore_from(&mut self, saved: Dc) {
        let mut old = core::mem::replace(self, saved);
        if !self.memory {
            core::mem::swap(&mut self.vis, &mut old.vis);
            self.origin = old.origin;
            self.extent = old.extent;
        }
        self.saved_by = old.saved_by;
        old.release_regions();
        self.compose();
    }
}

/// The saved state RestoreDC(`level`) restores with `saves` states saved: its level (1 the first
/// saved), a negative `level` counting back from the last (-1); none for 0 or a level past either
/// end (ERROR_INVALID_PARAMETER, as the mapmode capture's RestoreDC(5), (0) and (-2) with one
/// saved, and RestoreDC(-1) with none).
pub fn restore_level(saves: u32, level: i32) -> Option<u32> {
    let target = if level < 0 {
        i64::from(saves) + i64::from(level) + 1
    } else {
        i64::from(level)
    };
    (level != 0 && (1..=i64::from(saves)).contains(&target)).then_some(target as u32)
}

/// A DC's state as a service draws with it, out of the directory: the DC's attributes, and a copy
/// of its final region, the holder's own (the DC's own regions are not in it: their blocks are
/// the directory's body's, which another thread's call may give back).
#[derive(Debug)]
pub struct DcState {
    dc: Dc,
    clip: OwnedRegion,
}

impl DcState {
    /// The state of the DC `dc` (read in the hold of the directory that holds it); none when the
    /// pool has no room for its final region's copy.
    pub fn of(dc: &Dc) -> Option<DcState> {
        let clip = dc.final_copy()?;
        let mut copy = *dc;
        copy.vis = Region::none();
        copy.meta = None;
        copy.clip_rgn = None;
        copy.rao = None;
        Some(DcState { dc: copy, clip })
    }

    /// The final region every drawing is clipped to (the surface's coordinates).
    pub fn clip(&self) -> Clip<'_> {
        self.clip.clip()
    }
}

impl core::ops::Deref for DcState {
    type Target = Dc;

    fn deref(&self) -> &Dc {
        &self.dc
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_dc_starts_at_the_defaults() {
        let dc = Dc::screen(640, 480);
        assert_eq!(dc.final_region().bounds(), Rect::new(0, 0, 640, 480));
        assert_eq!(
            (dc.text_color, dc.bk_color, dc.bk_mode),
            (0x00_0000, 0xFF_FFFF, OPAQUE)
        );
        assert_eq!(dc.brush, stock_handle(WHITE_BRUSH).unwrap());
        assert_eq!(dc.pen, stock_handle(BLACK_PEN).unwrap());
        assert_eq!(dc.font, stock_handle(SYSTEM_FONT).unwrap());
        // GetCurrentObject's answers (controls `drawdc`); no object of another kind.
        assert_eq!(dc.object(OBJ_BRUSH), Some(dc.brush));
        assert_eq!(dc.object(OBJ_PEN), Some(dc.pen));
        assert_eq!(dc.object(OBJ_FONT), Some(dc.font));
        assert_eq!(dc.object(OBJ_DC), None);
        assert_eq!(
            Dc::screen(0, 0).final_region().bounds(),
            Rect::new(0, 0, 0, 0),
            "before the mode is set"
        );
    }

    /// The attributes answer their previous values, as the guidc capture's calls see them; a mode
    /// that is no mode and an index that is none leave the DC as it was.
    #[test]
    fn the_attributes_answer_their_previous_values() {
        let mut dc = Dc::screen(640, 480);
        assert_eq!(dc.set_attribute(DC_TEXT_COLOR, 0x00_00FF), Some(0x00_0000));
        assert_eq!(dc.set_attribute(DC_BK_COLOR, 0xFF_0000), Some(0xFF_FFFF));
        assert_eq!(dc.set_attribute(DC_BK_MODE, TRANSPARENT), Some(OPAQUE));
        assert_eq!(dc.set_attribute(DC_BK_MODE, OPAQUE), Some(TRANSPARENT));
        let before = dc;
        assert_eq!(dc.set_attribute(DC_BK_MODE, 3), None);
        assert_eq!(dc.set_attribute(DC_BK_MODE, 0), None);
        assert_eq!(dc.set_attribute(99, 1), None);
        assert_eq!(dc, before);
        assert_eq!(dc.attribute(DC_TEXT_COLOR), Some(0x00_00FF));
        assert_eq!(dc.attribute(DC_BK_COLOR), Some(0xFF_0000));
        assert_eq!(dc.attribute(DC_BK_MODE), Some(OPAQUE));
        assert_eq!(dc.attribute(99), None);
        // The mix mode and the fill mode take any value, as the shapes capture's SetROP2(17) and
        // SetPolyFillMode(3) do.
        assert_eq!(dc.set_attribute(DC_ROP2, 17), Some(R2_COPYPEN));
        assert_eq!(dc.attribute(DC_ROP2), Some(17));
        assert_eq!(dc.set_attribute(DC_POLY_FILL_MODE, 3), Some(ALTERNATE));
        assert_eq!(dc.attribute(DC_POLY_FILL_MODE), Some(3));
    }

    /// The bitmaps capture's attributes: the stretch mode starts BLACKONWHITE and takes any value
    /// (0 and 5 too); the brush origin starts at 0,0 and goes negative; the kind is a memory DC's
    /// or a screen DC's.
    #[test]
    fn the_stretch_mode_and_the_brush_origin() {
        let mut dc = Dc::memory();
        assert_eq!(dc.attribute(DC_STRETCH_MODE), Some(1));
        assert_eq!(dc.set_attribute(DC_STRETCH_MODE, 0), Some(1));
        assert_eq!(dc.set_attribute(DC_STRETCH_MODE, 5), Some(0));
        assert_eq!(dc.set_attribute(DC_BRUSH_ORG_X, 9), Some(0));
        assert_eq!(dc.set_attribute(DC_BRUSH_ORG_Y, -1i32 as u32), Some(0));
        assert_eq!(dc.attribute(DC_BRUSH_ORG_Y), Some(-1i32 as u32));
        assert_eq!(dc.pattern_origin(), (9, -1));
        assert_eq!(dc.attribute(DC_OBJECT_TYPE), Some(rtl::dib::OBJ_MEMDC));
        assert_eq!(Dc::screen(640, 480).attribute(DC_OBJECT_TYPE), Some(OBJ_DC));
        assert_eq!(dc.set_attribute(DC_OBJECT_TYPE, 3), None, "read alone");
    }

    /// RestoreDC's levels, as the mapmode capture's `savedc` asks them: -1 the last, a positive
    /// level absolute; 0, and a level past either end, none.
    #[test]
    fn restore_levels() {
        assert_eq!(restore_level(3, -1), Some(3));
        assert_eq!(restore_level(2, -1), Some(2));
        assert_eq!(restore_level(3, 1), Some(1));
        assert_eq!(restore_level(0, -1), None);
        assert_eq!(restore_level(1, 5), None);
        assert_eq!(restore_level(1, 0), None);
        assert_eq!(restore_level(1, -2), None);
        assert_eq!(restore_level(1, 1), Some(1));
        assert_eq!(
            restore_level(u32::MAX, i32::MIN),
            Some(u32::MAX - 0x8000_0000 + 1)
        );
    }
}
