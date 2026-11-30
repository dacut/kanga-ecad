//! Number formatting and unit conversion matching KiCad's.
//!
//! KiCad writes floating-point values with `{fmt}`'s `{:.10g}` (ten significant digits, trailing
//! zeros removed), switching to fixed-point notation for very small magnitudes so that they are
//! not written in exponential form. Lengths are stored internally as integers ("internal units",
//! e.g. nanometers on boards) and written in millimeters.
//!
//! These functions are checked against reference output generated with the `{fmt}` library KiCad
//! uses (see `tests/data/gen_number_vectors.cpp`).

use crate::BuildError;

/// The magnitude board lengths are clamped to when read, in internal units (KiCad's `INT_LIMIT`
/// in the board parser).
pub const BOARD_UNITS_LIMIT: f64 = (i32::MAX - 10) as f64;

/// The magnitude schematic and symbol-library lengths are clamped to when read, in internal
/// units (`INT_MAX * 0.7071` in KiCad's schematic parser).
// KiCad uses the literal 0.7071, not 1/√2; the exact value matters for matching its clamping.
#[allow(clippy::approx_constant)]
pub const SCHEMATIC_UNITS_LIMIT: f64 = i32::MAX as f64 * 0.7071;

/// The most significant digits an `f64`'s exact decimal expansion can have. Asking `%g` for more
/// only adds zeros, which it then removes, so precision is limited to this (Rust's formatter would
/// panic past 65,535).
const MAX_SIGNIFICANT_DIGITS: usize = 767;

/// Reads a number as KiCad's `DSNLEXER::parseDouble` does (with `fast_float`), for text that has
/// already been recognized as a number: `None` if it starts with `+` (which `fast_float` accepts
/// only when asked to, and KiCad does not ask) or is out of range.
pub(crate) fn parse_double(text: &str) -> Option<f64> {
    if text.starts_with('+') {
        return None;
    }

    parse_in_range(text)
}

/// Reads a number, or `None` if it is out of range for an `f64`: if it overflows to infinity, or
/// if nonzero digits underflow to zero.
pub(crate) fn parse_in_range(text: &str) -> Option<f64> {
    let value: f64 = text.parse().ok()?;
    let mantissa = text.split(['e', 'E']).next().unwrap_or(text);
    let underflow = value == 0.0 && mantissa.bytes().any(|b| matches!(b, b'1'..=b'9'));
    (value.is_finite() && !underflow).then_some(value)
}

/// Formats a floating-point value as KiCad's `FormatDouble2Str` does.
///
/// This is used for unitless values and angles. Values with a magnitude of at most `1e-4` are
/// written in fixed-point with up to 16 decimal places; everything else with ten significant
/// digits, in exponential form only for magnitudes of `1e10` and above.
///
/// Fails if `value` is NaN or infinite, since those cannot be written as numbers.
pub fn format_double(value: f64) -> Result<String, BuildError> {
    format_scaled(value, 16)
}

/// Formats a value as `{fmt}`'s (and C's) `{:.{precision}g}` does: `precision` significant
/// digits, trailing zeros removed, exponential notation for exponents below -4 or at least
/// `precision`.
///
/// KiCad writes most angles with `{:.10g}` and some (symbol-library field angles) with `{:g}`,
/// which is precision 6. Fails if `value` is NaN or infinite, or `precision` is zero. Precision
/// past what an `f64` can show (767 digits) gives the same result as 767.
pub fn format_general(value: f64, precision: usize) -> Result<String, BuildError> {
    let precision = precision.min(MAX_SIGNIFICANT_DIGITS);
    let formatted =
        if value.is_finite() && precision > 0 { general(value, precision) } else { None };
    formatted.ok_or_else(|| BuildError::InvalidNumber(value.to_string()))
}

/// Formats a length or other scaled integer as KiCad's `EDA_UNIT_UTILS::FormatInternalUnits`
/// does: `value / iu_per_unit`, with up to 10 decimal places for magnitudes of at most `1e-4`.
///
/// `iu_per_unit` is the scale for the kind of value, e.g. `1e6` for board lengths in millimeters
/// (nanometers per millimeter) or `1e4` for schematic lengths.
///
/// Fails if the result is NaN or infinite (for example, if `iu_per_unit` is zero).
pub fn format_internal_units(value: i32, iu_per_unit: f64) -> Result<String, BuildError> {
    format_scaled(f64::from(value) / iu_per_unit, 10)
}

