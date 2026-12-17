//! Device contexts: win32k's DC objects, and the services gdi32's DC, object, text and pixel calls
//! and user32's GetDC family come through; the drawing itself is the rasterizer's
//! ([`super::raster`]).
//!
//! A DC is an object of the object manager ([`crate::ob`]'s Dc type), its body a [`Dc`]: its
//! target, the screen or (a memory DC) its selected bitmap; its origin, where its logical (0, 0)
//! lands on the screen; its regions (see the clipping notes); its text and background colors and
//! background mode; the
//! objects it has selected. Its creator's process holds it through an entry of the GDI handle
//! table ([`super::gdi`]), as Windows 2000 keeps a DC in GDI's own handle table, so its handle
//! names it in that process alone, and a DC goes with its process's other GDI objects at its end.
//! (Windows 2000 keeps a DC's attributes in user-mode memory gdi32 reads; here its state is the
//! kernel's, and every attribute gdi32 reads or writes is a service.)
//!
//! What the minimal subset serves:
//!
//! - the screen's DCs and the windows': gdi32's CreateDC of the display ([`open_dc`]) and user32's
//!   GetDC family of no window make a DC of the whole screen, its origin the screen's; GetDC and
//!   GetDCEx of a window ([`get_dc`], [`get_dc_ex`]) a DC of its client area, GetWindowDC
//!   ([`get_window_dc`]) and GetDCEx with DCX_WINDOW of its window rectangle, and BeginPaint
//!   ([`paint_dc`]) one of its client area clipped to the update region: the DC's origin is the
//!   area's top left, its visible region the area on the screen within the window's visible region
//!   ([`super::paint::visible_region`]: within its ancestors' client areas, less its shown children
//!   with WS_CLIPCHILDREN or DCX_CLIPCHILDREN, less its siblings above it with WS_CLIPSIBLINGS or
//!   DCX_CLIPSIBLINGS; GetDC, GetWindowDC and BeginPaint clip as the window's style says), cut to
//!   the update region for BeginPaint's. Top-level windows do not cut one another's yet;
//! - the coordinates a drawing service takes are logical: the DC's page transform takes them to
//!   device coordinates ([`super::mapping`]: the mapping mode, the window's and viewport's origins
//!   and extents, attributes), and the DC's origin onto the surface ([`Dc::screen_point`], the one
//!   way every service's coordinates go). Sizes the drawing keeps in pixels (a pen's width, a
//!   font's height, ExtTextOut's advances) are not scaled;
//! - SaveDC's states ([`save_dc`], [`restore_dc`]): a copy of the whole DC (its objects,
//!   attributes, mapping, regions, current position, modes) saved as a DC object of its own,
//!   chained from the DC, restored relative (-1 the last) or absolute (its level), the states above
//!   it dropped;
//! - the stock objects as constant handles ([`rtl::gdi::stock_handle`]), which a DC selects by
//!   kind; brushes as objects and global brushes ([`super::brush`]), the DC keeping the selected
//!   brush's fill beside its handle; font objects ([`super::fonts`]), the DC keeping the selected
//!   font's object id beside its handle; the stock pens and pen objects ([`super::pen`]), the DC
//!   keeping a copy of the selected pen beside its handle (a selection of an object of another kind
//!   answers STATUS_OBJECT_TYPE_MISMATCH);
//! - the current position, the mix mode and the polygon fill mode, which the lines and shapes draw
//!   with ([`super::shape`]);
//! - the stock fonts are the built-in 8x16 one ([`super::font`]): ExtTextOutW draws its glyphs at
//!   (x, y) as their cells' top left, glyph pixels in the text color, the cells' other pixels in
//!   the background color when the background mode is OPAQUE (TRANSPARENT leaves them), every pixel
//!   clipped to the DC's clipping region (and to the rectangle, with ETO_CLIPPED); ETO_OPAQUE fills
//!   the rectangle with the background color first;
//! - a font object is realised against the TrueType faces loaded ([`super::fonts`]), the built-in
//!   font when no face answers it: the text, its metrics and its extent are then the face's, at its
//!   size, each glyph from the realised font's cache, (x, y) the cell's top left and the baseline
//!   its ascent below, clipped as the built-in font's;
//! - SetPixel and GetPixel through the framebuffer, clipped alike;
//! - memory DCs (CreateCompatibleDC's, [`create_compatible_dc`]): a DC that draws on the bitmap it
//!   holds, the default 1 by 1 monochrome one at first ([`super::bitmap`]), its origin (0, 0) and
//!   its visible region the bitmap's extent; text, pixels and fills go to the bitmap's pixels as to
//!   the screen's, through the surface the DC draws on ([`super::bitmap::with_surface`]);
//! - the stretch mode and the brush origin, as attributes (SetStretchBltMode takes any value, as
//!   Windows 2000's does).
//!
//! # Clipping
//!
//! A DC clips as Windows 2000's does, through regions ([`super::region`]'s y-x banded rectangles,
//! each the DC's own block): its visible region (the surface's coordinates: the screen's extent,
//! a window's area on the screen, BeginPaint's cut to the update region, a memory DC's bitmap's
//! extent), its meta region and its clipping region (device coordinates, from the DC's origin;
//! none of either at first, and F2K serves no SetMetaRgn), and the final region they make, the
//! visible region within the other two, which the rasterizer clips every pixel of every drawing to
//! ([`super::raster::Clip`]). A service draws with a copy of the final region ([`DcState`]), never
//! with the DC's own blocks, which another thread's clipping call may give back meanwhile; the
//! DC's deletion gives its blocks back.
//!
//! The clipping calls work on the clipping region, a call that finds none starting from the DC's
//! extent (a mode over no clipping region is the mode over the whole DC: RGN_OR makes it the
//! extent, RGN_DIFF the extent less the region); their logical rectangles go to device
//! coordinates through the mapping, while SelectClipRgn's region is in device coordinates already.
//! Each answers the final region's complexity, as the regions capture shows, but IntersectClipRect,
//! which answers COMPLEXREGION whatever is left.
//!
//! The services (F2K's argument lists, see [`crate::win32k`]; a DC handle that names no DC is
//! STATUS_INVALID_HANDLE):
//!
//! - NtGdiOpenDCW(ptr Device, ptr<u32> Dc): a screen DC, for the primary display (a null device, or
//!   `\\.\DISPLAY1`);
//! - NtGdiCreateCompatibleDC(handle Dc, ptr<u32> MemoryDc): a memory DC;
//! - NtUserGetDC(handle Window, ptr<u32> Dc), NtUserGetDCEx(handle Window, handle Region, u32
//!   Flags, ptr<u32> Dc), NtUserGetWindowDC(handle Window, ptr<u32> Dc): the window's DC (the
//!   screen's for no window); STATUS_INVALID_HANDLE for a handle that names no window;
//! - NtGdiDeleteObjectApp(handle Object): a DC's, a brush's, a pen's, a font's or a bitmap's handle
//!   closed (a bitmap a DC holds is not: STATUS_CANNOT_DELETE); a global object (a stock object, a
//!   global brush, the default bitmap) is never deleted (the call succeeds);
//! - NtGdiGetStockObject(u32 Index, ptr<u32> Object): the stock object's handle;
//! - NtGdiSelectBrush, NtGdiSelectPen, NtGdiSelectFont(handle Dc, handle Object, ptr<u32>
//!   Previous): the object selected, the one it replaces answered (NtGdiSelectFont takes a font
//!   object's handle too); STATUS_OBJECT_TYPE_MISMATCH for an object of another kind,
//!   STATUS_INVALID_HANDLE for a handle that names none;
//! - NtGdiGetDCDword(handle Dc, u32 Index, ptr<u32> Value) and NtGdiGetAndSetDCDword(handle Dc, u32
//!   Index, u32 Value, ptr<u32> Previous): the text color, the background color, the background
//!   mode, the stretch mode, the brush origin's coordinates, the window origin's, the mix mode, the
//!   polygon fill mode, and (read alone) the DC's kind, OBJ_DC or OBJ_MEMDC ([`rtl::gdi`]'s DC_
//!   indexes);
//! - NtGdiExtTextOutW(handle Dc, i32 X, i32 Y, u32 Options, ptr Rect, ptr String, u32 Count, ptr
//!   Dx): the text drawn (`Dx`, when given, the advance of each character), and NtGdiEngTextOut,
//!   the engine's entry, the same;
//! - NtGdiGetTextMetricsW(handle Dc, ptr Metric) and NtGdiGetTextExtent(handle Dc, ptr String, u32
//!   Count, ptr Size, u32 Flags): the font's TEXTMETRICW, a string's SIZE (glyph indices with
//!   GTEEFL_INDICES, measured as characters over a raster-style face: its indices are its codes);
//! - NtGdiSetPixel(handle Dc, i32 X, i32 Y, u32 Color, ptr<u32> Set) and NtGdiGetPixel(handle Dc,
//!   i32 X, i32 Y, ptr<u32> Color): the color set, or read; CLR_INVALID for a pixel outside the
//!   final region;
//! - NtGdiExtSelectClipRgn(handle Dc, handle Region, u32 Mode, ptr<u32> Complexity),
//!   NtGdiIntersectClipRect and NtGdiExcludeClipRect(handle Dc, i32 Left, i32 Top, i32 Right, i32
//!   Bottom, ptr<u32> Complexity), NtGdiOffsetClipRgn(handle Dc, i32 X, i32 Y, ptr<u32>
//!   Complexity): the clipping region changed (see the clipping notes), the final region's
//!   complexity answered; STATUS_NO_MEMORY when the pool has no room (the clipping as it was);
//! - NtGdiGetAppClipBox(handle Dc, ptr Box, ptr<u32> Complexity): the final region's box in logical
//!   coordinates; NtGdiGetRandomRgn(handle Dc, handle Region, u32 Which, ptr<u32> Result): with
//!   CLIPRGN, the region made a copy of the clipping region (1), or 0 without one;
//! - NtGdiPtVisible(handle Dc, i32 X, i32 Y, ptr<u32> Visible) and NtGdiRectVisible(handle Dc, ptr
//!   Rect, ptr<u32> Visible): whether the logical point, or any of the rectangle, is inside the
//!   final region;
//! - NtGdiSaveDC(handle Dc, ptr<u32> Level) and NtGdiRestoreDC(handle Dc, i32 Level): the DC's
//!   state saved, its level answered; a saved state restored ([`restore_level`]: -1 the last),
//!   STATUS_INVALID_PARAMETER for a level that names none;
//! - NtGdiComputeXformCoefficients(handle Dc): MM_ISOTROPIC's adjustment, after gdi32 set an extent
//!   a coordinate at a time (the mapping's attributes are NtGdiGetAndSetDCDword's DC_ indexes, its
//!   points NtGdiGetDCPoint's, [`super::shape`]);
//! - NtGdiScaleViewportExtEx and NtGdiScaleWindowExtEx(handle Dc, i32 XNum, i32 XDenom, i32 YNum,
//!   i32 YDenom, ptr Previous, ptr<u32> Result): the extents scaled, 1 or 0 answered
//!   ([`scale_ext`]);
//! - NtGdiTransformPoints(handle Dc, ptr In, ptr Out, u32 Count, u32 Mode): LPtoDP's and DPtoLP's
//!   points, through the mapping.

use rtl::gdi::*;
use rtl::pod::Pod;
use rtl::user::{CS_CLASSDC, CS_OWNDC};

use super::bitmap::with_surface;
use super::brush::Fill;
use super::fonts::table::Realization;
use super::layout;
use super::mapping::{Device, Mapping};
use super::raster::{advanced, get_pixel_on, set_pixel_on, Clip, Surface, TextOut};
use super::region::{ordered, OwnedRegion, Region};
// The sibling modules the submodules reach as `super::…`.
use super::{
    bitmap,
    brush,
    display,
    font,
    fonts,
    gdi,
    mapping,
    paint,
    pen,
    raster,
    region,
    shape,
    window,
};
use crate::hw::vbe::Framebuffer;
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// The characters a text service copies from the caller at a time, through buffers on the stack.
const CHUNK: usize = 64;

mod clip;
mod select;
mod state;
mod text;

pub use clip::*;
pub use select::*;
// The group's internal helpers, for the sibling modules ([`super::dc`]).
pub(super) use select::{dc_of, update_dc};
#[cfg(target_arch = "x86")]
pub(super) use select::{paint_dc, release_paint_dc};
pub use state::*;
pub use text::*;
