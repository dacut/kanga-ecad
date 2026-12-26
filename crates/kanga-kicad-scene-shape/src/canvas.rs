//! Putting shapes on layers.

use {
    crate::curve::Vector,
    kanga_kicad_common::Color as KicadColor,
    kanga_scene::{Color, Geometry, Paint, Point, Shape, Stroke},
};

/// A color from a file, or the layer's if it gives none.
pub fn paint(color: Option<KicadColor>) -> Paint {
    match color {
        Some(color) if !color.is_unspecified() => {
            let KicadColor { r, g, b, a } = color;
            Paint::Color(Color { r, g, b, a: (a * 255.0).round() as u8 })
        }
        _ => Paint::Layer,
    }
}

/// Rounds to a point in the scene, or the nearest one there is.
pub fn point([x, y]: Vector) -> Point {
    Point { x: x.round() as i32, y: y.round() as i32 }
}

/// Connected lines through points, which are rounded.
pub fn polyline(points: &[Vector], closed: bool) -> Geometry {
    Geometry::Polyline { points: points.iter().copied().map(point).collect(), closed }
}

/// Collects shapes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Canvas {
    /// The shapes drawn so far.
    pub shapes: Vec<Shape>,
}

impl Canvas {
    /// Draws lines with a solid pen.
    pub fn stroke(&mut self, layer: impl Into<u32>, width: u32, paint: Paint, geometry: Geometry) {
        let stroke = Stroke { width, paint, dashes: Vec::new() };
        self.shape(layer, Some(stroke), None, geometry);
    }

    /// Fills the inside of a shape.
    pub fn fill(&mut self, layer: impl Into<u32>, paint: Paint, geometry: Geometry) {
        self.shape(layer, None, Some(paint), geometry);
    }

    /// Draws a shape with an outline, a fill, or both.
    pub fn shape(
        &mut self,
        layer: impl Into<u32>,
        stroke: Option<Stroke>,
        fill: Option<Paint>,
        geometry: Geometry,
    ) {
        self.shapes.push(Shape { layer: layer.into(), stroke, fill, geometry });
    }
}
