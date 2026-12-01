//! Tables: `(table ...)` and their cells (KiCad's `PCB_TABLE` and `PCB_TABLECELL`).

use {
    crate::{
        TextBox,
        util::{decode_uuid, push_flag, push_uuid},
    },
    kanga_kicad_common::{CustomProperties, LineStyle, PcbCoord, Stroke, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, pair,
    },
};

/// A table's lines before a file sets them: -1 nm wide, as KiCad reads tables.
const UNSET_STROKE: Stroke<PcbCoord> =
    Stroke { width: PcbCoord(-1), style: LineStyle::Default, color: None };

/// A cell of a [`Table`]: a text box that may span several rows and columns,
/// `(table_cell "text" ... (span cols rows) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    /// The cell's box and text. Cells have no border of their own, so its
    /// [`border`](TextBox::border) and [`stroke`](TextBox::stroke) are not written.
    pub text_box: TextBox,

    /// The number of columns the cell spans.
    pub column_span: i32,

    /// The number of rows the cell spans.
    pub row_span: i32,
}

/// Reads `(table_cell ...)` as KiCad's `parsePCB_TABLECELL` does.
impl FromSexpr for TableCell {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        ListDecoder::new(value, "table_cell")?;
        let (text_box, span) = TextBox::decode_content(value, true, ctx)?;
        let (column_span, row_span) = span.unwrap_or((1, 1));
        Ok(Self { text_box, column_span, row_span })
    }
}

impl ToSexpr for TableCell {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.text_box.encode_content("table_cell", Some((self.column_span, self.row_span)), ctx)
    }
}

