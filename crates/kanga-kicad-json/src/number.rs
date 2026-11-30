//! nlohmann's floating-point formatting (`nlohmann::detail::to_chars`), ported under
//! nlohmann/json's MIT license (see `grisu.rs` for its notice).

use crate::grisu::grisu2;

/// Decimal exponents from here up to [`MAX_EXP`] are written in fixed notation.
const MIN_EXP: i32 = -4;

/// `std::numeric_limits<double>::digits10`.
const MAX_EXP: i32 = 15;

/// Formats a float as nlohmann's `dump` does: Grisu2's digits (which read back as the same value
/// and are almost always the shortest), a `.0` on whole numbers, fixed notation for decimal exponents from -4 through 15, and
/// otherwise exponential notation with at least two exponent digits (`1e-05`, `1.5e+20`).
/// NaN and infinities are written as `null`.
pub fn format_float(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_owned();
    }

    let mut out = String::new();

    if value.is_sign_negative() {
        out.push('-');
    }

    let value = value.abs();

    if value == 0.0 {
        out.push_str("0.0");
        return out;
    }

    // The value is `digits * 10^exponent`. nlohmann's layout works with the position of the
    // decimal point `n`, so that the value is `0.d1d2...dk * 10^n`.
    let (digits, exponent) = grisu2(value);
    let digits = String::from_utf8_lossy(&digits).into_owned();
    let k = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let n = k + exponent;

    if k <= n && n <= MAX_EXP {
        // digits followed by zeros: "1234000.0"
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
        out.push_str(".0");
    } else if 0 < n && n <= MAX_EXP {
        // "12.34"
        let (int, frac) = digits.split_at(n as usize);
        out.push_str(int);
        out.push('.');
        out.push_str(frac);
    } else if MIN_EXP < n && n <= 0 {
        // "0.001234"
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        // "1.234e+56" or "1e-07"
        let (first, rest) = digits.split_at(1);
        out.push_str(first);

        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }

        let e = n - 1;
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", e.unsigned_abs()));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts() {
        assert_eq!(format_float(0.0), "0.0");
        assert_eq!(format_float(-0.0), "-0.0");
        assert_eq!(format_float(1.0), "1.0");
        assert_eq!(format_float(0.05), "0.05");
        assert_eq!(format_float(123.456), "123.456");
        assert_eq!(format_float(1234567.0), "1234567.0");
        assert_eq!(format_float(0.0001), "0.0001");
        assert_eq!(format_float(0.00001), "1e-05");
        assert_eq!(format_float(1.5e-7), "1.5e-07");
        assert_eq!(format_float(1e14), "100000000000000.0");
        assert_eq!(format_float(1e15), "1e+15");
        assert_eq!(format_float(1e16), "1e+16");
        assert_eq!(format_float(-2.5e100), "-2.5e+100");
        assert_eq!(format_float(f64::NAN), "null");
    }
}
