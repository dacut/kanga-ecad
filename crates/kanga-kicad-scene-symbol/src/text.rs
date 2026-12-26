//! Text, text boxes, and fields.

use {
    crate::{
        DrawOptions,
        curve::Vector,
        layer::{Canvas, SymbolLayer, paint, point},
        shape::{Body, draw_shape},
    },
    kanga_kicad_common::{Angle, HorizontalAlign, Property, TextEffects, VerticalAlign},
    kanga_kicad_symbol::{ShapeStyle, Symbol, Text, TextBox, unescape},
    kanga_scene::{Geometry, Paint},
    kanga_stroke_font::{TextStyle, wrap_text},
};

pub(crate) const HORIZONTAL: Angle = Angle::ZERO;
pub(crate) const VERTICAL: Angle = Angle(90.0);

/// Draws text that is ready to show.
pub(crate) fn draw_text(
    canvas: &mut Canvas,
    layer: SymbolLayer,
    paint: Paint,
    text: &str,
    position: Vector,
    style: &TextStyle,
) {
    let position = point(position);
    let mut lines = Vec::new();
    kanga_stroke_font::draw_text(text, (position.x, position.y), style, |stroke| {
        lines.push(stroke.iter().copied().map(point).collect());
    });

    if !lines.is_empty() {
        let width = u32::try_from(style.stroke_width).unwrap_or(0);
        canvas.stroke(layer, width, paint, Geometry::Lines(lines));
    }
}

fn style(effects: &TextEffects, angle: Angle, options: &DrawOptions) -> TextStyle {
    TextStyle { angle, ..TextStyle::from_effects(effects, options.line_width) }
}

pub(crate) fn draw_free_text(canvas: &mut Canvas, text: &Text, options: &DrawOptions) {
    // KiCad keeps hidden text as a field, which plots do not show.
    if text.private || text.hidden {
        return;
    }

    // KiCad draws text in symbols either way only.
    let angle = if text.angle == HORIZONTAL { HORIZONTAL } else { VERTICAL };
    let position = [f64::from(text.position.x.iu()), -f64::from(text.position.y.iu())];
    draw_text(
        canvas,
        SymbolLayer::Outline,
        paint(text.effects.font.color),
        &unescape(&text.text),
        position,
        &style(&text.effects, angle, options),
    );
}

pub(crate) fn draw_text_box(canvas: &mut Canvas, text_box: &TextBox, options: &DrawOptions) {
    if text_box.private {
        return;
    }

    let (corner, size) = (text_box.position, text_box.size);
    let corner = [f64::from(corner.x.iu()), -f64::from(corner.y.iu())];
    let opposite = [corner[0] + f64::from(size.x.iu()), corner[1] - f64::from(size.y.iu())];
    let [left, top] = [corner[0].min(opposite[0]), corner[1].min(opposite[1])];
    let [right, bottom] = [corner[0].max(opposite[0]), corner[1].max(opposite[1])];

    let box_style =
        ShapeStyle { stroke: text_box.stroke, fill: text_box.fill, ..ShapeStyle::default() };
    let body = Body::Rectangle { corners: [[left, top], [right, bottom]], radius: 0.0 };
    draw_shape(canvas, &box_style, body, None, options);

    let margins = &text_box.margins;
    let [margin_left, margin_top, margin_right, margin_bottom] =
        [margins.left, margins.top, margins.right, margins.bottom].map(|m| f64::from(m.iu()));
    let vertical = text_box.angle.degrees().rem_euclid(180.0) == 90.0;
    let justify = text_box.effects.justify;

    // Vertical text reads upward, so its left is at the bottom and its top at the left.
    let (column, x, y);
    if vertical {
        column = bottom - top - (margin_top + margin_bottom);
        x = match justify.vertical {
            VerticalAlign::Top => left + margin_left,
            VerticalAlign::Center => (left + right) / 2.0,
            VerticalAlign::Bottom => right - margin_right,
        };
        y = match justify.horizontal {
            HorizontalAlign::Left => bottom - margin_bottom,
            HorizontalAlign::Center => (top + bottom) / 2.0,
            HorizontalAlign::Right => top + margin_top,
        };
    } else {
        column = right - left - (margin_left + margin_right);
        x = match justify.horizontal {
            HorizontalAlign::Left => left + margin_left,
            HorizontalAlign::Center => (left + right) / 2.0,
            HorizontalAlign::Right => right - margin_right,
        };
        y = match justify.vertical {
            VerticalAlign::Top => top + margin_top,
            VerticalAlign::Center => (top + bottom) / 2.0,
            VerticalAlign::Bottom => bottom - margin_bottom,
        };
    }

    let style = style(&text_box.effects, text_box.angle, options);
    let text = wrap_text(&unescape(&text_box.text), column as i64, &style);
    let paint = paint(text_box.effects.font.color);
    draw_text(canvas, SymbolLayer::Outline, paint, &text, [x.trunc(), y.trunc()], &style);
}

pub(crate) fn draw_field(
    canvas: &mut Canvas,
    field: &Property,
    symbol: &Symbol,
    unit: u32,
    options: &DrawOptions,
) {
    if field.hidden && !options.hidden_fields {
        return;
    }

    let mut text = unescape(&field.value);
    let layer = match field.name.as_str() {
        "Reference" => {
            // As symbols are before they are annotated.
            text.push('?');
            if symbol.unit_count() > 1 {
                text.push_str(&symbol.unit_name(unit));
            }
            SymbolLayer::Reference
        }
        "Value" => SymbolLayer::Value,
        _ => SymbolLayer::Field,
    };

    if field.show_name {
        text = format!("{}: {text}", field.name);
    }

    let position = [f64::from(field.position.x.iu()), -f64::from(field.position.y.iu())];
    let style = style(&field.effects, field.angle, options);
    draw_text(canvas, layer, paint(field.effects.font.color), &text, position, &style);
}
