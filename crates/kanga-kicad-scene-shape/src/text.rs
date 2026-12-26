//! Text, and text in boxes.

use {
    crate::{
        canvas::{Canvas, point},
        curve::Vector,
    },
    kanga_kicad_common::{
        Angle, Budget, HorizontalAlign, Margins, SchCoord, TextEffects, VerticalAlign,
    },
    kanga_scene::{Bounds, Paint},
    kanga_stroke_font::{TextStyle, scratch_bytes, text_box, wrap_text},
};

/// Draws text that is ready to show.
pub fn draw_text(
    canvas: &mut Canvas,
    layer: impl Into<u32>,
    paint: Paint,
    text: &str,
    position: Vector,
    style: &TextStyle,
) {
    let Ok(_loan) = canvas.budget().lend(scratch_bytes(text)) else { return };

    let position = point(position);
    let mut lines = Vec::new();
    kanga_stroke_font::draw_text(text, (position.x, position.y), style, |stroke| {
        // Without room for all of them, the budget tells.
        canvas.add_line(&mut lines, stroke.iter().copied().map(point));
    });

    let width = u32::try_from(style.stroke_width).unwrap_or(0);
    canvas.lines(layer.into(), width, paint, lines);
}

/// The style of text with some effects at an angle. `width` is that of the lines of text that does
/// not give its own.
pub fn text_style(effects: &TextEffects, angle: Angle, width: SchCoord) -> TextStyle {
    TextStyle { angle, ..TextStyle::from_effects(effects, width) }
}

/// The room for text in a box.
#[derive(Clone, Copy, Debug)]
pub struct TextArea<'a> {
    /// The box's top left and bottom right corners.
    pub corners: [Vector; 2],

    /// The space around the text.
    pub margins: &'a Margins,
}

impl TextArea<'_> {
    fn margins(&self) -> [f64; 4] {
        let Margins { left, top, right, bottom } = *self.margins;
        [left, top, right, bottom].map(|margin| f64::from(margin.iu()))
    }

    /// Breaks text into lines that fit, which are charged to `budget`. There are none if that is not
    /// enough for it.
    pub fn wrap(&self, text: &str, style: &TextStyle, budget: &Budget) -> String {
        let Ok(_loan) = budget.lend(scratch_bytes(text)) else { return String::new() };

        // The result can have a line break after each letter, and room for twice as much.
        if budget.spend_each(4, text.len()).is_err() {
            return String::new();
        }

        let [[left, top], [right, bottom]] = self.corners;
        let [margin_left, margin_top, margin_right, margin_bottom] = self.margins();
        let column = if is_vertical(style.angle) {
            bottom - top - (margin_top + margin_bottom)
        } else {
            right - left - (margin_left + margin_right)
        };
        wrap_text(text, column as i64, style)
    }

    /// Where text with a style goes.
    pub fn position(&self, style: &TextStyle) -> Vector {
        let [[left, top], [right, bottom]] = self.corners;
        let [margin_left, margin_top, margin_right, margin_bottom] = self.margins();
        let justify = style.justify;

        // Vertical text reads upward, so its left is at the bottom and its top at the left.
        let (x, y);
        if is_vertical(style.angle) {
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
        [x.trunc(), y.trunc()]
    }
}

/// Whether text at an angle reads up or down.
pub fn is_vertical(angle: Angle) -> bool {
    angle.degrees().rem_euclid(180.0) == 90.0
}

/// The area text covers, as positions relative to where the text is, for text at an angle that is
/// a multiple of 90 degrees. It is empty if `budget` is not enough to find it.
pub fn text_bounds(text: &str, style: &TextStyle, vertical: bool, budget: &Budget) -> Bounds {
    let Ok(_loan) = budget.lend(scratch_bytes(text)) else {
        return Bounds { left: 0, top: 0, right: 0, bottom: 0 };
    };

    let area = text_box(text, (0, 0), style);
    let [left, top, right, bottom] = [area.left, area.top, area.right, area.bottom].map(i64::from);
    if vertical {
        Bounds { left: top, top: -right, right: bottom, bottom: -left }
    } else {
        Bounds { left, top, right, bottom }
    }
}
