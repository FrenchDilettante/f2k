//! The floating-point functions: ceil, floor, fabs and modf, worked on a double's bits, and _ftol,
//! the compiler's conversion of a double to an integer (src/math.s: it takes its value in ST0).
//!
//! As the C runtime reference documents them, and as Windows 2000's capture pins what it leaves
//! open: ceil and floor round toward plus and minus infinity, a result of zero keeping the value's
//! sign (ceil of -0.5 is -0); fabs clears the sign of a number; modf splits a value into its
//! integer part, toward zero, and the fraction `value - part`, which has the value's sign unless
//! it is an exact zero (modf of -2.0 is +0 and -2; of -0.0, -0 and -0). An infinity is its own
//! integer part (its fraction a zero of its sign) and its own ceil and floor. A NaN comes back as
//! itself from each, fabs included (the capture's fabs of -1.#IND is -1.#IND); ceil, floor and modf
//! then set errno to EDOM, the capture's 33, where MSDN documents no error return.
//!
//! The trigonometric and hyperbolic functions (sin, cos, tan, atan, atan2, sinh, cosh, tanh) carry
//! their working in a double-double — a value as a pair of doubles holding about 106 bits — so a
//! result rounds to the same double the capture pins: the angle or the exponent is reduced with
//! pi/2 and ln 2 each split into parts that keep the subtraction's low bits, and the kernels are
//! the usual polynomials evaluated in that precision. An angle beyond about 2^20 reduces only
//! approximately (a double carries no more of pi than that); the capture pins 0 and 1. A NaN
//! argument comes back as itself with errno EDOM, an infinity to sin, cos or tan likewise, and a
//! hyperbolic overflow is an infinity with errno ERANGE, the capture's 34.

use crate::thread::{set_errno, EDOM, ERANGE};

/// A double's sign bit.
const SIGN: u64 = 1 << 63;
/// The fraction's bits, below the exponent.
const FRACTION_BITS: i32 = 52;
/// The exponent's bias.
const BIAS: i32 = 1023;

/// `value`'s integer part, toward zero, with its sign: an infinity, a NaN and a value of 2^52 or
/// more in magnitude are their own.
fn truncate(value: f64) -> f64 {
    let bits = value.to_bits();
    let exponent = ((bits >> FRACTION_BITS) & 0x7FF) as i32 - BIAS;
    if exponent >= FRACTION_BITS {
        return value;
    }
    if exponent < 0 {
        return f64::from_bits(bits & SIGN);
    }
    let fraction = (1u64 << (FRACTION_BITS - exponent)) - 1;
    f64::from_bits(bits & !fraction)
}

/// `magnitude` with the sign of `sign`.
fn with_sign_of(magnitude: f64, sign: f64) -> f64 {
    f64::from_bits(magnitude.to_bits() & !SIGN | sign.to_bits() & SIGN)
}

/// The smallest integer not below `value`.
pub fn ceiling(value: f64) -> f64 {
    let whole = truncate(value);
    if whole < value {
        whole + 1.0
    } else {
        whole
    }
}

/// The largest integer not above `value`.
pub fn floored(value: f64) -> f64 {
    let whole = truncate(value);
    if whole > value {
        whole - 1.0
    } else {
        whole
    }
}

/// `value`'s fraction and integer part: the part with its sign, the fraction the difference (so
/// +0 for a nonzero integer), a zero's own zero, and an infinity's a zero of its sign.
pub fn split(value: f64) -> (f64, f64) {
    let whole = truncate(value);
    let fraction = if value.is_infinite() {
        with_sign_of(0.0, value)
    } else if value == 0.0 {
        value
    } else {
        value - whole
    };
    (fraction, whole)
}

/// The nearest integer, halves away from zero (core's f64 has no round).
fn rounded(value: f64) -> f64 {
    let whole = truncate(value);
    let fraction = value - whole;
    if fraction >= 0.5 {
        whole + 1.0
    } else if fraction <= -0.5 {
        whole - 1.0
    } else {
        whole
    }
}

