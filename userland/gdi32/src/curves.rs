// Catalogued export surface, consumed as the exports land.
#![allow(dead_code)]
//! The curve calls: PolyBezier, PolyBezierTo, PolylineTo, PolyPolyline, PolyDraw, Arc, ArcTo and
//! AngleArc, and the DC's arc direction (GetArcDirection, SetArcDirection).
//!
//! Polylines (PolylineTo, PolyPolyline) go to the kernel's polyline service with their integer
//! points ([`imports::poly_poly_draw`]); PolylineTo leaves the last point the DC's current
//! position. The curves proper (beziers, arcs, PolyDraw) are built as 28.4 paths in logical
//! coordinates ([`crate::path`]) and rasterized here, pixel by pixel through SetPixel with the
//! DC's pen color: the kernel's drawing services take whole-pixel points alone, while a curve's
//! path is kept in sixteenths of a pixel.
//!
//! What the calls answer, as the curves capture shows Windows 2000's: PolyBezier takes 1+3k
//! points (the first the start, then three per segment), PolyBezierTo 3k (the current position
//! the first), PolyDraw walks the points' types (PT_MOVETO, PT_LINETO, PT_BEZIERTO,
//! PT_CLOSEFIGURE) — an unknown type or a Bezier short of points fails the whole call with
//! ERROR_INVALID_PARAMETER, nothing drawn and the current position untouched; PolylineTo and
//! PolyPolyline of no points fail without an error. Arc draws the ellipse's arc between the
//! radials in the DC's arc direction and leaves the position; ArcTo draws the line to the arc's
//! start too and leaves the arc's end; AngleArc draws the line to the arc's start and the arc,
//! and leaves its end (a radius of 0 the line to the centre alone). The arc direction is
//! counter-clockwise on a new DC; SetArcDirection takes only the two directions and answers the
//! previous one. The direction is DC state the kernel has no room for, so gdi32 keeps it here,
//! keyed by the DC's handle (as the bitmaps' dimensions are kept, in [`crate::bitmap`]).

use core::sync::atomic::{AtomicBool, Ordering};

use rtl::array_vec::ArrayVec;
use rtl::gdi::{
    stock_object,
    LogPen,
    Point,
    DCPT_CURRENT_POSITION,
    DC_OBJECT_TYPE,
    I_POLYPOLYLINE,
    NULL_PEN,
    OBJ_PEN,
    WHITE_PEN,
};
use rtl::stub::Memory;
use rtl::sync::{Locked, RawLock};

use crate::imports::{self, Caller, Probed};
use crate::path::{self, Fx, Points};
use crate::{answered, failed, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER};

/// The arc directions (wingdi.h's AD_*): counter-clockwise, the default, and clockwise.
const AD_COUNTERCLOCKWISE: i32 = 1;
const AD_CLOCKWISE: i32 = 2;

/// PolyDraw's point types (wingdi.h's PT_*): the type in bits 1-2, close-figure in bit 0.
const PT_CLOSEFIGURE: u8 = 0x01;
const PT_LINETO: u8 = 0x02;
const PT_BEZIERTO: u8 = 0x04;
const PT_MOVETO: u8 = 0x06;
const PT_TYPE_MASK: u8 = 0x06;
const PT_ALL: u8 = 0x07;

/// The most points or counts a call reads from the caller.
const MOST_POINTS: usize = 4096;

/// A path being built: 28.4 points, refusing past [`path::MOST_PATH`].
type Path = ArrayVec<Fx, { path::MOST_PATH }>;

impl Points for Path {
    fn new() -> Self {
        ArrayVec::new()
    }

    fn len(&self) -> usize {
        ArrayVec::len(self)
    }

    fn push_point(&mut self, point: Fx) -> bool {
        self.try_push(point).is_ok()
    }
}

