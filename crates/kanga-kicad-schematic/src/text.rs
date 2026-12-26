//! Text, labels, text boxes, and tables.

use {
    crate::{
        shape::fix_outline_fill,
        util::{decode_point, decode_stroke, point_list, push_tail},
    },
    kanga_kicad_common::{
        Angle, CustomProperties, Fill, HorizontalAlign, Justify, Point, Property, SchCoord, Stroke,
        TextEffects, Uuid, VerticalAlign,
    },
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    kanga_kicad_symbol::{Margins, ShapeStyle},
};

/// The field of a global label listing the pages it appears on.
pub const INTERSHEET_REFS_FIELD: &str = "Intersheetrefs";

/// The field of a label naming a net class for its net.
pub const NET_CLASS_FIELD: &str = "Netclass";

/// The shape of a label's flag (and, for the first five, its electrical direction).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LabelShape {
    /// `input`.
    #[default]
    Input,

    /// `output`.
    Output,

    /// `bidirectional`.
    Bidirectional,

    /// `tri_state`.
    TriState,

    /// `passive` (unspecified).
    Passive,

    /// `dot` (directive labels).
    Dot,

    /// `round` (directive labels).
    Round,

    /// `diamond` (directive labels).
    Diamond,

    /// `rectangle` (directive labels).
    Rectangle,
}

impl LabelShape {
    const KEYWORDS: [(Self, &'static str); 9] = [
        (Self::Input, "input"),
        (Self::Output, "output"),
        (Self::Bidirectional, "bidirectional"),
        (Self::TriState, "tri_state"),
        (Self::Passive, "passive"),
        (Self::Dot, "dot"),
        (Self::Round, "round"),
        (Self::Diamond, "diamond"),
        (Self::Rectangle, "rectangle"),
    ];

    /// The keyword KiCad writes.
    pub fn keyword(self) -> &'static str {
        Self::KEYWORDS.iter().find(|(shape, _)| *shape == self).map_or("passive", |(_, k)| k)
    }

    /// Whether this is one of the electrical shapes sheet pins can have.
    pub fn is_electrical(self) -> bool {
        matches!(
            self,
            Self::Input | Self::Output | Self::Bidirectional | Self::TriState | Self::Passive
        )
    }
}

impl FromSexpr for LabelShape {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        let keyword = value.as_symbol().unwrap_or_default();
        Self::KEYWORDS.iter().find(|(_, k)| *k == keyword).map(|(shape, _)| *shape).ok_or_else(|| {
            DecodeError::expected(
                "input, output, bidirectional, tri_state, passive, dot, round, diamond, or rectangle",
                value,
            )
        })
    }
}

impl ToSexpr for LabelShape {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::symbol(self.keyword())?.into())
    }
}

/// Free text on a sheet: `(text "Note" (exclude_from_sim no) (at 10 10 0) (effects ...) ...)`.
///
/// The angle is kept as written; KiCad turns angles past upright (such as 180°) around when
/// loading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    /// The text.
    pub text: String,

    /// Excluded from simulation (text can hold simulation directives).
    pub exclude_from_sim: bool,

    /// The anchor point.
    pub position: Point,

    /// The rotation.
    pub angle: Angle,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// The text's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for Text {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "text")?;
        let mut text = Self { text: d.next(ctx)?, ..Self::default() };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "exclude_from_sim" => text.exclude_from_sim = child.single(ctx)?,
                "at" => {
                    text.position = Point::decode_from(&mut child, ctx)?;
                    text.angle = child.next(ctx)?;
                    child.finish()?;
                }

                // Text is always visible; a `hide` in its effects is ignored.
                "effects" => text.effects = child.decode(ctx)?,

                // Accepted but meaningless for text, as in KiCad.
                "fields_autoplaced" => {
                    Entry::List(child).bool_or(true, ctx)?;
                }

                "uuid" => text.uuid = child.single(ctx)?,
                "locked" => text.locked = child.single(ctx)?,
                "custom_property" => text.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(text)
    }
}

impl ToSexpr for Text {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut at = point_list("at", &self.position, ctx)?;
        at.push(self.angle.to_sexpr(ctx)?);

        let mut list = List::named("text")?
            .with(self.text.to_sexpr(ctx)?)
            .with(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?)
            .with(at)
            .with(self.effects.to_sexpr(ctx)?);
        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

/// Which kind of [`Label`] a label is.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LabelKind {
    /// A net label local to its sheet. `(label ...)`.
    #[default]
    Local,

