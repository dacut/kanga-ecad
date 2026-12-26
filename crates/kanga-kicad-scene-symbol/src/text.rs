//! Text, text boxes, and fields.

use {
    crate::{
        DrawOptions,
        layer::{SHAPE_LAYERS, SymbolLayer},
    },
    kanga_kicad_common::{Angle, Budget, HorizontalAlign, Property, SchCoord, VerticalAlign},
    kanga_kicad_scene_shape::{
        Body, Canvas, TextArea, Vector, corners, draw_shape, draw_text, is_vertical, paint,
        text_bounds, text_style,
    },
    kanga_kicad_symbol::{Placement, ShapeStyle, Symbol, Text, TextBox, unescape},
    kanga_scene::Bounds,
    kanga_stroke_font::TextStyle,
};

const HORIZONTAL: Angle = Angle::ZERO;
const VERTICAL: Angle = Angle(90.0);

pub(crate) fn draw_free_text(
    canvas: &mut Canvas,
    text: &Text,
    placement: &Placement,
    options: &DrawOptions,
) {
    // KiCad keeps hidden text as a field, which plots do not show.
    if text.private || text.hidden {
        return;
    }
    let Ok(_loan) = canvas.budget().lend_for_text(&text.text) else { return };

    // KiCad draws text in symbols either way only.
    let was_horizontal = text.angle == HORIZONTAL;
    let is_horizontal = was_horizontal != placement.swaps_axes();
    let angle = if is_horizontal { HORIZONTAL } else { VERTICAL };
    let mut style = text_style(&text.effects, angle, options.text_width);

    // Text always reads to the right or up. If turning the symbol turns it the other way, it keeps
    // its place by being aligned to the other side instead.
    let along = placement.turn(if was_horizontal { [1, 0] } else { [0, -1] });
    if along == [-1, 0] || along == [0, 1] {
        style.justify.horizontal = opposite(style.justify.horizontal);
    }
    // KiCad only does the same across the text when the symbol is mirrored.
    if placement.is_mirrored() && was_horizontal == (placement.matrix[0] > 0) {
        style.justify.vertical = match style.justify.vertical {
            VerticalAlign::Top => VerticalAlign::Bottom,
            VerticalAlign::Center => VerticalAlign::Center,
            VerticalAlign::Bottom => VerticalAlign::Top,
        };
    }

    let position = vector(placement.place(text.position));
    let paint = paint(text.effects.font.color);
    let style = drawn_style(style, options);
    draw_text(canvas, SymbolLayer::Outline, paint, &unescape(&text.text), position, &style);
}

/// The area KiCad takes text in a symbol to cover on the sheet, which it measures as the file has it:
/// without resolving variables, and with escapes such as `{slash}` written out.
pub(crate) fn placed_text_bounds(text: &Text, placement: &Placement, budget: &Budget) -> Bounds {
    let style = text_style(&text.effects, HORIZONTAL, SchCoord(0));
    let area = text_bounds(&text.text, &style, text.angle != HORIZONTAL, budget);
    let [x, y] = placement.place(text.position);
    let [x1, y1] = placement.turn([area.left, area.top]);
    let [x2, y2] = placement.turn([area.right, area.bottom]);
    Bounds {
        left: x + x1.min(x2),
        top: y + y1.min(y2),
        right: x + x1.max(x2),
        bottom: y + y1.max(y2),
    }
}

/// The style to draw text in, given the one it is laid out in, which has no least width of lines.
fn drawn_style(style: TextStyle, options: &DrawOptions) -> TextStyle {
    TextStyle { stroke_width: style.stroke_width.max(options.lines.min_width.iu()), ..style }
}

fn opposite(align: HorizontalAlign) -> HorizontalAlign {
    match align {
        HorizontalAlign::Left => HorizontalAlign::Right,
        HorizontalAlign::Center => HorizontalAlign::Center,
        HorizontalAlign::Right => HorizontalAlign::Left,
    }
}

fn vector(position: [i64; 2]) -> Vector {
    position.map(|v| v as f64)
}

pub(crate) fn draw_text_box(
    canvas: &mut Canvas,
    text_box: &TextBox,
    placement: &Placement,
    options: &DrawOptions,
) {
    if text_box.private {
        return;
    }
    let Ok(_loan) = canvas.budget().lend_for_text(&text_box.text) else { return };

    let position = [text_box.position.x.to_i64(), -text_box.position.y.to_i64()];
    let size = [text_box.size.x.to_i64(), text_box.size.y.to_i64()];
    let opposite = [position[0] + size[0], position[1] - size[1]];

    // The lines break where they do in the symbol, whichever way it is turned.
    let style = text_style(&text_box.effects, text_box.angle, options.text_width);
    let margins = &text_box.margins;
    let area = TextArea { corners: corners(vector(position), vector(opposite)), margins };
    let text = area.wrap(&unescape(&text_box.text), &style, canvas.budget());

    let [position, opposite] = [position, opposite].map(|p| vector(placement.move_to_sheet(p)));
    let area = TextArea { corners: corners(position, opposite), margins };
    let angle = match (placement.swaps_axes(), is_vertical(text_box.angle)) {
        (false, _) => text_box.angle,
        (true, false) => VERTICAL,
        (true, true) => HORIZONTAL,
    };
    let style = TextStyle { angle, ..style };

    let box_style =
        ShapeStyle { stroke: text_box.stroke, fill: text_box.fill, ..ShapeStyle::default() };
    let body = Body::Rectangle { corners: area.corners, radius: 0.0 };
    draw_shape(canvas, SHAPE_LAYERS, &box_style, body, None, &options.lines);
    let paint = paint(text_box.effects.font.color);
    let position = area.position(&style);
    draw_text(canvas, SymbolLayer::Outline, paint, &text, position, &drawn_style(style, options));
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
    let Ok(_name) = canvas.budget().lend_for_text(&field.name) else { return };
    let Ok(_value) = canvas.budget().lend_for_text(&field.value) else { return };

    let mut text = unescape(&field.value);
    let layer = match field.name.as_str() {
        "Reference" => {
            // As symbols are before they are annotated.
            text.push('?');
            if symbol.unit_count() > 1 {
                let name = symbol.unit_name(unit);
                if canvas.budget().spend(name.len()).is_err() {
                    return;
                }
                text.push_str(&name);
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
    let mut style =
        drawn_style(text_style(&field.effects, field.angle, options.text_width), options);
    // Fields that are small have thinner lines, even if that is less than the least width.
    let size = field.effects.font.size;
    style.stroke_width = style.stroke_width.min(size.width.iu().min(size.height.iu()) / 4);
    draw_text(canvas, layer, paint(field.effects.font.color), &text, position, &style);
}
