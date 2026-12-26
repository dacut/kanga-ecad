//! Placing text.

use {
    crate::{
        glyph::{Glyph, UNITS_PER_EM, glyph},
        markup::{Mark, Piece, parse},
        pen,
    },
    kanga_kicad_common::{Angle, Coord, HorizontalAlign, Justify, TextEffects, VerticalAlign},
    std::f64::consts::FRAC_1_SQRT_2,
};

/// Text size per font unit.
const SCALE: f64 = 1.0 / UNITS_PER_EM as f64;

/// The distance between lines, as a multiple of the text height: KiCad's pitch, and the factor it
/// applies to keep the spacing of its older versions.
const LINE_PITCH: f64 = 1.68;
const LINE_PITCH_ADJUSTMENT: f64 = 0.9583;

/// How far italic text leans to the right for each unit of height.
const ITALIC_TILT: f64 = 1.0 / 8.0;

/// The size of superscripts and subscripts, and how far they move down, as multiples of the
/// size of the text around them and of their own height.
const SCRIPT_SIZE: f64 = 0.8;
const SUBSCRIPT_OFFSET: f64 = 0.15;
const SUPERSCRIPT_OFFSET: f64 = -0.35;

/// The heights of overbars and underlines above a line's position, as multiples of the text height.
const OVERBAR_HEIGHT: f64 = 1.23;
const UNDERLINE_HEIGHT: f64 = -0.16;

/// How much shorter bars are at each end, as a multiple of the text width.
const BAR_TRIM: f64 = 0.1;

/// The gap after a glyph, which measurements leave out, as a multiple of the text width.
const GLYPH_GAP: f64 = 0.2;

/// Tabs move to the next multiple of this many characters.
const TAB_COLUMNS: i64 = 4;

/// How text looks and how it is placed around its position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Character width.
    pub width: i32,

    /// Character height.
    pub height: i32,

    /// The width of the pen, which affects the text's position slightly. [`stroke_width`] gives the
    /// width KiCad uses.
    ///
    /// [`stroke_width`]: crate::stroke_width
    pub stroke_width: i32,

    /// Whether the text leans to the right.
    pub italic: bool,

    /// Whether the text is underlined.
    pub underline: bool,

    /// Where the text is relative to its position, and whether it is mirrored left to right.
    pub justify: Justify,

    /// Counterclockwise rotation around the text's position.
    pub angle: Angle,

    /// Line spacing, as a multiple of the normal spacing.
    pub line_spacing: f64,
}

impl TextStyle {
    /// Upright text, centered on its position.
    pub fn new(width: i32, height: i32, stroke_width: i32) -> Self {
        Self {
            width,
            height,
            stroke_width,
            italic: false,
            underline: false,
            justify: Justify::default(),
            angle: Angle::ZERO,
            line_spacing: 1.0,
        }
    }

    /// The style that text effects from a KiCad file describe, unrotated.
    ///
    /// `default_stroke_width` is for text that gives none, as for
    /// [`stroke_width`](crate::stroke_width).
    pub fn from_effects<C: Coord>(effects: &TextEffects<C>, default_stroke_width: C) -> Self {
        let font = &effects.font;
        Self {
            italic: font.italic,
            justify: effects.justify,
            line_spacing: font.line_spacing,
            ..Self::new(
                font.size.width.iu(),
                font.size.height.iu(),
                pen::stroke_width(font, default_stroke_width).iu(),
            )
        }
    }
}

/// About the most bytes that drawing, measuring, or wrapping a text takes for a while, besides the
/// result.
pub fn scratch_bytes(text: &str) -> usize {
    // Marks and web addresses divide text into pieces, and spaces into words. Lists can take three
    // times as much as is in them while they grow.
    const BREAK_BYTES: usize = 3 * (4 * size_of::<Piece<'_>>() + 2 * size_of::<String>());

    let breaks = text.bytes().filter(|byte| matches!(byte, b' ' | b'{')).count() + 1;
    let has_marks = text.contains('{');
    let letter_bytes = 4 + if has_marks { 2 * size_of::<usize>() } else { 0 };
    text.len().saturating_mul(letter_bytes).saturating_add(breaks.saturating_mul(BREAK_BYTES))
}

/// Draws text by calling `stroke` with the points of each stroke in turn, to be joined with lines
/// by a round pen of the style's width.
pub fn draw_text(
    text: &str,
    position: (i32, i32),
    style: &TextStyle,
    mut stroke: impl FnMut(&[[f64; 2]]),
) {
    let transform = Transform::new(position, style);
    let mut points = Vec::new();

    for line in place_lines(text, position, style) {
        draw_line(&line, style, &transform, &mut points, &mut stroke);
    }
}

/// The area text covers, before rotation around the text's position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextBox {
    /// The smallest *x*.
    pub left: i64,

    /// The smallest *y*.
    pub top: i64,

    /// The largest *x*.
    pub right: i64,

    /// The largest *y*.
    pub bottom: i64,
}

