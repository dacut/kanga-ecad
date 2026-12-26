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

mod curve;
mod layer;
mod pin;
mod shape;
mod text;

use {
    crate::{layer::Canvas, pin::draw_pin, shape::draw_item},
    kanga_kicad_common::{Property, SchCoord},
    kanga_kicad_symbol::{DrawItem, Symbol},
    kanga_scene::{Item, ItemId, Scene},
};

pub use layer::SymbolLayer;

/// How symbols are drawn. The lengths are settings of a schematic, with KiCad's defaults for them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawOptions {
    /// The width of lines and text that do not give their own.
    pub line_width: SchCoord,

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
            line_width: SchCoord::from_mils(6),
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
    let mut items = Vec::new();
    let mut push = |id: SymbolItem, canvas: Canvas| {
        if !canvas.shapes.is_empty() {
            items.push(Item { id: id.into(), parent: None, shapes: canvas.shapes });
        }
    };

    for (unit_index, part) in (0..).zip(&symbol.units) {
        if ![0, unit].contains(&part.unit) || ![0, body_style].contains(&part.body_style) {
            continue;
        }

        for (index, item) in (0..).zip(&part.items) {
            let mut canvas = Canvas::default();
            match item {
                DrawItem::Pin(pin) => draw_pin(&mut canvas, pin, symbol, options),
                item => draw_item(&mut canvas, item, options),
            }
            push(SymbolItem::Drawing(unit_index, index), canvas);
        }
    }

    for (index, field) in (0..).zip(fields) {
        let mut canvas = Canvas::default();
        text::draw_field(&mut canvas, field, symbol, unit, options);
        push(SymbolItem::Field(index), canvas);
    }

    Scene {
        units_per_mm: SchCoord::IU_PER_MM as u32,
        layers: SymbolLayer::ALL.map(SymbolLayer::layer).into(),
        items,
    }
}