/// A table on a board or in a footprint (KiCad's `PCB_TABLE`).
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// The table's UUID. KiCad gives a table without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// Whether the table is locked. `(locked yes)`.
    pub locked: bool,

    /// The layer.
    pub layer: Layer,

    /// The number of columns. The cells fill the table row by row.
    ///
    /// It may be no more than the number of cells or of column widths, whichever is larger: a
    /// table with more has no rows, which KiCad does not create, and writing its columns could
    /// take far more memory than the table itself.
    pub column_count: i32,

    /// Whether the outside border is drawn. `(border (external yes) ...)`.
    pub external_border: bool,

    /// Whether the line under the header row is drawn. `(border (header yes) ...)`.
    pub header_border: bool,

    /// The border's line, written when either border is drawn.
    pub border_stroke: Stroke<PcbCoord>,

    /// Whether lines are drawn between rows. `(separators (rows yes) ...)`.
    pub row_separators: bool,

    /// Whether lines are drawn between columns. `(separators (cols yes) ...)`.
    pub column_separators: bool,

    /// The separators' line, written when either kind is drawn.
    pub separator_stroke: Stroke<PcbCoord>,

    /// The width of each column. Missing widths are written as zero.
    pub column_widths: Vec<PcbCoord>,

    /// The height of each row. Missing heights are written as zero.
    pub row_heights: Vec<PcbCoord>,

    /// The cells, row by row.
    pub cells: Vec<TableCell>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Table {
    /// An empty table on `layer` with `column_count` columns, drawn with all of its lines.
    pub fn new(column_count: i32, layer: Layer) -> Self {
        let stroke =
            Stroke { width: crate::DEFAULT_LINE_WIDTH, style: LineStyle::Default, color: None };

        Self {
            uuid: None,
            locked: false,
            layer,
            column_count,
            external_border: true,
            header_border: true,
            border_stroke: stroke,
            row_separators: true,
            column_separators: true,
            separator_stroke: stroke,
            column_widths: Vec::new(),
            row_heights: Vec::new(),
            cells: Vec::new(),
            custom_properties: CustomProperties::default(),
        }
    }

    /// The number of rows (`PCB_TABLE::GetRowCount`): the cells divided by the columns, or zero
    /// for a table with no columns.
    pub fn row_count(&self) -> usize {
        match usize::try_from(self.column_count) {
            Ok(columns) if columns > 0 => self.cells.len() / columns,
            _ => 0,
        }
    }

    /// Checks that the column count is within what the table holds (see
    /// [`column_count`](Self::column_count)).
    fn check_column_count(&self) -> Result<(), String> {
        let limit = self.cells.len().max(self.column_widths.len());

        match usize::try_from(self.column_count) {
            Ok(columns) if columns > limit => Err(format!(
                "table has {columns} columns but only {} cells and {} column widths",
                self.cells.len(),
                self.column_widths.len()
            )),
            _ => Ok(()),
        }
    }

    /// Reads one child of a table body, as KiCad's `parseTableBodyToken` does, returning `false`
    /// if `child` is not part of a table body. `identity` is whether the table's own UUID, lock,
    /// and layer may appear (they do not in a drill chart, whose owner has them).
    pub(crate) fn decode_body_child(
        &mut self,
        mut child: ListDecoder<'_>,
        identity: bool,
        ctx: &Context,
    ) -> Result<bool, DecodeError> {
        match child.head() {
            "column_count" => self.column_count = child.single(ctx)?,
            "uuid" if identity => self.uuid = decode_uuid(child, ctx)?,
            "locked" if identity => self.locked = child.single(ctx)?,
            "layer" if identity => self.layer = child.single(ctx)?,

            // Legacy, and empty.
            "angle" => child.finish()?,

            "column_widths" => {
                self.column_widths = child
                    .list()
                    .args()
                    .iter()
                    .map(|v| PcbCoord::from_sexpr(v, ctx))
                    .collect::<Result<_, _>>()?;
            }
            "row_heights" => {
                self.row_heights = child
                    .list()
                    .args()
                    .iter()
                    .map(|v| PcbCoord::from_sexpr(v, ctx))
                    .collect::<Result<_, _>>()?;
            }
            "cells" => {
                for cell in child.children() {
                    let cell = cell?;

                    if cell.head() != "table_cell" {
                        return Err(cell.unexpected());
                    }

                    self.cells.push(cell.decode(ctx)?);
                }
            }
            "border" => {
                for item in child.children() {
                    let item = item?;

                    match item.head() {
                        "external" => self.external_border = item.single(ctx)?,
                        "header" => self.header_border = item.single(ctx)?,
                        "stroke" => self.border_stroke = decode_line(&item, ctx)?,
                        _ => return Err(item.unexpected()),
                    }
                }
            }
            "separators" => {
                for item in child.children() {
                    let item = item?;

                    match item.head() {
                        "rows" => self.row_separators = item.single(ctx)?,
                        "cols" => self.column_separators = item.single(ctx)?,
                        "stroke" => self.separator_stroke = decode_line(&item, ctx)?,
                        _ => return Err(item.unexpected()),
                    }
                }
            }
            "custom_property" => self.custom_properties.decode_entry(child, ctx)?,
            _ => return Ok(false),
        }

        Ok(true)
    }

    /// Appends the table's geometry and cells, as KiCad's `formatTableData` does.
    pub(crate) fn encode_body(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        self.check_column_count().map_err(EncodeError::Invalid)?;
        list.push(pair("column_count", &self.column_count, ctx)?);

        let mut border = List::named("border")?
            .with(pair("external", &self.external_border, ctx)?)
            .with(pair("header", &self.header_border, ctx)?);

        if self.external_border || self.header_border {
            border.push(self.border_stroke.to_sexpr(ctx)?);
        }

        list.push(border);

        let mut separators = List::named("separators")?
            .with(pair("rows", &self.row_separators, ctx)?)
            .with(pair("cols", &self.column_separators, ctx)?);

        if self.row_separators || self.column_separators {
            separators.push(self.separator_stroke.to_sexpr(ctx)?);
        }

        list.push(separators);

        let sizes = |name: &str, sizes: &[PcbCoord], count: usize| -> Result<List, EncodeError> {
            (0..count).try_fold(List::named(name)?, |list, i| {
                Ok(list.with(sizes.get(i).copied().unwrap_or(PcbCoord::ZERO).to_sexpr(ctx)?))
            })
        };

        let columns = usize::try_from(self.column_count).unwrap_or(0);
        list.push(sizes("column_widths", &self.column_widths, columns)?);
        list.push(sizes("row_heights", &self.row_heights, self.row_count())?);

        let mut cells = List::named("cells")?;

        for cell in &self.cells {
            cells.push(cell.to_sexpr(ctx)?);
        }

        list.push(cells);
        self.custom_properties.encode_into(list, ctx)
    }
}

