//! Angles.

use kanga_kicad_sexpr::{
    Atom, Context, DecodeError, EncodeError, FromSexpr, ToSexpr, Value, number::format_general,
};

/// An angle in degrees, as KiCad stores them (`EDA_ANGLE`).
///
/// Angles are kept as read; KiCad does not normalize them when loading.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Angle(pub f64);

impl Angle {
    /// Zero degrees.
    pub const ZERO: Self = Self(0.0);

    /// The angle in degrees.
    pub const fn degrees(self) -> f64 {
        self.0
    }

    /// Formats the angle with `precision` significant digits.
    pub(crate) fn encode_with_precision(&self, precision: usize) -> Result<Value, EncodeError> {
        Ok(Atom::number(format_general(self.0, precision)?)?.into())
    }
}

/// Reads a number of degrees.
impl FromSexpr for Angle {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        f64::from_sexpr(value, ctx).map(Self)
    }
}

/// Writes degrees with ten significant digits, as KiCad's `FormatAngle` does.
impl ToSexpr for Angle {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        self.encode_with_precision(10)
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    #[test]
    fn round_trip() {
        let ctx = Context::new(0);
        let angle = Angle::from_sexpr(&parse("90").unwrap(), &ctx).unwrap();
        assert_eq!(angle, Angle(90.0));
        assert_eq!(angle.to_sexpr(&ctx).unwrap().to_string(), "90");
        assert_eq!(Angle(1.0 / 3.0).to_sexpr(&ctx).unwrap().to_string(), "0.3333333333");
        assert_eq!(Angle(1e-5).to_sexpr(&ctx).unwrap().to_string(), "1e-05");
        assert_eq!(Angle(1.0 / 3.0).encode_with_precision(6).unwrap().to_string(), "0.333333");
        assert!(Angle(f64::NAN).to_sexpr(&ctx).is_err());
    }
}
