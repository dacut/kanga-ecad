//! Drawings of KiCad schematics, as [`kanga_scene`] scenes.
//!
//! [`sheet_scene`] draws one use of a sheet the way KiCad shows it, following `SCH_SCREEN::Plot`
//! and what it calls:
//!
//! ```
//! use {
//!     kanga_kicad_connectivity::Connectivity,
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//!     kanga_kicad_scene_schematic::{SchematicLayer, SheetOptions, sheet_scene},
//! };
//!
//! let schematic = r#"(kicad_sch (version 20261123) (generator "eeschema")
//!     (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!     (wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default))
//!         (uuid "0e9c0f3b-6a8c-4f7e-8a51-6e1f4b8a2c11"))
//!     (sheet_instances (path "/" (page "1"))))"#;
//! let files: MemoryFiles =
//!     [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic)].into_iter().collect();
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//!
//! let design = Design::new(&project, &DesignOptions::default());
//! let nets = Connectivity::new(&design);
//! let options = SheetOptions::from_project_file(&project.file, design.budget());
//! let scene = sheet_scene(&design, &nets, 0, &options);
//! assert_eq!(scene.items[0].shapes[0].layer, SchematicLayer::Wire as u32);
//! ```
//!
//! # Differences from KiCad
//!
//! - Each kind of thing has a [layer](SchematicLayer) of its own, so what covers what depends on
//!   the layers first and on the order of items second, as on KiCad's screen.
//! - Bézier curves can be filled. KiCad's SVG plots leave them unfilled.
//! - The colors are not KiCad's.
//!
//! # Not yet handled
//!
//! - The frame around the page and its title block.
//! - Wires that hop over others they cross.
//! - Text in outline fonts is drawn with KiCad's own font.
//! - What KiCad changes when it opens files from older versions, such as adding junctions.
//! - Expressions in text (`@{...}`) are drawn as they are written.
//! - Results of simulations (`${OP}`) are shown as missing.

mod id;
mod label;
mod layer;
mod line;
mod options;
mod sheet;
mod symbol;
mod text;

use {
    crate::{
        label::LabelPages,
        layer::{GRAPHIC_LAYERS, RULE_AREA_LAYERS},
    },
    kanga_image_header::Header,
    kanga_kicad_common::{Point as KicadPoint, Property, SchCoord, Uuid},
    kanga_kicad_connectivity::{Connectivity, NetKind},
    kanga_kicad_design::{Design, DesignText, Nets},
    kanga_kicad_net_class::EffectiveClass,
    kanga_kicad_scene_shape::{Canvas, FileShape, Vector, point},
    kanga_kicad_schematic::{Image, Item, RuleArea, Shape, ShapeKind},
    kanga_kicad_symbol::{Polyline, ShapeStyle, unescape_within},
    kanga_scene::{
        Geometry, Image as SceneImage, Item as SceneItem, ItemId, Scene, Shape as SceneShape,
    },
    std::{borrow::Cow, sync::OnceLock},
};

pub use {
    id::SheetPart,
    layer::SchematicLayer,
    options::{SheetOptions, SheetReferences},
};

/// Draws one use of a sheet, as [`SheetScenes::scene`] does. To draw several sheets of a design,
/// use that instead.
pub fn sheet_scene(
    design: &Design<'_>,
    connectivity: &Connectivity,
    sheet: usize,
    options: &SheetOptions,
) -> Scene {
    SheetScenes::new(design, connectivity, options).scene(sheet)
}

/// Draws the sheets of a design. What they have in common is only worked out once.
///
/// Items have their UUIDs as IDs. The pins of symbols and sheets, the cells of tables, fields,
/// and crosses over what is not to be fitted are items of their own, with the item they are part of
/// as their parent. Fields and crosses have IDs made by [`SheetPart::id`]. Other items that have no
/// UUID in the file get one when the project is loaded, or, if they are the pins of symbols, from
/// [`PlacedSymbol::placed_pins`](kanga_kicad_schematic::PlacedSymbol::placed_pins).
#[derive(Debug)]
pub struct SheetScenes<'a> {
    design: &'a Design<'a>,
    connectivity: &'a Connectivity,
    options: &'a SheetOptions,

    /// Found when a label first needs it.
    label_pages: OnceLock<LabelPages>,
}