/// Read the caller's `count` POINTs at `at`; none when the memory is not all readable or the
/// list would not fit.
fn read_points(at: usize, count: usize) -> Option<ArrayVec<Point, MOST_POINTS>> {
    let mut out = ArrayVec::new();
    for index in 0..count {
        let at = at.checked_add(index.checked_mul(8)?)?;
        if !(0..8).all(|byte| Probed.readable(at + byte)) {
            return None;
        }
        // SAFETY: all eight bytes probed readable.
        let point = unsafe { (at as *const Point).read_unaligned() };
        if out.try_push(point).is_err() {
            return None;
        }
    }
    Some(out)
}

/// Read the caller's `count` type bytes at `at`; none when not all readable.
fn read_types(at: usize, count: usize) -> Option<ArrayVec<u8, MOST_POINTS>> {
    let mut out = ArrayVec::new();
    for index in 0..count {
        let at = at.checked_add(index)?;
        if !Probed.readable(at) {
            return None;
        }
        // SAFETY: the byte probed readable.
        let byte = unsafe { (at as *const u8).read() };
        if out.try_push(byte).is_err() {
            return None;
        }
    }
    Some(out)
}

/// Read the caller's `count` dwords at `at`; none when not all readable.
fn read_counts(at: usize, count: usize) -> Option<ArrayVec<u32, MOST_POINTS>> {
    let mut out = ArrayVec::new();
    for index in 0..count {
        let at = at.checked_add(index.checked_mul(4)?)?;
        if !(0..4).all(|byte| Probed.readable(at + byte)) {
            return None;
        }
        // SAFETY: all four bytes probed readable.
        let each = unsafe { (at as *const u32).read_unaligned() };
        if out.try_push(each).is_err() {
            return None;
        }
    }
    Some(out)
}

/// The DC's current position; none for a DC that is none.
fn current_position(dc: usize) -> Option<Point> {
    let mut point = Point::default();
    answered(imports::dc_point(
        dc,
        DCPT_CURRENT_POSITION,
        Caller::of_mut(&mut point),
    ))
    .map(|()| point)
}

/// Whether `dc` names a DC.
fn is_dc(dc: usize) -> bool {
    answered(imports::dc_dword(dc, DC_OBJECT_TYPE)).is_some()
}

/// The DC's pen's color: `Some(None)` for the null pen (nothing to plot), none for a DC that is
/// none. A stock pen's color is at hand; another pen's LOGPEN is read.
fn pen_color(dc: usize) -> Option<Option<u32>> {
    let pen = answered(imports::dc_object(dc, OBJ_PEN))? as u32;
    if let Some((index, OBJ_PEN)) = stock_object(pen) {
        return Some(match index {
            NULL_PEN => None,
            WHITE_PEN => Some(0x00FF_FFFF),
            _ => Some(0),
        });
    }
    let mut log_pen = LogPen::default();
    let size = imports::object(
        pen as usize,
        size_of::<LogPen>() as u32,
        Caller::of_mut(&mut log_pen),
    )
    .ok()?;
    (size as usize == size_of::<LogPen>()).then_some(Some(log_pen.color))
}

/// Plot the path's pixels into `dc` in `color` (a null pen plots nothing).
fn plot(dc: usize, color: Option<u32>, path: &[Fx], closed: bool) {
    if let Some(color) = color {
        path::path_pixels(path, closed, |x, y| {
            let _ = imports::set_pixel(dc, x, y, color);
        });
    }
}

// --- The DC's arc direction
// ------------------------------------------------------------------------

/// One DC's arc direction: its handle's.
type Direction = (u32, i32);

/// How many DCs' directions are kept at once.
const CAPACITY: usize = 256;

/// A spin lock over the directions: one word, taken with a compare-and-swap.
struct Spin(AtomicBool);