    /// A net label connecting across all sheets. `(global_label ...)`.
    Global,

    /// A connection to the parent sheet's pin. `(hierarchical_label ...)`.
    Hierarchical,

    /// A flag carrying directives such as net classes. Written `(netclass_flag ...)`; also read
    /// as `(directive_label ...)`.
    Directive,
}

impl LabelKind {
    fn head(self) -> &'static str {
        match self {
            Self::Local => "label",
            Self::Global => "global_label",
            Self::Hierarchical => "hierarchical_label",
            Self::Directive => "netclass_flag",
        }
    }

    /// The kind for list head `head`.
    pub(crate) fn from_head(head: &str) -> Option<Self> {
        match head {
            "label" => Some(Self::Local),
            "global_label" => Some(Self::Global),
            "hierarchical_label" => Some(Self::Hierarchical),
            "netclass_flag" | "directive_label" => Some(Self::Directive),
            _ => None,
        }
    }

    fn has_shape(self) -> bool {
        self != Self::Local
    }

    fn default_shape(self) -> LabelShape {
        match self {
            Self::Global => LabelShape::Bidirectional,
            Self::Directive => LabelShape::Round,
            Self::Local | Self::Hierarchical => LabelShape::Input,
        }
    }
}

/// A net label: `(global_label "SDA" (shape bidirectional) (at 10 20 0) ... (property ...))`.
///
/// The angle is kept as written. (KiCad derives a "spin style" from it when loading and adds it
/// back when saving, which leaves files it wrote unchanged.)
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// Local, global, hierarchical, or directive.
    pub kind: LabelKind,

    /// The net name (or, for a directive label, its text).
    pub text: String,

    /// The flag shape (not used by local labels).
    pub shape: LabelShape,

    /// The length of a directive label's stem.
    pub pin_length: SchCoord,

    /// The connection point.
    pub position: Point,

    /// The rotation.
    pub angle: Angle,

    /// Whether the fields were placed automatically.
    pub fields_autoplaced: bool,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// The label's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// Fields, such as a global label's [intersheet references](INTERSHEET_REFS_FIELD) or a
    /// directive label's [net class](NET_CLASS_FIELD).
    pub properties: Vec<Property>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Label {
    /// Creates a label of `kind` with KiCad's defaults.
    pub fn new(kind: LabelKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            shape: kind.default_shape(),
            pin_length: SchCoord::from_mils(100),
            position: Point::ORIGIN,
            angle: Angle::ZERO,
            fields_autoplaced: false,
            effects: TextEffects::default(),
            uuid: Uuid::NIL,
            locked: false,
            properties: Vec::new(),
            custom_properties: CustomProperties::default(),
        }
    }

    pub(crate) fn decode(
        value: &Value,
        ctx: &Context,
        kind: LabelKind,
    ) -> Result<Self, DecodeError> {
        let d = ListDecoder::any(value)?;
        let mut d = d;
        let mut label = Self::new(kind, d.next::<String>(ctx)?);

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // Read but only written for text, as in KiCad.
                "exclude_from_sim" => {
                    child.single::<bool>(ctx)?;
                }

                "at" => {
                    label.position = Point::decode_from(&mut child, ctx)?;
                    label.angle = child.next(ctx)?;
                    child.finish()?;
                }
                "shape" if kind.has_shape() => label.shape = child.single(ctx)?,
                "length" if kind == LabelKind::Directive => label.pin_length = child.single(ctx)?,
                "fields_autoplaced" => {
                    label.fields_autoplaced |= Entry::List(child).bool_or(true, ctx)?
                }
                "effects" => label.effects = child.decode(ctx)?,
                "uuid" => label.uuid = child.single(ctx)?,
                "locked" => label.locked = child.single(ctx)?,

                "property" => {
                    let mut property: Property = child.decode(ctx)?;

                    // A global label's intersheet references field comes first, under its
                    // canonical name.
                    if kind == LabelKind::Global
                        && (property.name.eq_ignore_ascii_case(INTERSHEET_REFS_FIELD)
                            || property.name.eq_ignore_ascii_case("Intersheet References"))
                    {
                        property.name = INTERSHEET_REFS_FIELD.to_owned();
                        label.properties.retain(|p| p.name != INTERSHEET_REFS_FIELD);
                        label.properties.insert(0, property);
                    } else {
                        // KiCad used to save the name as it was shown.
                        if property.name == "Net Class" {
                            property.name = NET_CLASS_FIELD.to_owned();
                        }

                        label.properties.push(property);
                    }
                }

                "custom_property" => label.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // As in KiCad, a label without fields counts as autoplaced.
        if label.properties.is_empty() {
            label.fields_autoplaced = true;
        }

        Ok(label)
    }
}