impl TextBox {
    /// The distance from left to right.
    pub const fn width(&self) -> i64 {
        self.right - self.left
    }

    /// The distance from top to bottom.
    pub const fn height(&self) -> i64 {
        self.bottom - self.top
    }
}

/// Measures text as KiCad does (`EDA_TEXT::GetTextBox`), for selecting it and drawing around it.
///
/// This is an estimate with some room around the text, but parts of tall or deep characters can
/// still be outside it. So can the last line, if the first is empty: KiCad takes the height of a
/// line from the first one. KiCad also places the fields of symbols by the center of this box, so
/// changing it would move them.
pub fn text_box(text: &str, position: (i32, i32), style: &TextStyle) -> TextBox {
    let first = lines(text).next().unwrap_or("");
    let line_count = lines(text).count().max(1) as i64;

    let (mut width, line_height) = line_size(first, style);
    for line in lines(text).skip(1) {
        width = width.max(line_size(line, style).0);
    }

    // KiCad's allowances for what the line's height leaves out.
    let margin = round(line_height as f64 * 0.17);
    let overbar = if first.contains("~{") { line_height / 6 } else { 0 };
    let height = line_height + margin + (line_count - 1) * interline(style) + overbar;

    let lean = if style.italic { round(f64::from(style.height) * ITALIC_TILT) } else { 0 };
    let (x, y) = (i64::from(position.0), i64::from(position.1));

    let left = match (style.justify.horizontal, style.justify.mirror) {
        (HorizontalAlign::Left, false) | (HorizontalAlign::Right, true) => x,
        (HorizontalAlign::Center, _) => x - (width - lean) / 2,
        (HorizontalAlign::Left, true) | (HorizontalAlign::Right, false) => x - (width - lean),
    };

    let top = match style.justify.vertical {
        VerticalAlign::Top => y - margin,
        VerticalAlign::Center => y - height / 2,
        VerticalAlign::Bottom => y - height + margin,
    };

    TextBox { left, top, right: left + width, bottom: top + height }
}

/// The distance between the baselines of lines of text.
pub fn interline(style: &TextStyle) -> i64 {
    round(line_pitch(style)).clamp(i32::MIN.into(), i32::MAX.into())
}

fn line_pitch(style: &TextStyle) -> f64 {
    f64::from(style.height) * LINE_PITCH * LINE_PITCH_ADJUSTMENT * style.line_spacing
}

/// Splits text into lines. As in KiCad, a line break at the end does not start another line.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    let count = if text.is_empty() { 0 } else { usize::MAX };
    text.strip_suffix('\n').unwrap_or(text).split('\n').take(count)
}

/// How far text without marks moves the position of what comes after it.
pub(crate) fn advance(text: &str, style: &TextStyle, small: bool) -> i64 {
    let script = small.then_some(Mark::Subscript);
    place_run(text, (0, 0), style, script, |_, _, _| {}).x
}

/// A line of text and where its first glyph is placed.
struct Line<'a> {
    text: &'a str,
    x: i64,
    y: i64,
}

/// Finds where each line starts (KiCad's `getLinePositions`).
///
/// This rounds toward zero at each step, as KiCad does.
fn place_lines<'a>(
    text: &'a str,
    position: (i32, i32),
    style: &TextStyle,
) -> impl Iterator<Item = Line<'a>> {
    let (height, stroke_width) = (f64::from(style.height), f64::from(style.stroke_width));
    let interline = i64::from(line_pitch(style) as i32);
    let line_count = lines(text).count() as i64;

    let total = (height * 1.17) as i64 + (line_count - 1) * interline;
    let x = (stroke_width / 1.52) as i64;
    let y = (height - stroke_width * 0.052) as i64
        - match style.justify.vertical {
            VerticalAlign::Top => 0,
            VerticalAlign::Center => total / 2,
            VerticalAlign::Bottom => total,
        };

    lines(text).zip(0..).map(move |(text, index)| {
        let start = (position.0.into(), i64::from(position.1) + index * interline);
        let width = || line_end(text, start, style) - start.0;

        let x = match style.justify.horizontal {
            HorizontalAlign::Left => x,
            HorizontalAlign::Center => -width() / 2,
            HorizontalAlign::Right => -(width() + x),
        };

        Line { text, x: start.0 + x, y: start.1 + y }
    })
}

