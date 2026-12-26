//! Drawings of KiCad library symbols, as [`kanga_scene`] scenes.
//!
//! [`symbol_scene`] draws one unit of a symbol the way KiCad shows it, following `LIB_SYMBOL::Plot`
//! and what it calls:
//!
//! ```
//! use {
//!     kanga_kicad_scene_symbol::{DrawOptions, SymbolLayer, symbol_scene},
//!     kanga_kicad_symbol::SymbolLib,
//! };
//!
//! let source = r#"(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor")
//!     (symbol "R" (property "Reference" "R" (at 2 0 90) (effects (font (size 1.27 1.27))))
//!         (symbol "R_0_1" (rectangle (start -1 -2.5) (end 1 2.5)
//!             (stroke (width 0.254) (type default)) (fill (type none))))))"#;
//! let lib = SymbolLib::parse(source).unwrap();
//! let resistor = lib.symbol("R").unwrap();
//! let scene = symbol_scene(resistor, &resistor.properties, 1, 1, &DrawOptions::default());
//!
//! // The outline, and `R?`.
//! let layers: Vec<u32> =
//!     scene.items.iter().flat_map(|item| &item.shapes).map(|shape| shape.layer).collect();
//! assert_eq!(layers, [SymbolLayer::Outline as u32, SymbolLayer::Reference as u32]);
//! ```
//!
//! # Differences from KiCad
//!
//! - Each kind of thing has a [layer](SymbolLayer) of its own, so what covers what depends on the
//!   layers first and on the order of items second, as on KiCad's screen. KiCad's plots go by the
//!   order of items for all but fills.
//! - Bézier curves can be filled. KiCad's SVG plots leave them unfilled.
//! - The colors are not KiCad's.
//!
//! # Not yet handled
//!
//! - Text variables (`${VALUE}`) are drawn as they are written.
//! - Text in outline fonts is drawn with KiCad's own font.
//! - The numbers of stacked pins (`[1-3,5]`) are drawn as they are written, on one line.

mod layer;
mod pin;
mod text;

use {
    crate::{
        layer::SHAPE_LAYERS,
        pin::{draw_pin, pin_ends, pin_lines},
        text::{draw_field, draw_free_text, draw_text_box, placed_text_bounds},
    },
    kanga_kicad_common::{Budget, Point as KicadPoint, Property, SchCoord},
    kanga_kicad_scene_shape::{Canvas, FileShape},
    kanga_kicad_symbol::{DrawItem, Placement, Symbol, Unit},
    kanga_scene::{Bounds, Geometry, Item, ItemId, Point, Scene, Shape},
    std::borrow::Cow,
};

pub use {kanga_kicad_scene_shape::LineOptions, layer::SymbolLayer};

/// How symbols are drawn. The lengths are settings of a schematic, with KiCad's defaults for them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawOptions {
    /// How lines and pins are drawn where they do not say.
    pub lines: LineOptions,

    /// The width of the lines of text that does not give its own, except that of pins.
    pub text_width: SchCoord,

    /// The gap between pins and their text, as a fraction of 24 mils.
    pub text_offset_ratio: f64,

    /// Half the size of the decorations of pins, such as circles for inverted ones. If zero, it
    /// follows from the size of the pin's text.
    pub pin_symbol_size: SchCoord,

    /// Whether hidden pins are drawn.
    pub hidden_pins: bool,

    /// Whether hidden fields are drawn.
    pub hidden_fields: bool,
}

impl Default for DrawOptions {
    fn default() -> Self {
        Self {
            lines: LineOptions::default(),
            text_width: SchCoord::from_mils(6),
            text_offset_ratio: 0.15,
            pin_symbol_size: SchCoord::from_mils(25),
            hidden_pins: false,
            hidden_fields: false,
        }
    }
}

/// Which part of a symbol an item of its scene shows. What is in a library has no UUIDs, so the
/// [`ItemId`]s are made from positions.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SymbolItem {
    /// A drawing or pin: an index in [`Symbol::units`], and one in that unit's items.
    Drawing(u32, u32),

    /// A field: an index in the properties.
    Field(u32),
}

impl From<SymbolItem> for ItemId {
    fn from(item: SymbolItem) -> Self {
        let words = match item {
            SymbolItem::Drawing(unit, item) => [1, unit, item],
            SymbolItem::Field(index) => [2, index, 0],
        };
        let mut id = [0; 16];

        for (bytes, word) in id.as_chunks_mut().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
        Self(id)
    }
}