/// Writes the label as KiCad's `saveText` does.
impl ToSexpr for Label {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named(self.kind.head())?.with(self.text.to_sexpr(ctx)?);

        if self.kind == LabelKind::Directive {
            list.push(pair("length", &self.pin_length, ctx)?);
        }

        if self.kind.has_shape() {
            list.push(pair("shape", &self.shape, ctx)?);
        }

        let mut at = point_list("at", &self.position, ctx)?;
        at.push(self.angle.to_sexpr(ctx)?);
        list.push(at);

        if self.fields_autoplaced && !self.properties.is_empty() {
            list.push(pair("fields_autoplaced", &true, ctx)?);
        }

        list.push(self.effects.to_sexpr(ctx)?);
        list.push(pair("uuid", &self.uuid, ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        for property in &self.properties {
            list.push(property.to_sexpr(ctx)?);
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Text in a box: `(text_box "Note" (exclude_from_sim no) (at ...) (size ...) (margins ...) ...)`.
/// Table cells have the same content.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// The text.
    pub text: String,

    /// Excluded from simulation.
    pub exclude_from_sim: bool,

    /// The top-left corner.
    pub position: Point,

    /// The rotation.
    pub angle: Angle,

    /// The width and height.
    pub size: Point,

    /// The space between border and text.
    pub margins: Margins,

    /// The border (not used by table cells).
    pub stroke: Stroke,

    /// The background.
    pub fill: Fill,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// The box's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Default for TextBox {
    fn default() -> Self {
        Self {
            text: String::new(),
            exclude_from_sim: false,
            position: Point::ORIGIN,
            angle: Angle::ZERO,
            size: Point::ORIGIN,
            margins: Margins::default(),
            stroke: Stroke::default(),
            fill: Fill::default(),
            effects: TextEffects {
                justify: Justify {
                    horizontal: HorizontalAlign::Left,
                    vertical: VerticalAlign::Top,
                    mirror: false,
                },
                ..TextEffects::default()
            },
            uuid: Uuid::NIL,
            locked: false,
            custom_properties: CustomProperties::default(),
        }
    }
}

impl TextBox {
    /// Reads a text box or table cell, as KiCad's `parseSchTextBoxContent` does. Returns the
    /// cell span when `head` is `table_cell`.
    fn decode(value: &Value, ctx: &Context, head: &str) -> Result<(Self, (i32, i32)), DecodeError> {
        let mut d = ListDecoder::new(value, head)?;
        let mut text_box = Self { text: d.next(ctx)?, ..Self::default() };
        let mut span = (1, 1);
        let (mut end, mut size, mut margins) = (None, None, None);

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "exclude_from_sim" => text_box.exclude_from_sim = child.single(ctx)?,

                // `start` and `end` are a legacy form from KiCad 6.99 development.
                "start" => text_box.position = decode_point(child, ctx)?,
                "end" => end = Some(decode_point(child, ctx)?),
                "size" => size = Some(decode_point(child, ctx)?),

                "at" => {
                    text_box.position = Point::decode_from(&mut child, ctx)?;
                    text_box.angle = child.next(ctx)?;
                    child.finish()?;
                }

                "span" if head == "table_cell" => {
                    span = (child.next(ctx)?, child.next(ctx)?);
                    child.finish()?;
                }

                "margins" => {
                    margins = Some(Margins {
                        left: child.next(ctx)?,
                        top: child.next(ctx)?,
                        right: child.next(ctx)?,
                        bottom: child.next(ctx)?,
                    });
                    child.finish()?;
                }

                "stroke" => text_box.stroke = decode_stroke(&child, ctx)?,
                "fill" => text_box.fill = child.decode(ctx)?,
                "effects" => text_box.effects = child.decode(ctx)?,
                "uuid" => text_box.uuid = child.single(ctx)?,
                "locked" => text_box.locked = child.single(ctx)?,
                "custom_property" => text_box.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        let mut style =
            ShapeStyle { stroke: text_box.stroke, fill: text_box.fill, ..ShapeStyle::default() };
        fix_outline_fill(&mut style);
        text_box.fill = style.fill;

        text_box.size = match (end, size) {
            (Some(end), _) => Point::new(end.x - text_box.position.x, end.y - text_box.position.y),
            (None, Some(size)) => size,
            (None, None) => return Err(d.missing("a `(size ...)`")),
        };

        // Without margins, KiCad uses half the border width plus 0.75 times the text height.
        text_box.margins = margins.unwrap_or_else(|| {
            let half_width = (f64::from(text_box.stroke.width.iu()) / 2.0).round() as i32;
            let height = (f64::from(text_box.effects.font.size.height.iu()) * 0.75).round() as i32;
            Margins::uniform(SchCoord(half_width.saturating_add(height)))
        });

        Ok((text_box, span))
    }

    fn encode(
        &self,
        head: &str,
        span: Option<(i32, i32)>,
        ctx: &Context,
    ) -> Result<Value, EncodeError> {
        let mut at = point_list("at", &self.position, ctx)?;
        at.push(self.angle.to_sexpr(ctx)?);

        let margins = &self.margins;
        let mut list = List::named(head)?
            .with(self.text.to_sexpr(ctx)?)
            .with(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?)
            .with(at)
            .with(point_list("size", &self.size, ctx)?)
            .with(
                List::named("margins")?
                    .with(margins.left.to_sexpr(ctx)?)
                    .with(margins.top.to_sexpr(ctx)?)
                    .with(margins.right.to_sexpr(ctx)?)
                    .with(margins.bottom.to_sexpr(ctx)?),
            );

        match span {
            Some((columns, rows)) => {
                list.push(List::named("span")?.with(Atom::from(columns)).with(Atom::from(rows)))
            }
            None => list.push(self.stroke.to_sexpr(ctx)?),
        }

        list.push(self.fill.to_sexpr(ctx)?);
        list.push(self.effects.to_sexpr(ctx)?);
        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

impl FromSexpr for TextBox {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, ctx, "text_box").map(|(text_box, _)| text_box)
    }
}

impl ToSexpr for TextBox {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.encode("text_box", None, ctx)
    }
}

/// A cell of a [`Table`]: `(table_cell "text" ... (span 1 1) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    /// The cell's text and formatting. (Its stroke is not used; the table draws the borders.)
    pub content: TextBox,

    /// How many columns the cell spans.
    pub column_span: i32,

    /// How many rows the cell spans.
    pub row_span: i32,
}

impl FromSexpr for TableCell {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let (content, (column_span, row_span)) = TextBox::decode(value, ctx, "table_cell")?;
        Ok(Self { content, column_span, row_span })
    }
}