/// 2^k, by its exponent bits (core's f64 has no powi); exact for a double's exponent range.
fn pow2(k: i32) -> f64 {
    if k > 1023 {
        f64::INFINITY
    } else if k < -1022 {
        0.0
    } else {
        f64::from_bits(((k + 1023) as u64) << FRACTION_BITS)
    }
}

/// The square root, by scaling into [1, 4), a seed and Newton steps (core's f64 has no sqrt).
fn square_root(value: f64) -> f64 {
    if value <= 0.0 {
        return value;
    }
    let mut scale = 0;
    let mut m = value;
    while m >= 4.0 {
        m *= 0.25;
        scale += 1;
    }
    while m < 1.0 {
        m *= 4.0;
        scale -= 1;
    }
    let mut y = 1.0 + (m - 1.0) * 0.5;
    for _ in 0..6 {
        y = 0.5 * (y + m / y);
    }
    y * pow2(scale)
}

/// `value` itself, errno set to EDOM, for a NaN; None for a number.
fn domain_error(value: f64) -> Option<f64> {
    if value.is_nan() {
        set_errno(EDOM);
        Some(value)
    } else {
        None
    }
}

/// ceil.
#[unsafe(export_name = "f2k_export_ceil")]
pub extern "C" fn ceil(value: f64) -> f64 {
    domain_error(value).unwrap_or_else(|| ceiling(value))
}

/// floor.
#[unsafe(export_name = "f2k_export_floor")]
pub extern "C" fn floor(value: f64) -> f64 {
    domain_error(value).unwrap_or_else(|| floored(value))
}

/// fabs: a NaN unchanged, its sign kept.
#[unsafe(export_name = "f2k_export_fabs")]
pub extern "C" fn fabs(value: f64) -> f64 {
    if value.is_nan() {
        return value;
    }
    f64::from_bits(value.to_bits() & !SIGN)
}

/// modf: `value`'s fraction, its integer part stored at `integer`.
///
/// # Safety
///
/// `integer` is a double's storage.
#[unsafe(export_name = "f2k_export_modf")]
pub unsafe extern "C" fn modf(value: f64, integer: *mut f64) -> f64 {
    let (fraction, whole) = match domain_error(value) {
        Some(nan) => (nan, nan),
        None => split(value),
    };
    // SAFETY: the caller's double.
    unsafe { integer.write_unaligned(whole) };
    fraction
}

/// A double-double: `hi` with the correction `lo`, |lo| at most half an ulp of `hi`. The trig
/// kernels evaluate in it, so their result rounds to the double the capture pins.
#[derive(Clone, Copy)]
struct Dd {
    hi: f64,
    lo: f64,
}

/// Knuth's two-sum: `a + b` exactly, as a double-double.
fn two_sum(a: f64, b: f64) -> Dd {
    let sum = a + b;
    let round = sum - a;
    Dd {
        hi: sum,
        lo: (a - (sum - round)) + (b - round),
    }
}

/// `a + b` exactly, for |a| >= |b|.
fn quick_two_sum(a: f64, b: f64) -> Dd {
    let sum = a + b;
    Dd {
        hi: sum,
        lo: b - (sum - a),
    }
}

impl Dd {
    fn new(value: f64) -> Dd {
        Dd { hi: value, lo: 0.0 }
    }

    fn add(self, other: Dd) -> Dd {
        let sum = two_sum(self.hi, other.hi);
        quick_two_sum(sum.hi, sum.lo + self.lo + other.lo)
    }

    fn neg(self) -> Dd {
        Dd {
            hi: -self.hi,
            lo: -self.lo,
        }
    }

    /// The product, exactly to a double-double (Dekker's split; the values here are far from
    /// overflowing it).
    fn mul(self, other: Dd) -> Dd {
        const SPLIT: f64 = 134_217_729.0; // 2^27 + 1
        let product = self.hi * other.hi;
        let a_split = SPLIT * self.hi;
        let a_hi = a_split - (a_split - self.hi);
        let a_lo = self.hi - a_hi;
        let b_split = SPLIT * other.hi;
        let b_hi = b_split - (b_split - other.hi);
        let b_lo = other.hi - b_hi;
        let lo = ((a_hi * b_hi - product) + a_hi * b_lo + a_lo * b_hi)
            + a_lo * b_lo
            + self.hi * other.lo
            + self.lo * other.hi;
        quick_two_sum(product, lo)
    }