impl<'a> SheetScenes<'a> {
    /// Prepares to draw the sheets of `design`.
    pub fn new(
        design: &'a Design<'a>,
        connectivity: &'a Connectivity,
        options: &'a SheetOptions,
    ) -> Self {
        Self { design, connectivity, options, label_pages: OnceLock::new() }
    }

    /// Draws one use of a sheet: the one at the index `sheet` in [`Design::sheets`]. The scene is
    /// empty if there is none, or if its file could not be read, and incomplete if the design's
    /// [budget](Design::budget) is not enough.
    pub fn scene(&self, sheet: usize) -> Scene {
        let mut drawing = Drawing {
            design: self.design,
            connectivity: self.connectivity,
            sheet,
            options: self.options,
            label_pages: &self.label_pages,
            items: Vec::new(),
            images: Vec::new(),
        };
        if let Some(schematic) = self.design.sheets.get(sheet).and_then(|sheet| sheet.schematic) {
            drawing.draw(&schematic.items);
        }

        Scene {
            units_per_mm: SchCoord::IU_PER_MM as u32,
            layers: SchematicLayer::ALL.map(SchematicLayer::layer).into(),
            images: drawing.images,
            items: drawing.items,
        }
    }
}

/// A scene being made.
struct Drawing<'a> {
    design: &'a Design<'a>,
    connectivity: &'a Connectivity,

    /// The index of the sheet use.
    sheet: usize,

    options: &'a SheetOptions,

    /// See [`SheetScenes`].
    label_pages: &'a OnceLock<LabelPages>,

    items: Vec<SceneItem>,
    images: Vec<SceneImage>,
}

/// A place on a sheet, in schematic units.
fn at(p: KicadPoint) -> Vector {
    [p.x, p.y].map(|v| f64::from(v.iu()))
}

/// The same as whole numbers.
fn position(p: KicadPoint) -> [i64; 2] {
    [p.x.to_i64(), p.y.to_i64()]
}

fn vector(position: [i64; 2]) -> Vector {
    position.map(|v| v as f64)
}