/// Where the text after a line would start.
fn line_end(text: &str, start: (i64, i64), style: &TextStyle) -> i64 {
    let mut end = start.0;
    for_each_run(text, false, |event| {
        if let Event::Text(text, script) = event {
            end = place_run(text, (end, start.1), style, script, |_, _, _| {}).x;
        }
    });
    end
}

/// The width and height of a single line of text, with a margin for the pen (KiCad's
/// `StringBoundaryLimits`).
///
/// Unlike [`text_box`], this has no allowance for overbars and what reaches below the line.
pub fn line_size(text: &str, style: &TextStyle) -> (i64, i64) {
    let mut end = 0;
    let mut bounds: Option<[i64; 4]> = None;

    for_each_run(text, false, |event| {
        if let Event::Text(text, script) = event {
            let start = end;
            let run = place_run(text, (start, 0), style, script, |_, _, _| {});
            end = run.x;

            let right = run.x - round(run.width * GLYPH_GAP);
            let top = (run.y as f64 - run.height) as i64;
            let run = [start.min(right), top.min(0), start.max(right), top.max(0)];

            bounds = Some(bounds.map_or(run, |all| {
                [all[0].min(run[0]), all[1].min(run[1]), all[2].max(run[2]), all[3].max(run[3])]
            }));
        }
    });

    let [left, top, right, bottom] = bounds.unwrap_or_default();
    let margin = 2 * round(f64::from(style.stroke_width) * 1.5);
    (right - left + margin, bottom - top + margin)
}

/// Part of a line, from [`for_each_run`].
enum Event<'a> {
    /// The start of an overbar or underline.
    BarStart,

    /// Text, and whether it is a [`Mark::Superscript`] or [`Mark::Subscript`].
    Text(&'a str, Option<Mark>),

    /// The end of the last bar started, and its height above the line's position as a multiple of
    /// the text height.
    BarEnd(f64),
}

/// Goes through a line's text and overbars, and also its underlines if `underline` is set.
fn for_each_run<'a>(line: &'a str, underline: bool, mut event: impl FnMut(Event<'a>)) {
    let mut open: Vec<Mark> = Vec::new();
    let (mut subscripts, mut superscripts) = (0, 0);

    for piece in parse(line) {
        // As in KiCad, each part outside marks and each outermost mark has its own underline.
        if underline && open.is_empty() {
            event(Event::BarStart);
        }

        match piece {
            Piece::Open(mark) => {
                open.push(mark);
                match mark {
                    Mark::Subscript => subscripts += 1,
                    Mark::Superscript => superscripts += 1,
                    Mark::Overbar => event(Event::BarStart),
                }
            }
            Piece::Close => match open.pop() {
                Some(Mark::Subscript) => subscripts -= 1,
                Some(Mark::Superscript) => superscripts -= 1,
                Some(Mark::Overbar) => event(Event::BarEnd(OVERBAR_HEIGHT)),
                None => {}
            },
            Piece::Text(text) => {
                // Nesting does not make text any smaller, and subscripts win over superscripts.
                let script = if subscripts > 0 {
                    Some(Mark::Subscript)
                } else if superscripts > 0 {
                    Some(Mark::Superscript)
                } else {
                    None
                };
                event(Event::Text(text, script));
            }
        }

        if underline && open.is_empty() {
            event(Event::BarEnd(UNDERLINE_HEIGHT));
        }
    }
}

/// Where a run of text ended.
struct RunEnd {
    /// Where the next run starts.
    x: i64,

    /// The vertical position, which is not that of the line in superscripts and subscripts.
    y: i64,

    /// The size the run's characters were drawn at.
    width: f64,
    height: f64,
}

