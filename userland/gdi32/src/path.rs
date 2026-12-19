//! Path building and rasterization for the curve calls ([`crate::curves`]: PolyBezier,
//! PolyBezierTo, PolyDraw, Arc, ArcTo, AngleArc): points in 28.4 fixed point ([`Fx`]), the same
//! units GDI keeps a path's points in, and the pixel rules the shapes' rasterizer applies (see
//! the kernel's stroke module for the shapes: cosmetic lines by grid-intersection quantization,
//! curves flattened to chords).
//!
//! Under the default MM_TEXT mapping a logical pixel is a device pixel, and the curve calls are
//! rasterized in logical coordinates: [`giq`] lights, for a line, the pixel whose diamond (the
//! points less than half a pixel from its centre, in x plus y) the line crosses, per column it
//! crosses (per row, for a line steeper than 45 degrees), the start's pixel lit and the end's
//! left out. A Bezier is flattened into chords until its control points are within half a pixel
//! of its chords ([`chords`], [`flatten`]); an ellipse is four Bezier quadrants with the 0.5523
//! control distance ([`ellipse_quads`]), and an arc the points between the radials' angles
//! ([`arc_points`], [`angle_arc_points`]).

use rtl::gdi::Point;

/// Sixteenths of a pixel: one coordinate's unit.
pub const ONE: i64 = 16;

/// A point in 28.4 fixed point (sixteenths of a logical pixel).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fx {
    pub x: i64,
    pub y: i64,
}

impl Fx {
    /// The centre of the pixel (`x`, `y`).
    pub const fn pixel(x: i32, y: i32) -> Fx {
        Fx {
            x: x as i64 * ONE,
            y: y as i64 * ONE,
        }
    }

