//! Text, text boxes, tables, and fields.

use {
    crate::{Drawing, SchematicLayer, SheetPart, at, layer::GRAPHIC_LAYERS, position, vector},
    kanga_kicad_common::{
        Angle, Font, Property, SchCoord, Stroke as KicadStroke, TextEffects, Uuid,
    },
    kanga_kicad_scene_shape::{
        Body, Canvas, TextArea, Vector, corners, draw_shape, draw_text, paint, polyline, text_style,
    },
    kanga_kicad_schematic::{Table, Text, TextBox},
    kanga_kicad_symbol::ShapeStyle,
    kanga_scene::{ItemId, Stroke},
    kanga_stroke_font::TextStyle,
};

/// How much higher KiCad draws text than where it is.
const TEXT_RISE: f64 = 2500.0;

impl Drawing<'_> {
    pub(crate) fn free_text(&mut self, text: &Text) {
        let mut canvas = self.canvas();
        let [x, y] = at(text.position);
        // Text is never upside down, even if the file says so.
        let angle = Angle(text.angle.degrees().rem_euclid(180.0));
        let style = self.options.text_style(&text.effects, angle);
        let layer =
            if self.is_on_bus(text.uuid) { SchematicLayer::Bus } else { SchematicLayer::Graphic };
        let paint = paint(text.effects.font.color);
        let shown = self.shown(&text.text);
        draw_text(&mut canvas, layer, paint, &shown, [x, y - TEXT_RISE], &style);
        self.push(text.uuid, canvas.shapes);
    }

    pub(crate) fn text_box(&mut self, text_box: &TextBox) {
        let mut canvas = self.canvas();
        self.draw_box(&mut canvas, text_box, text_box.stroke);
        self.push(text_box.uuid, canvas.shapes);
    }

    fn draw_box(&self, canvas: &mut Canvas, text_box: &TextBox, stroke: KicadStroke) {
        let (corner, size) = (at(text_box.position), at(text_box.size));
        let corners = corners(corner, [corner[0] + size[0], corner[1] + size[1]]);
        let shape = ShapeStyle { stroke, fill: text_box.fill, ..ShapeStyle::default() };
        let body = Body::Rectangle { corners, radius: 0.0 };
        draw_shape(canvas, GRAPHIC_LAYERS, &shape, body, None, &self.options.lines);

        let style = self.options.text_style(&text_box.effects, text_box.angle);
        let area = TextArea { corners, margins: &text_box.margins };
        let text = area.wrap(&self.shown(&text_box.text), &style, canvas.budget());
        let paint = paint(text_box.effects.font.color);
        draw_text(canvas, SchematicLayer::Graphic, paint, &text, area.position(&style), &style);
    }

    pub(crate) fn table(&mut self, table: &Table) {
        let columns = usize::try_from(table.column_count).unwrap_or(0).max(1);
        let rows = table.cells.len() / columns;
        let mut canvas = self.canvas();
        self.borders(&mut canvas, table, rows, columns);
        self.push(table.uuid, canvas.shapes);

        for cell in &table.cells {
            // Those that others span have no size.
            if cell.column_span >= 1 && cell.row_span >= 1 {
                let mut canvas = self.canvas();
                let stroke = KicadStroke { width: SchCoord(-1), ..KicadStroke::default() };
                self.draw_box(&mut canvas, &cell.content, stroke);
                let id = ItemId(cell.content.uuid.0);
                self.push_part(id, Some(table.uuid), false, canvas.shapes);
            }
        }
    }

    fn borders(&self, canvas: &mut Canvas, table: &Table, rows: usize, columns: usize) {
        let Some(first) = table.cells.first() else { return };

        // The corners of a cell, clockwise, from the top left as seen by a reader of its text.
        let turns = (first.content.angle.degrees().rem_euclid(360.0) / 90.0).round() as usize % 4;
        let corners_of = |row: usize, column: usize| {
            let content = &table.cells[row * columns + column].content;
            let (corner, size) = (at(content.position), at(content.size));
            let [[left, top], [right, bottom]] =
                corners(corner, [corner[0] + size[0], corner[1] + size[1]]);
            let mut corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
            corners.rotate_right(turns);
            corners
        };
        let mut line = |stroke: &KicadStroke, from: Vector, to: Vector| {
            let width = match stroke.width.iu() {
                0 => self.options.lines.width.iu(),
                width => width,
            };
            let width = self.options.lines.pen_width(u32::try_from(width).unwrap_or(0));
            let dashes = self.options.lines.dashes(stroke.style, width);
            let stroke = Stroke { width, paint: paint(stroke.color), dashes };
            let line = polyline(&[from, to], false);
            canvas.shape(SchematicLayer::Graphic, Some(stroke), None, line);
        };

        // The first row has the lines of the border, if it is a header, including those between its
        // columns, even if there are none in the rest of the table.
        let stroke = |row: usize, separators: bool| {
            if row == 0 && table.header_border {
                Some(&table.border_stroke)
            } else {
                separators.then_some(&table.separator_stroke)
            }
        };

        for (index, cell) in table.cells.iter().enumerate().take(rows * columns) {
            let (row, column) = (index / columns, index % columns);
            let ends_at = |start: usize, span: i32| start as i64 + i64::from(span);
            let corners = corners_of(row, column);

            if column + 1 < columns
                && cell.column_span != 0
                && ends_at(column, cell.column_span) != columns as i64
                && let Some(stroke) = stroke(row, table.column_separators)
            {
                line(stroke, corners[1], corners[2]);
            }
            if row + 1 < rows
                && cell.row_span != 0
                && ends_at(row, cell.row_span) != rows as i64
                && let Some(stroke) = stroke(row, table.row_separators)
            {
                line(stroke, corners[2], corners[3]);
            }
        }

        if table.external_border && table.border_stroke.width.iu() >= 0 && rows > 0 {
            let corners = [
                corners_of(0, 0)[0],
                corners_of(0, columns - 1)[1],
                corners_of(rows - 1, columns - 1)[2],
                corners_of(rows - 1, 0)[3],
            ];
            for index in 0..4 {
                line(&table.border_stroke, corners[index], corners[(index + 1) % 4]);
            }
        }
    }

    /// The style a field is drawn in, which has thinner lines than other text if it is small. As
    /// in KiCad, that goes before the least width of lines.
    pub(crate) fn field_style(&self, field: &Property, angle: Angle) -> TextStyle {
        let mut style = self.options.text_style(&field.effects, angle);
        let size = field.effects.font.size;
        style.stroke_width = style.stroke_width.min(size.width.iu().min(size.height.iu()) / 4);
        style
    }

    /// Adds a field of a sheet or label, with text that is ready to show, some way from where it
    /// says it is.
    pub(crate) fn field(
        &mut self,
        parent: Uuid,
        (index, field): (usize, &Property),
        layer: SchematicLayer,
        text: &str,
        offset: [i64; 2],
        faded: bool,
    ) {
        if field.hidden && !self.options.hidden_fields {
            return;
        }

        let [x, y] = position(field.position);
        let position = vector([x + offset[0], y + offset[1]]);
        let style = self.field_style(field, field.angle);
        let mut canvas = self.canvas();
        draw_text(&mut canvas, layer, paint(field.effects.font.color), text, position, &style);
        let id = SheetPart::Field(index as u32).id(parent);
        self.push_part(id, Some(parent), faded, canvas.shapes);
    }
}

/// The style in which KiCad measures text, which does not depend on the default width of lines.
pub(crate) fn measured_style(field: &Property) -> TextStyle {
    text_style(&field.effects, Angle::ZERO, SchCoord(0))
}

/// The effects of a text without what is not drawn, which can be long. Whether the font is an
/// outline font still shows, since that decides how wide lines are.
pub(crate) fn effects_to_draw(effects: &TextEffects) -> TextEffects {
    let face = (!effects.font.is_stroke_font()).then(|| "outline".to_owned());
    TextEffects { font: Font { face, ..effects.font }, hyperlink: None, ..*effects }
}
