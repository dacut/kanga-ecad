//! Pins: their lines, decorations, names, and numbers.

use {
    crate::{DrawOptions, SymbolLayer},
    kanga_kicad_common::{Angle, Budget, HorizontalAlign, Justify, SchCoord, VerticalAlign},
    kanga_kicad_scene_shape::{Canvas, Vector, draw_text, point, polyline},
    kanga_kicad_symbol::{
        Pin, PinNumberDisplay, PinOrientation, PinShape, PinType, Placement, StackedSummary,
        Symbol, stacked_items,
    },
    kanga_scene::{Geometry, Paint, Shape},
    kanga_stroke_font::{TextStyle, line_size, scratch_bytes},
};

/// The gap between pins and their text, besides the one that schematics set.
const TEXT_MARGIN: SchCoord = SchCoord::from_mils(4);

/// Half the size of the cross on pins that must not be connected.
const NO_CONNECT_SIZE: SchCoord = SchCoord::from_mils(15);

/// The shortest pin that a list of stacked numbers has to fit along to be on one line, for pins
/// shorter than that.
const MIN_NUMBERS_WIDTH: SchCoord = SchCoord::from_mils(50);

/// The largest icon for stacked pins: 1.5 mm.
const MAX_ICON_SIZE: SchCoord = SchCoord(15_000);

/// A pin's place, in whole units. As in KiCad, division rounds toward zero.
struct Place {
    /// Where wires connect.
    end: [i64; 2],

    /// Where the pin meets the symbol.
    root: [i64; 2],

    /// The direction from the end to the root.
    orientation: PinOrientation,

    /// The other direction, as a unit vector.
    outward: [i64; 2],

    line_width: i64,
}

impl Place {
    fn new(pin: &Pin, placement: &Placement, options: &DrawOptions) -> Self {
        let end = placement.place(pin.position);
        let orientation = placement.orient(pin.orientation);
        let outward = match orientation {
            PinOrientation::Right => [-1, 0],
            PinOrientation::Left => [1, 0],
            PinOrientation::Up => [0, 1],
            PinOrientation::Down => [0, -1],
        };
        let length = pin.length.to_i64();
        Self {
            end,
            root: [0, 1].map(|axis| end[axis] - outward[axis] * length),
            orientation,
            outward,
            line_width: options.lines.width.to_i64().max(0),
        }
    }

    fn vertical(&self) -> bool {
        self.outward[0] == 0
    }

    /// The point some way outward from the root and some way across. For horizontal pins, across is
    /// down, and for vertical ones, it is to the right.
    fn at(&self, outward: i64, across: i64) -> Vector {
        let [x, y] = self.outward.map(|direction| direction * outward);
        let [dx, dy] = if self.vertical() { [across, 0] } else { [0, across] };
        [(self.root[0] + x + dx) as f64, (self.root[1] + y + dy) as f64]
    }

    /// The point beside the middle of the pin.
    fn beside(&self, across: i64) -> [i64; 2] {
        let [x, y] = [0, 1].map(|axis| (self.root[axis] + self.end[axis]) / 2);
        if self.vertical() { [x + across, y] } else { [x, y + across] }
    }
}

pub(crate) fn draw_pin(
    canvas: &mut Canvas,
    pin: &Pin,
    symbol: &Symbol,
    placement: &Placement,
    options: &DrawOptions,
) {
    if pin.hidden && !options.hidden_pins {
        return;
    }

    let place = Place::new(pin, placement, options);
    draw_line(canvas, pin, &place, options);

    // Stacked numbers are divided into a list, and then joined.
    let numbers = pin.number.matches(',').count() + 1;
    let list = numbers.saturating_mul(6 * size_of::<String>());
    let bytes = list.saturating_add(4 * pin.number.len());
    let Ok(_loan) = canvas.budget().lend(bytes) else { return };
    PinText { pin, symbol, place, options }.draw(canvas);
}

/// The lines of a pin without its text.
pub(crate) fn pin_lines(
    pin: &Pin,
    placement: &Placement,
    options: &DrawOptions,
    budget: &Budget,
) -> Vec<Shape> {
    let mut canvas = Canvas::new(budget);
    draw_line(&mut canvas, pin, &Place::new(pin, placement, options), options);
    canvas.shapes
}

/// Where wires connect to a pin, and where it meets the symbol.
pub(crate) fn pin_ends(pin: &Pin, placement: &Placement) -> [[i64; 2]; 2] {
    let place = Place::new(pin, placement, &DrawOptions::default());
    [place.end, place.root]
}