    const fn sub(self, other: Fx) -> Fx {
        Fx {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }
}

// jscpd:ignore-start: ported from the kernel's win32k stroke.rs (the same fixed-point line and
// Bezier math)
impl From<Point> for Fx {
    fn from(point: Point) -> Fx {
        Fx::pixel(point.x, point.y)
    }
}

/// `a × b`, the cross product's z.
fn cross(a: Fx, b: Fx) -> i128 {
    i128::from(a.x) * i128::from(b.y) - i128::from(a.y) * i128::from(b.x)
}

/// `n / d` rounded down (`d` not zero).
fn floor_div(n: i128, d: i128) -> i128 {
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    n.div_euclid(d)
}

/// `n / d` rounded up (`d` not zero).
fn ceil_div(n: i128, d: i128) -> i128 {
    -floor_div(-n, d)
}

/// `n / d` rounded to the nearest, a half up (`d` not zero).
fn round_div(n: i128, d: i128) -> i128 {
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    floor_div(2 * n + d, 2 * d)
}

fn clamp32(value: i128) -> i32 {
    value.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}
// jscpd:ignore-end

/// The pixel whose diamond holds `p` (the points less than half a pixel from its centre, in x
/// plus y); none for a point between diamonds.
fn diamond_of(p: Fx) -> Option<(i32, i32)> {
    let x = (p.x + ONE / 2).div_euclid(ONE);
    let y = (p.y + ONE / 2).div_euclid(ONE);
    ((p.x - x * ONE).abs() + (p.y - y * ONE).abs() < ONE / 2).then_some((x as i32, y as i32))
}

/// The pixels a line from `a` to `b` lights, in order from `a`, each handed to `f` (see the
/// module notes).
// jscpd:ignore-start: ported from the kernel's win32k stroke.rs (the same fixed-point line and
// Bezier math)
pub fn giq(a: Fx, b: Fx, mut f: impl FnMut(i32, i32)) {
    if a == b {
        return;
    }
    let end = diamond_of(b);
    let mut last = None;
    let mut emit = |pixel: (i32, i32)| {
        if Some(pixel) != end && Some(pixel) != last {
            last = Some(pixel);
            f(pixel.0, pixel.1);
        }
    };
    if let Some(start) = diamond_of(a) {
        emit(start);
    }
    let (dx, dy) = (i128::from(b.x - a.x), i128::from(b.y - a.y));
    let one = i128::from(ONE);
    let half = one / 2;
    if dx.abs() >= dy.abs() {
        let step: i128 = if dx > 0 { 1 } else { -1 };
        let mut column = if dx > 0 {
            floor_div(i128::from(a.x), one) + 1
        } else {
            ceil_div(i128::from(a.x), one) - 1
        };
        while (dx > 0 && column * one < i128::from(b.x))
            || (dx < 0 && column * one > i128::from(b.x))
        {
            // The line's y at the column, num / dx: its row rounded, a half up.
            let num = i128::from(a.y) * dx + (column * one - i128::from(a.x)) * dy;
            let row = ceil_div(num - half * dx, one * dx);
            emit((clamp32(column), clamp32(row)));
            column += step;
        }
    } else {
        let step: i128 = if dy > 0 { 1 } else { -1 };
        let mut row = if dy > 0 {
            floor_div(i128::from(a.y), one) + 1
        } else {
            ceil_div(i128::from(a.y), one) - 1
        };
        while (dy > 0 && row * one < i128::from(b.y)) || (dy < 0 && row * one > i128::from(b.y)) {
            let num = i128::from(a.x) * dy + (row * one - i128::from(a.y)) * dx;
            let column = ceil_div(num - half * dy, one * dy);
            emit((clamp32(column), clamp32(row)));
            row += step;
        }
    }
}

// jscpd:ignore-end
/// The pixels the path lights, in order, each handed to `f`: every segment's pixels (the figure
/// closed back to its first point when `closed`).
pub fn path_pixels(path: &[Fx], closed: bool, mut f: impl FnMut(i32, i32)) {
    // A pixel the previous segment lit is not lit again where the segments meet.
    let mut last = None;
    let mut emit = |pixel: (i32, i32)| {
        if Some(pixel) != last {
            last = Some(pixel);
            f(pixel.0, pixel.1);
        }
    };
    let mut segment = |a: Fx, b: Fx| giq(a, b, |x, y| emit((x, y)));
    for pair in path.windows(2) {
        segment(pair[0], pair[1]);
    }
    if closed && path.len() > 1 {
        segment(path[path.len() - 1], path[0]);
    }
}

// --- Bezier flattening ---------------------------------------------------------------------------

// jscpd:ignore-start: ported from the kernel's win32k stroke.rs (the same fixed-point line and
// Bezier math)
/// 0.5522847498 (the Bezier quadrant's control distance, a radius's part), in 32-bit fixed point.
const KAPPA: i128 = 2_372_003_169;

/// `radius` times [`KAPPA`], rounded.
fn kappa(radius: i64) -> i64 {
    ((i128::from(radius) * KAPPA + (1 << 31)) >> 32) as i64
}

/// The point at `t = k / n` of the Bezier from `p0` to `p3` through the controls `p1` and `p2`,
/// rounded to the sixteenth (at a half: `(p0 + 3 p1 + 3 p2 + p3) / 8`).
fn bezier_at(p0: Fx, p1: Fx, p2: Fx, p3: Fx, k: i64, n: i64) -> Fx {
    let (k, m) = (i128::from(k), i128::from(n - k));
    let n3 = i128::from(n).pow(3);
    let at = |a: i64, b: i64, c: i64, d: i64| {
        let sum = m * m * m * i128::from(a)
            + 3 * m * m * k * i128::from(b)
            + 3 * m * k * k * i128::from(c)
            + k * k * k * i128::from(d);
        round_div(sum, n3) as i64
    };
    Fx {
        x: at(p0.x, p1.x, p2.x, p3.x),
        y: at(p0.y, p1.y, p2.y, p3.y),
    }
}

/// The flatness a Bezier is cut to: its control points within half a pixel of its chords.
const FLATNESS: i128 = ONE as i128 / 2;

/// The most chords a Bezier is cut into.
const MOST_CHORDS: i64 = 64;

// jscpd:ignore-start: ported from the kernel's win32k stroke.rs (the same fixed-point line and
// Bezier math)
/// How many chords the Bezier `p0`-`p3` is cut into: halved until its control points are within
/// [`FLATNESS`] of its chords (each halving bringing them about four times nearer).
fn chords(p0: Fx, p1: Fx, p2: Fx, p3: Fx) -> i64 {
    let chord = p3.sub(p0);
    let length_sq = i128::from(chord.x).pow(2) + i128::from(chord.y).pow(2);
    let far = cross(chord, p1.sub(p0))
        .abs()
        .max(cross(chord, p2.sub(p0)).abs());
    let mut n = 1i64;
    let mut tolerance = FLATNESS;
    while n < MOST_CHORDS && far * far > tolerance * tolerance * length_sq.max(1) {
        n *= 2;
        tolerance *= 4;
    }
    n
}

// jscpd:ignore-end

/// The Bezier `p0`-`p3` as a path of points (both ends included); none when it would not fit.
pub fn bezier_path<P: Points>(p0: Fx, p1: Fx, p2: Fx, p3: Fx) -> Option<P> {
    let mut out = P::new();
    flatten(p0, p1, p2, p3, &mut out).then_some(out)
}

/// A growable point list that refuses past its capacity.
pub trait Points {
    /// An empty list.
    fn new() -> Self;
    fn len(&self) -> usize;
    /// Whether the list holds no point yet.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Push `point`; false when the list is full.
    fn push_point(&mut self, point: Fx) -> bool;
}

/// The Bezier `p0`-`p3` flattened into `out` (its start and its chords' ends, `p3` included);
/// false when the list ran out of room.
pub fn flatten<P: Points>(p0: Fx, p1: Fx, p2: Fx, p3: Fx, out: &mut P) -> bool {
    let n = chords(p0, p1, p2, p3);
    (0..=n).all(|k| {
        let point = if k == 0 {
            p0
        } else {
            bezier_at(p0, p1, p2, p3, k, n)
        };
        out.push_point(point)
    })
}

// jscpd:ignore-end

// --- Angles (the arc calls take degrees; the radials' angles come from atan2) -------------------

/// `x` rounded down (core's f64 has no floor).
fn floor(x: f64) -> f64 {
    let t = x as i64;
    (if (t as f64) > x { t - 1 } else { t }) as f64
}

/// `x` rounded up.
fn ceil(x: f64) -> f64 {
    -floor(-x)
}

/// `x` rounded to the nearest, a half away from zero.
fn round(x: f64) -> f64 {
    if x >= 0.0 {
        floor(x + 0.5)
    } else {
        ceil(x - 0.5)
    }
}

/// cos of `deg` degrees.
fn cos_deg(deg: f64) -> f64 {
    trig(deg, false)
}

/// sin of `deg` degrees.
fn sin_deg(deg: f64) -> f64 {
    trig(deg, true)
}

/// cos (or sin) of `deg` degrees: the angle reduced to [0, 90] degrees, then a Taylor series.
fn trig(deg: f64, sin: bool) -> f64 {
    let mut deg = deg - 360.0 * floor(deg / 360.0);
    let sign = if sin {
        if deg > 180.0 {
            deg -= 180.0;
            -1.0
        } else if deg > 90.0 {
            deg = 180.0 - deg;
            1.0
        } else {
            1.0
        }
    } else if deg > 270.0 {
        deg = 360.0 - deg;
        1.0
    } else if deg > 180.0 {
        deg -= 180.0;
        -1.0
    } else if deg > 90.0 {
        deg = 180.0 - deg;
        -1.0
    } else {
        1.0
    };
    let x = deg.to_radians();
    let x2 = x * x;
    let (mut term, mut sum) = if sin { (x, x) } else { (1.0f64, 1.0f64) };
    for k in 1..14 {
        let divisor = if sin {
            (2 * k) as f64 * (2 * k + 1) as f64
        } else {
            (2 * k - 1) as f64 * (2 * k) as f64
        };
        term *= -x2 / divisor;
        sum += term;
    }
    sign * sum
}

/// atan of `z` (|z| <= 1), a polynomial within 1e-5 rad.
fn atan_small(z: f64) -> f64 {
    let z2 = z * z;
    z * (0.9998660 + z2 * (-0.3302995 + z2 * (0.1801410 + z2 * (-0.0851330 + z2 * 0.0208351))))
}

/// atan2(`y`, `x`) in degrees, in (-180, 180]: the angle of the vector (`x`, `y`), y down,
/// clockwise from the positive x axis.
fn atan2_deg(y: f64, x: f64) -> f64 {
    if x == 0.0 {
        return if y > 0.0 {
            90.0
        } else if y < 0.0 {
            -90.0
        } else {
            0.0
        };
    }
    let z = y / x;
    let atan = if z.abs() <= 1.0 {
        atan_small(z)
    } else {
        // atan(z) = sign(z) * pi/2 - atan(1/z)
        let half_pi = core::f64::consts::FRAC_PI_2;
        if z > 0.0 {
            half_pi - atan_small(x / y)
        } else {
            -half_pi - atan_small(x / y)
        }
    };
    if x > 0.0 {
        atan.to_degrees()
    } else if y >= 0.0 {
        atan.to_degrees() + 180.0
    } else {
        atan.to_degrees() - 180.0
    }
}

/// The angle of the radial point (`px`, `py`) about (`cx`, `cy`), in whole degrees, y down,
/// clockwise from the positive x axis (rounded).
fn radial_angle(px: i32, py: i32, cx: i64, cy: i64) -> i64 {
    let deg = atan2_deg(
        f64::from(py) * ONE as f64 - cy as f64,
        f64::from(px) * ONE as f64 - cx as f64,
    );
    round(deg) as i64
}

/// The angle of the radial point (`px`, `py`) about (`cx`, `cy`), in whole degrees, y up,
/// counter-clockwise from the positive x axis (rounded).
fn radial_angle_up(px: i32, py: i32, cx: i64, cy: i64) -> i64 {
    -radial_angle(px, py, cx, cy)
}

/// The point at `deg` degrees on the ellipse (`cx`, `cy`, `rx`, `ry`), in 28.4 (y up,
/// counter-clockwise).
fn ellipse_point(cx: i64, cy: i64, rx: i64, ry: i64, deg: f64) -> Fx {
    Fx {
        x: round_div(
            i128::from(cx) * 65536 + i128::from(rx) * round(cos_deg(deg) * 65536.0) as i128,
            65536,
        ) as i64,
        y: round_div(
            i128::from(cy) * 65536 - i128::from(ry) * round(sin_deg(deg) * 65536.0) as i128,
            65536,
        ) as i64,
    }
}

// --- The arc's ellipse and path
// -------------------------------------------------------------------

/// The ellipse inscribed in the box from (`left`, `top`) to (`right`, `bottom`): its centre and
/// radii in 28.4 (the box's right and bottom edges excluded, as the shapes' rasterizer takes
/// them).
pub fn arc_ellipse(left: i32, top: i32, right: i32, bottom: i32) -> (i64, i64, i64, i64) {
    let (l, t, r, b) = (
        i64::from(left) * ONE,
        i64::from(top) * ONE,
        i64::from(right - 1) * ONE,
        i64::from(bottom - 1) * ONE,
    );
    (
        (l + r + 1).div_euclid(2),
        (t + b + 1).div_euclid(2),
        (r - l + 1).div_euclid(2),
        (b - t + 1).div_euclid(2),
    )
}

/// One quadrant of the ellipse (`cx`, `cy`, `rx`, `ry`), counter-clockwise from its right end
/// (y up), as a Bezier, flattened `chords` into `out`; false when the list ran out of room.
fn ellipse_quad<P: Points>(
    cx: i64,
    cy: i64,
    rx: i64,
    ry: i64,
    quad: usize,
    chords: i64,
    out: &mut P,
) -> bool {
    let (kx, ky) = (kappa(rx), kappa(ry));
    let (r, t, l, b) = (cx + rx, cy - ry, cx - rx, cy + ry);
    let quads = [
        [
            Fx { x: r, y: cy },
            Fx { x: r, y: cy - ky },
            Fx { x: cx + kx, y: t },
            Fx { x: cx, y: t },
        ],
        [
            Fx { x: cx, y: t },
            Fx { x: cx - kx, y: t },
            Fx { x: l, y: cy - ky },
            Fx { x: l, y: cy },
        ],
        [
            Fx { x: l, y: cy },
            Fx { x: l, y: cy + ky },
            Fx { x: cx - kx, y: b },
            Fx { x: cx, y: b },
        ],
        [
            Fx { x: cx, y: b },
            Fx { x: cx + kx, y: b },
            Fx { x: r, y: cy + ky },
            Fx { x: r, y: cy },
        ],
    ];
    let [p0, p1, p2, p3] = quads[quad % 4];
    (0..=chords).all(|k| {
        let point = if k == 0 {
            p0
        } else {
            bezier_at(p0, p1, p2, p3, k, chords)
        };
        out.push_point(point)
    })
}

/// The most points a path holds.
pub const MOST_PATH: usize = 1024;

/// The arc of the ellipse in the box from (`left`, `top`) to (`right`, `bottom`) between the
/// radial points (`x1`, `y1`) and (`x2`, `y2`), counter-clockwise when `ccw`, clockwise
/// otherwise, as a path of points; none when the path would not fit.
///
/// The radials' angles are taken in whole degrees; the arc is sampled at most 30 degrees a
/// step, and a full turn (the radials alike) is the ellipse's four quadrants, two chords each.
// clippy::too_many_arguments: the parameters mirror the Arc export's ABI call for call (the
// bounding box, the two radial points, the direction), which the export passes through
// unchanged; grouping them into structs would obscure that mapping at the ABI edge.
#[allow(clippy::too_many_arguments)]
pub fn arc_points<P: Points>(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    ccw: bool,
) -> Option<P> {
    let (cx, cy, rx, ry) = arc_ellipse(left, top, right, bottom);
    let start = radial_angle(x1, y1, cx, cy);
    let mut sweep = radial_angle_up(x2, y2, cx, cy) - radial_angle_up(x1, y1, cx, cy);
    if ccw {
        if sweep <= 0 {
            sweep += 360;
        }
    } else if sweep >= 0 {
        sweep -= 360;
    }
    let mut out = P::new();
    if sweep.abs() == 360 {
        // A full turn: the four quadrants, two chords each, the x radius a half pixel wider.
        let l = i64::from(left) * ONE;
        let r = i64::from(right - 1) * ONE;
        let rx = (r - l).div_euclid(2) + ONE / 2;
        for quad in 0..4 {
            if !ellipse_quad(cx, cy, rx, ry, quad, 2, &mut out) {
                return None;
            }
        }
        // The last quadrant's end is the first's start: drop the duplicate.
        return Some(out);
    }
    let steps = (sweep.abs() + 29) / 30;
    (0..=steps)
        .all(|k| {
            let deg = start as f64 + sweep as f64 * k as f64 / steps as f64;
            out.push_point(ellipse_point(cx, cy, rx, ry, deg))
        })
        .then_some(out)
}

/// The point ArcTo's line from the current position ends at: the arc's start angle snapped to
/// the nearest cardinal (a multiple of 90 degrees), on the arc's ellipse.
pub fn arc_to_line_end(left: i32, top: i32, right: i32, bottom: i32, x1: i32, y1: i32) -> Fx {
    let (cx, cy, rx, ry) = arc_ellipse(left, top, right, bottom);
    let t1 = radial_angle(x1, y1, cx, cy);
    let snapped = 90 * round_div(i128::from(t1), 90) as i64;
    ellipse_point(cx, cy, rx, ry, snapped as f64)
}

/// The point at `deg` degrees on the circle (`cx`, `cy`, `radius`) (logical units).
fn circle_point(cx: i32, cy: i32, radius: i32, deg: f64) -> Fx {
    ellipse_point(
        i64::from(cx) * ONE,
        i64::from(cy) * ONE,
        i64::from(radius) * ONE,
        i64::from(radius) * ONE,
        deg,
    )
}

/// The arc of the circle (`cx`, `cy`, `radius`) from `start` to `start + sweep` degrees (y up,
/// counter-clockwise for a positive sweep), as a path of points, sampled at most 22.5 degrees a
/// step; none when the path would not fit. The arc's end point, for the current position.
pub fn angle_arc_points<P: Points>(
    cx: i32,
    cy: i32,
    radius: u32,
    start: f32,
    sweep: f32,
) -> Option<(P, Fx)> {
    let start = f64::from(start);
    let sweep = f64::from(sweep);
    let end = start + sweep;
    let steps = (ceil(sweep.abs() / 22.5) as i64).max(1);
    let mut out = P::new();
    let ok = (0..=steps).all(|k| {
        let deg = start + sweep * k as f64 / steps as f64;
        out.push_point(circle_point(cx, cy, radius as i32, deg))
    });
    ok.then_some((out, circle_point(cx, cy, radius as i32, end)))
}

/// The pixel the 28.4 point `p` names, truncated toward negative infinity (the current
/// position's rule).
pub fn pixel_of(p: Fx) -> (i32, i32) {
    (p.x.div_euclid(ONE) as i32, p.y.div_euclid(ONE) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A short buffer for the tests' paths.
    struct Buf(Vec<Fx>);
    impl Points for Buf {
        fn new() -> Self {
            Buf(Vec::new())
        }

        fn len(&self) -> usize {
            self.0.len()
        }

        fn push_point(&mut self, point: Fx) -> bool {
            self.0.push(point);
            true
        }
    }

    fn pixels(path: &[Fx]) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        path_pixels(path, false, |x, y| out.push((x, y)));
        out
    }

    /// The pixels as a set, in order: the capture lists them per row, the path lights them in
    /// its own order.
    fn sorted(mut v: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
        v.sort();
        v
    }

    /// giq: a shallow line lights the nearest pixel per column, the end's left out; a steep one
    /// per row; a diagonal both ways the same.
    #[test]
    fn giq_lights_the_nearest_pixel_per_column_or_row() {
        assert_eq!(
            pixels(&[
                Fx::pixel(2, 2),
                Fx::pixel(12, 2),
                Fx::pixel(12, 8),
                Fx::pixel(2, 8)
            ]),
            [
                (2, 2),
                (3, 2),
                (4, 2),
                (5, 2),
                (6, 2),
                (7, 2),
                (8, 2),
                (9, 2),
                (10, 2),
                (11, 2),
                (12, 2),
                (12, 3),
                (12, 4),
                (12, 5),
                (12, 6),
                (12, 7),
                (12, 8),
                (11, 8),
                (10, 8),
                (9, 8),
                (8, 8),
                (7, 8),
                (6, 8),
                (5, 8),
                (4, 8),
                (3, 8)
            ]
        );
        assert_eq!(
            pixels(&[Fx::pixel(0, 0), Fx::pixel(6, 6)]),
            [(0, 0), (1, 1), (2, 2), (3, 3), (4, 4), (5, 5)]
        );
        assert_eq!(
            pixels(&[Fx::pixel(6, 6), Fx::pixel(0, 0)]),
            [(6, 6), (5, 5), (4, 4), (3, 3), (2, 2), (1, 1)]
        );
    }

    /// The Bezier (1,14) (5,1) (20,1) (30,14) flattens to four chords, and the path lights the
    /// capture's pixels (the curves fixture's first PolyBezier).
    #[test]
    fn a_bezier_flattens_and_lights_the_capture_s_pixels() {
        let path: Buf = bezier_path(
            Fx::pixel(1, 14),
            Fx::pixel(5, 1),
            Fx::pixel(20, 1),
            Fx::pixel(30, 14),
        )
        .unwrap();
        assert_eq!(path.0.len(), 9, "eight chords, nine points");
        assert_eq!(path.0[0], Fx::pixel(1, 14));
        assert_eq!(path.0[8], Fx::pixel(30, 14));
        let got = pixels(&path.0);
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
        let mut expected = Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(got), sorted(expected));
    }

