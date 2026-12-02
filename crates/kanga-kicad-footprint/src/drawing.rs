//! The graphic items of a footprint.

use {
    kanga_kicad_board_item::{Barcode, Dimension, ReferenceImage, Shape, Table, Text, TextBox},
    kanga_kicad_common::Uuid,
    kanga_kicad_sexpr::{Context, DecodeError, EncodeError, FileFormat, FromSexpr, ToSexpr, Value},
};

/// A graphic item of a footprint (one of KiCad's footprint "drawings").
#[derive(Clone, Debug, PartialEq)]
pub enum Drawing {
    /// A line, rectangle, circle, arc, polygon, curve, or ellipse: `(fp_line ...)` and so on.
    Shape(Shape),

    /// Text: `(fp_text user ...)`. A footprint's reference and value, and its hidden text, are
    /// [`Field`](crate::Field)s instead.
    Text(Text),

    /// A text box: `(fp_text_box ...)`.
    TextBox(TextBox),

    /// A table: `(table ...)`.
    Table(Table),

    /// A dimension: `(dimension ...)`.
    Dimension(Dimension),

    /// A reference image: `(image ...)`.
    Image(ReferenceImage),

    /// A barcode: `(barcode ...)`.
    Barcode(Barcode),
}

impl Drawing {
    /// The item's UUID, if it has one.
    pub fn uuid(&self) -> Option<Uuid> {
        match self {
            Self::Shape(item) => item.uuid,
            Self::Text(item) => item.uuid,
            Self::TextBox(item) => item.uuid,
            Self::Table(item) => item.uuid,
            Self::Dimension(item) => item.uuid,
            Self::Image(item) => item.uuid,
            Self::Barcode(item) => item.uuid,
        }
    }

    /// Reads the drawing with head `head`, or returns `None` for other heads. Footprint text is
    /// read by the footprint, which turns some of it into fields.
    pub(crate) fn decode(
        head: &str,
        value: &Value,
        ctx: &Context,
    ) -> Option<Result<Self, DecodeError>> {
        let drawing = match head {
            "fp_text_box" => TextBox::from_sexpr(value, ctx).map(Self::TextBox),
            "table" => Table::from_sexpr(value, ctx).map(Self::Table),
            "dimension" => Dimension::from_sexpr(value, ctx).map(Self::Dimension),
            "image" => ReferenceImage::from_sexpr(value, ctx).map(Self::Image),
            "barcode" => Barcode::from_sexpr(value, ctx).map(Self::Barcode),
            head if head.starts_with("fp_") && Shape::is_shape_head(head) => {
                Shape::from_sexpr(value, ctx).map(Self::Shape)
            }
            _ => return None,
        };

        Some(drawing)
    }
}

/// Writes the item as it is written in a footprint (`fp_line` rather than `gr_line`, and so on),
/// whatever the format of `ctx`.
impl ToSexpr for Drawing {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let ctx = &ctx.with_format(FileFormat::Footprint);

        match self {
            Self::Shape(item) => item.to_sexpr(ctx),
            Self::Text(item) => item.to_sexpr(ctx),
            Self::TextBox(item) => item.to_sexpr(ctx),
            Self::Table(item) => item.to_sexpr(ctx),
            Self::Dimension(item) => item.to_sexpr(ctx),
            Self::Image(item) => item.to_sexpr(ctx),
            Self::Barcode(item) => item.to_sexpr(ctx),
        }
    }
}
