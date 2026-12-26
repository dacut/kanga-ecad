//! Drawings as shapes on layers.
//!
//! A [`Scene`] is what a viewer needs to show a design, and no more: shapes in fixed-point
//! coordinates, the layers they are on, and the ID of the item each belongs to, so that items can
//! be picked, highlighted, and replaced when they change. It knows nothing about the design's file
//! format, and nothing about how it will be shown.
//!
//! [`Scene::encode`] turns a scene into bytes for a viewer, and [`Scene::decode`] reads them back.
//! When the drawing changes, a [`SceneChange`] has only what is different.
//!
//! ```
//! use kanga_scene::{Geometry, Item, ItemId, Layer, Paint, Point, Scene, Shape, Stroke};
//!
//! let line = Geometry::Polyline {
//!     points: vec![Point { x: 0, y: 0 }, Point { x: 25_400, y: 0 }],
//!     closed: false,
//! };
//! let scene = Scene {
//!     units_per_mm: 10_000,
//!     layers: vec![Layer { name: "Wires".to_owned(), ..Layer::default() }],
//!     images: Vec::new(),
//!     items: vec![Item {
//!         id: ItemId([1; 16]),
//!         parent: None,
//!         faded: false,
//!         shapes: vec![Shape {
//!             layer: 0,
//!             stroke: Some(Stroke { width: 1_524, paint: Paint::Layer, dashes: Vec::new() }),
//!             fill: None,
//!             geometry: line,
//!         }],
//!     }],
//! };
//!
//! assert_eq!(Scene::decode(&scene.encode()).unwrap(), scene);
//! ```

mod bounds;
mod change;
mod codec;

pub use {
    bounds::{ArcCircle, Bounds},
    change::{ChangeMismatch, ImageSource, ItemsChange, SceneChange},
    codec::{DecodeError, VERSION},
};

/// A drawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// How many units of length make a millimeter. Coordinates and widths are in these units, with
    /// *y* pointing down.
    pub units_per_mm: u32,

    /// The layers, from the one drawn first (at the back) to the one drawn last.
    pub layers: Vec<Layer>,

    /// The pictures that [`Geometry::Image`] shows, each of which can be in several places.
    pub images: Vec<Image>,

    /// The items. Within a layer, shapes are drawn in the order of their items, and then in their
    /// order in the item.
    pub items: Vec<Item>,
}

/// A set of shapes that are drawn, colored, and hidden together.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Layer {
    /// The layer's name.
    pub name: String,

    /// The color of shapes with [`Paint::Layer`]. A viewer may use another, to suit its background
    /// or the user's taste.
    pub color: Color,
}

/// A picture, as the bytes of a file.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Image {
    /// The kind of file, such as `image/png`.
    pub media_type: String,

    /// How many pixels it is wide, as the file says. Decoding it takes memory for all of them,
    /// however small the file is.
    pub width: u32,

    /// How many pixels it is high.
    pub height: u32,

    /// The file.
    pub data: Vec<u8>,
}

/// Identifies an item. These are the bytes of a UUID in most formats.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ItemId(pub [u8; 16]);

impl ItemId {
    /// The ID of what cannot be selected, such as the frame around a page.
    pub const NONE: Self = Self([0; 16]);
}

/// Something in the design that can be selected, and its shapes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// The item's ID.
    pub id: ItemId,

    /// The item this is part of and moves with, such as the symbol that a pin belongs to.
    pub parent: Option<ItemId>,

    /// Whether the item is drawn faded, halfway to the background, such as a part that is not to be
    /// fitted.
    pub faded: bool,

    /// The item's shapes.
    pub shapes: Vec<Shape>,
}

/// A shape on a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The layer's index in [`Scene::layers`].
    pub layer: u32,

    /// How the outline is drawn, if it is.
    pub stroke: Option<Stroke>,

    /// How the inside is filled, if it is. Polylines and arcs are filled up to the line between
    /// their ends, and [`Geometry::Lines`] has no inside.
    pub fill: Option<Paint>,

    /// The shape itself.
    pub geometry: Geometry,
}

/// How lines are drawn. Their ends and corners are round.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stroke {
    /// The width. Zero is the thinnest visible line, whatever the zoom.
    pub width: u32,

    /// The color.
    pub paint: Paint,

    /// The lengths of dashes and the gaps between them, in turn and starting with a dash, repeated
    /// along the line. They are measured between the centers of the round ends. Empty for a solid
    /// line. The thinnest lines, of width zero, are always solid.
    pub dashes: Vec<u32>,
}

/// A color, or the layer's.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Paint {
    /// The layer's color.
    #[default]
    Layer,

    /// The shape's own color.
    Color(Color),
}

/// A color, with its opacity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Color {
    /// Red.
    pub r: u8,

    /// Green.
    pub g: u8,

    /// Blue.
    pub b: u8,

    /// Opacity: 0 is invisible and 255 opaque.
    pub a: u8,
}

impl Color {
    /// Opaque black.
    pub const BLACK: Self = Self::rgb(0, 0, 0);

    /// An opaque color.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
    }
}

/// A position.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Point {
    /// Distance to the right.
    pub x: i32,

    /// Distance down.
    pub y: i32,
}

/// The form of a shape.
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// Connected lines.
    Polyline {
        /// The corners and ends.
        points: Vec<Point>,

        /// Whether a line joins the last point to the first.
        closed: bool,
    },

    /// Separate series of connected lines drawn alike, such as the strokes of text.
    Lines(Vec<Vec<Point>>),

    /// A circle.
    Circle {
        /// The center.
        center: Point,

        /// The radius.
        radius: u32,
    },

    /// Part of a circle, from one point to another through a third. If all are on one line, it is
    /// that line.
    Arc {
        /// One end.
        start: Point,

        /// A point in between.
        mid: Point,

        /// The other end.
        end: Point,
    },

    /// A picture, stretched to a parallelogram. It has no use for a stroke or fill.
    Image {
        /// The picture's index in [`Scene::images`].
        image: u32,

        /// Where its top left, top right, and bottom left corners are.
        corners: [Point; 3],

        /// Opacity: 0 is invisible and 255 opaque.
        opacity: u8,
    },
}
