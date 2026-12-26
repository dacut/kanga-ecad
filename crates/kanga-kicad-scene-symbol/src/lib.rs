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

mod layer;
mod pin;
mod text;

use {
    crate::{
        layer::SHAPE_LAYERS,
        pin::draw_pin,
        text::{draw_field, draw_free_text, draw_text_box},
    },
    kanga_kicad_common::{Point as KicadPoint, Property, SchCoord},
    kanga_kicad_scene_shape::{Canvas, FileShape},
    kanga_kicad_symbol::{DrawItem, Placement, Symbol},
    kanga_scene::{Geometry, Item, ItemId, Point, Scene, Shape},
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
    let mut parts = placed_symbol(symbol, unit, body_style, &Placement::default(), options);
    for (index, field) in (0..).zip(fields) {
        let mut canvas = Canvas::default();
        draw_field(&mut canvas, field, symbol, unit, options);
        parts.push((SymbolItem::Field(index), canvas.shapes));
    }

    parts.retain(|(_, shapes)| !shapes.is_empty());
    let items = parts
        .into_iter()
        .map(|(id, shapes)| Item { id: id.into(), parent: None, shapes })
        .collect();

    Scene {
        units_per_mm: SchCoord::IU_PER_MM as u32,
        layers: SymbolLayer::ALL.map(SymbolLayer::layer).into(),
        images: Vec::new(),
        items,
    }
}

/// Draws one unit of a symbol where it is placed on a sheet, without its fields. Text and pins'
/// names and numbers stay readable, however the symbol is turned.
///
/// The parts are in the order of the symbol's definition, including those without shapes. The
/// layers are [`SymbolLayer`]s.
pub fn placed_symbol(
    symbol: &Symbol,
    unit: u32,
    body_style: u32,
    placement: &Placement,
    options: &DrawOptions,
) -> Vec<(SymbolItem, Vec<Shape>)> {
    let mut parts = Vec::new();

    for (unit_index, part) in (0..).zip(&symbol.units) {
        if ![0, unit].contains(&part.unit) || ![0, body_style].contains(&part.body_style) {
            continue;
        }

        for (index, item) in (0..).zip(&part.items) {
            let shapes = draw_item(item, symbol, placement, options);
            parts.push((SymbolItem::Drawing(unit_index, index), shapes));
        }
    }
    parts
}

fn draw_item(
    item: &DrawItem,
    symbol: &Symbol,
    placement: &Placement,
    options: &DrawOptions,
) -> Vec<Shape> {
    let mut canvas = Canvas::default();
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
