//! Shape fills.

use {
    crate::{
        Color,
        util::{pair, symbol},
    },
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
    },
};

/// How a closed shape is filled.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FillType {
    /// Not filled. `none`.
    #[default]
    None,

    /// Filled with the outline color. `outline`.
    Outline,

    /// Filled with the symbol body background color. `background`.
    Background,

    /// Filled with the fill's own color. `color`.
    Color,

    /// Hatched with the fill's color. `hatch`.
    Hatch,

    /// Hatched in the other direction. `reverse_hatch`.
    ReverseHatch,

    /// Cross-hatched. `cross_hatch`.
    CrossHatch,
}

impl FillType {
    /// All fill types.
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Outline,
        Self::Background,
        Self::Color,
        Self::Hatch,
        Self::ReverseHatch,
        Self::CrossHatch,
    ];

    /// The fill type's keyword.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Outline => "outline",
            Self::Background => "background",
            Self::Color => "color",
            Self::Hatch => "hatch",
            Self::ReverseHatch => "reverse_hatch",
            Self::CrossHatch => "cross_hatch",
        }
    }

    /// The fill type named `keyword`.
    pub fn from_keyword(keyword: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|fill| fill.keyword() == keyword)
    }

    /// Whether the fill draws with [`Fill::color`], which is only written for these types.
    pub const fn uses_color(self) -> bool {
        matches!(self, Self::Color | Self::Hatch | Self::ReverseHatch | Self::CrossHatch)
    }
}

impl FromSexpr for FillType {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        value.as_symbol().and_then(Self::from_keyword).ok_or_else(|| {
            DecodeError::expected(
                "none, outline, hatch, reverse_hatch, cross_hatch, color or background",
                value,
            )
        })
    }
}

impl ToSexpr for FillType {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        symbol(self.keyword())
    }
}

/// How a shape is filled: `(fill (type color) (color 255 255 194 1))`.
///
/// Sheets use the same list for their background color but write it without a type, as
/// `(fill (color ...))`; reading that gives a [`FillType::None`] fill with a color, and writing it
/// is up to the sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fill {
    /// The kind of fill.
    pub fill_type: FillType,

    /// The color for [fill types that use one](FillType::uses_color). `None` is KiCad's
    /// unspecified color, written as `(color 0 0 0 0)`.
    pub color: Option<Color>,
}

/// Reads a fill as KiCad's schematic `parseFill` does: missing properties are no fill and no
/// color.
impl FromSexpr for Fill {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "fill")?;
        let mut fill = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "type" => fill.fill_type = child.single(ctx)?,
                "color" => fill.color = Color::decode_optional(&child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(fill)
    }
}

/// Writes a fill as KiCad's `formatFill` does: the color is written only for fill types that use
/// it.
impl ToSexpr for Fill {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("fill")?.with(pair("type", &self.fill_type, ctx)?);

        if self.fill_type.uses_color() {
            list.push(self.color.unwrap_or(Color::UNSPECIFIED).to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<Fill, DecodeError> {
        Fill::from_sexpr(&parse(src).unwrap(), &CTX)
    }

    fn encode(fill: Fill) -> String {
        fill.to_sexpr(&CTX).unwrap().to_string()
    }

    #[test]
    fn round_trip() {
        for src in [
            "(fill (type none))",
            "(fill (type background))",
            "(fill (type color) (color 255 255 194 1))",
            "(fill (type cross_hatch) (color 0 0 0 0))",
        ] {
            assert_eq!(encode(decode(src).unwrap()), src);
        }
    }

    #[test]
    fn color_only_written_when_used() {
        let fill = decode("(fill (color 1 2 3 1) (type outline))").unwrap();
        assert_eq!(fill.color, Some(Color::rgba(1, 2, 3, 1.0)));
        assert_eq!(encode(fill), "(fill (type outline))");
        assert_eq!(encode(decode("(fill)").unwrap()), "(fill (type none))");
    }

    #[test]
    fn errors() {
        assert!(decode("(fill (type solid))").is_err());
        assert!(decode("(fill (type))").is_err());
        assert!(decode("(fill yes)").is_err());
    }
}