/// Reads a table's `(stroke ...)`, which starts from a solid line -1 nm wide.
fn decode_line(d: &ListDecoder<'_>, ctx: &Context) -> Result<Stroke<PcbCoord>, DecodeError> {
    let mut stroke = Stroke { style: LineStyle::Solid, ..UNSET_STROKE };
    stroke.update_from(d.value(), ctx)?;
    Ok(stroke)
}

/// Reads `(table ...)` as KiCad's `parsePCB_TABLE` does.
impl FromSexpr for Table {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "table")?;
        let mut table = Self::new(0, Layer::F_CU);
        table.border_stroke = UNSET_STROKE;
        table.separator_stroke = UNSET_STROKE;

        for child in d.children() {
            let child = child?;
            let unexpected = child.unexpected();

            if !table.decode_body_child(child, true, ctx)? {
                return Err(unexpected);
            }
        }

        table.check_column_count().map_err(|error| DecodeError::invalid(error, value))?;
        Ok(table)
    }
}

/// Writes `(table ...)` as KiCad's writer does.
impl ToSexpr for Table {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("table")?;
        push_uuid(&mut list, self.uuid, ctx)?;
        push_flag(&mut list, "locked", self.locked, ctx)?;
        list.push(pair("layer", &self.layer, ctx)?);
        self.encode_body(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    const TABLE: &str = "(table (uuid \"11111111-1111-1111-1111-111111111111\") (layer \"F.SilkS\") \
                         (column_count 2) (border (external yes) (header no) (stroke (width 0.1) (type \
                         solid))) (separators (rows no) (cols no)) (column_widths 5 6) (row_heights 2) \
                         (cells (table_cell \"a\" (start 0 0) (end 5 2) (margins 0.5 0.5 0.5 0.5) (span 1 1) \
                         (layer \"F.SilkS\") (effects (font (size 1 1))) (knockout no)) (table_cell \"b\" \
                         (start 5 0) (end 11 2) (margins 0.5 0.5 0.5 0.5) (span 1 1) (angle 90) (layer \
                         \"F.SilkS\") (effects (font (size 1 1))) (knockout yes))))";

    #[test]
    fn round_trip() {
        let table = Table::from_sexpr(&parse(TABLE).unwrap(), &BOARD).unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.cells[1].text_box.text, "b");
        assert_eq!(table.to_sexpr(&BOARD).unwrap().to_string(), TABLE);
    }

    #[test]
    fn sizes_follow_the_counts() {
        let mut table = Table::from_sexpr(&parse(TABLE).unwrap(), &BOARD).unwrap();
        table.column_widths.truncate(1);
        table.row_heights.push(PcbCoord(1));
        let text = table.to_sexpr(&BOARD).unwrap().to_string();
        assert!(text.contains("(column_widths 5 0)"), "{text}");
        assert!(text.contains("(row_heights 2)"), "{text}");

        table.column_count = 0;
        assert_eq!(table.row_count(), 0);
    }

    #[test]
    fn column_count_is_bounded_by_the_contents() {
        // A huge count with nothing behind it is refused rather than written out column by
        // column.
        let huge = "(table (column_count 2147483647))";
        let error = Table::from_sexpr(&parse(huge).unwrap(), &BOARD).unwrap_err();
        assert!(error.to_string().contains("2147483647 columns"), "{error}");

        let mut table = Table::new(i32::MAX, Layer::F_SILKS);
        assert!(table.to_sexpr(&BOARD).is_err());

        // Up to the number of cells or widths is fine, as are counts that give no columns.
        table.column_count = 2;
        table.column_widths = vec![PcbCoord(1), PcbCoord(2)];
        assert!(table.to_sexpr(&BOARD).is_ok());
        for src in ["(table (column_count 2) (column_widths 1 2))", "(table (column_count -3))"] {
            assert!(Table::from_sexpr(&parse(src).unwrap(), &BOARD).is_ok(), "{src}");
        }
    }

    #[test]
    fn errors() {
        let bad = |src: &str| Table::from_sexpr(&parse(src).unwrap(), &BOARD).is_err();
        assert!(bad("(table (angle 0))"));
        assert!(bad("(table (cells (text_box \"x\")))"));
        assert!(bad("(table (border (internal yes)))"));
        assert!(bad("(table (rows 2))"));
        assert!(!bad("(table (angle))"));
    }
}
