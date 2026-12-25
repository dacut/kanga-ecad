//! The layers of a symbol's scene, and putting shapes on them.

use {
    crate::curve::Vector,
    kanga_kicad_common::Color as KicadColor,
    kanga_scene::{Color, Geometry, Layer, Paint, Point, Shape, Stroke},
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

    pub(crate) fn layer(self) -> Layer {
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

/// A color from the file, or the layer's if it gives none.
pub(crate) fn paint(color: Option<KicadColor>) -> Paint {
    match color {
        Some(color) if !color.is_unspecified() => {
            let KicadColor { r, g, b, a } = color;
            Paint::Color(Color { r, g, b, a: (a * 255.0).round() as u8 })
        }
        _ => Paint::Layer,
    }
}

/// Rounds to a point in the scene, or the nearest one there is.
pub(crate) fn point([x, y]: Vector) -> Point {
    Point { x: x.round() as i32, y: y.round() as i32 }
}

pub(crate) fn polyline(points: &[Vector], closed: bool) -> Geometry {
    Geometry::Polyline { points: points.iter().copied().map(point).collect(), closed }
}

/// Collects shapes.
#[derive(Default)]
pub(crate) struct Canvas {
    pub shapes: Vec<Shape>,
}

impl Canvas {
    /// Draws lines with a solid pen.
    pub fn stroke(&mut self, layer: SymbolLayer, width: u32, paint: Paint, geometry: Geometry) {
        let stroke = Stroke { width, paint, dashes: Vec::new() };
        self.shape(layer, Some(stroke), None, geometry);
    }

    pub fn fill(&mut self, layer: SymbolLayer, paint: Paint, geometry: Geometry) {
        self.shape(layer, None, Some(paint), geometry);
    }

    pub fn shape(
        &mut self,
        layer: SymbolLayer,
        stroke: Option<Stroke>,
        fill: Option<Paint>,
        geometry: Geometry,
    ) {
        self.shapes.push(Shape { layer: layer as u32, stroke, fill, geometry });
    }
}