impl SymbolItem {
    /// The part an ID made from one stands for, or `None` for any other ID.
    pub fn from_id(id: ItemId) -> Option<Self> {
        let (words, _) = id.0.as_chunks();
        let item = match [0, 1, 2].map(|index| u32::from_be_bytes(words[index])) {
            [1, unit, item] => Self::Drawing(unit, item),
            [2, index, _] => Self::Field(index),
            _ => return None,
        };

        (ItemId::from(item) == id).then_some(item)
    }
}

/// Draws one unit of a symbol in one body style, both counted from 1, around the symbol's origin.
/// The unit's own drawings come with those that all units or body styles share. Drawings that are
/// private to the library are left out.
///
/// `fields` are the symbol's properties. A [derived](Symbol::extends) symbol has its own, but the
/// drawings of its [root](kanga_kicad_symbol::SymbolLib::root), which is what `symbol` must be.
pub fn symbol_scene(
    symbol: &Symbol,
    fields: &[Property],
    unit: u32,
    body_style: u32,
    options: &DrawOptions,
) -> Scene {
    let budget = Budget::unlimited();
    let as_defined = |_: &Unit, item| Cow::Borrowed(item);
    let placement = Placement::default();
    let mut parts =
        placed_symbol(symbol, unit, body_style, as_defined, &placement, options, &budget);
    for (index, field) in (0..).zip(fields) {
        let mut canvas = Canvas::new(&budget);
        draw_field(&mut canvas, field, symbol, unit, options);
        parts.push((SymbolItem::Field(index), canvas.shapes));
    }

    parts.retain(|(_, shapes)| !shapes.is_empty());
    let items = parts
        .into_iter()
        .map(|(id, shapes)| Item { id: id.into(), parent: None, faded: false, shapes })
        .collect();

    Scene {
        units_per_mm: SchCoord::IU_PER_MM as u32,
        layers: SymbolLayer::ALL.map(SymbolLayer::layer).into(),
        images: Vec::new(),
        items,
    }
}

/// Draws one unit of a symbol where it is placed on a sheet, without its fields. Text and pins'
/// names and numbers stay readable, however the symbol is turned. A unit or body style of 0 stands
/// for all of them.
///
/// `placed` gives each drawing and pin as it is where the symbol is placed, which can have other text
/// than in the definition. It is given them one after another, with the unit they are in, so that no
/// copy of the whole symbol is needed.
///
/// The parts are in the order of the symbol's definition, including those without shapes. The
/// layers are [`SymbolLayer`]s. What `budget` is not enough for is left out.
pub fn placed_symbol<'a>(
    symbol: &'a Symbol,
    unit: u32,
    body_style: u32,
    mut placed: impl FnMut(&'a Unit, &'a DrawItem) -> Cow<'a, DrawItem>,
    placement: &Placement,
    options: &DrawOptions,
    budget: &Budget,
) -> Vec<(SymbolItem, Vec<Shape>)> {
    let mut parts = Vec::new();

    for (unit_index, part) in (0..).zip(&symbol.units) {
        if !part.is_part_of(unit, body_style) {
            continue;
        }

        for (index, item) in (0..).zip(&part.items) {
            // Hidden items have no shapes, but can be many.
            if budget.spend(size_of::<(SymbolItem, Vec<Shape>)>()).is_err() {
                return parts;
            }
            let shapes = draw_item(&placed(part, item), symbol, placement, options, budget);
            parts.push((SymbolItem::Drawing(unit_index, index), shapes));
        }
    }
    parts
}

/// The areas a unit of a symbol covers on a sheet, without its fields and the text of its pins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SymbolBounds {
    /// The body, which visible pins reach but are not part of.
    pub body: Bounds,

    /// The body and the pins.
    pub with_pins: Bounds,
}

/// The size of the marks for pins that are not connected.
const OPEN_PIN_RADIUS: SchCoord = SchCoord::from_mils(15);

