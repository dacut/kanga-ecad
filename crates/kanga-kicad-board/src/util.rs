//! Helpers shared by the decoders.

use kanga_kicad_sexpr::number::{format_double, format_general};

/// A number as KiCad writes it (`FormatDouble2Str`), so that what is written reads back the same.
pub(crate) fn as_written(value: f64) -> f64 {
    format_double(value).ok().and_then(|text| text.parse().ok()).unwrap_or(value)
}

/// A number as KiCad writes angles and generator settings, with ten significant digits.
pub(crate) fn as_written_g10(value: f64) -> f64 {
    format_general(value, 10).ok().and_then(|text| text.parse().ok()).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding() {
        assert_eq!(as_written(4.123456789012), 4.123456789);
        assert_eq!(as_written(0.00001234567890123), 0.0000123456789012);
        assert_eq!(as_written_g10(0.10000000000002274), 0.1);
        assert!(as_written(f64::NAN).is_nan());
    }
}