    /// The quotient, refined twice past the leading one.
    fn div(self, other: Dd) -> Dd {
        let q1 = self.hi / other.hi;
        let r1 = self.add(other.mul(Dd::new(q1)).neg());
        let q2 = r1.hi / other.hi;
        let r2 = r1.add(other.mul(Dd::new(q2)).neg());
        let q3 = r2.hi / other.hi;
        quick_two_sum(q1 + q2, q3)
    }

    /// Times `factor`, each part (exact for a power of two).
    fn scale(self, factor: f64) -> Dd {
        quick_two_sum(self.hi * factor, self.lo * factor)
    }

    /// Divided by a small integer, each part.
    fn div_int(self, n: i32) -> Dd {
        let n = n as f64;
        quick_two_sum(self.hi / n, self.lo / n)
    }

    /// The nearest double.
    fn round(self) -> f64 {
        self.hi + self.lo
    }
}

/// pi/2, split so a multiple of it subtracts from an angle keeping the low bits: its high, middle
/// and low parts, as their bit patterns.
const PIO2_HI: f64 = f64::from_bits(0x3FF921FB54400000);
const PIO2_MID: f64 = f64::from_bits(0x3DD0B4611A626331);
const PIO2_LO: f64 = f64::from_bits(0x3C91A62633145C07);
/// pi, split the same way into its high and low parts.
const PI_HI: f64 = f64::from_bits(0x400921FB54442D18);
const PI_LO: f64 = f64::from_bits(0x3CA1ACDB23ADC9F8);
/// ln 2, split the same way, and its inverse.
const LN2_HI: f64 = f64::from_bits(0x3FE62E42FEE00000);
const LN2_LO: f64 = f64::from_bits(0x3DEA39EF35793C76);
const INV_LN2: f64 = f64::from_bits(0x3FF71547652B82FE);

/// The sin kernel's polynomial coefficients, in x^2.
const SIN_POLY: [f64; 6] = [
    -0.16666666666666663,
    0.00833333333332249,
    -0.0001984126982985795,
    2.7557313707070068e-06,
    -2.5050760253406863e-08,
    1.58969099521155e-10,
];
/// The cos kernel's polynomial coefficients, in x^2.
const COS_POLY: [f64; 6] = [
    0.0416666666666666,
    -0.001388888888887411,
    2.480158728947673e-05,
    -2.7557314351390663e-07,
    2.087572321298175e-09,
    -1.1359647557788195e-11,
];

/// The polynomial `coeffs[0] + z*(coeffs[1] + ...)`, in double-double.
fn poly(coeffs: &[f64], z: Dd) -> Dd {
    let mut result = Dd::new(coeffs[coeffs.len() - 1]);
    for &c in coeffs[..coeffs.len() - 1].iter().rev() {
        result = Dd::new(c).add(z.mul(result));
    }
    result
}

/// sin over |x| <= pi/4.
fn kernel_sin(x: Dd) -> Dd {
    let z = x.mul(x);
    x.add(x.mul(z).mul(poly(&SIN_POLY, z)))
}

/// cos over |x| <= pi/4.
fn kernel_cos(x: Dd) -> Dd {
    let z = x.mul(x);
    let t = z.scale(0.5).add(z.mul(z).mul(poly(&COS_POLY, z)).neg());
    Dd::new(1.0).add(t.neg())
}

/// `x` as n*(pi/2) + r with |r| <= pi/4, pi/2 in three parts so the subtraction keeps the low
/// bits.
fn reduce_angle(x: f64) -> (i64, Dd) {
    let n = rounded(x / core::f64::consts::FRAC_PI_2);
    let n_pio2 = Dd::new(PIO2_HI)
        .mul(Dd::new(n))
        .add(Dd::new(PIO2_MID).mul(Dd::new(n)))
        .add(Dd::new(PIO2_LO).mul(Dd::new(n)));
    (n as i64, Dd::new(x).add(n_pio2.neg()))
}

