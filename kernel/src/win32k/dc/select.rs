//! The DC services of opening and selecting: screen, window and memory DCs, the objects selected,
//! the attributes.

use super::*;

// --- The services --------------------------------------------------------------------------------

/// NtGdiOpenDCW(Device, Dc): a screen DC for the primary display, its handle into `out`;
/// STATUS_INVALID_PARAMETER for another device.
pub fn open_dc(call: &mut NtCall, device: UserAddr, out: UserPtr<u32>) -> NtResult {
    if !device.is_null() && !names_primary_display(device)? {
        return Err(STATUS_INVALID_PARAMETER);
    }
    screen_dc(call, out)
}

/// NtGdiCreateCompatibleDC(Dc, MemoryDc): a memory DC (see [`Dc::memory`]), its handle into `out`;
/// the DC it is made compatible with (none: the screen) must be one (the screen is the one
/// device: every memory DC is the screen's).
pub fn create_compatible_dc(call: &mut NtCall, dc: Handle, out: UserPtr<u32>) -> NtResult {
    if dc.raw() != 0 {
        dc_of(call, dc)?;
    }
    hand_out(call, Dc::memory(), out)
}

/// GetDCEx's flag for a DC of the window rectangle rather than the client area.
pub const DCX_WINDOW: u32 = 0x0000_0001;
/// GetDCEx's flag for a DC out of the DC cache.
pub const DCX_CACHE: u32 = 0x0000_0002;
/// GetDCEx's flag for the DC its window's class style picks (GetDC's and GetWindowDC's own), its
/// clipping the window's style's (WS_CLIPCHILDREN, WS_CLIPSIBLINGS).
pub const DCX_USESTYLE: u32 = 0x0001_0000;
/// GetDCEx's flag for a DC that does not draw over the window's shown children.
pub const DCX_CLIPCHILDREN: u32 = 0x0000_0008;
/// GetDCEx's flag for a DC that does not draw over the window's shown siblings above it.
pub const DCX_CLIPSIBLINGS: u32 = 0x0000_0010;

/// Whether GetDCEx with `flags` has a DC to answer for a window whose class style is
/// `class_style`. Windows 2000's _GetDCEx takes a DC out of its cache for DCX_CACHE, and for
/// DCX_USESTYLE (which GetDC and GetWindowDC pass) when the class keeps no DC of its own; with
/// neither it answers the window's own or class DC (CS_OWNDC, CS_CLASSDC), and NULL for a window
/// whose class keeps none, with no error. So the guidc capture's GetDCEx(h, NULL, DCX_WINDOW)
/// answers NULL where GetWindowDC answers a DC, and WM_NCPAINT's documented GetDCEx(hwnd, hrgn,
/// DCX_WINDOW | DCX_INTERSECTRGN) needs DCX_CACHE added to work.
pub fn answers_dc(flags: u32, class_style: u32) -> bool {
    flags & (DCX_CACHE | DCX_USESTYLE) != 0 || class_style & (CS_OWNDC | CS_CLASSDC) != 0
}

/// NtUserGetDC(Window, Dc): a DC of the window's client area (the screen's for no window).
pub fn get_dc(call: &mut NtCall, window: Handle, out: UserPtr<u32>) -> NtResult {
    window_dc(call, window, DCX_USESTYLE, out)
}

/// NtUserGetDCEx(Window, Region, Flags, Dc): GetDC's DC, or GetWindowDC's with DCX_WINDOW; 0 (and
/// success: Windows 2000 sets no error) for a window that has no DC for `flags` (see
/// [`answers_dc`]). The DC clips as DCX_CLIPCHILDREN and DCX_CLIPSIBLINGS say, or as the window's
/// style says with DCX_USESTYLE ([`super::paint::visible_region`]); the region and its flags are
/// not looked at.
pub fn get_dc_ex(
    call: &mut NtCall,
    window: Handle,
    _region: Handle,
    flags: u32,
    out: UserPtr<u32>,
) -> NtResult {
    if window.raw() != 0 && !answers_dc(flags, class_style(call, window)?) {
        out.write(0)?;
        return Ok(STATUS_SUCCESS);
    }
    window_dc(call, window, flags, out)
}