/// The shared logic of KiCad's formatters, which differ only in how many decimal places they
/// allow for magnitudes of at most `1e-4`.
fn format_scaled(value: f64, small_decimals: usize) -> Result<String, BuildError> {
    let formatted = if !value.is_finite() {
        None
    } else if value != 0.0 && value.abs() <= 0.0001 {
        Some(fixed_trimmed(value, small_decimals))
    } else {
        general(value, 10)
    };

    formatted.ok_or_else(|| BuildError::InvalidNumber(value.to_string()))
}

/// Converts a value read from a file (e.g. millimeters) to internal units as KiCad's parsers do:
/// scale by `iu_per_unit`, clamp to ±`limit` (such as [`BOARD_UNITS_LIMIT`] or
/// [`SCHEMATIC_UNITS_LIMIT`]; pass `f64::INFINITY` for no clamp), and round half away from zero,
/// saturating at the limits of `i32`. NaN converts to 0, as does every value if `limit` is NaN.
pub fn to_internal_units(value: f64, iu_per_unit: f64, limit: f64) -> i32 {
    let scaled = value * iu_per_unit;
    let limit = limit.abs();

    if scaled.is_nan() || limit.is_nan() {
        0
    } else {
        // `as` saturates out-of-range values at i32::MIN / i32::MAX, as KiROUND does.
        scaled.clamp(-limit, limit).round() as i32
    }
}

/// `{:.{decimals}f}` with trailing zeros, then a trailing decimal point, removed.
fn fixed_trimmed(value: f64, decimals: usize) -> String {
    let mut s = format!("{value:.decimals$}");
    trim_fraction(&mut s);
    s
}

/// `{fmt}`'s (and C's) `{:.{precision}g}` for finite values. Returns `None` only if Rust's
/// exponential formatting is not shaped as expected, which does not happen for finite values.
fn general(value: f64, precision: usize) -> Option<String> {
    if value == 0.0 {
        return Some(if value.is_sign_negative() { "-0".into() } else { "0".into() });
    }

    // The decimal exponent after rounding to `precision` significant digits decides between
    // fixed and exponential notation.
    let sci = format!("{value:.*e}", precision.saturating_sub(1));
    let (mantissa, exp) = sci.split_once('e')?;
    let exp: i32 = exp.parse().ok()?;
    let precision = i32::try_from(precision).ok()?;

    if exp < -4 || exp >= precision {
        let mut mantissa = mantissa.to_owned();
        trim_fraction(&mut mantissa);
        let sign = if exp < 0 { '-' } else { '+' };
        Some(format!("{mantissa}e{sign}{:02}", exp.unsigned_abs()))
    } else {
        let decimals = usize::try_from(precision - 1 - exp).ok()?;
        Some(fixed_trimmed(value, decimals))
    }
}

