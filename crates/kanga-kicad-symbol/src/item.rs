//! The items a symbol unit is drawn with.

use {
    crate::{Arc, Bezier, Circle, Ellipse, Pin, Polyline, Rectangle, Text, TextBox},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, ListDecoder, ToSexpr, Value,
    },
};

/// One graphic item or pin in a symbol unit.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawItem {
    /// `(arc ...)`.
    Arc(Arc),

    /// `(bezier ...)`.
    Bezier(Bezier),

    /// `(circle ...)`.
    Circle(Circle),

    /// `(ellipse ...)` or `(ellipse_arc ...)`.
    Ellipse(Ellipse),

    /// `(pin ...)`.
    Pin(Pin),

    /// `(polyline ...)`.
    Polyline(Polyline),

    /// `(rectangle ...)`.
    Rectangle(Rectangle),

    /// `(text ...)`.
    Text(Text),

    /// `(text_box ...)`.
    TextBox(TextBox),
}

impl DrawItem {
    /// The list heads that are draw items.
    pub const HEADS: [&'static str; 10] = [
        "arc",
        "bezier",
        "circle",
        "ellipse",
        "ellipse_arc",
        "pin",
        "polyline",
        "rectangle",
        "text",
        "text_box",
    ];

    /// The pin, if this is one.
    pub fn as_pin(&self) -> Option<&Pin> {
        match self {
            Self::Pin(pin) => Some(pin),
            _ => None,
        }
    }
}

impl FromSexpr for DrawItem {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let d = ListDecoder::any(value)?;

        Ok(match d.head() {
            "arc" => Self::Arc(Arc::from_sexpr(value, ctx)?),
            "bezier" => Self::Bezier(Bezier::from_sexpr(value, ctx)?),
            "circle" => Self::Circle(Circle::from_sexpr(value, ctx)?),
            "ellipse" => Self::Ellipse(Ellipse::decode_ellipse(value, ctx)?),
            "ellipse_arc" => Self::Ellipse(Ellipse::decode_arc(value, ctx)?),
            "pin" => Self::Pin(Pin::from_sexpr(value, ctx)?),
            "polyline" => Self::Polyline(Polyline::from_sexpr(value, ctx)?),
            "rectangle" => Self::Rectangle(Rectangle::from_sexpr(value, ctx)?),
            "text" => Self::Text(Text::from_sexpr(value, ctx)?),
            "text_box" => Self::TextBox(TextBox::from_sexpr(value, ctx)?),
            _ => {
                return Err(DecodeError::expected(
                    "arc, bezier, circle, ellipse, ellipse_arc, pin, polyline, rectangle, text, or \
                     text_box",
                    value,
                ));
            }
        })
    }
}

impl ToSexpr for DrawItem {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        match self {
            Self::Arc(item) => item.to_sexpr(ctx),
            Self::Bezier(item) => item.to_sexpr(ctx),
            Self::Circle(item) => item.to_sexpr(ctx),
            Self::Ellipse(item) => item.to_sexpr(ctx),
            Self::Pin(item) => item.to_sexpr(ctx),
            Self::Polyline(item) => item.to_sexpr(ctx),
            Self::Rectangle(item) => item.to_sexpr(ctx),
            Self::Text(item) => item.to_sexpr(ctx),
            Self::TextBox(item) => item.to_sexpr(ctx),
        }
    }
}