/// Places the characters of text without marks (KiCad's `GetTextAsGlyphs`), calling `each` with
/// every glyph, its position, and its size.
fn place_run(
    text: &str,
    start: (i64, i64),
    style: &TextStyle,
    script: Option<Mark>,
    mut each: impl FnMut(Glyph, (i64, i64), (f64, f64)),
) -> RunEnd {
    let (mut x, mut y) = start;
    let (full_width, mut height) = (f64::from(style.width), f64::from(style.height));
    let mut width = full_width;

    if let Some(script) = script {
        width *= SCRIPT_SIZE;
        height *= SCRIPT_SIZE;
        let offset = if script == Mark::Subscript { SUBSCRIPT_OFFSET } else { SUPERSCRIPT_OFFSET };
        y = (y as f64 + height * offset) as i64;
    }

    let mut column = 0;

    for c in text.chars() {
        if c == '\t' {
            // Columns are as wide as the text's nominal width, whatever the characters are.
            let tab = i64::from(style.width);
            column = (column / TAB_COLUMNS + 1) * TAB_COLUMNS - 1;
            let mut stop =
                ((start.0 + tab * column) as f64 + full_width * advance_width(glyph(' '))) as i64;

            if tab > 0 && stop <= x {
                let skipped = (x - stop) / (tab * TAB_COLUMNS) + 1;
                column += skipped * TAB_COLUMNS;
                stop += skipped * tab * TAB_COLUMNS;
            }

            x = stop;
        } else {
            let glyph = glyph(c);
            each(glyph, (x, y), (width, height));
            x += round(width * advance_width(glyph));
        }

        column += 1;
    }

    RunEnd { x, y, width, height }
}

/// A glyph's width as a multiple of the text size.
fn advance_width(glyph: Glyph) -> f64 {
    // As KiCad does it, since the difference would not always round the same way otherwise.
    f64::from(glyph.right()) * SCALE - f64::from(glyph.left()) * SCALE
}

/// Draws one line.
fn draw_line(
    line: &Line<'_>,
    style: &TextStyle,
    transform: &Transform,
    points: &mut Vec<[f64; 2]>,
    stroke: &mut impl FnMut(&[[f64; 2]]),
) {
    let tilt = if style.italic { ITALIC_TILT } else { 0.0 };
    let mut x = line.x;
    let mut bars = Vec::new();

    let draw_bar = |start: i64, end: i64, height: f64, stroke: &mut dyn FnMut(&[[f64; 2]])| {
        let trim = f64::from(style.width) * BAR_TRIM;
        let y = line.y as f64 - f64::from(style.height) * height;
        stroke(&[
            transform.apply([start as f64 + trim, y]),
            transform.apply([end as f64 - trim, y]),
        ]);
    };

    for_each_run(line.text, style.underline, |event| match event {
        Event::BarStart => bars.push(x),
        Event::BarEnd(height) => {
            if let Some(start) = bars.pop() {
                draw_bar(start, x, height, stroke);
            }
        }
        Event::Text(text, script) => {
            x = place_run(text, (x, line.y), style, script, |glyph, at, size| {
                let left = f64::from(glyph.left()) * SCALE;
                for raw in glyph.raw_strokes() {
                    points.clear();
                    points.extend(raw.map(|(x, y)| {
                        let y = f64::from(y) * SCALE * size.1;
                        let x = (f64::from(x) * SCALE - left) * size.0 - y * tilt;
                        transform.apply([x + at.0 as f64, y + at.1 as f64])
                    }));
                    stroke(points);
                }
            })
            .x;
        }
    });
}

/// Mirrors and rotates points around the text's position.
struct Transform {
    origin: [f64; 2],
    mirror: bool,
    sin: f64,
    cos: f64,
}

impl Transform {
    fn new(position: (i32, i32), style: &TextStyle) -> Self {
        let (sin, cos) = sin_cos(style.angle);
        Self {
            origin: [position.0.into(), position.1.into()],
            mirror: style.justify.mirror,
            sin,
            cos,
        }
    }

    fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [origin_x, origin_y] = self.origin;
        let x = if self.mirror { origin_x - x } else { x - origin_x };
        let y = y - origin_y;
        [y * self.sin + x * self.cos + origin_x, y * self.cos - x * self.sin + origin_y]
    }
}

/// The sine and cosine of an angle, exact for multiples of 45°.
fn sin_cos(angle: Angle) -> (f64, f64) {
    let degrees = angle.degrees().rem_euclid(360.0);
    let diagonal = FRAC_1_SQRT_2;

    if degrees % 45.0 != 0.0 {
        return degrees.to_radians().sin_cos();
    }

    match (degrees / 45.0) as u8 {
        1 => (diagonal, diagonal),
        2 => (1.0, 0.0),
        3 => (diagonal, -diagonal),
        4 => (0.0, -1.0),
        5 => (-diagonal, -diagonal),
        6 => (-1.0, 0.0),
        7 => (-diagonal, diagonal),
        _ => (0.0, 1.0),
    }
}