impl ToSexpr for TableCell {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.content.encode("table_cell", Some((self.column_span, self.row_span)), ctx)
    }
}

/// A table: `(table (column_count 2) (border ...) (separators ...) ... (cells ...))`.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// The number of columns.
    pub column_count: i32,

    /// The width of each column.
    pub column_widths: Vec<SchCoord>,

    /// The height of each row.
    pub row_heights: Vec<SchCoord>,

    /// Whether the outer border is drawn.
    pub external_border: bool,

    /// Whether the line under the header row is drawn.
    pub header_border: bool,

    /// How the border is drawn.
    pub border_stroke: Stroke,

    /// Whether lines between rows are drawn.
    pub row_separators: bool,

    /// Whether lines between columns are drawn.
    pub column_separators: bool,

    /// How the separators are drawn.
    pub separator_stroke: Stroke,

    /// The table's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// The cells, row by row.
    pub cells: Vec<TableCell>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for Table {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "table")?;
        let default_stroke = Stroke { width: SchCoord::from_mils(6), ..Stroke::default() };
        let mut table = Self {
            column_count: 0,
            column_widths: Vec::new(),
            row_heights: Vec::new(),
            external_border: true,
            header_border: true,
            border_stroke: default_stroke,
            row_separators: true,
            column_separators: true,
            separator_stroke: default_stroke,
            uuid: Uuid::NIL,
            locked: false,
            cells: Vec::new(),
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "column_count" => table.column_count = child.single(ctx)?,
                "column_widths" => {
                    while let Some(width) = child.next_value() {
                        table.column_widths.push(SchCoord::from_sexpr(width, ctx)?);
                    }
                }
                "row_heights" => {
                    while let Some(height) = child.next_value() {
                        table.row_heights.push(SchCoord::from_sexpr(height, ctx)?);
                    }
                }
                "cells" => {
                    for cell in child.children() {
                        let cell = cell?;

                        if cell.head() != "table_cell" {
                            return Err(cell.unexpected());
                        }

                        table.cells.push(cell.decode(ctx)?);
                    }
                }
                "border" => {
                    for part in child.children() {
                        let part = part?;

                        match part.head() {
                            "external" => table.external_border = part.single(ctx)?,
                            "header" => table.header_border = part.single(ctx)?,
                            "stroke" => table.border_stroke.update_from(part.value(), ctx)?,
                            _ => return Err(part.unexpected()),
                        }
                    }
                }
                "separators" => {
                    for part in child.children() {
                        let part = part?;

                        match part.head() {
                            "rows" => table.row_separators = part.single(ctx)?,
                            "cols" => table.column_separators = part.single(ctx)?,
                            "stroke" => table.separator_stroke.update_from(part.value(), ctx)?,
                            _ => return Err(part.unexpected()),
                        }
                    }
                }
                "uuid" => table.uuid = child.single(ctx)?,
                "locked" => table.locked = child.single(ctx)?,
                "custom_property" => table.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        if table.cells.is_empty() {
            return Err(DecodeError::invalid("invalid table: no cells defined", value));
        }

        let columns = usize::try_from(table.column_count).unwrap_or(0);

        if columns == 0 {
            return Err(DecodeError::invalid(
                "invalid table: column count must be positive",
                value,
            ));
        }

        if !table.cells.len().is_multiple_of(columns) {
            return Err(DecodeError::invalid("invalid table: incomplete row", value));
        }

        Ok(table)
    }
}

