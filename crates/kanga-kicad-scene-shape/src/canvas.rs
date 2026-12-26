//! Putting shapes on layers.

use {
    crate::curve::Vector,
    kanga_kicad_common::{Budget, Color as KicadColor},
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

/// Collects shapes, as long as there is memory for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas<'a> {
    /// The shapes drawn so far.
    pub shapes: Vec<Shape>,

    budget: &'a Budget,
}

impl<'a> Canvas<'a> {
    /// An empty canvas. Shapes that `budget` is not enough for are left out.
    pub fn new(budget: &'a Budget) -> Self {
        Self { shapes: Vec::new(), budget }
    }

    /// What the canvas takes its memory from.
    pub fn budget(&self) -> &'a Budget {
        self.budget
    }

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
        let has_room = match &geometry {
            Geometry::Polyline { points, .. } => self.budget.spend(size_of_val(points.as_slice())),
            Geometry::Lines(lines) => {
                self.budget.spend_all(lines.iter().map(|line| line_bytes(line.len())))
            }
            Geometry::Circle { .. } | Geometry::Arc { .. } | Geometry::Image { .. } => Ok(()),
        };
        if has_room.is_ok() {
            self.push(Shape { layer: layer.into(), stroke, fill, geometry });
        }
    }

    /// Makes room for a number of things that are only needed to draw a shape, and tells whether there
    /// is any.
    pub(crate) fn has_room_for(&self, count: usize, bytes: usize) -> bool {
        self.budget.spend_each(count, bytes).is_ok()
    }

    /// Adds one to the lines of a shape, or tells that there is no room for it. Shapes can have very
    /// many lines, so this is for [`lines`](Self::lines) that are still being made.
    pub(crate) fn add_line(
        &self,
        lines: &mut Vec<Vec<Point>>,
        points: impl ExactSizeIterator<Item = Point>,
    ) -> bool {
        self.budget.spend_each(points.len(), size_of::<Point>()).is_ok()
            && self.budget.push(lines, points.collect()).is_ok()
    }

    /// Draws lines that [there was room for](Self::add_line), if there are any.
    pub(crate) fn lines(&mut self, layer: u32, width: u32, paint: Paint, lines: Vec<Vec<Point>>) {
        if !lines.is_empty() {
            let stroke = Some(Stroke { width, paint, dashes: Vec::new() });
            self.push(Shape { layer, stroke, fill: None, geometry: Geometry::Lines(lines) });
        }
    }

    fn push(&mut self, shape: Shape) {
        let dashes = shape.stroke.iter().map(|stroke| size_of_val(stroke.dashes.as_slice()));
        if self.budget.spend_all(dashes).is_ok() {
            // If there is no room for the shape either, the budget tells.
            let _ = self.budget.push(&mut self.shapes, shape);
        }
    }
}

/// What one of the lines in [`Geometry::Lines`] takes.
fn line_bytes(points: usize) -> usize {
    size_of::<Vec<Point>>().saturating_add(points.saturating_mul(size_of::<Point>()))
}
