//! Line strokes.

use {
    crate::{
        Color, Coord, SchCoord,
        util::{pair, symbol},
    },
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
        number::to_internal_units,
    },
};

/// A line style.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LineStyle {
    /// Whatever the item's default is. `default`.
    #[default]
    Default,

    /// `solid`.
    Solid,

    /// `dash`.
    Dash,

    /// `dot`.
    Dot,

    /// `dash_dot`.
    DashDot,

    /// `dash_dot_dot`.
    DashDotDot,
}

impl LineStyle {
    /// All styles.
    pub const ALL: [Self; 6] =
        [Self::Default, Self::Solid, Self::Dash, Self::Dot, Self::DashDot, Self::DashDotDot];

    /// The style's keyword.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Solid => "solid",
            Self::Dash => "dash",
            Self::Dot => "dot",
            Self::DashDot => "dash_dot",
            Self::DashDotDot => "dash_dot_dot",
        }
    }

    /// The style named `keyword`.
    pub fn from_keyword(keyword: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.keyword() == keyword)
    }
}

impl FromSexpr for LineStyle {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        value.as_symbol().and_then(Self::from_keyword).ok_or_else(|| {
            DecodeError::expected("solid, dash, dash_dot, dash_dot_dot, dot or default", value)
        })
    }
}

impl ToSexpr for LineStyle {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        symbol(self.keyword())
    }
}

/// How a line is drawn: `(stroke (width 0.1524) (type dash) (color 255 0 0 1))`.
///
/// The width is in schematic units ([`SchCoord`]) unless another length type is given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stroke<C = SchCoord> {
    /// The line width; zero means the item's default width.
    pub width: C,

    /// The line style.
    pub style: LineStyle,

    /// The color, or `None` for the item's default.
    pub color: Option<Color>,
}

impl<C: Coord> Stroke<C> {
    /// Reads `(stroke ...)` onto `self`: properties in the list replace those in `self`, and
    /// missing ones are kept. KiCad starts from different values depending on the owner (for
    /// example, symbol shapes start from a 6 mil width).
    pub fn update_from(&mut self, value: &Value, ctx: &Context) -> Result<(), DecodeError> {
        let mut d = ListDecoder::new(value, "stroke")?;
        let stroke = self;

        for child in d.children() {
            let child = child?;

            match child.head() {
                // Unlike other lengths, stroke widths are rounded but not clamped.
                "width" => {
                    let mm: f64 = child.single(ctx)?;
                    stroke.width = C::from_iu(to_internal_units(mm, C::IU_PER_MM, f64::INFINITY));
                }
                "type" => stroke.style = child.single(ctx)?,
                "color" => stroke.color = Color::decode_optional(&child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }
}

/// Reads a stroke as KiCad's `STROKE_PARAMS_PARSER` does. Properties that are missing keep their
/// [`Default`] values.
impl<C: Coord> FromSexpr for Stroke<C> {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut stroke = Self::default();
        stroke.update_from(value, ctx)?;
        Ok(stroke)
    }
}

/// Writes a stroke as KiCad's `STROKE_PARAMS::Format` does; the color is omitted when `None`.
impl<C: Coord> ToSexpr for Stroke<C> {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("stroke")?.with(pair("width", &self.width, ctx)?).with(pair(
            "type",
            &self.style,
            ctx,
        )?);

        if let Some(color) = &self.color {
            list.push(color.to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<Stroke, DecodeError> {
        Stroke::from_sexpr(&parse(src).unwrap(), &CTX)
    }

    #[test]
    fn round_trip() {
        for src in [
            "(stroke (width 0) (type default))",
            "(stroke (width 0.1524) (type dash_dot_dot) (color 255 0 0 1))",
        ] {
            let value = parse(src).unwrap();
            let stroke: Stroke = Stroke::from_sexpr(&value, &CTX).unwrap();
            assert_eq!(stroke.to_sexpr(&CTX).unwrap(), value, "{src}");
        }
    }

    #[test]
    fn defaults_and_normalization() {
        let stroke = decode("(stroke (color 0 0 0 0) (type solid))").unwrap();
        assert_eq!(stroke, Stroke { style: LineStyle::Solid, ..Stroke::default() });
        assert_eq!(stroke.to_sexpr(&CTX).unwrap().to_string(), "(stroke (width 0) (type solid))");
        assert_eq!(decode("(stroke)").unwrap(), Stroke::default());
        assert_eq!(decode("(stroke (width 1e300))").unwrap().width, SchCoord(i32::MAX));
    }

    #[test]
    fn board_units() {
        let value = parse("(stroke (width 0.000001) (type solid))").unwrap();
        let stroke = Stroke::<crate::PcbCoord>::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(stroke.width, crate::PcbCoord(1));
        assert_eq!(stroke.to_sexpr(&CTX).unwrap(), value);

        // Widths are not clamped to the board limit, only to `i32`.
        let wide =
            Stroke::<crate::PcbCoord>::from_sexpr(&parse("(stroke (width 1e300))").unwrap(), &CTX);
        assert_eq!(wide.unwrap().width, crate::PcbCoord(i32::MAX));
    }

    #[test]
    fn errors() {
        assert!(decode("(stroke (type wavy))").is_err());
        assert!(decode("(stroke (width))").is_err());
        assert!(decode("(stroke (bogus 1))").is_err());
        assert!(decode("(stroke solid)").is_err());
    }
}