impl Drawing<'_> {
    fn draw(&mut self, items: &[Item]) {
        // The symbols of the design are in the same order as in the sheet.
        let (design, sheet) = (self.design, self.sheet);
        let symbols = design.symbols.iter().enumerate();
        let mut symbols = symbols.filter(|(_, symbol)| symbol.sheet == sheet).peekable();

        for item in items {
            if design.budget().is_exceeded() {
                return;
            }

            match item {
                Item::Symbol(symbol) => {
                    if let Some((index, _)) =
                        symbols.next_if(|(_, s)| std::ptr::eq(s.symbol, symbol))
                    {
                        self.symbol(index);
                    }
                }
                Item::Sheet(sheet) => self.sheet(sheet),
                Item::Line(line) => self.line(line),
                Item::BusEntry(entry) => self.bus_entry(entry),
                Item::Junction(junction) => self.junction(junction),
                Item::NoConnect(mark) => self.no_connect(mark),
                Item::Shape(shape) => self.shape(shape),
                Item::RuleArea(area) => self.rule_area(area),
                Item::Text(text) => self.free_text(text),
                Item::Label(label) => self.label(label),
                Item::TextBox(text_box) => self.text_box(text_box),
                Item::Table(table) => self.table(table),
                Item::Image(image) => self.image(image),
                Item::Group(_) | Item::Invalid(_) => {}
            }
        }
    }

    /// Where to draw an item.
    fn canvas(&self) -> Canvas<'_> {
        Canvas::new(self.design.budget())
    }

    /// Adds an item, if there is anything to see.
    fn push(&mut self, id: Uuid, shapes: Vec<SceneShape>) {
        self.push_part(ItemId(id.0), None, false, shapes);
    }

    fn push_part(
        &mut self,
        id: ItemId,
        parent: Option<Uuid>,
        faded: bool,
        shapes: Vec<SceneShape>,
    ) {
        if !shapes.is_empty() {
            let parent = parent.map(|parent| ItemId(parent.0));
            let item = SceneItem { id, parent, faded, shapes };
            // If there is no room for this, the budget tells.
            let _ = self.design.budget().push(&mut self.items, item);
        }
    }

    /// Text as it is shown, with the variables of the sheet.
    fn shown(&self, text: &str) -> String {
        self.text().resolve_sheet_text(self.sheet, &self.unescape(text))
    }

    /// Text without its escapes, or nothing if there is not enough memory for that.
    fn unescape<'t>(&self, text: &'t str) -> Cow<'t, str> {
        unescape_within(text, self.design.budget())
    }

    /// The text of a field with its name, if that is shown.
    fn with_name<'t>(&self, field: &Property, text: Cow<'t, str>) -> Cow<'t, str> {
        let names = [field.name.len(), 2, text.len()];
        if field.show_name && self.design.budget().spend_all(names).is_ok() {
            [&field.name, ": ", &text].concat().into()
        } else {
            text
        }
    }

    /// Resolves text variables.
    fn text(&self) -> DesignText<'_> {
        self.design.text(Nets::Known(self.connectivity))
    }

    /// The net class of an item or pin.
    fn class_of(&self, id: Uuid) -> &EffectiveClass {
        self.connectivity.class_of(self.sheet, id)
    }

    fn is_on_bus(&self, id: Uuid) -> bool {
        self.connectivity.net_of(self.sheet, id).is_some_and(|net| net.kind == NetKind::Bus)
    }

    fn shape(&mut self, shape: &Shape) {
        let mut canvas = self.canvas();
        let file_shape = match &shape.kind {
            ShapeKind::Arc(arc) => FileShape::Arc(arc),
            ShapeKind::Bezier(bezier) => FileShape::Bezier(bezier),
            ShapeKind::Circle(circle) => FileShape::Circle(circle),
            ShapeKind::Ellipse(ellipse) => FileShape::Ellipse(ellipse),
            ShapeKind::Polyline(polyline) => FileShape::Polyline(polyline),
            ShapeKind::Rectangle(rectangle) => FileShape::Rectangle(rectangle),
        };
        file_shape.draw(&mut canvas, GRAPHIC_LAYERS, at, &self.options.lines);
        self.push(shape.uuid, canvas.shapes);
    }

    fn rule_area(&mut self, area: &RuleArea) {
        // The line back to the start may be missing in the file.
        let mut outline = Cow::Borrowed(&area.outline);
        if let (Some(&first), Some(&last)) = (outline.points.first(), outline.points.last())
            && first != last
        {
            let count = outline.points.len() + 1;
            if self.design.budget().spend_each(count, size_of::<KicadPoint>()).is_err() {
                return;
            }
            let mut points = Vec::with_capacity(count);
            points.extend_from_slice(&outline.points);
            points.push(first);

            // What the user added to the style is not drawn, and can be long.
            let Polyline { start_ending, end_ending, ref style, .. } = *outline;
            let ShapeStyle { private, stroke, fill, .. } = *style;
            let style = ShapeStyle { private, stroke, fill, ..ShapeStyle::default() };
            outline = Cow::Owned(Polyline { points, start_ending, end_ending, style });
        }

        let mut canvas = self.canvas();
        let shape = FileShape::Polyline(&outline);
        shape.draw(&mut canvas, RULE_AREA_LAYERS, at, &self.options.lines);
        self.push(area.uuid, canvas.shapes);
    }

    fn image(&mut self, image: &Image) {
        // This is somewhat more than the file has.
        if self.design.budget().spend(image.data.len()).is_err() {
            return;
        }
        let Some(data) = image.file() else { return };
        let Some(header) = Header::read(&data) else { return };

        let index = self.images.iter().position(|other| other.data == data);
        let index = index.unwrap_or_else(|| {
            let media_type = header.format.media_type().to_owned();
            let Header { width, height, .. } = header;
            self.images.push(SceneImage { media_type, width, height, data });
            self.images.len() - 1
        });

        // Images turn counterclockwise around their center.
        let [width, height] = image.size(&header);
        let center = at(image.position);
        let (sin, cos) = image.rotation.degrees().to_radians().sin_cos();
        let corners = [[-width, -height], [width, -height], [-width, height]].map(|[x, y]| {
            let [x, y] = [x / 2.0, y / 2.0];
            point([center[0] + x * cos + y * sin, center[1] - x * sin + y * cos])
        });

        let geometry = Geometry::Image {
            image: index as u32,
            corners,
            opacity: (image.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        };
        let mut canvas = self.canvas();
        canvas.shape(SchematicLayer::Image, None, None, geometry);
        self.push(image.uuid, canvas.shapes);
    }
}