/// Rounds to the nearest integer, halves away from zero.
fn round(value: f64) -> i64 {
    value.round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A style in which every font unit is one length unit.
    fn style(horizontal: HorizontalAlign, vertical: VerticalAlign) -> TextStyle {
        TextStyle {
            justify: Justify { horizontal, vertical, mirror: false },
            ..TextStyle::new(21, 21, 0)
        }
    }

    fn strokes(text: &str, position: (i32, i32), style: &TextStyle) -> Vec<Vec<[i64; 2]>> {
        let mut strokes = Vec::new();
        draw_text(text, position, style, |points| {
            strokes.push(points.iter().map(|point| point.map(round)).collect());
        });
        strokes
    }

    #[test]
    fn rotates_and_mirrors_around_the_position() {
        let mut style = style(HorizontalAlign::Left, VerticalAlign::Top);
        assert_eq!(strokes("I", (100, 100), &style), [[[105, 122], [105, 101]]]);

        style.justify.mirror = true;
        assert_eq!(strokes("I", (100, 100), &style), [[[95, 122], [95, 101]]]);

        style.justify.mirror = false;
        style.angle = Angle(90.0);
        assert_eq!(strokes("I", (100, 100), &style), [[[122, 95], [101, 95]]]);

        style.angle = Angle(-90.0);
        assert_eq!(strokes("I", (100, 100), &style), [[[78, 105], [99, 105]]]);
    }

    #[test]
    fn splits_lines() {
        let count = |text| lines(text).count();
        assert_eq!([count(""), count("\n"), count("a\n"), count("\n\n")], [0, 1, 1, 2]);
        assert_eq!(lines("a\n\nb").collect::<Vec<_>>(), ["a", "", "b"]);
    }

    #[test]
    fn line_spacing() {
        let mut style = style(HorizontalAlign::Left, VerticalAlign::Top);
        assert_eq!(interline(&style), 34);
        assert_eq!(strokes("I\nI", (0, 0), &style)[1], [[5, 55], [5, 34]]);

        style.line_spacing = 2.0;
        assert_eq!(interline(&style), 68);
        assert_eq!(strokes("I\nI", (0, 0), &style)[1], [[5, 89], [5, 68]]);
    }

    #[test]
    fn underlines_each_part() {
        let mut style = style(HorizontalAlign::Left, VerticalAlign::Top);
        style.underline = true;

        // Two letters, and one bar under each part: the mark is one part, with its bar over it.
        let strokes = strokes("I~{I_{I}}", (0, 0), &style);
        assert_eq!(strokes.len(), 6);
        assert_eq!(strokes[1], [[2, 24], [8, 24]]);
        assert_eq!(strokes[4], [[12, -5], [26, -5]]);
        assert_eq!(strokes[5], [[12, 24], [26, 24]]);
    }

    #[test]
    fn measures_text() {
        let left = style(HorizontalAlign::Left, VerticalAlign::Top);
        let one = text_box("II", (100, 100), &left);

        // Two letters less the gap after the last, and the height with its margin.
        assert_eq!(one, TextBox { left: 100, top: 96, right: 116, bottom: 121 });

        let two = text_box("I\nIII", (100, 100), &left);
        assert_eq!((two.width(), two.height()), (26, one.height() + 34));

        // As in KiCad, an empty first line has no height.
        assert_eq!(text_box("\nI", (100, 100), &left).height(), 34);

        let right = style(HorizontalAlign::Right, VerticalAlign::Bottom);
        let moved = text_box("II", (100, 100), &right);
        assert_eq!(moved, TextBox { left: 84, top: 79, right: 100, bottom: 104 });

        assert_eq!(text_box("", (5, 5), &left), TextBox { left: 5, top: 5, right: 5, bottom: 5 });
    }

    #[test]
    fn empty_text_has_no_strokes() {
        let style = TextStyle::new(21, 21, 3);
        assert_eq!(strokes("", (0, 0), &style).len(), 0);
        assert_eq!(strokes("\n", (0, 0), &style).len(), 0);
    }

    /// Files can hold any numbers, so no size may overflow.
    #[test]
    fn extreme_styles() {
        let text = "\tI ~{I_{I}}\t\nI\t\t";

        for size in [i32::MIN, -1, 0, 1, i32::MAX] {
            for line_spacing in [f64::NEG_INFINITY, 0.0, f64::NAN, f64::MAX] {
                for position in [i32::MIN, i32::MAX] {
                    let style = TextStyle { line_spacing, ..TextStyle::new(size, size, size) };
                    let position = (position, position);
                    draw_text(text, position, &style, |points| assert!(!points.is_empty()));
                    text_box(text, position, &style);
                    crate::wrap_text(text, i64::from(size), &style);
                }
            }
        }
    }
}