/// sin of `x`, quadrant signs applied.
fn quadrant_sin(x: f64) -> Dd {
    let (n, r) = reduce_angle(x);
    match n.rem_euclid(4) {
        0 => kernel_sin(r),
        1 => kernel_cos(r),
        2 => kernel_sin(r).neg(),
        _ => kernel_cos(r).neg(),
    }
}

/// cos of `x`, quadrant signs applied.
fn quadrant_cos(x: f64) -> Dd {
    let (n, r) = reduce_angle(x);
    match n.rem_euclid(4) {
        0 => kernel_cos(r),
        1 => kernel_sin(r).neg(),
        2 => kernel_cos(r).neg(),
        _ => kernel_sin(r),
    }
}

/// e^value for a finite value: k = round(value/ln 2), then the series over value - k*ln 2, ln 2
/// in two parts, scaled back by 2^k.
fn exp_dd(value: f64) -> Dd {
    let k = floored(INV_LN2 * value + if value > 0.0 { 0.5 } else { -0.5 });
    let k_ln2 = Dd::new(LN2_HI)
        .mul(Dd::new(k))
        .add(Dd::new(LN2_LO).mul(Dd::new(k)));
    let r = Dd::new(value).add(k_ln2.neg());
    let mut sum = Dd::new(1.0);
    let mut term = Dd::new(1.0);
    let mut n = 1;
    loop {
        term = term.mul(r).div_int(n);
        sum = sum.add(term);
        if term.hi.abs() < 1e-20 {
            break;
        }
        n += 1;
    }
    sum.scale(pow2(k as i32))
}

/// The atan series x - x^3/3 + x^5/5 - ..., for |x| <= 1/16.
fn atan_series(x: Dd) -> Dd {
    let z = x.mul(x);
    let mut sum = x;
    let mut term = x;
    let mut n = 1;
    loop {
        term = term.mul(z).neg();
        sum = sum.add(term.div_int(2 * n + 1));
        if term.hi.abs() < 1e-22 {
            break;
        }
        n += 1;
    }
    sum
}

/// atan of a value in [0, 1]: the half-angle identity tan(a/2) = t/(1 + sqrt(1 + t^2)) until the
/// argument is small enough for the series, then the angle back up (each doubling exact).
fn atan_pos(a: f64) -> Dd {
    let mut x = Dd::new(a);
    let mut halves = 0;
    while x.hi > 0.0625 {
        let root = square_root(1.0 + x.hi * x.hi);
        x = x.div(Dd::new(1.0).add(Dd::new(root)));
        halves += 1;
    }
    let mut result = atan_series(x);
    while halves > 0 {
        result = result.scale(2.0);
        halves -= 1;
    }
    result
}

/// atan of any finite value, in double-double.
fn atan_dd(x: f64) -> Dd {
    let negative = x.is_sign_negative();
    let a = x.abs();
    let result = if a > 1.0 {
        // pi/2 as half of pi's double-double (the halving is exact).
        Dd::new(PI_HI)
            .add(Dd::new(PI_LO))
            .scale(0.5)
            .add(atan_pos(1.0 / a).neg())
    } else {
        atan_pos(a)
    };
    if negative {
        result.neg()
    } else {
        result
    }
}

/// sin.
#[unsafe(export_name = "f2k_export_sin")]
pub extern "C" fn sin(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() {
        set_errno(EDOM);
        return f64::NAN;
    }
    if value == 0.0 {
        return value;
    }
    quadrant_sin(value).round()
}

/// cos.
#[unsafe(export_name = "f2k_export_cos")]
pub extern "C" fn cos(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() {
        set_errno(EDOM);
        return f64::NAN;
    }
    if value == 0.0 {
        return 1.0;
    }
    quadrant_cos(value).round()
}

/// tan.
#[unsafe(export_name = "f2k_export_tan")]
pub extern "C" fn tan(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() {
        set_errno(EDOM);
        return f64::NAN;
    }
    if value == 0.0 {
        return value;
    }
    quadrant_sin(value).div(quadrant_cos(value)).round()
}