// SAFETY: `lock` returns only once the calling thread holds the word, which no other thread then
// holds until the matching `unlock`; the acquire and release orderings pass what one holder
// wrote to the next.
unsafe impl RawLock for Spin {
    fn lock(&self) {
        while self
            .0
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn unlock(&self) {
        self.0.store(false, Ordering::Release);
    }
}

/// The DCs' arc directions, behind the lock (the table made at the first use).
static DIRECTIONS: Locked<Option<ArrayVec<Direction, CAPACITY>>, Spin> =
    Locked::new(Spin(AtomicBool::new(false)), None);

/// Run `f` on the directions table.
fn with_directions<R>(f: impl FnOnce(&mut ArrayVec<Direction, CAPACITY>) -> R) -> R {
    DIRECTIONS.with(|table| f(table.get_or_insert_with(ArrayVec::new)))
}

/// The arc direction `dc` has: counter-clockwise until set.
fn arc_direction(dc: u32) -> i32 {
    with_directions(|table| {
        table
            .as_slice()
            .iter()
            .find(|entry| entry.0 == dc)
            .map_or(AD_COUNTERCLOCKWISE, |entry| entry.1)
    })
}

/// The arc direction `dc` set to `direction`, the one it had answered.
fn set_direction(dc: u32, direction: i32) -> i32 {
    with_directions(|table| {
        let old = table
            .as_slice()
            .iter()
            .find(|entry| entry.0 == dc)
            .map_or(AD_COUNTERCLOCKWISE, |entry| entry.1);
        match table.as_mut_slice().iter_mut().find(|entry| entry.0 == dc) {
            Some(entry) => entry.1 = direction,
            None => {
                let _ = table.try_push((dc, direction));
            }
        }
        old
    })
}

// --- The exports
// -----------------------------------------------------------------------------------

/// PolyBezier: the Bezier curves through `count` points at `points` (the first the start, then
/// three per segment), the current position untouched; FALSE with ERROR_INVALID_PARAMETER for a
/// count that is not 1+3k.
#[unsafe(export_name = "f2k_export_PolyBezier")]
pub extern "system" fn poly_bezier(dc: usize, points: usize, count: u32) -> u32 {
    if count < 4 || (count - 1) % 3 != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let Some(pts) = read_points(points, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let mut path = Path::new();
    for segment in 0..(count as usize - 1) / 3 {
        let base = 3 * segment;
        if !path::flatten(
            Fx::from(pts[base]),
            Fx::from(pts[base + 1]),
            Fx::from(pts[base + 2]),
            Fx::from(pts[base + 3]),
            &mut path,
        ) {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
    }
    plot(dc, color, path.as_slice(), false);
    1
}

/// PolyBezierTo: the Bezier curves from the current position through `count` points at `points`
/// (three per segment), the last point left the current position; FALSE with
/// ERROR_INVALID_PARAMETER for a count that is not 3k.
#[unsafe(export_name = "f2k_export_PolyBezierTo")]
pub extern "system" fn poly_bezier_to(dc: usize, points: usize, count: u32) -> u32 {
    if count < 3 || count % 3 != 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let Some(pts) = read_points(points, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(current) = current_position(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let mut path = Path::new();
    if !path.push_point(Fx::from(current)) {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    for segment in 0..count as usize / 3 {
        let base = 3 * segment;
        let start = *path.as_slice().last().unwrap();
        if !path::flatten(
            start,
            Fx::from(pts[base]),
            Fx::from(pts[base + 1]),
            Fx::from(pts[base + 2]),
            &mut path,
        ) {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
    }
    plot(dc, color, path.as_slice(), false);
    let last = pts[pts.len() - 1];
    answered(imports::move_to(dc, last.x, last.y, Caller::NONE)).map_or(0, |()| 1)
}

/// PolylineTo: the lines from the current position through `count` points at `points`, the last
/// left the current position; FALSE without an error for no points.
#[unsafe(export_name = "f2k_export_PolylineTo")]
pub extern "system" fn polyline_to(dc: usize, points: usize, count: u32) -> u32 {
    if count == 0 {
        return 0;
    }
    let Some(pts) = read_points(points, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(current) = current_position(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let mut all: ArrayVec<Point, MOST_POINTS> = ArrayVec::new();
    if all.try_push(current).is_err() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    for point in pts.as_slice() {
        if all.try_push(*point).is_err() {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
    }
    let counts = [all.len() as u32];
    if answered(imports::poly_poly_draw(
        dc,
        Caller(all.as_slice().as_ptr() as usize),
        &counts,
        I_POLYPOLYLINE,
    ))
    .is_none()
    {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let last = pts[pts.len() - 1];
    answered(imports::move_to(dc, last.x, last.y, Caller::NONE)).map_or(0, |()| 1)
}

/// PolyPolyline: the polylines whose point counts are the `count` dwords at `poly_points`, their
/// points at `points`, the current position untouched; FALSE without an error for no polyline.
#[unsafe(export_name = "f2k_export_PolyPolyline")]
pub extern "system" fn poly_polyline(
    dc: usize,
    points: usize,
    poly_points: usize,
    count: u32,
) -> u32 {
    if count == 0 {
        return 0;
    }
    let Some(counts) = read_counts(poly_points, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    answered(imports::poly_poly_draw(
        dc,
        Caller(points),
        counts.as_slice(),
        I_POLYPOLYLINE,
    ))
    .map_or(0, |()| 1)
}

/// One figure of a PolyDraw: its path, and whether it closes back to its start.
#[derive(Clone, Copy, Default)]
struct Figure {
    path: Path,
    closed: bool,
}

/// PolyDraw: the figure of `count` points at `points` with their types at `types` (PT_MOVETO,
/// PT_LINETO, PT_BEZIERTO, PT_CLOSEFIGURE), the last point left the current position; FALSE with
/// ERROR_INVALID_PARAMETER for an unknown type or a Bezier short of points, nothing drawn.
#[unsafe(export_name = "f2k_export_PolyDraw")]
pub extern "system" fn poly_draw(dc: usize, points: usize, types: usize, count: i32) -> u32 {
    if count <= 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    let Some(pts) = read_points(points, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(types) = read_types(types, count as usize) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let Some(current) = current_position(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    // Build the whole path first: a bad type draws and moves nothing.
    let mut figures: ArrayVec<Figure, 16> = ArrayVec::new();
    let mut figure = Figure {
        path: Path::new(),
        closed: false,
    };
    let mut position = current;
    let mut index = 0usize;
    while index < count as usize {
        let byte = types[index];
        let kind = byte & PT_TYPE_MASK;
        let close = byte & PT_CLOSEFIGURE != 0;
        if byte & !PT_ALL != 0 || kind == 0 {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
        // A point connects to the current position, so the figure starts there when it is empty.
        if figure.path.as_slice().is_empty()
            && kind != PT_MOVETO
            && !figure.path.push_point(Fx::from(position))
        {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
        match kind {
            PT_MOVETO => {
                if !figure.path.as_slice().is_empty() {
                    figure.closed = false;
                    if figures
                        .try_push(Figure {
                            path: core::mem::replace(&mut figure.path, Path::new()),
                            closed: false,
                        })
                        .is_err()
                    {
                        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
                    }
                }
                position = pts[index];
                if !figure.path.push_point(Fx::from(position)) {
                    return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
                }
                index += 1;
            }
            PT_LINETO => {
                position = pts[index];
                if !figure.path.push_point(Fx::from(position)) {
                    return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
                }
                index += 1;
            }
            _ => {
                // PT_BEZIERTO: three points, the first two the controls.
                if index + 3 > count as usize {
                    return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
                }
                let start = *figure.path.as_slice().last().unwrap();
                if !path::flatten(
                    start,
                    Fx::from(pts[index]),
                    Fx::from(pts[index + 1]),
                    Fx::from(pts[index + 2]),
                    &mut figure.path,
                ) {
                    return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
                }
                position = pts[index + 2];
                index += 3;
            }
        }
        if close {
            figure.closed = true;
            if figures
                .try_push(Figure {
                    path: core::mem::replace(&mut figure.path, Path::new()),
                    closed: true,
                })
                .is_err()
            {
                return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
            }
        }
    }
    if !figure.path.as_slice().is_empty()
        && figures
            .try_push(Figure {
                path: figure.path,
                closed: figure.closed,
            })
            .is_err()
    {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    for figure in figures.as_slice() {
        plot(dc, color, figure.path.as_slice(), figure.closed);
    }
    answered(imports::move_to(dc, position.x, position.y, Caller::NONE)).map_or(0, |()| 1)
}

/// Arc: the arc of the ellipse in the box from (`left`, `top`) to (`right`, `bottom`) between
/// the radial points (`x1`, `y1`) and (`x2`, `y2`), in the DC's arc direction; the current
/// position untouched.
#[unsafe(export_name = "f2k_export_Arc")]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn arc(
    dc: usize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
) -> u32 {
    if !is_dc(dc) {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let ccw = arc_direction(dc as u32) == AD_COUNTERCLOCKWISE;
    let Some(path) = path::arc_points::<Path>(left, top, right, bottom, x1, y1, x2, y2, ccw) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    plot(dc, color, path.as_slice(), false);
    1
}

/// ArcTo: Arc's arc, plus the line from the current position to the arc's start; the arc's end
/// point left the current position.
#[unsafe(export_name = "f2k_export_ArcTo")]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn arc_to(
    dc: usize,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
) -> u32 {
    if !is_dc(dc) {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let Some(current) = current_position(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let ccw = arc_direction(dc as u32) == AD_COUNTERCLOCKWISE;
    let Some(path) = path::arc_points::<Path>(left, top, right, bottom, x1, y1, x2, y2, ccw) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    // The line from the current position to the arc's start snapped to the nearest cardinal,
    // then the arc without its own first point.
    let mut all = Path::new();
    if !all.push_point(Fx::from(current))
        || !all.push_point(path::arc_to_line_end(left, top, right, bottom, x1, y1))
    {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    for &p in path.as_slice()[1..].iter() {
        if !all.push_point(p) {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
    }
    plot(dc, color, all.as_slice(), false);
    let end = path::pixel_of(*path.as_slice().last().unwrap());
    answered(imports::move_to(dc, end.0, end.1, Caller::NONE)).map_or(0, |()| 1)
}

/// AngleArc: the line from the current position to the arc's start, then the arc of the circle
/// (`x`, `y`, `radius`) from `start` degrees over `sweep` degrees (counter-clockwise for a
/// positive sweep); the arc's end point left the current position. A radius of 0 draws the line
/// to the centre alone.
#[unsafe(export_name = "f2k_export_AngleArc")]
pub extern "system" fn angle_arc(
    dc: usize,
    x: i32,
    y: i32,
    radius: u32,
    start: u32,
    sweep: u32,
) -> u32 {
    if !is_dc(dc) {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let Some(current) = current_position(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let Some(color) = pen_color(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let start = f32::from_bits(start);
    let sweep = f32::from_bits(sweep);
    if radius == 0 {
        plot(dc, color, &[Fx::from(current), Fx::pixel(x, y)], false);
        return answered(imports::move_to(dc, x, y, Caller::NONE)).map_or(0, |()| 1);
    }
    let Some((path, end)) = path::angle_arc_points::<Path>(x, y, radius, start, sweep) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    let mut all = Path::new();
    if !all.push_point(Fx::from(current)) {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    for &p in path.as_slice() {
        if !all.push_point(p) {
            return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
        }
    }
    plot(dc, color, all.as_slice(), false);
    let end = path::pixel_of(end);
    answered(imports::move_to(dc, end.0, end.1, Caller::NONE)).map_or(0, |()| 1)
}

/// GetArcDirection: the DC's arc direction (AD_COUNTERCLOCKWISE until set); 0 with the last
/// error for a DC that is none.
#[unsafe(export_name = "f2k_export_GetArcDirection")]
pub extern "system" fn get_arc_direction(dc: usize) -> i32 {
    if !is_dc(dc) {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0) as i32;
    }
    arc_direction(dc as u32)
}

/// SetArcDirection: the DC's arc direction set (AD_COUNTERCLOCKWISE or AD_CLOCKWISE), the one it
/// had answered; 0 with ERROR_INVALID_PARAMETER for another direction.
#[unsafe(export_name = "f2k_export_SetArcDirection")]
pub extern "system" fn set_arc_direction(dc: usize, direction: i32) -> i32 {
    if !is_dc(dc) {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0) as i32;
    }
    if direction != AD_COUNTERCLOCKWISE && direction != AD_CLOCKWISE {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0) as i32;
    }
    set_direction(dc as u32, direction)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::{serialize, DC, DRAWS, HOST_DC, LAST_ERROR, PIXELS};

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn sorted(mut v: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
        v.sort();
        v
    }

    fn reset() {
        HOST_DC.with(|state| *state.borrow_mut() = HostDc::new());
        PIXELS.with(|pixels| pixels.borrow_mut().clear());
        DRAWS.with(|draws| draws.borrow_mut().clear());
        DIRECTIONS.with(|table| *table = None);
        LAST_ERROR.with(|error| error.set(0xF2F2));
    }

    use crate::imports::host::HostDc;

    fn plotted() -> std::vec::Vec<(i32, i32)> {
        PIXELS.with(|pixels| pixels.borrow().iter().map(|&(x, y, _)| (x, y)).collect())
    }

    fn pts(points: &[(i32, i32)]) -> std::vec::Vec<Point> {
        points.iter().map(|&(x, y)| Point { x, y }).collect()
    }

    /// PolyBezier of the capture's first curve plots its pixels and leaves the position; counts
    /// that are not 1+3k fail with ERROR_INVALID_PARAMETER before anything.
    ///
    /// Pins: gdi32.PolyBezier, gdi32.PolyBezierTo
    #[test]
    fn poly_bezier_draws_the_curve_and_checks_the_count() {
        let _guard = serialize();
        reset();
        let one = pts(&[(1, 14), (5, 1), (20, 1), (30, 14)]);
        assert_eq!(poly_bezier(DC, one.as_ptr() as usize, 4), 1);
        assert_eq!(last_error(), 0xF2F2, "a success leaves the last error");
        let got = plotted();
        let rows = [
            (4, "............###................."),
            (5, ".........###...####............."),
            (6, ".......##..........###.........."),
            (7, "......#...............#........."),
            (8, ".....#.................##......."),
            (9, "....#....................#......"),
            (10, "...#......................#....."),
            (11, "..#........................#...."),
            (12, "..#.........................#..."),
            (13, ".#...........................#.."),
            (14, ".#.............................."),
        ];
        let mut expected = std::vec::Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(got), sorted(expected));
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (0, 0));

        assert_eq!(poly_bezier(DC, one.as_ptr() as usize, 3), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(poly_bezier(DC, one.as_ptr() as usize, 1), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

        // PolyBezierTo of two points fails and leaves the position.
        let to = pts(&[(8, 0), (22, 15)]);
        LAST_ERROR.with(|error| error.set(0xF2F2));
        assert_eq!(poly_bezier_to(DC, to.as_ptr() as usize, 2), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (0, 0));
    }

    /// PolyBezierTo from (1,14) through (8,0) (22,15) to (30,2) plots the capture's pixels and
    /// leaves (30,2) the current position.
    #[test]
    fn poly_bezier_to_uses_and_moves_the_current_position() {
        let _guard = serialize();
        reset();
        let _ = imports::move_to(DC, 1, 14, Caller::NONE);
        let to = pts(&[(8, 0), (22, 15), (30, 2)]);
        assert_eq!(poly_bezier_to(DC, to.as_ptr() as usize, 3), 1);
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (30, 2));
        let rows = [
            (3, ".............................#.."),
            (4, "............................#..."),
            (5, "...........................#...."),
            (6, ".........................##....."),
            (7, "......................###......."),
            (8, ".......###############.........."),
            (9, ".....##........................."),
            (10, "....#..........................."),
            (11, "...#............................"),
            (12, "..#............................."),
            (13, "..#............................."),
            (14, ".#.............................."),
        ];
        let mut expected = std::vec::Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(plotted()), sorted(expected));
    }

    /// PolylineTo draws [current, points...] as one polyline and moves the position; no points
    /// fails without an error. PolyPolyline passes its counts through and moves nothing.
    ///
    /// Pins: gdi32.PolylineTo, gdi32.PolyPolyline
    #[test]
    fn polylines_draw_through_the_service_and_move_the_position_only_when_they_should() {
        let _guard = serialize();
        reset();
        let _ = imports::move_to(DC, 2, 2, Caller::NONE);
        let to = pts(&[(12, 2), (12, 8), (2, 8)]);
        assert_eq!(polyline_to(DC, to.as_ptr() as usize, 3), 1);
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (2, 8));
        let draws = DRAWS.with(|draws| draws.borrow().clone());
        assert_eq!(draws.len(), 1);
        assert_eq!(
            draws[0].1,
            pts(&[(2, 2), (12, 2), (12, 8), (2, 8)]),
            "the current position heads the points"
        );
        assert_eq!(draws[0].2, [4]);
        assert_eq!(draws[0].3, I_POLYPOLYLINE);

        LAST_ERROR.with(|error| error.set(0xF2F2));
        assert_eq!(polyline_to(DC, to.as_ptr() as usize, 0), 0);
        assert_eq!(last_error(), 0xF2F2, "no points fails without an error");

        let pp = pts(&[(1, 1), (6, 1), (6, 6), (9, 2), (14, 7)]);
        let counts = [3u32, 2];
        let _ = imports::move_to(DC, 0, 9, Caller::NONE);
        assert_eq!(
            poly_polyline(DC, pp.as_ptr() as usize, counts.as_ptr() as usize, 2),
            1
        );
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (0, 9));
        let draws = DRAWS.with(|draws| draws.borrow().clone());
        assert_eq!(draws.len(), 2);
        assert_eq!(draws[1].2, [3, 2]);

        LAST_ERROR.with(|error| error.set(0xF2F2));
        assert_eq!(
            poly_polyline(DC, pp.as_ptr() as usize, counts.as_ptr() as usize, 0),
            0
        );
        assert_eq!(last_error(), 0xF2F2, "no polyline fails without an error");
        let bad = [3u32, 1];
        assert_eq!(
            poly_polyline(DC, pp.as_ptr() as usize, bad.as_ptr() as usize, 2),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }

    /// PolyDraw builds the figure (move, line, Bezier, close) and leaves the last point the
    /// position; an unknown type or a short Bezier fails with nothing drawn and the position
    /// untouched.
    ///
    /// Pins: gdi32.PolyDraw
    #[test]
    fn poly_draw_builds_the_figure_and_checks_the_types() {
        let _guard = serialize();
        reset();
        let points = pts(&[(2, 2), (14, 2), (14, 8), (8, 13), (2, 8), (2, 5), (9, 6)]);
        let types = [
            PT_MOVETO,
            PT_LINETO,
            PT_BEZIERTO,
            PT_BEZIERTO,
            PT_BEZIERTO,
            PT_LINETO | PT_CLOSEFIGURE,
            PT_MOVETO,
        ];
        assert_eq!(
            poly_draw(DC, points.as_ptr() as usize, types.as_ptr() as usize, 7),
            1
        );
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (9, 6));
        let rows = [
            (2, "..#############."),
            (3, "..#...........#."),
            (4, "..#...........#."),
            (5, "..#..........#.."),
            (6, "..#..........#.."),
            (7, "..#.........#..."),
            (8, "..##.......#...."),
            (9, "....##...##....."),
            (10, "......###......."),
        ];
        let mut expected = std::vec::Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(plotted()), sorted(expected));

        let bad = [PT_MOVETO, 0x10, PT_LINETO];
        PIXELS.with(|pixels| pixels.borrow_mut().clear());
        LAST_ERROR.with(|error| error.set(0xF2F2));
        assert_eq!(
            poly_draw(DC, points.as_ptr() as usize, bad.as_ptr() as usize, 3),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert!(plotted().is_empty());
        assert_eq!(
            HOST_DC.with(|state| state.borrow().current),
            (9, 6),
            "untouched"
        );

        let short = [PT_MOVETO, PT_LINETO, PT_BEZIERTO, PT_BEZIERTO];
        assert_eq!(
            poly_draw(DC, points.as_ptr() as usize, short.as_ptr() as usize, 4),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert!(plotted().is_empty());
    }

    /// The arc direction: counter-clockwise on a new DC, set answers the previous, another
    /// direction fails with ERROR_INVALID_PARAMETER and changes nothing. Arc draws in the
    /// direction and leaves the position; ArcTo leaves the arc's end.
    ///
    /// Pins: gdi32.Arc, gdi32.ArcTo, gdi32.AngleArc, gdi32.GetArcDirection, gdi32.SetArcDirection
    #[test]
    fn arc_direction_and_arcs() {
        let _guard = serialize();
        reset();
        assert_eq!(get_arc_direction(DC), AD_COUNTERCLOCKWISE);
        assert_eq!(set_arc_direction(DC, AD_CLOCKWISE), AD_COUNTERCLOCKWISE);
        assert_eq!(get_arc_direction(DC), AD_CLOCKWISE);
        LAST_ERROR.with(|error| error.set(0xF2F2));
        assert_eq!(set_arc_direction(DC, 3), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(get_arc_direction(DC), AD_CLOCKWISE, "unchanged");

        // The counter-clockwise arc of (2,2)-(22,22) from (22,12) to (12,2).
        assert_eq!(set_arc_direction(DC, AD_COUNTERCLOCKWISE), AD_CLOCKWISE);
        let _ = imports::move_to(DC, 0, 0, Caller::NONE);
        assert_eq!(arc(DC, 2, 2, 22, 22, 22, 12, 12, 2), 1);
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (0, 0));
        let rows = [
            (2, "............##.........."),
            (3, "..............###......."),
            (4, ".................#......"),
            (5, "..................#....."),
            (6, "...................#...."),
            (7, "....................#..."),
            (8, "....................#..."),
            (9, "....................#..."),
            (10, ".....................#.."),
            (11, ".....................#.."),
        ];
        let mut expected = std::vec::Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(plotted()), sorted(expected));

        // ArcTo from (0,23): the line to the arc's start too, the arc's end (11,2) the position.
        PIXELS.with(|pixels| pixels.borrow_mut().clear());
        let _ = imports::move_to(DC, 0, 23, Caller::NONE);
        assert_eq!(arc_to(DC, 2, 2, 22, 22, 22, 12, 12, 2), 1);
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (11, 2));

        // AngleArc(12,12,8, 0, 90) from (2,12): the line to (20,12) and the quarter arc, the end
        // (12,4) the position. A radius of 0 draws the line to the centre alone.
        PIXELS.with(|pixels| pixels.borrow_mut().clear());
        let _ = imports::move_to(DC, 2, 12, Caller::NONE);
        assert_eq!(
            angle_arc(DC, 12, 12, 8, 0.0f32.to_bits(), 90.0f32.to_bits()),
            1
        );
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (12, 4));
        let rows = [
            (4, ".............##........."),
            (5, "...............##......."),
            (6, ".................#......"),
            (7, "..................#....."),
            (8, "...................#...."),
            (9, "...................#...."),
            (10, "....................#..."),
            (11, "....................#..."),
            (12, "..###################..."),
        ];
        let mut expected = std::vec::Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(plotted()), sorted(expected));

        PIXELS.with(|pixels| pixels.borrow_mut().clear());
        let _ = imports::move_to(DC, 2, 2, Caller::NONE);
        assert_eq!(
            angle_arc(DC, 12, 12, 0, 0.0f32.to_bits(), 90.0f32.to_bits()),
            1
        );
        assert_eq!(HOST_DC.with(|state| state.borrow().current), (12, 12));
        assert_eq!(
            plotted().len(),
            10,
            "the line to the centre, its end left out"
        );
    }
}
