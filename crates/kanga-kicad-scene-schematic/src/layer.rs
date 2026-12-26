//! The layers of a schematic's scene.

use {
    kanga_kicad_scene_shape::ShapeLayers,
    kanga_kicad_scene_symbol::SymbolLayer,
    kanga_scene::{Color, Layer},
};

/// The layers of a schematic's scene, from back to front. Their numbers are their positions in
/// [`Scene::layers`](kanga_scene::Scene::layers).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SchematicLayer {
    /// The insides of sheet boxes.
    SheetFill,

    /// The insides of graphic shapes.
    ShapeFill,

    /// The insides of symbols.
    SymbolFill,

    /// Images.
    Image,

    /// Hatching of graphic shapes, and fills in the color of their outline or their own.
    ShapeOutlineFill,

    /// Hatching and other fills of rule areas.
    RuleAreaFill,

    /// The outlines of sheet boxes.
    Sheet,

    /// Hatching in symbols, and fills in the color of their outline or their own.
    SymbolOutlineFill,

    /// The outlines of symbols, and text that is part of them.
    SymbolOutline,

    /// Pins, without their text.
    Pin,

    /// Buses, and labels on them.
    Bus,

    /// Wires, and their entries to buses.
    Wire,

    /// Graphic shapes and text.
    Graphic,

    /// Fields of sheets other than the name and file.
    SheetField,

    /// The pins of sheets.
    SheetPin,

    /// The names of sheets.
    SheetName,

    /// The files of sheets.
    SheetFile,

    /// Local labels.
    LocalLabel,

    /// Global labels.
    GlobalLabel,

    /// Hierarchical labels.
    HierarchicalLabel,

    /// Marks that say something is meant to have no connection.
    NoConnect,

    /// Junctions.
    Junction,

    /// Rule areas.
    RuleArea,

    /// Directive labels, which give nets their classes.
    Directive,

    /// References from global labels to the other sheets they are on.
    SheetReference,

    /// The names of pins.
    PinName,

    /// The numbers of pins.
    PinNumber,

    /// Fields of symbols and labels.
    Field,

    /// The values of symbols.
    Value,

    /// The references of symbols.
    Reference,

    /// Crosses over parts that are not to be fitted.
    NotFitted,
}

impl SchematicLayer {
    /// All layers, from back to front.
    pub const ALL: [Self; 31] = [
        Self::SheetFill,
        Self::ShapeFill,
        Self::SymbolFill,
        Self::Image,
        Self::ShapeOutlineFill,
        Self::RuleAreaFill,
        Self::Sheet,
        Self::SymbolOutlineFill,
        Self::SymbolOutline,
        Self::Pin,
        Self::Bus,
        Self::Wire,
        Self::Graphic,
        Self::SheetField,
        Self::SheetPin,
        Self::SheetName,
        Self::SheetFile,
        Self::LocalLabel,
        Self::GlobalLabel,
        Self::HierarchicalLabel,
        Self::NoConnect,
        Self::Junction,
        Self::RuleArea,
        Self::Directive,
        Self::SheetReference,
        Self::PinName,
        Self::PinNumber,
        Self::Field,
        Self::Value,
        Self::Reference,
        Self::NotFitted,
    ];