fn draw_line(canvas: &mut Canvas, pin: &Pin, place: &Place, options: &DrawOptions) {
    // Unlike the lines, the text has no least width in KiCad.
    let width = options.lines.pen_width(place.line_width as u32);
    let mut stroke = |geometry| canvas.stroke(SymbolLayer::Pin, width, Paint::Layer, geometry);
    let line = |points: &[Vector]| polyline(points, false);

    // Half the size of decorations outside the symbol, and inside it.
    let number_size = pin.number_size.to_i64() / 2;
    let (outside, inside) = match (options.pin_symbol_size.to_i64(), pin.name_size.to_i64()) {
        (0, 0) => (number_size, number_size),
        (0, name_size) => (number_size, name_size / 2),
        (size, _) => (size, size),
    };

    // Where the pin's line starts.
    let start = match pin.shape {
        PinShape::Inverted | PinShape::InvertedClock => 2 * outside,
        PinShape::FallingEdgeClock => 2 * inside,
        _ => 0,
    };
    let end = place.end.map(|v| v as f64);
    stroke(line(&[place.at(start, 0), end]));

    if matches!(pin.shape, PinShape::Inverted | PinShape::InvertedClock) {
        let radius = u32::try_from(outside.abs()).unwrap_or(0);
        stroke(Geometry::Circle { center: point(place.at(outside, 0)), radius });
    }

    let tip = match pin.shape {
        PinShape::Clock | PinShape::InvertedClock | PinShape::ClockLow => Some(-2 * inside),
        PinShape::FallingEdgeClock => Some(2 * inside),
        _ => None,
    };
    if let Some(tip) = tip {
        stroke(line(&[place.at(0, inside), place.at(tip, 0), place.at(0, -inside)]));
    }

    let size = 2 * outside;
    match pin.shape {
        PinShape::InputLow | PinShape::ClockLow => {
            stroke(line(&[place.at(size, 0), place.at(size, -size), place.at(0, 0)]));
        }
        PinShape::OutputLow => stroke(line(&[place.at(0, -size), place.at(size, 0)])),
        PinShape::NonLogic => stroke(cross(place.at(0, 0), outside)),
        _ => {}
    }

    if pin.electrical_type == PinType::NoConnect {
        stroke(cross(end, NO_CONNECT_SIZE.to_i64()));
    }
}

/// Two diagonal lines through a point.
fn cross([x, y]: Vector, size: i64) -> Geometry {
    let size = size as f64;
    let line = |slope: f64| vec![[x - size, y - size * slope], [x + size, y + size * slope]];
    let lines = [line(1.0), line(-1.0)];
    Geometry::Lines(lines.map(|line| line.into_iter().map(point).collect()).into())
}

/// How a pin's number is shown.
enum Number {
    Line(String),

    /// Stacked numbers, one on each line, between braces.
    List(Vec<String>),

    /// Stacked numbers as an icon, with text before and after it.
    Icon {
        before: String,
        after: String,
    },
}

impl Number {
    fn new(pin: &Pin, budget: &Budget) -> Option<Self> {
        // The icon shows even where the text is too small to.
        let summary = StackedSummary::of(&pin.number);
        if let Some(summary) = &summary
            && summary.count > 1
        {
            let (first, count) = (|| summary.first.clone(), || summary.count.to_string());
            match pin.number_display {
                PinNumberDisplay::All | PinNumberDisplay::First => {}
                PinNumberDisplay::FirstAndIcon => {
                    return Some(Self::Icon { before: first(), after: String::new() });
                }
                PinNumberDisplay::FirstAndCount => {
                    return Some(Self::Icon { before: first(), after: count() });
                }
                PinNumberDisplay::IconOnly => {
                    return Some(Self::Icon { before: String::new(), after: String::new() });
                }
            }
        }

        if pin.number.is_empty() || pin.number_size.iu() <= 0 {
            return None;
        }

        let Some(items) = stacked_items(&pin.number) else {
            return Some(Self::Line(pin.number.clone()));
        };

        if let (PinNumberDisplay::First, Some(summary)) = (pin.number_display, summary) {
            return Some(Self::Line(summary.first));
        }

        let line = format!("[{}]", items.join(","));
        let room = pin.length.max(MIN_NUMBERS_WIDTH).to_i64();
        if items.len() < 2 || measure(&line, pin.number_size.iu(), budget)[0] <= room {
            Some(Self::Line(line))
        } else {
            Some(Self::List(items))
        }
    }
}

/// The width and height of text of a size, which are zero if `budget` is not enough to find them.
fn measure(text: &str, size: i32, budget: &Budget) -> [i64; 2] {
    let Ok(_loan) = budget.lend(scratch_bytes(text)) else { return [0; 2] };

    let stroke_width = (f64::from(size) / 8.0).round() as i32;
    line_size(text, &TextStyle::new(size, size, stroke_width)).into()
}

struct PinText<'a> {
    pin: &'a Pin,
    symbol: &'a Symbol,
    place: Place,
    options: &'a DrawOptions,
}

