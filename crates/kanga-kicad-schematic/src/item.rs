//! The items on a sheet.

use {
    crate::{
        BusEntry, Group, Image, Junction, Label, LabelKind, Line, LineKind, NoConnect,
        PlacedSymbol, RuleArea, Shape, ShapeKind, Sheet, Table, Text, TextBox,
    },
    kanga_kicad_common::Uuid,
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, ListDecoder, Location, ToSexpr, Value,
    },
};

/// An item that [`Schematic::parse_lenient`](crate::Schematic::parse_lenient) could not read,
/// kept as written and written back unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidItem {
    /// Why it could not be read.
    pub error: DecodeError,

    /// Where in the source the problem is, if known.
    pub location: Option<Location>,

    /// The item's S-expression, as read.
    pub value: Value,
}

/// One item on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A placed symbol. `(symbol ...)`.
    Symbol(PlacedSymbol),

    /// A subsheet. `(sheet ...)`.
    Sheet(Sheet),

    /// A wire, bus, or graphic line.
    Line(Line),

    /// A bus entry. `(bus_entry ...)`.
    BusEntry(BusEntry),

    /// A junction. `(junction ...)`.
    Junction(Junction),

    /// A no-connect marker. `(no_connect ...)`.
    NoConnect(NoConnect),

    /// A graphic shape.
    Shape(Shape),

    /// A rule area. `(rule_area ...)`.
    RuleArea(RuleArea),

    /// Free text. `(text ...)`.
    Text(Text),

    /// A net label of any kind.
    Label(Label),

    /// A text box. `(text_box ...)`.
    TextBox(TextBox),

    /// A table. `(table ...)`.
    Table(Table),

    /// A bitmap image. `(image ...)`.
    Image(Image),

    /// A group of items. `(group ...)`.
    Group(Group),

    /// An item that could not be read (only from lenient parsing).
    Invalid(InvalidItem),
}

impl Item {
    /// Whether `head` starts a sheet item.
    pub(crate) fn is_item_head(head: &str) -> bool {
        matches!(
            head,
            "symbol"
                | "sheet"
                | "wire"
                | "bus"
                | "bus_entry"
                | "junction"
                | "no_connect"
                | "rule_area"
                | "text"
                | "text_box"
                | "table"
                | "image"
                | "group"
        ) || Shape::HEADS.contains(&head)
            || LabelKind::from_head(head).is_some()
    }

    /// The item's UUID, if it has one.
    pub fn uuid(&self) -> Option<&Uuid> {
        Some(match self {
            Self::Symbol(item) => &item.uuid,
            Self::Sheet(item) => &item.uuid,
            Self::Line(item) => &item.uuid,
            Self::BusEntry(item) => &item.uuid,
            Self::Junction(item) => &item.uuid,
            Self::NoConnect(item) => &item.uuid,
            Self::Shape(item) => &item.uuid,
            Self::RuleArea(item) => &item.uuid,
            Self::Text(item) => &item.uuid,
            Self::Label(item) => &item.uuid,
            Self::TextBox(item) => &item.uuid,
            Self::Table(item) => &item.uuid,
            Self::Image(item) => &item.uuid,
            Self::Group(item) => &item.uuid,
            Self::Invalid(_) => return None,
        })
    }

    /// The item's position in KiCad's save order by type (its `KICAD_T` order).
    pub(crate) fn type_rank(&self) -> u8 {
        match self {
            Self::Shape(_) => 0,
            Self::Text(_) => 1,
            Self::TextBox(_) => 2,
            Self::Junction(_) => 3,
            Self::NoConnect(_) => 4,
            Self::BusEntry(_) => 5,
            Self::Line(_) => 6,
            Self::Image(_) => 7,
            Self::Table(_) => 8,
            Self::Label(label) => match label.kind {
                LabelKind::Local => 9,
                LabelKind::Global => 10,
                LabelKind::Hierarchical => 11,
                LabelKind::Directive => 13,
            },
            Self::RuleArea(_) => 12,
            Self::Symbol(_) => 14,
            Self::Group(_) => 15,
            Self::Sheet(_) => 16,
            Self::Invalid(_) => u8::MAX,
        }
    }
}

impl FromSexpr for Item {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let head = ListDecoder::any(value)?.head();

        Ok(match head {
            "symbol" => Self::Symbol(PlacedSymbol::from_sexpr(value, ctx)?),
            "sheet" => Self::Sheet(Sheet::from_sexpr(value, ctx)?),
            "wire" => Self::Line(Line::decode_kind(value, ctx, LineKind::Wire)?),
            "bus" => Self::Line(Line::decode_kind(value, ctx, LineKind::Bus)?),
            "bus_entry" => Self::BusEntry(BusEntry::from_sexpr(value, ctx)?),
            "junction" => Self::Junction(Junction::from_sexpr(value, ctx)?),
            "no_connect" => Self::NoConnect(NoConnect::from_sexpr(value, ctx)?),
            "rule_area" => Self::RuleArea(RuleArea::from_sexpr(value, ctx)?),
            "text" => Self::Text(Text::from_sexpr(value, ctx)?),
            "text_box" => Self::TextBox(TextBox::from_sexpr(value, ctx)?),
            "table" => Self::Table(Table::from_sexpr(value, ctx)?),
            "image" => Self::Image(Image::from_sexpr(value, ctx)?),
            "group" => Self::Group(Group::from_sexpr(value, ctx)?),

            // As in KiCad: a two-point polyline is a graphic line; more points make a shape.
            "polyline" => {
                let shape = Shape::from_sexpr(value, ctx)?;
                let ShapeKind::Polyline(polyline) = &shape.kind else {
                    return Err(DecodeError::expected("a polyline", value));
                };

                match polyline.points.len() {
                    0 | 1 => {
                        return Err(DecodeError::invalid(
                            "schematic polyline has too few points",
                            value,
                        ));
                    }
                    2 => Self::Line(Line {
                        kind: LineKind::Graphic,
                        start: polyline.points[0],
                        end: polyline.points[1],
                        stroke: polyline.style.stroke,
                        start_ending: polyline.start_ending,
                        end_ending: polyline.end_ending,
                        uuid: shape.uuid,
                        locked: shape.locked,
                        custom_properties: polyline.style.custom_properties.clone(),
                    }),
                    _ => Self::Shape(shape),
                }
            }

            head if Shape::HEADS.contains(&head) => Self::Shape(Shape::from_sexpr(value, ctx)?),
            head => match LabelKind::from_head(head) {
                Some(kind) => Self::Label(Label::decode(value, ctx, kind)?),
                None => return Err(DecodeError::expected("a schematic item", value)),
            },
        })
    }
}

impl ToSexpr for Item {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        match self {
            Self::Symbol(item) => item.to_sexpr(ctx),
            Self::Sheet(item) => item.to_sexpr(ctx),
            Self::Line(item) => item.to_sexpr(ctx),
            Self::BusEntry(item) => item.to_sexpr(ctx),
            Self::Junction(item) => item.to_sexpr(ctx),
            Self::NoConnect(item) => item.to_sexpr(ctx),
            Self::Shape(item) => item.to_sexpr(ctx),
            Self::RuleArea(item) => item.to_sexpr(ctx),
            Self::Text(item) => item.to_sexpr(ctx),
            Self::Label(item) => item.to_sexpr(ctx),
            Self::TextBox(item) => item.to_sexpr(ctx),
            Self::Table(item) => item.to_sexpr(ctx),
            Self::Image(item) => item.to_sexpr(ctx),
            Self::Group(item) => item.to_sexpr(ctx),
            Self::Invalid(item) => Ok(item.value.clone()),
        }
    }
}