    /// The layer's name and color.
    pub fn layer(self) -> Layer {
        let (name, color) = match self {
            Self::SymbolFill => return SymbolLayer::Fill.layer(),
            Self::SymbolOutlineFill => return SymbolLayer::OutlineFill.layer(),
            Self::SymbolOutline => return SymbolLayer::Outline.layer(),
            Self::Pin => return SymbolLayer::Pin.layer(),
            Self::PinName => return SymbolLayer::PinName.layer(),
            Self::PinNumber => return SymbolLayer::PinNumber.layer(),
            Self::Reference => return SymbolLayer::Reference.layer(),
            Self::Value => return SymbolLayer::Value.layer(),
            Self::Field => return SymbolLayer::Field.layer(),
            // Invisible, unless a sheet has a color of its own.
            Self::SheetFill => ("Sheet fill", Color { r: 0xff, g: 0xff, b: 0xff, a: 0 }),
            Self::ShapeFill => ("Shape fill", Color::rgb(0xff, 0xf8, 0xd8)),
            Self::Image => ("Image", Color::BLACK),
            Self::ShapeOutlineFill => ("Shape fill in outline color", GRAPHIC),
            Self::RuleAreaFill => ("Rule area fill", RULE_AREA),
            Self::Sheet => ("Sheet", Color::rgb(0x7c, 0x2d, 0x1a)),
            Self::Bus => ("Bus", Color::rgb(0x1f, 0x3a, 0x93)),
            Self::Wire => ("Wire", Color::rgb(0x1e, 0x7d, 0x46)),
            Self::Graphic => ("Graphic", GRAPHIC),
            Self::SheetField => ("Sheet field", Color::rgb(0x6a, 0x4c, 0x93)),
            Self::SheetPin => ("Sheet pin", Color::rgb(0x1d, 0x5f, 0x74)),
            Self::SheetName => ("Sheet name", Color::rgb(0x1d, 0x5f, 0x74)),
            Self::SheetFile => ("Sheet file", Color::rgb(0x7a, 0x5c, 0x12)),
            Self::LocalLabel => ("Local label", Color::rgb(0x22, 0x22, 0x22)),
            Self::GlobalLabel => ("Global label", Color::rgb(0x9c, 0x2f, 0x2f)),
            Self::HierarchicalLabel => ("Hierarchical label", Color::rgb(0x7a, 0x5c, 0x12)),
            Self::NoConnect => ("No connection", Color::rgb(0x1f, 0x3a, 0x93)),
            Self::Junction => ("Junction", Color::rgb(0x1e, 0x7d, 0x46)),
            Self::RuleArea => ("Rule area", RULE_AREA),
            Self::Directive => ("Directive label", Color::rgb(0x55, 0x55, 0x55)),
            Self::SheetReference => ("Sheet reference", Color::rgb(0x9c, 0x2f, 0x2f)),
            Self::NotFitted => ("Not fitted", Color { r: 0xd0, g: 0x20, b: 0x20, a: 0xd9 }),
        };
        Layer { name: name.to_owned(), color }
    }
}

const GRAPHIC: Color = Color::rgb(0x2b, 0x4a, 0xb8);
const RULE_AREA: Color = Color::rgb(0xd0, 0x20, 0x20);

impl From<SchematicLayer> for u32 {
    fn from(layer: SchematicLayer) -> Self {
        layer as Self
    }
}

impl From<SymbolLayer> for SchematicLayer {
    fn from(layer: SymbolLayer) -> Self {
        match layer {
            SymbolLayer::Fill => Self::SymbolFill,
            SymbolLayer::OutlineFill => Self::SymbolOutlineFill,
            SymbolLayer::Outline => Self::SymbolOutline,
            SymbolLayer::Pin => Self::Pin,
            SymbolLayer::PinName => Self::PinName,
            SymbolLayer::PinNumber => Self::PinNumber,
            SymbolLayer::Reference => Self::Reference,
            SymbolLayer::Value => Self::Value,
            SymbolLayer::Field => Self::Field,
        }
    }
}

/// The layers of graphic shapes.
pub(crate) const GRAPHIC_LAYERS: ShapeLayers = ShapeLayers {
    fill: SchematicLayer::ShapeFill as u32,
    outline_fill: SchematicLayer::ShapeOutlineFill as u32,
    outline: SchematicLayer::Graphic as u32,
};

/// The layers of rule areas.
pub(crate) const RULE_AREA_LAYERS: ShapeLayers = ShapeLayers {
    fill: SchematicLayer::ShapeFill as u32,
    outline_fill: SchematicLayer::RuleAreaFill as u32,
    outline: SchematicLayer::RuleArea as u32,
};