    /// The arc ellipse of the box (2,2)-(22,22): centre (11.5, 11.5), radii 9.5, in 28.4.
    #[test]
    fn the_arc_ellipse_excludes_the_box_s_right_and_bottom() {
        assert_eq!(arc_ellipse(2, 2, 22, 22), (184, 184, 152, 152));
        assert_eq!(arc_ellipse(4, 6, 20, 18), (184, 184, 120, 88));
    }

    /// The radial angles: (22,12) about (11.5,11.5) is 3 degrees clockwise from the right end (y
    /// down), (12,2) is 87 counter-clockwise (y up), so the sweep is 90.
    #[test]
    fn radial_angles_round_to_whole_degrees() {
        assert_eq!(radial_angle(22, 12, 184, 184), 3);
        assert_eq!(radial_angle_up(12, 2, 184, 184), 87);
        assert_eq!(
            radial_angle_up(12, 2, 184, 184) - radial_angle_up(22, 12, 184, 184),
            90
        );
    }

    /// The counter-clockwise arc of (2,2)-(22,22) from (22,12) to (12,2): sampled at 3, 33, 63,
    /// 93 degrees, and it lights the capture's pixels.
    #[test]
    fn an_arc_samples_at_most_thirty_degrees_a_step() {
        let path: Buf = arc_points(2, 2, 22, 22, 22, 12, 12, 2, true).unwrap();
        assert_eq!(path.0.len(), 4);
        assert_eq!(path.0[0], ellipse_point(184, 184, 152, 152, 3.0));
        assert_eq!(path.0[3], ellipse_point(184, 184, 152, 152, 93.0));
        let got = pixels(&path.0);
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
        let mut expected = Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(got), sorted(expected));
    }

    /// A full turn is the four quadrants, two chords each, and lights the capture's full-ellipse
    /// pixels for the box (4,6)-(20,18).
    #[test]
    fn a_full_turn_is_the_four_quadrants() {
        let path: Buf = arc_points(4, 6, 20, 18, 20, 12, 20, 12, true).unwrap();
        assert_eq!(
            path.0.len(),
            4 * 3,
            "three points per quadrant, ends shared"
        );
        let rows = [
            (6, "..........####.........."),
            (7, ".......###....###......."),
            (8, "......#..........#......"),
            (9, ".....#............#....."),
            (10, "....#..............#...."),
            (11, "....#..............#...."),
            (12, "....#..............#...."),
            (13, "....#..............#...."),
            (14, ".....#............#....."),
            (15, "......#..........#......"),
            (16, ".......###....###......."),
            (17, "..........####.........."),
        ];
        let mut expected = Vec::new();
        for (y, row) in rows {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    expected.push((x as i32, y));
                }
            }
        }
        assert_eq!(sorted(pixels(&path.0)), sorted(expected));
    }

    /// AngleArc's arc from 0 to 90 degrees on the circle (12,12) r 8 ends at (12,4), truncated.
    #[test]
    fn angle_arc_end_points_truncate_to_pixels() {
        let (path, end): (Buf, Fx) = angle_arc_points(12, 12, 8, 0.0, 90.0).unwrap();
        assert_eq!(path.0.len(), 5, "four steps of 22.5 degrees");
        assert_eq!(pixel_of(end), (12, 4));
        let (_, end2): (Buf, Fx) = angle_arc_points(12, 12, 8, 45.0, -90.0).unwrap();
        assert_eq!(pixel_of(end2), (17, 17));
    }
}