/// Writes the table as KiCad's `saveTable` does. Fails for a table that could not be read back:
/// one with no cells, no columns, or an incomplete last row.
impl ToSexpr for Table {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let invalid = |what: &str| Err(EncodeError::Invalid(format!("invalid table: {what}")));
        let columns = usize::try_from(self.column_count).unwrap_or(0);

        if self.cells.is_empty() {
            return invalid("no cells");
        }

        if columns == 0 {
            return invalid("column count must be positive");
        }

        // Also keeps the column count no larger than the number of cells.
        if !self.cells.len().is_multiple_of(columns) {
            return invalid("incomplete row");
        }

        let rows = self.cells.len() / columns;

        let mut border = List::named("border")?
            .with(pair("external", &self.external_border, ctx)?)
            .with(pair("header", &self.header_border, ctx)?);

        if self.external_border || self.header_border {
            border.push(self.border_stroke.to_sexpr(ctx)?);
        }

        let mut separators = List::named("separators")?
            .with(pair("rows", &self.row_separators, ctx)?)
            .with(pair("cols", &self.column_separators, ctx)?);

        if self.row_separators || self.column_separators {
            separators.push(self.separator_stroke.to_sexpr(ctx)?);
        }

        let mut widths = List::named("column_widths")?;
        for col in 0..columns {
            widths.push(self.column_widths.get(col).copied().unwrap_or_default().to_sexpr(ctx)?);
        }

        let mut heights = List::named("row_heights")?;
        for row in 0..rows {
            heights.push(self.row_heights.get(row).copied().unwrap_or_default().to_sexpr(ctx)?);
        }