/// atan.
#[unsafe(export_name = "f2k_export_atan")]
pub extern "C" fn atan(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    atan_dd(value).round()
}

/// atan2: the angle of the point (x, y), with the zero and infinity cases by their signs.
#[unsafe(export_name = "f2k_export_atan2")]
pub extern "C" fn atan2(y: f64, x: f64) -> f64 {
    if y.is_nan() || x.is_nan() {
        set_errno(EDOM);
        return f64::NAN;
    }
    if x == 0.0 {
        if y == 0.0 {
            return if x.is_sign_negative() {
                with_sign_of(core::f64::consts::PI, y)
            } else {
                y
            };
        }
        return with_sign_of(core::f64::consts::FRAC_PI_2, y);
    }
    let base = atan_dd(y / x);
    if x > 0.0 {
        base.round()
    } else if y.is_sign_negative() {
        base.add(Dd::new(PI_HI).add(Dd::new(PI_LO)).neg()).round()
    } else {
        base.add(Dd::new(PI_HI).add(Dd::new(PI_LO))).round()
    }
}

/// sinh.
#[unsafe(export_name = "f2k_export_sinh")]
pub extern "C" fn sinh(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() {
        return value;
    }
    if value.abs() > 710.0 {
        set_errno(ERANGE);
        return value.signum() * f64::INFINITY;
    }
    let e = exp_dd(value);
    if !e.hi.is_finite() {
        set_errno(ERANGE);
        return value.signum() * f64::INFINITY;
    }
    let result = e.add(exp_dd(-value).neg()).scale(0.5).round();
    if result.is_infinite() {
        set_errno(ERANGE);
    }
    result
}

/// cosh.
#[unsafe(export_name = "f2k_export_cosh")]
pub extern "C" fn cosh(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() {
        return f64::INFINITY;
    }
    if value.abs() > 710.0 {
        set_errno(ERANGE);
        return f64::INFINITY;
    }
    let e = exp_dd(value);
    if !e.hi.is_finite() {
        set_errno(ERANGE);
        return f64::INFINITY;
    }
    let result = e.add(exp_dd(-value)).scale(0.5).round();
    if result.is_infinite() {
        set_errno(ERANGE);
    }
    result
}

