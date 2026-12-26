//! The boxes that stand for other sheets.

use {
    crate::{
        Drawing, SchematicLayer, SheetPart, at,
        text::{measured_style, with_name},
    },
    kanga_kicad_common::{Property, SchCoord},
    kanga_kicad_scene_shape::{Canvas, corners, is_vertical, paint, polyline, text_bounds},
    kanga_kicad_schematic::{SHEET_FILE_FIELD, SHEET_NAME_FIELD, Sheet, SheetSide},
    kanga_kicad_symbol::unescape,
    kanga_scene::{Bounds, Geometry, ItemId, Paint, Shape, Stroke},
};

/// The width of the lines of crosses over what is not to be fitted.
const CROSS_WIDTH: SchCoord = SchCoord::from_mils(18);

impl Drawing<'_> {
    pub(crate) fn sheet(&mut self, sheet: &Sheet) {
        // The use of the sheet that the box stands for here.
        let child = self.design.sheets.iter().position(|child| {
            child.parent == Some(self.sheet)
                && child.sheet.is_some_and(|other| std::ptr::eq(other, sheet))
        });
        let not_fitted =
            child.map_or(sheet.dnp, |child| self.design.sheets[child].own_attributes.dnp);

        let (start, size) = (at(sheet.position), at(sheet.size));
        let [[left, top], [right, bottom]] =
            corners(start, [start[0] + size[0], start[1] + size[1]]);
        let outline = [[left, top], [right, top], [right, bottom], [left, bottom]];
        let outline = polyline(&outline, true);

        let mut canvas = Canvas::default();
        if let Paint::Color(color) = paint(sheet.background_color)
            && color.a > 0
        {
            canvas.fill(SchematicLayer::SheetFill, Paint::Color(color), outline.clone());
        }
        let width = match sheet.border_width.iu() {
            ..=0 => self.options.lines.width.iu(),
            width => width,
        };
        let pen = self.options.lines.pen_width(u32::try_from(width).unwrap_or(0));
        let stroke = Stroke { width: pen, paint: paint(sheet.border_color), dashes: Vec::new() };
        canvas.shape(SchematicLayer::Sheet, Some(stroke), None, outline);
        self.push_part(ItemId(sheet.uuid.0), None, not_fitted, canvas.shapes);

        let body = [left, top, right, bottom].map(|v| v as i64);
        let body = Bounds { left: body[0], top: body[1], right: body[2], bottom: body[3] };
        let body = body.inflate(i64::from(width / 2));
        let mut whole = body;

        for pin in &sheet.pins {
            let edge = match pin.side {
                SheetSide::Left => start[0],
                SheetSide::Right => start[0] + size[0],
                SheetSide::Top => start[1],
                SheetSide::Bottom => start[1] + size[1],
            };
            let text = self.child_text(child, &unescape(&pin.name));
            let area = self.sheet_pin(pin, sheet.uuid, text, edge as i64, not_fitted);
            whole = whole.union(area);
        }

        for (index, field) in sheet.properties.iter().enumerate() {
            let layer = match field.name.as_str() {
                SHEET_NAME_FIELD => SchematicLayer::SheetName,
                SHEET_FILE_FIELD => SchematicLayer::SheetFile,
                _ => SchematicLayer::SheetField,
            };
            let text = match child {
                Some(child) => self.design.shown_sheet_field(child, &field.name),
                None => unescape(&field.value),
            };
            let text = with_name(field, text);
            self.field(sheet.uuid, (index, field), layer, &text, [0; 2], not_fitted);
            if !field.hidden {
                whole = whole.union(field_bounds(field, &text));
            }
        }

        if not_fitted && self.options.not_fitted_markers {
            // Not faded, unlike the rest.
            let id = SheetPart::Cross.id(sheet.uuid);
            self.push_part(id, Some(sheet.uuid), false, vec![cross(body, whole)]);
        }
    }

    fn child_text(&self, child: Option<usize>, text: &str) -> String {
        self.design.resolve_sheet_text(child.unwrap_or(self.sheet), text)
    }
}

/// The area a field covers that is not part of a symbol.
fn field_bounds(field: &Property, text: &str) -> Bounds {
    let area = text_bounds(text, &measured_style(field), is_vertical(field.angle));
    let (x, y) = (field.position.x.to_i64(), field.position.y.to_i64());
    Bounds {
        left: area.left + x,
        top: area.top + y,
        right: area.right + x,
        bottom: area.bottom + y,
    }
}

/// A cross over something that is not to be fitted, given the area of its body, and that of all of
/// it.
pub(crate) fn cross(body: Bounds, whole: Bounds) -> Shape {
    let x = (body.left - whole.left).max(whole.right - body.right) as f64;
    let y = (body.top - whole.top).max(whole.bottom - body.bottom) as f64;
    let x = (x * 0.6).max(y * 0.3);
    let y = (y * 0.6).max(x * 0.3);
    let (x, y) = (x.round() as i64, y.round() as i64);

    let area = Bounds {
        left: body.left - x,
        top: body.top - y,
        right: body.right + x,
        bottom: body.bottom + y,
    };
    let point = |x: i64, y: i64| kanga_kicad_scene_shape::point([x as f64, y as f64]);
    let lines = vec![
        vec![point(area.left, area.top), point(area.right, area.bottom)],
        vec![point(area.right, area.top), point(area.left, area.bottom)],
    ];
    Shape {
        layer: SchematicLayer::NotFitted.into(),
        stroke: Some(Stroke {
            width: CROSS_WIDTH.iu() as u32,
            paint: Paint::Layer,
            dashes: Vec::new(),
        }),
        fill: None,
        geometry: Geometry::Lines(lines),
    }
}
