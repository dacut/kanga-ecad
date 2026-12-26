//! The layers of a symbol's scene.

use {
    kanga_kicad_scene_shape::ShapeLayers,
    kanga_scene::{Color, Layer},
};

/// The layers of a symbol's scene, from back to front. Their numbers are their positions in
/// [`Scene::layers`](kanga_scene::Scene::layers).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SymbolLayer {
    /// The insides of shapes.
    Fill,

    /// Hatching, and other fills that take the color of the outline but are behind all outlines.
    OutlineFill,

    /// The outlines of shapes, and text that is part of the drawing.
    Outline,

    /// Pins, without their text.
    Pin,

    /// The names of pins.
    PinName,

    /// The numbers of pins.
    PinNumber,

    /// The reference.
    Reference,

    /// The value.
    Value,

    /// Other fields.
    Field,
}

impl SymbolLayer {
    /// All layers, from back to front.
    pub const ALL: [Self; 9] = [
        Self::Fill,
        Self::OutlineFill,
        Self::Outline,
        Self::Pin,
        Self::PinName,
        Self::PinNumber,
        Self::Reference,
        Self::Value,
        Self::Field,
    ];

    /// The layer's name and color.
    pub fn layer(self) -> Layer {
        let (name, color) = match self {
            Self::Fill => ("Symbol fill", Color::rgb(0xff, 0xf8, 0xd8)),
            Self::OutlineFill => ("Symbol fill in outline color", OUTLINE),
            Self::Outline => ("Symbol outline", OUTLINE),
            Self::Pin => ("Pin", OUTLINE),
            Self::PinName => ("Pin name", Color::rgb(0x1d, 0x5f, 0x74)),
            Self::PinNumber => ("Pin number", Color::rgb(0xa8, 0x44, 0x2a)),
            Self::Reference => ("Reference", Color::rgb(0x1d, 0x5f, 0x74)),
            Self::Value => ("Value", Color::rgb(0x1d, 0x5f, 0x74)),
            Self::Field => ("Field", Color::rgb(0x6a, 0x4c, 0x93)),
        };
        Layer { name: name.to_owned(), color }
    }
}

const OUTLINE: Color = Color::rgb(0x7c, 0x2d, 0x1a);

impl From<SymbolLayer> for u32 {
    fn from(layer: SymbolLayer) -> Self {
        layer as Self
    }
}

/// The layers of a symbol's shapes.
pub(crate) const SHAPE_LAYERS: ShapeLayers = ShapeLayers {
    fill: SymbolLayer::Fill as u32,
    outline_fill: SymbolLayer::OutlineFill as u32,
    outline: SymbolLayer::Outline as u32,
};
