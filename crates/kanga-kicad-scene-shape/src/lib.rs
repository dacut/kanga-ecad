//! Drawing the shapes and text in KiCad files as [`kanga_scene`] shapes.
//!
//! Symbols and schematics have the same kinds of shapes and text, but on different layers and in
//! different places. This crate has what they share: outlines with dashes, fills and hatching,
//! decorations at the ends of lines, curves, and text that wraps in a box. The shapes collect in a
//! [`Canvas`].
//!
//! ```
//! use {
//!     kanga_kicad_common::{Budget, Point, SchCoord},
//!     kanga_kicad_scene_shape::{Canvas, FileShape, LineOptions, ShapeLayers},
//!     kanga_kicad_symbol::{Circle, ShapeStyle},
//! };
//!
//! let circle = Circle {
//!     center: Point::ORIGIN,
//!     radius: SchCoord::from_mils(50),
//!     style: ShapeStyle::default(),
//! };
//! let layers = ShapeLayers { fill: 0, outline_fill: 1, outline: 2 };
//! let at = |p: Point| [p.x, p.y].map(|v| f64::from(v.iu()));
//! let budget = Budget::unlimited();
//! let mut canvas = Canvas::new(&budget);
//! FileShape::Circle(&circle).draw(&mut canvas, layers, at, &LineOptions::default());
//! assert_eq!(canvas.shapes[0].layer, 2);
//! ```

mod canvas;
mod curve;
mod shape;
mod text;

use kanga_kicad_common::{LineStyle, SchCoord};

pub use {
    canvas::{Canvas, paint, point, polyline},
    curve::{Bezier, Ellipse, Vector},
    shape::{Body, FileShape, ShapeLayers, corners, draw_shape},
    text::{TextArea, draw_text, is_vertical, text_bounds, text_style},
};

/// How lines are drawn where they do not say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineOptions {
    /// The width.
    pub width: SchCoord,

    /// The width of the thinnest lines. Those that are meant to be thinner are drawn with this. When
    /// KiCad plots schematics, this can be chosen, and is 0.0847 mm by default.
    pub min_width: SchCoord,

    /// The length of dashes, as a multiple of the line's width. The round ends of dashes count.
    pub dash_ratio: f64,

    /// The length of the gaps between dashes, as a multiple of the line's width.
    pub gap_ratio: f64,
}

impl Default for LineOptions {
    /// KiCad's defaults, with the dashes of ISO 128-2.
    fn default() -> Self {
        Self {
            width: SchCoord::from_mils(6),
            min_width: SchCoord(212),
            dash_ratio: 12.0,
            gap_ratio: 3.0,
        }
    }
}

impl LineOptions {
    /// The width to draw a line with, given the one it is meant to have.
    pub fn pen_width(&self, width: u32) -> u32 {
        width.max(u32::try_from(self.min_width.iu()).unwrap_or(0))
    }

    /// The dashes KiCad draws a style of line with. The round ends of dashes add the width of the
    /// line to their length and take it from the gaps.
    pub fn dashes(&self, style: LineStyle, width: u32) -> Vec<u32> {
        let scale = |ratio: f64| (f64::from(width) * ratio).round() as u32;
        let dash = scale((self.dash_ratio - 1.0).max(1.0));
        let gap = scale((self.gap_ratio + 1.0).max(1.0));
        let dot = scale(0.2);

        match style {
            LineStyle::Default | LineStyle::Solid => Vec::new(),
            LineStyle::Dash => vec![dash, gap],
            LineStyle::Dot => vec![dot, gap],
            LineStyle::DashDot => vec![dash, gap, dot, gap],
            LineStyle::DashDotDot => vec![dash, gap, dot, gap, dot, gap],
        }
    }
}
