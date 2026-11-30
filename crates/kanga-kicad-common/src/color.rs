//! Colors.

use kanga_kicad_sexpr::{
    Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
};

/// An RGBA color, written `(color r g b a)` with 0–255 components and an alpha from 0 to 1.
///
/// KiCad's "unspecified" color, meaning "use the default", is all zeros
/// ([`UNSPECIFIED`](Self::UNSPECIFIED)). Types with an optional color hold `Option<Color>` and
/// read an all-zero color as `None`, as KiCad does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    /// Red, 0–255.
    pub r: u8,

    /// Green, 0–255.
    pub g: u8,

    /// Blue, 0–255.
    pub b: u8,

    /// Opacity, from 0 (transparent) to 1 (opaque).
    pub a: f64,
}

impl Color {
    /// KiCad's `COLOR4D::UNSPECIFIED`: all components zero.
    pub const UNSPECIFIED: Self = Self::rgba(0, 0, 0, 0.0);

    /// Creates a color.
    pub const fn rgba(r: u8, g: u8, b: u8, a: f64) -> Self {
        Self { r, g, b, a }
    }

    /// Whether this is [`UNSPECIFIED`](Self::UNSPECIFIED).
    pub fn is_unspecified(&self) -> bool {
        *self == Self::UNSPECIFIED
    }

    /// Reads a `(color ...)` child, giving `None` for the unspecified color.
    pub(crate) fn decode_optional(
        d: &ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<Option<Self>, DecodeError> {
        let color: Self = d.decode(ctx)?;
        Ok((!color.is_unspecified()).then_some(color))
    }
}

/// Reads `(color r g b a)`. As in KiCad, alpha is clamped to 0–1.
impl FromSexpr for Color {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "color")?;
        let r = d.next(ctx)?;
        let g = d.next(ctx)?;
        let b = d.next(ctx)?;
        let a = d.next::<f64>(ctx)?.clamp(0.0, 1.0);
        d.finish()?;
        Ok(Self { r, g, b, a })
    }
}

/// Writes `(color r g b a)`.
impl ToSexpr for Color {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        Ok(List::named("color")?
            .with(self.r.to_sexpr(ctx)?)
            .with(self.g.to_sexpr(ctx)?)
            .with(self.b.to_sexpr(ctx)?)
            .with(self.a.to_sexpr(ctx)?)
            .into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    #[test]
    fn round_trip() {
        let value = parse("(color 255 0 12 0.5)").unwrap();
        let color = Color::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(color, Color::rgba(255, 0, 12, 0.5));
        assert_eq!(color.to_sexpr(&CTX).unwrap(), value);
        assert_eq!(Color::UNSPECIFIED.to_sexpr(&CTX).unwrap().to_string(), "(color 0 0 0 0)");
    }

    #[test]
    fn alpha_is_clamped_and_components_checked() {
        let color = Color::from_sexpr(&parse("(color 1 2 3 7)").unwrap(), &CTX).unwrap();
        assert_eq!(color.a, 1.0);
        assert!(Color::from_sexpr(&parse("(color 256 0 0 1)").unwrap(), &CTX).is_err());
        assert!(Color::from_sexpr(&parse("(color 0 0 0)").unwrap(), &CTX).is_err());
        assert!(Color::from_sexpr(&parse("(color 0 0 0 1 2)").unwrap(), &CTX).is_err());
    }

    #[test]
    fn unspecified_is_none() {
        let value = parse("(color 0 0 0 0)").unwrap();
        let d = ListDecoder::new(&value, "color").unwrap();
        assert_eq!(Color::decode_optional(&d, &CTX).unwrap(), None);
    }
}