/// NtUserGetWindowDC(Window, Dc): a DC of the window's rectangle, its non-client area included
/// (the screen's for no window).
pub fn get_window_dc(call: &mut NtCall, window: Handle, out: UserPtr<u32>) -> NtResult {
    window_dc(call, window, DCX_WINDOW | DCX_USESTYLE, out)
}

/// NtGdiDeleteObjectApp(Object): a DC's, a brush's, a font's, a bitmap's or a region's handle
/// closed (the object goes with it); a global object stays (it is never deleted: the call
/// succeeds); STATUS_INVALID_HANDLE for anything else.
pub fn delete_object(call: &mut NtCall, object: Handle) -> NtResult {
    if global_object_kind(object.raw()).is_some() {
        return Ok(STATUS_SUCCESS);
    }
    close_object(call, object)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetStockObject(Index, Object): the stock object's handle; STATUS_INVALID_PARAMETER for an
/// index that names none.
pub fn get_stock_object(_call: &mut NtCall, index: u32, out: UserPtr<u32>) -> NtResult {
    let handle = stock_handle(index).ok_or(STATUS_INVALID_PARAMETER)?;
    out.write(handle)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiSelectBrush(Dc, Brush, Previous): a global brush or a brush object (see
/// [`super::brush::fill_of`]).
pub fn select_brush(call: &mut NtCall, dc: Handle, object: Handle, out: UserPtr<u32>) -> NtResult {
    dc_of(call, dc)?;
    let fill = super::brush::fill_of(call, object)?;
    let previous = update_dc(call, dc, |dc| dc.select_brush(object.raw(), fill))?;
    out.write(previous)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiSelectPen(Dc, Pen, Previous): a stock pen or a pen object, either kind (see
/// [`super::pen::pen_of`]).
pub fn select_pen(call: &mut NtCall, dc: Handle, object: Handle, out: UserPtr<u32>) -> NtResult {
    dc_of(call, dc)?;
    let pen = super::pen::pen_of(call, object)?;
    let previous = update_dc(call, dc, |dc| dc.select_pen(object.raw(), pen))?;
    out.write(previous)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiSelectFont(Dc, Font, Previous): a font object the calling process's `object` names (a
/// handle of the font kind: [`rtl::gdi::object_of`]), or a stock font (see [`select`]).
pub fn select_font(call: &mut NtCall, dc: Handle, object: Handle, out: UserPtr<u32>) -> NtResult {
    if !matches!(object_of(object.raw()), Some((OBJ_FONT, _))) {
        return select(call, dc, OBJ_FONT, object, out);
    }
    let id = super::fonts::font_object(object).ok_or(STATUS_INVALID_HANDLE)?;
    let previous = update_dc(call, dc, |dc| dc.select_font_object(object.raw(), id))?;
    out.write(previous)?;
    Ok(STATUS_SUCCESS)
}

/// Select the stock `object` of `kind` into `dc`, the object it replaces into `out`;
/// STATUS_OBJECT_TYPE_MISMATCH for an object of another kind (a global one, or one the calling
/// process's handle names), STATUS_INVALID_HANDLE for a handle that names none.
fn select(call: &mut NtCall, dc: Handle, kind: u32, object: Handle, out: UserPtr<u32>) -> NtResult {
    let Some(previous) = update_dc(call, dc, |dc| dc.select(kind, object.raw()))? else {
        return Err(if names_object(call, object) {
            STATUS_OBJECT_TYPE_MISMATCH
        } else {
            STATUS_INVALID_HANDLE
        });
    };
    out.write(previous)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetDCObject(Dc, ObjectType, Object): the brush, pen, font or bitmap selected
/// (GetCurrentObject); STATUS_INVALID_PARAMETER for another kind.
pub fn get_dc_object(call: &mut NtCall, dc: Handle, kind: u32, out: UserPtr<u32>) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let object = dc.object(kind).ok_or(STATUS_INVALID_PARAMETER)?;
    out.write(object)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetDCDword(Dc, Index, Value): the attribute at `index`; STATUS_INVALID_PARAMETER for an
/// index that names none.
pub fn get_dc_dword(call: &mut NtCall, dc: Handle, index: u32, out: UserPtr<u32>) -> NtResult {
    let (_reference, dc) = dc_of(call, dc)?;
    let value = dc.attribute(index).ok_or(STATUS_INVALID_PARAMETER)?;
    out.write(value)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetAndSetDCDword(Dc, Index, Value, Previous): the attribute at `index` set, the value it
/// had into `out`; STATUS_INVALID_PARAMETER for an index that names none or a background mode
/// that is no mode.
pub fn get_and_set_dc_dword(
    call: &mut NtCall,
    dc: Handle,
    index: u32,
    value: u32,
    out: UserPtr<u32>,
) -> NtResult {
    let previous = update_dc(call, dc, |dc| dc.set_attribute(index, value))?
        .ok_or(STATUS_INVALID_PARAMETER)?;
    out.write(previous)?;
    Ok(STATUS_SUCCESS)
}

/// Whether the NUL-terminated name at `at` is the primary display's (without regard to case).
fn names_primary_display(at: UserAddr) -> Result<bool, NtStatus> {
    let mut units = [0u16; rtl::display::CCHDEVICENAME];
    for (index, unit) in units.iter_mut().enumerate() {
        *unit = at.offset(2 * index as u32).cast::<u16>().read()?;
        if *unit == 0 {
            return Ok(super::display::is_primary_display(&units[..index]));
        }
    }
    Ok(false)
}

// --- The target's side: the objects and the screen ----------------------------------------------

/// The screen's pixel memory: the framebuffer's, on target.
#[cfg(target_arch = "x86")]
type ScreenMemory = crate::hw::vbe::trampoline::LfbMemory;

/// Run `f` against the screen, once the graphics mode is set; none before it.
#[cfg(target_arch = "x86")]
pub(crate) fn with_screen<R>(f: impl FnOnce(&mut Framebuffer<ScreenMemory>) -> R) -> Option<R> {
    crate::hw::vbe::with_framebuffer(f)
}

/// The screen's extent, as a new DC's clipping region: empty before the graphics mode is set.
#[cfg(target_arch = "x86")]
fn screen_extent() -> (i32, i32) {
    with_screen(|screen| (screen.geometry.width as i32, screen.geometry.height as i32))
        .unwrap_or((0, 0))
}

/// A new screen DC, its handle in the calling process (not inheritable) into `out`;
/// STATUS_INSUFFICIENT_RESOURCES when the DCs' pool or the handle table is full.
#[cfg(target_arch = "x86")]
fn screen_dc(call: &mut NtCall, out: UserPtr<u32>) -> NtResult {
    let (width, height) = screen_extent();
    hand_out(call, Dc::screen(width, height), out)
}

/// The clipping GetDCEx's `flags` ask of the window's DC (see [`super::paint::Clipping`]).
pub fn clipping_of(
    windows: &super::window::Windows,
    id: super::window::WindowId,
    flags: u32,
) -> super::paint::Clipping {
    let whole = flags & DCX_WINDOW != 0;
    let mut clip = super::paint::Clipping {
        whole,
        children: flags & DCX_CLIPCHILDREN != 0,
        siblings: flags & DCX_CLIPSIBLINGS != 0,
    };
    if flags & DCX_USESTYLE != 0 {
        let style = super::paint::Clipping::style(windows, id, whole);
        clip.children |= style.children;
        clip.siblings |= style.siblings;
    }
    clip
}

/// A new DC of the window `window` names, of its rectangle with DCX_WINDOW in `flags` and of its
/// client area otherwise, its visible region cut as the flags say ([`clipping_of`]), (the
/// screen's for a null handle), its handle into `out` (see [`screen_dc`]); STATUS_INVALID_HANDLE
/// for a handle that names no window, STATUS_NO_MEMORY when the pool has no room for the region.
#[cfg(target_arch = "x86")]
fn window_dc(call: &mut NtCall, window: Handle, flags: u32, out: UserPtr<u32>) -> NtResult {
    if window.raw() == 0 {
        return screen_dc(call, out);
    }
    let (area, visible) = crate::win32k::queue::with_manager(call.passive(), |m| {
        let id = m.windows.window_from_handle(window.raw())?;
        let clip = clipping_of(&m.windows, id, flags);
        let area = if clip.whole {
            m.windows.window_rect(id)
        } else {
            m.windows.client_rect(id)
        };
        Some((area, super::paint::visible_region(&m.windows, id, clip)))
    })
    .ok_or(STATUS_INVALID_HANDLE)?;
    let (width, height) = screen_extent();
    let mut dc = Dc::window(width, height, area);
    let Some(cut) = OwnedRegion::combined(Dc::rects_of(&dc.vis), visible.rects(), |a, b| a && b)
    else {
        dc.release_regions();
        return Err(STATUS_NO_MEMORY);
    };
    if !dc.set_vis(cut) {
        dc.release_regions();
        return Err(STATUS_NO_MEMORY);
    }
    hand_out(call, dc, out)
}

/// The class style of the window `window` names; STATUS_INVALID_HANDLE for a handle that names
/// none.
#[cfg(target_arch = "x86")]
fn class_style(call: &mut NtCall, window: Handle) -> Result<u32, NtStatus> {
    crate::win32k::queue::with_manager(call.passive(), |m| {
        m.windows.window_from_handle(window.raw())?;
        Some(
            m.windows
                .class_window(window.raw())
                .map_or(0, |w| m.classes.class_data(w.class).style),
        )
    })
    .ok_or(STATUS_INVALID_HANDLE)
}

/// A DC of state `dc` made, its handle into `out`; the DC closed again when `out` cannot be
/// written.
#[cfg(target_arch = "x86")]
fn hand_out(call: &mut NtCall, dc: Dc, out: UserPtr<u32>) -> NtResult {
    let handle = publish_dc(call, dc)?;
    if out.write(handle).is_err() {
        super::gdi::delete(handle, super::gdi::DC_KIND);
        return Err(STATUS_ACCESS_VIOLATION);
    }
    Ok(STATUS_SUCCESS)
}

/// BeginPaint's DC: a DC of the window's client area `client` (screen coordinates), its visible
/// region cut to `update` (the update region, client coordinates) and to `visible` (the window's
/// visible region, screen coordinates: [`super::paint::visible_region`]), its handle the calling
/// process's; STATUS_INSUFFICIENT_RESOURCES when the DCs' pool or the GDI table is full,
/// STATUS_NO_MEMORY when the pool has no room for the region.
#[cfg(target_arch = "x86")]
pub(crate) fn paint_dc(
    call: &mut NtCall,
    client: Rect,
    update: &OwnedRegion,
    visible: &OwnedRegion,
) -> Result<u32, NtStatus> {
    let (width, height) = screen_extent();
    let mut dc = Dc::window(width, height, client);
    let painted = paint_vis(&dc, update)
        .and_then(|painted| OwnedRegion::combined(painted.rects(), visible.rects(), |a, b| a && b))
        .ok_or(STATUS_NO_MEMORY);
    let painted = match painted {
        Ok(painted) => painted,
        Err(status) => {
            dc.release_regions();
            return Err(status);
        }
    };
    if !dc.set_vis(painted) {
        dc.release_regions();
        return Err(STATUS_NO_MEMORY);
    }
    publish_dc(call, dc)
}

/// BeginPaint's visible region: the window DC's `dc` cut to the update region `update` (client
/// coordinates, moved to the screen's by the DC's origin); none when the pool has no room.
pub fn paint_vis(dc: &Dc, update: &OwnedRegion) -> Option<OwnedRegion> {
    let moved = OwnedRegion::moved(update.rects(), dc.origin.0, dc.origin.1)?;
    OwnedRegion::combined(Dc::rects_of(&dc.vis), moved.rects(), |a, b| a && b)
}

/// EndPaint's release of BeginPaint's DC: its handle closed; STATUS_INVALID_HANDLE when the handle
/// names no DC.
#[cfg(target_arch = "x86")]
pub(crate) fn release_paint_dc(call: &mut NtCall, handle: u32) -> Result<(), NtStatus> {
    close_dc(call, Handle(handle))
}

/// A DC of state `dc` made, its GDI handle the calling process's ([`super::gdi`]);
/// STATUS_INSUFFICIENT_RESOURCES when the DCs' pool is full, the GDI table's refusal's status
/// (STATUS_NO_MEMORY: the process's quota, the table's ceiling) when it gives no handle.
#[cfg(target_arch = "x86")]
fn publish_dc(_call: &mut NtCall, mut dc: Dc) -> Result<u32, NtStatus> {
    let Some(id) = crate::ob::locked(|directory| directory.create_dc(dc)) else {
        dc.release_regions();
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    };
    super::gdi::insert(id)
}

/// Delete the calling process's DC `handle`; STATUS_INVALID_HANDLE when it names none.
#[cfg(target_arch = "x86")]
fn close_dc(_call: &mut NtCall, handle: Handle) -> Result<(), NtStatus> {
    if super::gdi::delete(handle.raw(), super::gdi::DC_KIND) {
        Ok(())
    } else {
        Err(STATUS_INVALID_HANDLE)
    }
}

/// Delete the calling process's object `handle` names, a DC (its handle has no kind bits), a
/// brush, a font, a bitmap or a region (its kind in its bits: [`rtl::gdi::object_of`]),
/// DeleteObject's; STATUS_INVALID_HANDLE otherwise.
#[cfg(target_arch = "x86")]
fn close_object(call: &mut NtCall, handle: Handle) -> Result<(), NtStatus> {
    match object_of(handle.raw()) {
        Some((OBJ_BRUSH, _)) if super::gdi::delete(handle.raw(), OBJ_BRUSH) => Ok(()),
        Some((OBJ_FONT, _)) => super::fonts::delete_font(call, handle),
        Some((rtl::dib::OBJ_BITMAP, _)) => super::bitmap::delete_bitmap(call, handle.raw()),
        Some((OBJ_REGION, _)) if super::gdi::delete(handle.raw(), OBJ_REGION) => Ok(()),
        Some((OBJ_PEN | OBJ_EXTPEN, _)) if super::pen::close_pen(call, handle.raw()) => Ok(()),
        Some(_) => Err(STATUS_INVALID_HANDLE),
        None => close_dc(call, handle),
    }
}

/// Whether `handle` is a global object's or an object's of the calling process (any kind).
#[cfg(target_arch = "x86")]
fn names_object(_call: &mut NtCall, handle: Handle) -> bool {
    global_object_kind(handle.raw()).is_some() || super::gdi::names(handle.raw())
}

/// The DC `handle` names in the calling process, referenced for as long as the caller keeps the
/// reference, and its state as it is now ([`DcState`]); STATUS_NO_MEMORY when the pool has no
/// room for its final region's copy.
#[cfg(target_arch = "x86")]
pub(crate) fn dc_of(
    _call: &mut NtCall,
    handle: Handle,
) -> Result<(crate::ob::ObRef, DcState), NtStatus> {
    let reference =
        super::gdi::reference(handle.raw(), super::gdi::DC_KIND).ok_or(STATUS_INVALID_HANDLE)?;
    let dc = crate::ob::locked(|directory| directory.dc(reference.id()).map(|dc| DcState::of(dc)))
        .ok_or(STATUS_INVALID_HANDLE)?
        .ok_or(STATUS_NO_MEMORY)?;
    Ok((reference, dc))
}

/// SaveDC's work on the DC `handle` names: a copy of it made a DC object of its own, chained from
/// the DC (the DC's reference on it); the DC's level answered.
#[cfg(target_arch = "x86")]
pub(super) fn save_state(call: &mut NtCall, handle: Handle) -> Result<u32, NtStatus> {
    let (reference, _) = dc_of(call, handle)?;
    let id = reference.id();
    crate::ob::locked(|directory| {
        let live = *directory.dc(id).ok_or(STATUS_INVALID_HANDLE)?;
        let mut copy = live.saved_copy().ok_or(STATUS_NO_MEMORY)?;
        copy.saved_by = Some(id);
        let Some(saved) = directory.create_dc(copy) else {
            copy.release_regions();
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        let live = directory.dc(id).expect("a referenced DC lives");
        live.saved = Some(saved);
        live.saves += 1;
        Ok(live.saves)
    })
}

/// RestoreDC's work on the DC `handle` names: the states above the one `level` names dropped
/// (their objects released), that one's taken back into the DC and dropped too.
#[cfg(target_arch = "x86")]
pub(super) fn restore_state(call: &mut NtCall, handle: Handle, level: i32) -> Result<(), NtStatus> {
    let (reference, _) = dc_of(call, handle)?;
    let id = reference.id();
    crate::ob::locked(|directory| {
        let live = *directory.dc(id).ok_or(STATUS_INVALID_HANDLE)?;
        let target = restore_level(live.saves, level).ok_or(STATUS_INVALID_PARAMETER)?;
        let mut top = live.saved;
        for _ in target..live.saves {
            let state = top.expect("a saved state per level");
            top = directory.dc(state).and_then(|state| state.saved.take());
            let followup = directory.dereference(state);
            debug_assert!(
                followup.is_none(),
                "a DC's deletion leaves nothing to finish"
            );
        }
        let state = top.expect("a saved state per level");
        let mut saved = core::mem::replace(
            directory.dc(state).expect("a saved state lives"),
            Dc::none(),
        );
        let followup = directory.dereference(state);
        debug_assert!(
            followup.is_none(),
            "a DC's deletion leaves nothing to finish"
        );
        let chain = saved.saved.take();
        let live = directory.dc(id).expect("a referenced DC lives");
        live.restore_from(saved);
        live.saved = chain;
        live.saves = target - 1;
        Ok(())
    })
}

/// Run `f` on the state of the DC `handle` names, in one hold of the directory.
#[cfg(target_arch = "x86")]
pub(crate) fn update_dc<R>(
    call: &mut NtCall,
    handle: Handle,
    f: impl FnOnce(&mut Dc) -> R,
) -> Result<R, NtStatus> {
    let (reference, _) = dc_of(call, handle)?;
    let result = crate::ob::locked(|directory| directory.dc(reference.id()).map(f))
        .ok_or(STATUS_INVALID_HANDLE);
    drop(reference);
    result
}

// The host builds have no processes and no screen: no handle names a DC, and nothing is drawn (the
// host tests drive the DC's state, the rasterizer and the pixels against fakes).

#[cfg(not(target_arch = "x86"))]
type ScreenMemory = NoScreen;

/// The host's screen memory: there is none.
#[cfg(not(target_arch = "x86"))]
pub struct NoScreen;

#[cfg(not(target_arch = "x86"))]
impl crate::hw::vbe::PixelMemory for NoScreen {
    fn store(&mut self, _: usize, _: u32) {}

    fn load(&mut self, _: usize) -> u32 {
        0
    }
}

#[cfg(not(target_arch = "x86"))]
pub(crate) fn with_screen<R>(_: impl FnOnce(&mut Framebuffer<ScreenMemory>) -> R) -> Option<R> {
    None
}

#[cfg(not(target_arch = "x86"))]
fn screen_dc(_: &mut NtCall, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
fn window_dc(_: &mut NtCall, _: Handle, _: u32, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
fn class_style(_: &mut NtCall, _: Handle) -> Result<u32, NtStatus> {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
fn hand_out(_: &mut NtCall, _: Dc, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
fn close_object(_: &mut NtCall, _: Handle) -> Result<(), NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

#[cfg(not(target_arch = "x86"))]
fn names_object(_: &mut NtCall, handle: Handle) -> bool {
    global_object_kind(handle.raw()).is_some()
}

#[cfg(not(target_arch = "x86"))]
pub(super) fn save_state(_: &mut NtCall, _: Handle) -> Result<u32, NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

#[cfg(not(target_arch = "x86"))]
pub(super) fn restore_state(_: &mut NtCall, _: Handle, _: i32) -> Result<(), NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

#[cfg(not(target_arch = "x86"))]
pub(crate) fn dc_of(_: &mut NtCall, _: Handle) -> Result<((), DcState), NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}

#[cfg(not(target_arch = "x86"))]
pub(crate) fn update_dc<R>(
    _: &mut NtCall,
    _: Handle,
    _: impl FnOnce(&mut Dc) -> R,
) -> Result<R, NtStatus> {
    Err(STATUS_INVALID_HANDLE)
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A screen DC starts as the platform's: black on white, OPAQUE, the white brush, the black
    /// pen and the system font selected, clipped to the screen.
    /// GetDCEx takes a DC from the cache for DCX_CACHE or DCX_USESTYLE; with neither, only a
    /// window whose class keeps its own DC has one: the guidc capture's GetDCEx(h, NULL,
    /// DCX_WINDOW) of a CS_HREDRAW | CS_VREDRAW class answers NULL.
    #[test]
    fn get_dc_ex_without_the_cache_needs_a_dc_of_the_class() {
        let redraw = 0x0001 | 0x0002;
        assert!(!answers_dc(DCX_WINDOW, redraw));
        assert!(!answers_dc(0, 0));
        assert!(answers_dc(DCX_WINDOW | DCX_CACHE, redraw));
        assert!(
            answers_dc(DCX_WINDOW | DCX_USESTYLE, redraw),
            "GetWindowDC's"
        );
        assert!(answers_dc(DCX_USESTYLE, 0), "GetDC's");
        assert!(answers_dc(DCX_WINDOW, CS_OWNDC));
        assert!(answers_dc(0, CS_CLASSDC));
    }

    /// A memory DC holds the default bitmap, its clipping region that bitmap's 1 by 1; a bitmap
    /// selected answers the one it replaces and makes its extent the clipping region.
    #[test]
    fn a_memory_dc_holds_its_bitmap() {
        let mut dc = Dc::memory();
        assert!(dc.memory);
        assert_eq!(dc.object(rtl::dib::OBJ_BITMAP), Some(DEFAULT_BITMAP));
        assert_eq!(dc.final_region().bounds(), Rect::new(0, 0, 1, 1));
        assert_eq!(dc.select_bitmap(0x7_0010, None, 16, 8), DEFAULT_BITMAP);
        assert_eq!(dc.final_region().bounds(), Rect::new(0, 0, 16, 8));
        assert_eq!(dc.select_bitmap(DEFAULT_BITMAP, None, 1, 1), 0x7_0010);
    }

    /// A window's DC: its origin the area's top left, its clipping region the area cut to the
    /// screen; the logical coordinates land at the origin.
    #[test]
    fn a_window_dc_draws_at_its_origin_clipped() {
        let dc = Dc::window(640, 480, Rect::new(600, 30, 700, 80));
        assert_eq!(dc.origin, (600, 30));
        assert_eq!(
            dc.final_region().bounds(),
            Rect::new(600, 30, 640, 80),
            "cut to the screen"
        );
        assert_eq!(dc.screen_point(0, 0), (600, 30));
        assert_eq!(dc.screen_point(-5, 7), (595, 37));
        assert_eq!(
            dc.screen_rect(Rect::new(1, 2, 3, 4)),
            Rect::new(601, 32, 603, 34)
        );
        assert_eq!(
            dc.brush,
            stock_handle(WHITE_BRUSH).unwrap(),
            "a DC's defaults"
        );
        let screen = Dc::screen(640, 480);
        assert_eq!(screen.origin, (0, 0));
        assert_eq!(screen.screen_point(3, 4), (3, 4));
        assert_eq!(
            Dc::window(640, 480, Rect::new(-10, -10, -1, -1))
                .final_region()
                .bounds(),
            Rect::new(0, 0, 0, 0),
            "off the screen: empty"
        );
    }

    /// Selecting a brush keeps its fill beside its handle: a stock brush's by its index, a brush
    /// object's or a global one's as given; the brush replaced is answered.
    #[test]
    fn a_selected_brush_keeps_its_fill() {
        let mut dc = Dc::screen(640, 480);
        let stock = |index| stock_handle(index).unwrap();
        assert_eq!(dc.brush_fill, Fill::Solid(0xFF_FFFF));
        assert_eq!(
            dc.select(OBJ_BRUSH, stock(BLACK_BRUSH)),
            Some(stock(WHITE_BRUSH))
        );
        assert_eq!(dc.brush_fill, Fill::Solid(0));
        assert_eq!(
            dc.select(OBJ_BRUSH, stock(NULL_BRUSH)),
            Some(stock(BLACK_BRUSH))
        );
        assert_eq!(dc.brush_fill, Fill::Null);
        assert_eq!(
            dc.select_brush(0x44, Fill::Solid(0x12_3456)),
            stock(NULL_BRUSH)
        );
        assert_eq!((dc.brush, dc.brush_fill), (0x44, Fill::Solid(0x12_3456)));
        let face = sys_color_brush(15).unwrap();
        assert_eq!(dc.select_brush(face, Fill::SysColor(15)), 0x44);
        assert_eq!(dc.select(OBJ_BRUSH, face), None, "not a stock object");
    }

    /// A stock object is selected over the one of its kind, which is answered; one of another
    /// kind, a palette, or a handle that is no stock object's is refused.
    #[test]
    fn stock_objects_select_by_kind() {
        let mut dc = Dc::screen(640, 480);
        let stock = |index| stock_handle(index).unwrap();
        assert_eq!(
            dc.select(OBJ_BRUSH, stock(WHITE_BRUSH)),
            Some(stock(WHITE_BRUSH))
        );
        assert_eq!(
            dc.select(OBJ_BRUSH, stock(BLACK_BRUSH)),
            Some(stock(WHITE_BRUSH))
        );
        assert_eq!(dc.brush, stock(BLACK_BRUSH));
        assert_eq!(dc.select(OBJ_PEN, stock(NULL_PEN)), Some(stock(BLACK_PEN)));
        assert_eq!(
            dc.select(OBJ_FONT, stock(ANSI_VAR_FONT)),
            Some(stock(SYSTEM_FONT))
        );
        let before = dc;
        assert_eq!(
            dc.select(OBJ_BRUSH, stock(BLACK_PEN)),
            None,
            "a pen is no brush"
        );
        assert_eq!(dc.select(OBJ_PAL, stock(DEFAULT_PALETTE)), None);
        assert_eq!(
            dc.select(OBJ_BRUSH, 0x0102_007C),
            None,
            "a process object's handle"
        );
        assert_eq!(dc, before);
    }
}