impl SymbolBounds {
    /// The areas for one unit of a symbol in one body style, or `None` if there is nothing to see.
    /// The shapes are drawn for that, one after another. What `budget` is not enough for is left out.
    pub fn new(
        symbol: &Symbol,
        unit: u32,
        body_style: u32,
        placement: &Placement,
        budget: &Budget,
    ) -> Option<Self> {
        let at = |[x, y]: [i64; 2]| Bounds { left: x, top: y, right: x, bottom: y };
        let mut bounds: Option<Self> = None;
        let mut add = |body: Bounds, with_pins: Bounds| {
            let new = Self { body, with_pins };
            bounds = Some(bounds.map_or(new, |old| Self {
                body: old.body.union(new.body),
                with_pins: old.with_pins.union(new.with_pins),
            }));
        };

        // Lines only count with a width of their own.
        let options = DrawOptions {
            lines: LineOptions {
                width: SchCoord(0),
                min_width: SchCoord(0),
                ..LineOptions::default()
            },
            text_width: SchCoord(0),
            ..DrawOptions::default()
        };

        for part in &symbol.units {
            if !part.is_part_of(unit, body_style) {
                continue;
            }

            for item in &part.items {
                if budget.is_exceeded() {
                    return bounds;
                }
                match item {
                    DrawItem::Pin(pin) if pin.hidden => {}
                    DrawItem::Pin(pin) => {
                        let [end, root] = pin_ends(pin, placement).map(at);
                        let lines = pin_lines(pin, placement, &options, budget);
                        let lines = lines.iter().filter_map(Shape::bounds).reduce(Bounds::union);
                        let whole = lines.map_or(end, |lines| lines.union(end)).union(root);

                        // Pins of definitions count as not connected, and so have a mark for that.
                        add(root, whole.union(end.inflate(OPEN_PIN_RADIUS.to_i64())).inflate(1));
                    }
                    DrawItem::Text(text) if text.private || text.hidden => {}
                    DrawItem::Text(text) => {
                        let area = placed_text_bounds(text, placement, budget);
                        add(area, area);
                    }
                    item => {
                        let shapes = draw_item(item, symbol, placement, &options, budget);
                        if let Some(area) =
                            shapes.iter().filter_map(Shape::bounds).reduce(Bounds::union)
                        {
                            add(area, area);
                        }
                    }
                }
            }
        }
        bounds
    }
}

fn draw_item(
    item: &DrawItem,
    symbol: &Symbol,
    placement: &Placement,
    options: &DrawOptions,
    budget: &Budget,
) -> Vec<Shape> {
    let mut canvas = Canvas::new(budget);
    let shape = match item {
        DrawItem::Arc(arc) => FileShape::Arc(arc),
        DrawItem::Bezier(bezier) => FileShape::Bezier(bezier),
        DrawItem::Circle(circle) => FileShape::Circle(circle),
        DrawItem::Ellipse(ellipse) => FileShape::Ellipse(ellipse),
        DrawItem::Polyline(polyline) => FileShape::Polyline(polyline),
        DrawItem::Rectangle(rectangle) => FileShape::Rectangle(rectangle),
        DrawItem::Pin(pin) => {
            draw_pin(&mut canvas, pin, symbol, placement, options);
            return canvas.shapes;
        }
        DrawItem::Text(text) => {
            draw_free_text(&mut canvas, text, placement, options);
            return canvas.shapes;
        }
        DrawItem::TextBox(text_box) => {
            draw_text_box(&mut canvas, text_box, placement, options);
            return canvas.shapes;
        }
    };

    // Shapes, with their hatching, turn with the symbol.
    let at = |p: KicadPoint| [f64::from(p.x.iu()), -f64::from(p.y.iu())];
    shape.draw(&mut canvas, SHAPE_LAYERS, at, &options.lines);
    if *placement != Placement::default() {
        for shape in &mut canvas.shapes {
            place_geometry(&mut shape.geometry, placement);
        }
    }
    canvas.shapes
}

fn place_geometry(geometry: &mut Geometry, placement: &Placement) {
    let place = |point: &mut Point| {
        let [x, y] = placement.move_to_sheet([point.x.into(), point.y.into()]);
        let limit = |v: i64| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        *point = Point { x: limit(x), y: limit(y) };
    };

    match geometry {
        Geometry::Polyline { points, .. } => points.iter_mut().for_each(place),
        Geometry::Lines(lines) => lines.iter_mut().flatten().for_each(place),
        Geometry::Circle { center, .. } => place(center),
        Geometry::Arc { start, mid, end } => [start, mid, end].into_iter().for_each(place),
        Geometry::Image { corners, .. } => corners.iter_mut().for_each(place),
    }
}