        let mut list = List::named("table")?
            .with(pair("column_count", &self.column_count, ctx)?)
            .with(border)
            .with(separators)
            .with(widths)
            .with(heights)
            .with(pair("uuid", &self.uuid, ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        let mut cells = List::named("cells")?;
        for cell in &self.cells {
            cells.push(cell.to_sexpr(ctx)?);
        }
        list.push(cells);

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context =
        Context::for_format(FileFormat::Schematic, kanga_kicad_common::SCHEMATIC_VERSION);
    const UUID: &str = "(uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\")";

    fn round_trip_label(src: &str, kind: LabelKind) -> Label {
        let value = parse(src).unwrap();
        let label = Label::decode(&value, &CTX, kind).unwrap();
        assert_eq!(label.to_sexpr(&CTX).unwrap(), value, "{src}");
        label
    }

    #[test]
    fn labels() {
        round_trip_label(
            &format!(
                "(label \"SDA\" (at 10 20 180) (effects (font (size 1.27 1.27)) (justify right bottom)) {UUID})"
            ),
            LabelKind::Local,
        );

        let global = round_trip_label(
            &format!(
                "(global_label \"VCC\" (shape input) (at 10 20 0) (fields_autoplaced yes) (effects (font (size 1.27 1.27)) (justify left)) {UUID}
                    (property \"Intersheetrefs\" \"${{INTERSHEET_REFS}}\" (at 0 0 0) (hide yes) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27)))))"
            ),
            LabelKind::Global,
        );
        assert_eq!(global.shape, LabelShape::Input);

        let flag = round_trip_label(
            &format!(
                "(netclass_flag \"\" (length 2.54) (shape round) (at 0 0 0) (effects (font (size 1.27 1.27))) {UUID})"
            ),
            LabelKind::Directive,
        );
        assert_eq!(flag.pin_length, SchCoord(25_400));
    }

    /// Older versions of KiCad saved the name as they showed it.
    #[test]
    fn net_class_fields() {
        let src = |name: &str| format!("(label \"x\" (at 0 0 0) (property \"{name}\" \"Fast\"))");
        for name in ["Net Class", "Netclass"] {
            let label = Label::decode(&parse(&src(name)).unwrap(), &CTX, LabelKind::Local).unwrap();
            assert_eq!(label.properties[0].name, NET_CLASS_FIELD);
        }
    }

    #[test]
    fn local_labels_have_no_shape() {
        let src = "(label \"x\" (shape input) (at 0 0 0))";
        assert!(Label::decode(&parse(src).unwrap(), &CTX, LabelKind::Local).is_err());
    }

    #[test]
    fn text_and_text_box() {
        let src = format!(
            "(text \"Hi\" (exclude_from_sim no) (at 1 2 0) (effects (font (size 1.27 1.27))) {UUID})"
        );
        let value = parse(&src).unwrap();
        assert_eq!(Text::from_sexpr(&value, &CTX).unwrap().to_sexpr(&CTX).unwrap(), value);

        let src = format!(
            "(text_box \"Box\" (exclude_from_sim no) (at 0 0 0) (size 10 5) (margins 1 1 1 1) (stroke (width 0) (type default)) (fill (type none)) (effects (font (size 1.27 1.27)) (justify left top)) {UUID})"
        );
        let value = parse(&src).unwrap();
        assert_eq!(TextBox::from_sexpr(&value, &CTX).unwrap().to_sexpr(&CTX).unwrap(), value);
    }

    #[test]
    fn tables() {
        let cell = |text: &str| {
            format!(
                "(table_cell \"{text}\" (exclude_from_sim no) (at 0 0 0) (size 5 2) (margins 0.5 0.5 0.5 0.5) (span 1 1) (fill (type none)) (effects (font (size 1.27 1.27)) (justify left top)) {UUID})"
            )
        };
        let src = format!(
            "(table (column_count 2) (border (external yes) (header yes) (stroke (width 0.1524) (type solid))) (separators (rows no) (cols no)) (column_widths 5 5) (row_heights 2) {UUID} (cells {} {}))",
            cell("a"),
            cell("b")
        );
        let value = parse(&src).unwrap();
        let table = Table::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(table.cells.len(), 2);
        assert_eq!(table.to_sexpr(&CTX).unwrap(), value);

        let incomplete = format!("(table (column_count 2) (cells {}))", cell("a"));
        assert!(Table::from_sexpr(&parse(&incomplete).unwrap(), &CTX).is_err());

        // What cannot be read is not written: no cells, no columns, an incomplete row, or (which
        // would otherwise write billions of widths) far more columns than cells.
        for (columns, cells) in [(2, 0), (0, 2), (-1, 2), (2, 3), (i32::MAX, 2)] {
            let mut bad = table.clone();
            bad.column_count = columns;
            bad.cells.resize(cells, table.cells[0].clone());
            assert!(
                matches!(bad.to_sexpr(&CTX), Err(EncodeError::Invalid(_))),
                "{columns}, {cells}"
            );
        }
    }
}