/// tanh: (e^x - e^-x)/(e^x + e^-x), which stays finite as the exponentials grow.
#[unsafe(export_name = "f2k_export_tanh")]
pub extern "C" fn tanh(value: f64) -> f64 {
    if let Some(nan) = domain_error(value) {
        return nan;
    }
    if value.is_infinite() || value.abs() >= 20.0 {
        return value.signum();
    }
    if value == 0.0 {
        return value;
    }
    let e = exp_dd(value);
    let em = exp_dd(-value);
    e.add(em.neg()).div(e.add(em)).round()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::errno;

    /// A double's bits, for comparisons that see the sign of a zero and a NaN's payload.
    fn bits(value: f64) -> u64 {
        value.to_bits()
    }

    /// ceil and floor over halves, signed zeros, values past 2^52 and the infinities; a NaN comes
    /// back as itself, errno EDOM.
    #[test]
    fn ceil_and_floor_round_outward_and_inward() {
        let huge = 4_503_599_627_370_495.5;
        for (value, up, down) in [
            (2.5, 3.0, 2.0),
            (-2.5, -2.0, -3.0),
            (2.0, 2.0, 2.0),
            (-2.0, -2.0, -2.0),
            (0.5, 1.0, 0.0),
            (-0.5, -0.0, -1.0),
            (0.2, 1.0, 0.0),
            (-0.2, -0.0, -1.0),
            (0.0, 0.0, 0.0),
            (-0.0, -0.0, -0.0),
            (huge, huge + 0.5, huge - 0.5),
            (-huge, -huge + 0.5, -huge - 0.5),
            (1e300, 1e300, 1e300),
            (-1e-300, -0.0, -1.0),
            (f64::INFINITY, f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
        ] {
            assert_eq!(bits(ceil(value)), bits(up), "ceil({value})");
            assert_eq!(bits(floor(value)), bits(down), "floor({value})");
        }
        for nan in [
            f64::from_bits(0x7FF8_0000_0000_0000),
            f64::from_bits(0xFFF8 << 48),
        ] {
            set_errno(0);
            assert_eq!(bits(ceil(nan)), bits(nan));
            assert_eq!(errno(), EDOM);
            set_errno(0);
            assert_eq!(bits(floor(nan)), bits(nan));
            assert_eq!(errno(), EDOM);
            assert_eq!(bits(fabs(nan)), bits(nan));
        }
        assert_eq!(bits(fabs(-0.0)), 0);
        assert_eq!(fabs(-2.5), 2.5);
        assert_eq!(fabs(f64::NEG_INFINITY), f64::INFINITY);
    }

    /// modf's integer part keeps the value's sign, its fraction too unless it is an exact zero; an
    /// infinity is its own integer part.
    #[test]
    fn modf_splits_with_the_sign() {
        for (value, fraction, whole) in [
            (3.75, 0.75, 3.0),
            (-3.75, -0.75, -3.0),
            (0.5, 0.5, 0.0),
            (-0.5, -0.5, -0.0),
            (7.0, 0.0, 7.0),
            (-2.0, 0.0, -2.0),
            (-0.0, -0.0, -0.0),
            (1e300, 0.0, 1e300),
            (f64::INFINITY, 0.0, f64::INFINITY),
            (f64::NEG_INFINITY, -0.0, f64::NEG_INFINITY),
        ] {
            let mut integer = 42.0;
            // SAFETY: a double's storage.
            let got = unsafe { modf(value, &mut integer) };
            assert_eq!(
                (bits(got), bits(integer)),
                (bits(fraction), bits(whole)),
                "{value}"
            );
        }
        let nan = f64::from_bits(0x7FF8_0000_0000_0000);
        let mut integer = 0.0;
        set_errno(0);
        // SAFETY: as above.
        let got = unsafe { modf(nan, &mut integer) };
        assert_eq!(errno(), EDOM);
        assert_eq!((bits(got), bits(integer)), (bits(nan), bits(nan)));
    }

    /// The trig block's pinned results, as their exact bits: sin, cos, tan, atan, atan2, sinh,
    /// cosh and tanh over 0 and 1 (and atan2 over (0, -1)), errno untouched.
    #[test]
    fn trig_matches_the_captured_bits() {
        set_errno(0);
        assert_eq!(bits(sin(0.0)), 0x0000_0000_0000_0000);
        assert_eq!(bits(sin(1.0)), 0x3FEA_ED54_8F09_0CEE);
        assert_eq!(bits(cos(0.0)), 0x3FF0_0000_0000_0000);
        assert_eq!(bits(cos(1.0)), 0x3FE1_4A28_0FB5_068C);
        assert_eq!(bits(tan(1.0)), 0x3FF8_EB24_5CBE_E3A6);
        assert_eq!(bits(atan(1.0)), 0x3FE9_21FB_5444_2D18);
        assert_eq!(bits(atan2(1.0, 1.0)), 0x3FE9_21FB_5444_2D18);
        assert_eq!(bits(atan2(0.0, -1.0)), 0x4009_21FB_5444_2D18);
        assert_eq!(bits(sinh(1.0)), 0x3FF2_CD9F_C44E_B982);
        assert_eq!(bits(cosh(1.0)), 0x3FF8_B075_51D9_F550);
        assert_eq!(bits(tanh(1.0)), 0x3FE8_5EFA_B514_F394);
        assert_eq!(errno(), 0);
    }

    /// The trig functions' symmetry and identities: the odd ones flip with the argument's sign,
    /// cos is even, sin^2 + cos^2 = 1, atan2(1, 1) = atan(1) = pi/4, cosh^2 - sinh^2 = 1 and
    /// tanh = sinh/cosh.
    #[test]
    fn trig_symmetry_and_identities() {
        assert_eq!(bits(sin(-1.0)), bits(-sin(1.0)));
        assert_eq!(bits(cos(-1.0)), bits(cos(1.0)));
        assert_eq!(bits(tan(-1.0)), bits(-tan(1.0)));
        assert_eq!(bits(atan(-1.0)), bits(-atan(1.0)));
        assert_eq!(bits(atan2(-1.0, 1.0)), bits(-atan2(1.0, 1.0)));
        assert_eq!(bits(sinh(-1.0)), bits(-sinh(1.0)));
        assert_eq!(bits(cosh(-1.0)), bits(cosh(1.0)));
        assert_eq!(bits(tanh(-1.0)), bits(-tanh(1.0)));
        assert_eq!(bits(sin(-0.0)), 0x8000_0000_0000_0000);
        assert_eq!(bits(tan(-0.0)), 0x8000_0000_0000_0000);
        assert!((sin(1.0) * sin(1.0) + cos(1.0) * cos(1.0) - 1.0).abs() < 1e-15);
        assert!((cosh(1.0) * cosh(1.0) - sinh(1.0) * sinh(1.0) - 1.0).abs() < 1e-15);
        assert!((tanh(1.0) - sinh(1.0) / cosh(1.0)).abs() < 1e-16);
        assert_eq!(atan(1.0), core::f64::consts::FRAC_PI_4);
        assert!((atan(2.0) - (core::f64::consts::FRAC_PI_2 - atan(0.5))).abs() < 1e-15);
        // atan(sqrt(2) - 1) is pi/8 to within an ulp (the correctly rounded value is one ulp
        // above the rounded constant).
        assert!(
            (atan(core::f64::consts::SQRT_2 - 1.0) - core::f64::consts::FRAC_PI_8).abs() < 2e-16
        );
        assert_eq!(sinh(0.0), 0.0);
        assert_eq!(cosh(0.0), 1.0);
        assert_eq!(tanh(0.0), 0.0);
        assert_eq!(tanh(f64::INFINITY), 1.0);
        assert_eq!(tanh(f64::NEG_INFINITY), -1.0);
        assert_eq!(sinh(f64::INFINITY), f64::INFINITY);
        assert_eq!(cosh(f64::NEG_INFINITY), f64::INFINITY);
        assert_eq!(atan(f64::INFINITY), core::f64::consts::FRAC_PI_2);
    }

    /// A NaN argument comes back as itself with errno EDOM; an infinity to sin, cos or tan the
    /// same; the hyperbolic functions take their infinities through.
    #[test]
    fn trig_domain_errors() {
        let nan = f64::from_bits(0x7FF8_0000_0000_0000);
        for value in [nan, f64::INFINITY, f64::NEG_INFINITY] {
            set_errno(0);
            assert!(sin(value).is_nan(), "sin({value})");
            assert_eq!(errno(), EDOM);
            set_errno(0);
            assert!(cos(value).is_nan(), "cos({value})");
            assert_eq!(errno(), EDOM);
            set_errno(0);
            assert!(tan(value).is_nan(), "tan({value})");
            assert_eq!(errno(), EDOM);
        }
        set_errno(0);
        assert!(atan(nan).is_nan());
        assert_eq!(errno(), EDOM);
        set_errno(0);
        assert!(atan2(nan, 1.0).is_nan());
        assert_eq!(errno(), EDOM);
        set_errno(0);
        assert!(sinh(nan).is_nan());
        assert_eq!(errno(), EDOM);
        set_errno(0);
        assert!(tanh(nan).is_nan());
        assert_eq!(errno(), EDOM);
        assert_eq!(sinh(f64::INFINITY), f64::INFINITY);
        assert_eq!(sinh(f64::NEG_INFINITY), f64::NEG_INFINITY);
        assert_eq!(cosh(f64::INFINITY), f64::INFINITY);
        // An overflow is an infinity with errno ERANGE.
        set_errno(0);
        assert_eq!(sinh(711.0), f64::INFINITY);
        assert_eq!(errno(), ERANGE);
        set_errno(0);
        assert_eq!(cosh(-711.0), f64::INFINITY);
        assert_eq!(errno(), ERANGE);
    }
}