/// Removes trailing zeros after a decimal point, then the point itself if nothing follows it.
fn trim_fraction(s: &mut String) {
    if s.contains('.') {
        let len = s.trim_end_matches('0').trim_end_matches('.').len();
        s.truncate(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_precision() {
        // As C's `%.Ng`: past the exact expansion, more precision changes nothing.
        assert_eq!(format_general(0.1, 70_000).unwrap(), format_general(0.1, 767).unwrap());
        assert!(
            format_general(0.1, 70_000)
                .unwrap()
                .starts_with("0.1000000000000000055511151231257827")
        );
        assert_eq!(format_general(1e-3, 65_534).unwrap(), format_general(1e-3, 767).unwrap());
        assert_eq!(
            format_general(5e-324, usize::MAX).unwrap().len(),
            "4.".len() + 750 + "e-324".len()
        );
        assert_eq!(format_general(123.0, usize::MAX).unwrap(), "123");
    }

    #[test]
    fn out_of_range_numbers() {
        assert_eq!(parse_double("1.27"), Some(1.27));
        assert_eq!(parse_double("-0"), Some(-0.0));
        assert_eq!(parse_double("0e999"), Some(0.0));
        assert_eq!(parse_double("000.000e-999"), Some(0.0));
        assert_eq!(parse_double("1e-320"), Some(1e-320));
        assert_eq!(parse_double("1e999"), None);
        assert_eq!(parse_double("-1e999"), None);
        assert_eq!(parse_double("1e-999"), None);
        assert_eq!(parse_double("0.0001e-999"), None);

        // KiCad's `fast_float` is not asked to allow a leading `+`.
        assert_eq!(parse_double("+1.5"), None);
        assert_eq!(parse_in_range("+1.5"), Some(1.5));
    }

    #[test]
    fn doubles() {
        assert_eq!(format_double(0.0).unwrap(), "0");
        assert_eq!(format_double(-0.0).unwrap(), "-0");
        assert_eq!(format_double(1.27).unwrap(), "1.27");
        assert_eq!(format_double(-90.0).unwrap(), "-90");
        assert_eq!(format_double(0.1 + 0.2).unwrap(), "0.3");
        assert_eq!(format_double(1e-4).unwrap(), "0.0001");
        assert_eq!(format_double(2.5e-5).unwrap(), "0.000025");
        assert_eq!(format_double(1e-20).unwrap(), "0");
        assert_eq!(format_double(-1e-20).unwrap(), "-0");
        assert_eq!(format_double(123456789.0123).unwrap(), "123456789");
        assert_eq!(format_double(9999999999.4).unwrap(), "9999999999");
        assert_eq!(format_double(9999999999.5).unwrap(), "1e+10");
        assert_eq!(format_double(1.5e15).unwrap(), "1.5e+15");
        assert_eq!(format_double(f64::MAX).unwrap(), "1.797693135e+308");
    }

    #[test]
    fn non_finite_is_an_error() {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(format_double(v), Err(BuildError::InvalidNumber(_))), "{v}");
        }

        assert!(format_internal_units(1, 0.0).is_err());
        assert!(format_internal_units(0, 0.0).is_err());
    }

    #[test]
    fn internal_units() {
        assert_eq!(format_internal_units(1_270_000, 1e6).unwrap(), "1.27");
        assert_eq!(format_internal_units(-25_400, 1e4).unwrap(), "-2.54");
        assert_eq!(format_internal_units(1, 1e6).unwrap(), "0.000001");
        assert_eq!(format_internal_units(0, 1e6).unwrap(), "0");
    }

    #[test]
    fn to_internal() {
        let board = |v| to_internal_units(v, 1e6, BOARD_UNITS_LIMIT);
        assert_eq!(board(1.27), 1_270_000);
        assert_eq!(board(0.0000005), 1);
        assert_eq!(board(-0.0000005), -1);
        assert_eq!(board(1e300), i32::MAX - 10);
        assert_eq!(board(-1e300), -(i32::MAX - 10));
        assert_eq!(board(f64::NAN), 0);

        let schematic = |v| to_internal_units(v, 1e4, SCHEMATIC_UNITS_LIMIT);
        assert_eq!(schematic(-2.54), -25_400);
        assert_eq!(schematic(1e300), 1_518_485_687);

        let unclamped = |v| to_internal_units(v, 1e4, f64::INFINITY);
        assert_eq!(unclamped(1e300), i32::MAX);
        assert_eq!(unclamped(-1e300), i32::MIN);
    }

    #[test]
    fn general_format() {
        assert_eq!(format_general(90.0, 6).unwrap(), "90");
        assert_eq!(format_general(12.3456789, 6).unwrap(), "12.3457");
        assert_eq!(format_general(1e-5, 6).unwrap(), "1e-05");
        assert_eq!(format_general(1234567.0, 6).unwrap(), "1.23457e+06");
        assert_eq!(format_general(-0.0, 10).unwrap(), "-0");
        assert!(format_general(1.0, 0).is_err());
        assert!(format_general(f64::NAN, 6).is_err());
    }
}