impl PinText<'_> {
    fn draw(&self, canvas: &mut Canvas) {
        let Self { pin, symbol, place, options } = self;
        let shows_name = symbol.show_pin_names && !pin.name.is_empty() && pin.name_size.iu() > 0;
        let name = shows_name.then_some(pin.name.as_str());
        let number = if symbol.show_pin_numbers { Number::new(pin, canvas.budget()) } else { None };

        // In whole mils. The conversion limits what schematics can set.
        let mil = f64::from(SchCoord::from_mils(1).iu());
        let gap = i64::from(((24.0 * options.text_offset_ratio).round() * mil) as i32);
        let offset = gap + TEXT_MARGIN.to_i64() + place.line_width;
        let inside = symbol.pin_name_offset.to_i64();

        // Numbers are above the pin, or to its left, unless a name is there.
        let mut number_below = false;

        if let Some(name) = name {
            let size = pin.name_size.iu();

            if inside != 0 {
                // Inside the symbol, starting or ending next to the pin.
                let horizontal = match place.orientation {
                    PinOrientation::Right | PinOrientation::Up => HorizontalAlign::Left,
                    PinOrientation::Left | PinOrientation::Down => HorizontalAlign::Right,
                };
                let justify = Justify { horizontal, ..Justify::default() };
                let [x, y] = place.at(-inside, 0);
                self.text(canvas, SymbolLayer::PinName, name, [x, y], size, justify);
            } else {
                number_below = true;
                let position = place.beside(-offset).map(|v| v as f64);
                let justify = Justify { vertical: VerticalAlign::Bottom, ..Justify::default() };
                self.text(canvas, SymbolLayer::PinName, name, position, size, justify);
            }

            if pin.stack_icon_on_name && is_stacked(&pin.number) {
                self.name_icon(canvas, name, inside, gap);
            }
        }

        if let Some(number) = number {
            self.number(canvas, &number, offset, number_below);
        }
    }

    fn text(
        &self,
        canvas: &mut Canvas,
        layer: SymbolLayer,
        text: &str,
        position: Vector,
        size: i32,
        justify: Justify,
    ) {
        let angle = if self.place.vertical() { Angle(90.0) } else { Angle::ZERO };
        let style = TextStyle {
            justify,
            angle,
            ..TextStyle::new(size, size, self.place.line_width as i32)
        };
        draw_text(canvas, layer, Paint::Layer, text, position, &style);
    }

    fn number(&self, canvas: &mut Canvas, number: &Number, offset: i64, below: bool) {
        let size = self.pin.number_size.iu();
        let layer = SymbolLayer::PinNumber;

        match number {
            Number::Line(text) => {
                let (offset, vertical) = match below {
                    false => (-offset, VerticalAlign::Bottom),
                    true => (offset, VerticalAlign::Top),
                };
                let position = self.place.beside(offset).map(|v| v as f64);
                let justify = Justify { vertical, ..Justify::default() };
                self.text(canvas, layer, text, position, size, justify);
            }
            Number::List(items) => self.list(canvas, items, offset, below),
            Number::Icon { before, after } => self.summary(canvas, before, after, offset, below),
        }
    }

    /// Stacks numbers between braces.
    fn list(&self, canvas: &mut Canvas, items: &[String], offset: i64, below: bool) {
        let size = self.pin.number_size.iu();
        let pitch = (f64::from(size) * 1.3).round() as i64;
        let count = items.len() as i64;
        let first = if below { offset + pitch / 2 } else { -offset - (2 * count - 1) * pitch / 2 };

        for (index, item) in (0..).zip(items) {
            let position = self.place.beside(first + index * pitch).map(|v| v as f64);
            let layer = SymbolLayer::PinNumber;
            self.text(canvas, layer, item, position, size, Justify::default());
        }

        let widest =
            items.iter().map(|item| measure(item, size, canvas.budget())[0]).max().unwrap_or(0);
        let brace = i64::from(size) / 3;
        let distance = widest / 2 + brace;
        let (top, bottom) = (first - 2 * brace, first + (count - 1) * pitch);
        let middle = (top + bottom) / 2;

        for side in [-1, 1] {
            // Points along the pin, and across it.
            let corners = [
                (distance, top),
                (distance + brace / 2, top),
                (distance + brace, middle),
                (distance + brace / 2, bottom),
                (distance, bottom),
            ];
            let points = corners.map(|(along, across)| {
                let [x, y] = self.place.beside(across);
                let along = side * along;
                let point = if self.place.vertical() { [x, y + along] } else { [x + along, y] };
                point.map(|v| v as f64)
            });
            let width = self.place.line_width as u32;
            let brace = polyline(&points, false);
            canvas.stroke(SymbolLayer::PinNumber, width, Paint::Layer, brace);
        }
    }

    /// Draws an icon with the first number before it and the count after it.
    fn summary(&self, canvas: &mut Canvas, before: &str, after: &str, offset: i64, below: bool) {
        let size = self.pin.number_size.iu().max(0);
        let size_of = |text: &str, size: i32| {
            if text.is_empty() || size == 0 { [0, 0] } else { measure(text, size, canvas.budget()) }
        };
        let sizes = [self.pin.number_size, self.pin.name_size, Pin::DEFAULT_TEXT_SIZE];
        let icon = sizes.into_iter().find(|size| size.iu() > 0).unwrap_or_default();
        let icon = icon.min(MAX_ICON_SIZE).to_i64();
        let icon_size = [icon * 4 / 5, 2 * (icon * 3 / 10) + (icon / 8).max(1)];

        let after_size = (i64::from(size) * 3 / 5) as i32;
        let (before_size, after_extent) = (size_of(before, size), size_of(after, after_size));
        let has_after = after_extent[0] > 0;
        let before_width = if before_size[0] > 0 { before_size[0] + icon / 4 } else { 0 };
        let after_width = if has_after { after_extent[0] + icon / 8 } else { 0 };
        let width = before_width + icon_size[0] + after_width;

        let drop = i64::from(size) / 5;
        let after_reach = if has_after { 2 * (drop + after_extent[1] / 2) } else { 0 };
        let height = before_size[1].max(icon_size[1]).max(i64::from(size)).max(after_reach);
        let across = if below { offset + height / 2 } else { -offset - height / 2 };

        // What is longer than the pin sticks out at its free end. Positions are in the direction of
        // reading, which is up for vertical text.
        let shift = ((width - self.pin.length.to_i64()) / 2).max(0);
        let shift = match self.place.orientation {
            PinOrientation::Left | PinOrientation::Down => shift,
            PinOrientation::Right | PinOrientation::Up => -shift,
        };
        let start = -width / 2 + shift;
        let place = |along: i64, drop: i64| {
            let [x, y] = self.place.beside(across + drop);
            if self.place.vertical() { [x, y - along] } else { [x + along, y] }
        };

        let justify = Justify { horizontal: HorizontalAlign::Left, ..Justify::default() };
        let after_start = start + before_width + icon_size[0] + icon / 8;
        for (text, position, size) in
            [(before, place(start, 0), size), (after, place(after_start, drop), after_size)]
        {
            if size > 0 {
                let position = position.map(|v| v as f64);
                self.text(canvas, SymbolLayer::PinNumber, text, position, size, justify);
            }
        }

        let center = place(start + before_width + icon_size[0] / 2, 0);
        self.icon(canvas, SymbolLayer::PinNumber, center, icon);
    }

    /// Draws the icon of stacked pins after a pin's name.
    fn name_icon(&self, canvas: &mut Canvas, name: &str, inside: i64, gap: i64) {
        let [width, height] = measure(name, self.pin.name_size.iu(), canvas.budget());
        let size = self.pin.name_size.min(MAX_ICON_SIZE).to_i64();
        let reach = size * 3 / 4;

        let center = if inside != 0 {
            self.place.at(-(inside + width + reach), 0).map(|v| v as i64)
        } else {
            // On the side of the symbol for pins to the left and up, and otherwise the other.
            let [x, y] = self.place.beside(-gap - height / 2);
            let along = width / 2 + reach;
            match self.place.orientation {
                PinOrientation::Left => [x + along, y],
                PinOrientation::Right => [x - along, y],
                PinOrientation::Up => [x, y + along],
                PinOrientation::Down => [x, y - along],
            }
        };
        self.icon(canvas, SymbolLayer::PinName, center, size);
    }

    /// Three bars, in the direction of the text.
    fn icon(&self, canvas: &mut Canvas, layer: SymbolLayer, center: [i64; 2], size: i64) {
        let (thickness, length) = ((size / 8).max(1), size * 4 / 5);

        for bar in [-1, 0, 1] {
            let (mut middle, mut extent) = ([0, bar * (size * 3 / 10)], [length, thickness]);
            if self.place.vertical() {
                middle.reverse();
                extent.reverse();
            }

            let [left, top] = [0, 1].map(|axis| center[axis] + middle[axis] - extent[axis] / 2);
            let [right, bottom] = [left + extent[0], top + extent[1]];
            let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
            let corners = corners.map(|corner| corner.map(|v| v as f64));
            canvas.fill(layer, Paint::Layer, polyline(&corners, true));
        }
    }
}

/// Whether a pin number is a list, valid or not.
fn is_stacked(number: &str) -> bool {
    StackedSummary::of(number).is_some_and(|summary| summary.count > 1)
}
