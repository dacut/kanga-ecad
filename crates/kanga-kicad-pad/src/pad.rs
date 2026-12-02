//! Pads: `(pad "1" thru_hole circle ...)` (KiCad's `PAD`).

use {
    crate::{
        drill::{Drill, DrillShape, LayerDrill, PostMachining, encode_drill},
        padstack::{LayerTarget, Padstack, PadstackLayer, PadstackReader},
        primitive::PadPrimitive,
        teardrop::TeardropParameters,
    },
    kanga_kicad_board_item::{
        NetRef, decode_point, decode_uuid, maybe_absent_bool, point_list, push_uuid,
    },
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, PcbPoint, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder,
        ToSexpr, Value, pair,
    },
};

/// Files up to this version wrote 0 for an unset solder mask or paste margin or clearance.
const ZERO_MEANS_UNSET_BEFORE: u32 = 20240202;

/// The size KiCad gives a pad with a size that is not positive: 1 µm square.
const MIN_PAD_SIZE: PcbPoint = PcbPoint::new(PcbCoord(1000), PcbCoord(1000));

/// What a pad is for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PadKind {
    /// A plated through hole. `thru_hole`.
    ThroughHole,

    /// A surface-mount pad. `smd`.
    Smd,

    /// A surface pad for an edge connector, with no solder paste. `connect`.
    Connector,

    /// A pad that is not part of the component, such as a test or fiducial pad.
    /// `non_component`.
    NonComponent,

    /// A hole that is not plated, with no number or net. `np_thru_hole`.
    NonPlatedHole,
}

impl PadKind {
    fn keyword(self) -> &'static str {
        match self {
            Self::ThroughHole => "thru_hole",
            Self::Smd => "smd",
            Self::Connector => "connect",
            Self::NonComponent => "non_component",
            Self::NonPlatedHole => "np_thru_hole",
        }
    }

    fn from_keyword(keyword: &str) -> Option<Self> {
        Some(match keyword {
            "thru_hole" => Self::ThroughHole,
            "smd" => Self::Smd,
            "connect" => Self::Connector,
            "non_component" => Self::NonComponent,
            "np_thru_hole" => Self::NonPlatedHole,
            _ => return None,
        })
    }

    /// Whether the pad has a hole. KiCad drops the drill of other pads.
    pub fn has_hole(self) -> bool {
        matches!(self, Self::ThroughHole | Self::NonPlatedHole)
    }

    /// The drill KiCad gives the pad when its file has none: 1 nm for a plated hole (standing in
    /// for no drill), 30 mils for one that is not plated, and none for other pads.
    fn default_drill(self) -> Drill {
        let size = match self {
            Self::ThroughHole => PcbPoint::new(PcbCoord(1), PcbCoord(1)),
            Self::NonPlatedHole => PcbPoint::new(PcbCoord::from_mils(30), PcbCoord::from_mils(30)),
            _ => PcbPoint::ORIGIN,
        };

        Drill { shape: DrillShape::Circle, size }
    }
}

/// The shape of a pad's copper.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PadShape {
    /// A circle. `circle`.
    Circle,

    /// A rectangle. `rect`.
    Rect,

    /// A rectangle with semicircular ends. `oval`.
    Oval,

    /// A trapezoid. `trapezoid`.
    Trapezoid,

    /// A rectangle with rounded corners. `roundrect`.
    RoundRect,

    /// A rounded rectangle with some corners chamfered. Written `roundrect`, with a chamfer
    /// ratio or chamfered corners.
    ChamferedRect,

    /// A shape made of [primitives](crate::PadPrimitive) over an anchor pad. `custom`.
    Custom,
}

impl PadShape {
    /// The keyword written for the shape.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Rect => "rect",
            Self::Oval => "oval",
            Self::Trapezoid => "trapezoid",
            Self::RoundRect | Self::ChamferedRect => "roundrect",
            Self::Custom => "custom",
        }
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        Ok(match value.as_symbol() {
            Some("circle") => Self::Circle,
            Some("rect") => Self::Rect,
            Some("oval") => Self::Oval,
            Some("trapezoid") => Self::Trapezoid,
            Some("roundrect") => Self::RoundRect,
            Some("custom") => Self::Custom,
            _ => {
                return Err(DecodeError::expected(
                    "circle, rect, oval, trapezoid, roundrect, or custom",
                    value,
                ));
            }
        })
    }

    /// Reads `(shape ...)`.
    pub(crate) fn decode(d: ListDecoder<'_>) -> Result<Self, DecodeError> {
        let value = d.clone().single_value()?;
        Self::from_value(&value)
    }

    /// Whether the shape has a rounded-corner ratio.
    fn is_rounded(self) -> bool {
        matches!(self, Self::RoundRect | Self::ChamferedRect)
    }
}

/// Which corners of a chamfered rectangle are chamfered: `(chamfer top_left bottom_right)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Chamfers {
    /// The top left corner. `top_left`.
    pub top_left: bool,

    /// The top right corner. `top_right`.
    pub top_right: bool,

    /// The bottom left corner. `bottom_left`.
    pub bottom_left: bool,

    /// The bottom right corner. `bottom_right`.
    pub bottom_right: bool,
}

impl Chamfers {
    /// Whether no corner is chamfered.
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// Reads `(chamfer ...)`.
    pub(crate) fn decode(mut d: ListDecoder<'_>) -> Result<Self, DecodeError> {
        let mut chamfers = Self::default();

        for entry in d.entries() {
            let corner = match entry?.name() {
                "top_left" => &mut chamfers.top_left,
                "top_right" => &mut chamfers.top_right,
                "bottom_left" => &mut chamfers.bottom_left,
                "bottom_right" => &mut chamfers.bottom_right,
                _ => {
                    return Err(DecodeError::expected(
                        "top_left, top_right, bottom_left, or bottom_right",
                        d.value(),
                    ));
                }
            };
            *corner = true;
        }

        Ok(chamfers)
    }

    /// Builds `(chamfer ...)`.
    pub(crate) fn encode(self) -> Result<List, EncodeError> {
        let mut list = List::named("chamfer")?;

        for (set, name) in [
            (self.top_left, "top_left"),
            (self.top_right, "top_right"),
            (self.bottom_left, "bottom_left"),
            (self.bottom_right, "bottom_right"),
        ] {
            if set {
                list.push(Atom::symbol(name)?);
            }
        }

        Ok(list)
    }
}

/// A special fabrication property of a pad: `(property pad_prop_bga)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PadProperty {
    /// None; not written.
    #[default]
    None,

    /// A BGA pad. `pad_prop_bga`.
    Bga,

    /// A fiducial for the whole board. `pad_prop_fiducial_glob`.
    FiducialGlobal,

    /// A fiducial for the footprint. `pad_prop_fiducial_loc`.
    FiducialLocal,

    /// A test point. `pad_prop_testpoint`.
    TestPoint,

    /// A heat sink. `pad_prop_heatsink`.
    Heatsink,

    /// A castellated pad on the board edge. `pad_prop_castellated`.
    Castellated,

    /// A mechanical pad. `pad_prop_mechanical`.
    Mechanical,

    /// A press-fit pin. `pad_prop_pressfit`.
    PressFit,
}

impl PadProperty {
    fn keyword(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Bga => "pad_prop_bga",
            Self::FiducialGlobal => "pad_prop_fiducial_glob",
            Self::FiducialLocal => "pad_prop_fiducial_loc",
            Self::TestPoint => "pad_prop_testpoint",
            Self::Heatsink => "pad_prop_heatsink",
            Self::Castellated => "pad_prop_castellated",
            Self::Mechanical => "pad_prop_mechanical",
            Self::PressFit => "pad_prop_pressfit",
        })
    }

    /// Reads `(property ...)` as KiCad does: the last known property counts, and unknown ones
    /// are skipped.
    fn decode(mut d: ListDecoder<'_>, mut property: Self) -> Result<Self, DecodeError> {
        while let Some(value) = d.next_value() {
            let Some(atom) = value.as_atom() else {
                return Err(DecodeError::expected("a pad property", value));
            };

            property = match atom.text() {
                "pad_prop_bga" => Self::Bga,
                "pad_prop_fiducial_glob" => Self::FiducialGlobal,
                "pad_prop_fiducial_loc" => Self::FiducialLocal,
                "pad_prop_testpoint" => Self::TestPoint,
                "pad_prop_heatsink" => Self::Heatsink,
                "pad_prop_castellated" => Self::Castellated,
                "pad_prop_mechanical" => Self::Mechanical,
                "pad_prop_pressfit" => Self::PressFit,
                "none" => Self::None,
                _ => property,
            };
        }

        Ok(property)
    }
}

/// How a pad behaves in simulation: `(sim_electrical_type source)`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SimElectricalType {
    /// A source. `source`.
    Source,

    /// A sink. `sink`.
    Sink,
}

/// How zones connect to a pad: `(zone_connect n)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ZoneConnection {
    /// As the footprint or zone says. `-1`; not written for the pad itself.
    #[default]
    Inherited,

    /// Not connected. `0`.
    None,

    /// With thermal reliefs. `1`.
    Thermal,

    /// Fully covered. `2`.
    Full,

    /// With thermal reliefs for through-hole pads only. `3`.
    ThroughHoleThermal,
}

impl ZoneConnection {
    /// The number written for the connection.
    pub fn code(self) -> i32 {
        match self {
            Self::Inherited => -1,
            Self::None => 0,
            Self::Thermal => 1,
            Self::Full => 2,
            Self::ThroughHoleThermal => 3,
        }
    }

    /// Reads `(zone_connect n)`, as pads and footprints write it.
    pub fn decode(d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let value = d.clone().single_value()?;

        Ok(match i64::from_sexpr(&value, ctx)? {
            -1 => Self::Inherited,
            0 => Self::None,
            1 => Self::Thermal,
            2 => Self::Full,
            3 => Self::ThroughHoleThermal,
            _ => return Err(DecodeError::expected("a zone connection from -1 to 3", &value)),
        })
    }
}

/// The anchor pad under a custom shape, which connections are made to.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AnchorShape {
    /// A circle. `circle`.
    #[default]
    Circle,

    /// A rectangle. `rect`.
    Rect,
}

impl AnchorShape {
    /// The keyword written for the shape.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Rect => "rect",
        }
    }
}

/// The outline zones keep their clearance from around a custom pad.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CustomShapeClearance {
    /// The pad's own outline. `outline`.
    #[default]
    Outline,

    /// The pad's convex hull. `convexhull`.
    ConvexHull,
}

impl CustomShapeClearance {
    /// The keyword written for the outline.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::ConvexHull => "convexhull",
        }
    }
}

/// Reads `(options (clearance ...) (anchor ...))` as KiCad's `parsePAD_option` does. The
/// clearance is read only for the front layer (`front`); KiCad does not check it for others.
pub(crate) fn decode_options(
    mut d: ListDecoder<'_>,
    front: bool,
) -> Result<(Option<CustomShapeClearance>, Option<AnchorShape>), DecodeError> {
    let (mut clearance, mut anchor) = (None, None);

    for child in d.children() {
        let child = child?;
        let value = child.clone().single_value()?;

        match child.head() {
            "anchor" => {
                anchor = Some(match value.as_symbol() {
                    Some("circle") => AnchorShape::Circle,
                    Some("rect") => AnchorShape::Rect,
                    _ => return Err(DecodeError::expected("circle or rect", &value)),
                });
            }
            "clearance" if front => {
                clearance = Some(match value.as_symbol() {
                    Some("outline") => CustomShapeClearance::Outline,
                    Some("convexhull") => CustomShapeClearance::ConvexHull,
                    _ => return Err(DecodeError::expected("outline or convexhull", &value)),
                });
            }
            "clearance" => {}
            _ => return Err(child.unexpected()),
        }
    }

    Ok((clearance, anchor))
}

/// Whether the solder mask covers a pad on each side: `(tenting (front yes) (back none))`.
///
/// `None` follows the board's setting.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Tenting {
    /// Whether the front is covered.
    pub front: Option<bool>,

    /// Whether the back is covered.
    pub back: Option<bool>,
}

impl Tenting {
    /// Reads `(tenting ...)` as KiCad's `parseFrontBackOptBool` does, including the legacy form
    /// `(tenting front back)`, which names the covered sides (`none` for neither).
    pub(crate) fn decode(mut d: ListDecoder<'_>) -> Result<Self, DecodeError> {
        let mut tenting = Self::default();

        while let Some(value) = d.next_value() {
            match value {
                Value::Atom(atom) => match atom.text() {
                    "front" if atom.kind() == AtomKind::Symbol => tenting.front = Some(true),
                    "back" if atom.kind() == AtomKind::Symbol => tenting.back = Some(true),
                    "none" if atom.kind() == AtomKind::Symbol => tenting = Self::default(),
                    _ => return Err(DecodeError::expected("front, back, or none", value)),
                },
                Value::List(_) => {
                    let side = ListDecoder::any(value)?;
                    let target = match side.head() {
                        "front" => &mut tenting.front,
                        "back" => &mut tenting.back,
                        _ => return Err(side.unexpected()),
                    };
                    let setting = side.clone().single_value()?;
                    *target = match setting.as_symbol() {
                        Some("yes") => Some(true),
                        Some("no") => Some(false),
                        Some("none") => None,
                        _ => return Err(DecodeError::expected("yes, no, or none", &setting)),
                    };
                }
            }
        }

        Ok(tenting)
    }

    /// Builds `(tenting (front ...) (back ...))`.
    fn encode(self) -> Result<List, EncodeError> {
        let side = |name: &str, setting: Option<bool>| -> Result<List, EncodeError> {
            let keyword = match setting {
                Some(true) => "yes",
                Some(false) => "no",
                None => "none",
            };
            Ok(List::named(name)?.with(Atom::symbol(keyword)?))
        };

        Ok(List::named("tenting")?.with(side("front", self.front)?).with(side("back", self.back)?))
    }
}

/// Which copper layers a through-hole pad keeps where nothing connects to it.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum UnusedLayers {
    /// All of them. `(remove_unused_layers no)`.
    #[default]
    KeepAll,

    /// None of them. `(remove_unused_layers yes) (keep_end_layers no)`.
    RemoveAll,

    /// The front and back. `(remove_unused_layers yes) (keep_end_layers yes)`.
    RemoveExceptEnds,
}

/// A signal delay: `(die_delay t)`, in picoseconds in the file. Kept in attoseconds as KiCad
/// does, so `Delay(1_000_000)` is 1 ps.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Delay(pub i32);

impl Delay {
    /// No delay.
    pub const ZERO: Self = Self(0);
}

/// Read as KiCad's `parseBoardUnits` reads times. Files before version `20250926` wrote the delay
/// as a length, at the same scale.
impl FromSexpr for Delay {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        // Picoseconds have the same scale as millimeters: 1e6 internal units each.
        Ok(Self(PcbCoord::from_sexpr(value, ctx)?.0))
    }
}

impl ToSexpr for Delay {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        PcbCoord(self.0).to_sexpr(ctx)
    }
}

/// A pad of a footprint: `(pad "1" thru_hole circle (at x y) (size w h) (drill d) (layers ...)
/// ...)`.
///
/// The pad's own shape properties are those of its front copper layer, and of every layer unless
/// it has a [`Padstack`]. Lengths and the position are relative to the footprint, as written.
///
/// # Reading
///
/// Pads are read as KiCad's `parsePAD` reads them, and normalized to what KiCad writes, so that
/// reading what is written gives the same pad:
///
/// - A pad that cannot have a number (one that is not plated, or has no copper) has none.
/// - A size that is not positive is 1 µm square.
/// - A pad that is not a plated or non-plated hole has no drill. A plated hole without a drill
///   has KiCad's stand-in drill of 1 nm. A drill written with one size is round in both
///   directions.
/// - Properties that apply only to some shapes are KiCad's defaults for other shapes: the
///   corner ratio for rectangles that are not rounded, the chamfers for rectangles that are not
///   chamfered, and the anchor, primitives, and custom-shape clearance for shapes that are not
///   custom. A padstack layer that inherits these from the pad gets the pad's values instead.
/// - Unused layers are removed only from plated through holes, and the zone layer connections
///   kept only for those that remove them.
/// - A pad on only the front and back copper layers is on all copper layers, as KiCad writes
///   both as `*.Cu`.
/// - In files before version `20240202`, a solder mask or paste margin or a clearance of zero
///   is unset.
/// - A legacy net number written with a net name is dropped for the name.
/// - The legacy `locked` flag is ignored; KiCad no longer locks pads.
#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    /// The pad number (KiCad's "number", often a pin name such as `A1`). Empty for a pad that
    /// cannot have one.
    pub number: String,

    /// What the pad is for.
    pub kind: PadKind,

    /// The copper shape.
    pub shape: PadShape,

    /// The position, relative to the footprint.
    pub position: PcbPoint,

    /// The rotation. Written in `(at x y angle)` when not zero.
    pub orientation: Angle,

    /// The size: the width as `x` and the height as `y`. For a custom shape, the anchor's size.
    pub size: PcbPoint,

    /// How much a trapezoid narrows, in `x` or `y`. `(rect_delta x y)`, written when not zero.
    pub delta: PcbPoint,

    /// The offset of the copper shape from the hole. Written in `(drill ... (offset x y))`.
    pub offset: PcbPoint,

    /// The corner radius of a rounded rectangle, as a fraction of its smaller side, from 0 to
    /// 0.5. `(roundrect_rratio r)`.
    pub roundrect_ratio: f64,

    /// The size of a chamfered rectangle's chamfers, as a fraction of its smaller side.
    /// `(chamfer_ratio r)`.
    pub chamfer_ratio: f64,

    /// Which corners of a chamfered rectangle are chamfered. `(chamfer ...)`.
    pub chamfers: Chamfers,

    /// The hole.
    pub drill: Drill,

    /// A back drill. `(backdrill ...)`.
    pub backdrill: Option<LayerDrill>,

    /// A second back drill. `(tertiary_drill ...)`.
    pub tertiary_drill: Option<LayerDrill>,

    /// A counterbore or countersink on the front. `(front_post_machining ...)`.
    pub front_post_machining: Option<PostMachining>,

    /// A counterbore or countersink on the back. `(back_post_machining ...)`.
    pub back_post_machining: Option<PostMachining>,

    /// A fabrication property. `(property ...)`.
    pub property: PadProperty,

    /// How the pad behaves in simulation. `(sim_electrical_type ...)`.
    pub sim_electrical_type: Option<SimElectricalType>,

    /// The layers the pad is on. `(layers ...)`.
    pub layers: LayerSet,

    /// Which copper layers a plated through hole keeps where nothing connects to it.
    pub unused_layers: UnusedLayers,

    /// The copper layers where zones always connect to the pad, for a pad that removes unused
    /// layers: `(zone_layer_connections "In1.Cu" ...)`. KiCad writes this only in boards.
    pub zone_layer_connections: Option<LayerSet>,

    /// The net the pad is connected to. `(net "...")`.
    pub net: Option<NetRef>,

    /// The function of the symbol pin the pad belongs to. `(pinfunction "...")`, written when
    /// not empty.
    pub pin_function: String,

    /// The electrical type of the symbol pin the pad belongs to. `(pintype "...")`, written when
    /// not empty.
    pub pin_type: String,

    /// The length from the pad to the die, for length matching. `(die_length l)`, written when
    /// not zero.
    pub die_length: PcbCoord,

    /// The delay from the pad to the die. `(die_delay t)`, written when not zero.
    pub die_delay: Delay,

    /// The solder mask expansion. `(solder_mask_margin m)`.
    pub solder_mask_margin: Option<PcbCoord>,

    /// The solder paste expansion. `(solder_paste_margin m)`.
    pub solder_paste_margin: Option<PcbCoord>,

    /// The solder paste expansion as a fraction of the pad size. `(solder_paste_margin_ratio r)`.
    pub solder_paste_margin_ratio: Option<f64>,

    /// The copper clearance. `(clearance c)`.
    pub clearance: Option<PcbCoord>,

    /// How zones connect to the pad. `(zone_connect n)`, written unless inherited.
    pub zone_connection: ZoneConnection,

    /// The width of thermal-relief spokes. `(thermal_bridge_width w)`.
    pub thermal_bridge_width: Option<PcbCoord>,

    /// The angle of thermal-relief spokes. `(thermal_bridge_angle a)`, written when it is not the
    /// default for the shape: 45° for a circle (or a custom shape with a round anchor) and 90°
    /// otherwise, which it is when not given.
    pub thermal_bridge_angle: Angle,

    /// The gap of thermal reliefs. `(thermal_gap g)`.
    pub thermal_gap: Option<PcbCoord>,

    /// The outline zones keep their clearance from around a custom shape.
    /// `(options (clearance ...))`.
    pub custom_clearance: CustomShapeClearance,

    /// The anchor of a custom shape. `(options (anchor ...))`.
    pub anchor: AnchorShape,

    /// The shapes a custom shape is made of. `(primitives ...)`.
    pub primitives: Vec<PadPrimitive>,

    /// How teardrops are made. `(teardrops ...)`, written unless the default.
    pub teardrops: TeardropParameters,

    /// Whether the solder mask covers the pad. `(tenting ...)`, written when either side is set.
    pub tenting: Tenting,

    /// The pad's UUID. KiCad gives a pad without one (or with one it cannot read) a random UUID
    /// when loading it.
    pub uuid: Option<Uuid>,

    /// The copper of the other layers, if it differs from the pad's own. `(padstack ...)`.
    pub padstack: Option<Padstack>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Pad {
    /// A pad of `kind` and `shape` with KiCad's defaults: 60 mils across, at the footprint's
    /// origin, on all copper layers and both solder masks, with the default drill for `kind`.
    pub fn new(kind: PadKind, shape: PadShape) -> Self {
        Self {
            number: String::new(),
            kind,
            shape,
            position: PcbPoint::ORIGIN,
            orientation: Angle::ZERO,
            size: PcbPoint::new(PcbCoord::from_mils(60), PcbCoord::from_mils(60)),
            delta: PcbPoint::ORIGIN,
            offset: PcbPoint::ORIGIN,
            roundrect_ratio: 0.25,
            chamfer_ratio: 0.2,
            chamfers: Chamfers::default(),
            drill: kind.default_drill(),
            backdrill: None,
            tertiary_drill: None,
            front_post_machining: None,
            back_post_machining: None,
            property: PadProperty::None,
            sim_electrical_type: None,
            layers: LayerSet::ALL_COPPER | LayerSet::of(&[Layer::F_MASK, Layer::B_MASK]),
            unused_layers: UnusedLayers::KeepAll,
            zone_layer_connections: None,
            net: None,
            pin_function: String::new(),
            pin_type: String::new(),
            die_length: PcbCoord::ZERO,
            die_delay: Delay::ZERO,
            solder_mask_margin: None,
            solder_paste_margin: None,
            solder_paste_margin_ratio: None,
            clearance: None,
            zone_connection: ZoneConnection::Inherited,
            thermal_bridge_width: None,
            thermal_bridge_angle: default_spoke_angle(shape, AnchorShape::Circle),
            thermal_gap: None,
            custom_clearance: CustomShapeClearance::Outline,
            anchor: AnchorShape::Circle,
            primitives: Vec::new(),
            teardrops: TeardropParameters::default(),
            tenting: Tenting::default(),
            uuid: None,
            padstack: None,
            custom_properties: CustomProperties::default(),
        }
    }

    /// The thermal spoke angle KiCad gives the pad when none is set, and does not write.
    pub fn default_thermal_bridge_angle(&self) -> Angle {
        default_spoke_angle(self.shape, self.anchor)
    }

    /// Whether KiCad writes `(drill ...)`: for a hole, or for a copper shape offset from the
    /// pad's center (including any padstack layer offset differently from the front).
    fn writes_drill(&self) -> bool {
        self.drill.size.x > PcbCoord::ZERO
            || self.drill.size.y > PcbCoord::ZERO
            || self.writes_offset()
    }

    /// Whether KiCad writes the offset in `(drill ...)`.
    fn writes_offset(&self) -> bool {
        self.offset != PcbPoint::ORIGIN
            || self
                .padstack
                .iter()
                .flat_map(|stack| stack.layers.values())
                .any(|layer| layer.offset != self.offset)
    }

    /// Applies a `(layer "F.Cu" ...)` padstack entry, which KiCad reads into the pad's own
    /// properties. Its thermal spoke angle is ignored, as KiCad sets the pad's after reading it.
    fn apply_front_layer(&mut self, layer: PadstackLayer) {
        self.offset = layer.offset;
        self.delta = layer.delta;
        self.shape = layer.shape.unwrap_or(self.shape);
        self.size = layer.size.unwrap_or(self.size);
        self.roundrect_ratio = layer.roundrect_ratio.unwrap_or(self.roundrect_ratio);
        self.chamfer_ratio = layer.chamfer_ratio.unwrap_or(self.chamfer_ratio);
        self.chamfers = layer.chamfers.unwrap_or(self.chamfers);
        self.anchor = layer.anchor.unwrap_or(self.anchor);
        self.primitives = layer.primitives.unwrap_or(std::mem::take(&mut self.primitives));
        self.thermal_gap = layer.thermal_gap.or(self.thermal_gap);
        self.thermal_bridge_width = layer.thermal_bridge_width.or(self.thermal_bridge_width);
        self.clearance = layer.clearance.or(self.clearance);
        self.zone_connection = layer.zone_connection.unwrap_or(self.zone_connection);
    }

    /// Normalizes what was read to what KiCad writes (see [`Pad`]).
    fn normalize(&mut self, stack: PadstackReader) {
        if (self.layers & LayerSet::ALL_COPPER).is_empty() || self.kind == PadKind::NonPlatedHole {
            self.number.clear();
        }

        if self.size.x <= PcbCoord::ZERO || self.size.y <= PcbCoord::ZERO {
            self.size = MIN_PAD_SIZE;
        }

        if self.shape == PadShape::ChamferedRect {
            self.shape = chamfered_shape(self.chamfer_ratio, self.chamfers);
        }

        let mut layers = stack.layers;

        for layer in layers.values_mut() {
            if layer.size.is_some_and(|size| size.x <= PcbCoord::ZERO || size.y <= PcbCoord::ZERO) {
                layer.size = Some(MIN_PAD_SIZE);
            }

            self.resolve_layer(layer);
        }

        if self.shape != PadShape::ChamferedRect {
            self.chamfer_ratio = 0.2;
            self.chamfers = Chamfers::default();
        }

        if !self.shape.is_rounded() {
            self.roundrect_ratio = 0.25;
        }

        if self.shape != PadShape::Custom {
            self.anchor = AnchorShape::Circle;
            self.custom_clearance = CustomShapeClearance::Outline;
            self.primitives.clear();
        }

        if self.layers & LayerSet::ALL_COPPER == LayerSet::FRONT_AND_BACK_COPPER {
            self.layers |= LayerSet::ALL_COPPER;
        }

        if self.kind != PadKind::ThroughHole {
            self.unused_layers = UnusedLayers::KeepAll;
        }

        if self.unused_layers == UnusedLayers::KeepAll {
            self.zone_layer_connections = None;
        }

        self.padstack = stack.mode.map(|mode| Padstack { mode, layers });
        self.normalize_drill();
    }

    /// Gives a padstack layer the pad's values for the properties its shape uses that the pad
    /// does not write, and drops those it does not use, as KiCad writes each layer's own.
    fn resolve_layer(&self, layer: &mut PadstackLayer) {
        let mut shape = layer.shape.unwrap_or(self.shape);

        if shape == PadShape::ChamferedRect {
            let ratio = *layer.chamfer_ratio.get_or_insert(self.chamfer_ratio);
            let chamfers = *layer.chamfers.get_or_insert(self.chamfers);

            // The layer is written as a rounded rectangle, which the chamfers written with it
            // make chamfered when read back, or not.
            shape = chamfered_shape(ratio, chamfers);
            layer.shape = Some(shape);
        }

        if shape != PadShape::ChamferedRect {
            layer.chamfer_ratio = None;
            layer.chamfers = None;
        }

        if shape.is_rounded() {
            layer.roundrect_ratio = layer.roundrect_ratio.or(Some(self.roundrect_ratio));
        } else {
            layer.roundrect_ratio = None;
        }

        if shape == PadShape::Custom {
            layer.anchor = layer.anchor.or(Some(self.anchor));

            if layer.primitives.is_none() {
                layer.primitives = Some(self.primitives.clone());
            }
        } else {
            layer.anchor = None;
            layer.primitives = None;
        }
    }

    /// Makes the drill what KiCad reads back from what it writes.
    fn normalize_drill(&mut self) {
        let writes_offset = self.writes_offset();

        if !self.kind.has_hole() {
            self.drill.size = PcbPoint::ORIGIN;
        } else {
            let PcbPoint { x, y } = self.drill.size;

            self.drill.size = match (x > PcbCoord::ZERO, y > PcbCoord::ZERO) {
                (true, true) => self.drill.size,
                (true, false) => PcbPoint::new(x, x),
                (false, true) => PcbPoint::new(y, y),
                (false, false) => self.kind.default_drill().size,
            };

            if x <= PcbCoord::ZERO && y <= PcbCoord::ZERO && !writes_offset {
                self.drill.shape = DrillShape::Circle;
            }
        }

        if !self.writes_drill() {
            self.drill.shape = DrillShape::Circle;
        }
    }
}

/// What a chamfered rectangle, written as `roundrect` with its chamfers, reads back as: still
/// chamfered only if the ratio or the corners make it so.
fn chamfered_shape(ratio: f64, chamfers: Chamfers) -> PadShape {
    if ratio > 0.0 || !chamfers.is_empty() { PadShape::ChamferedRect } else { PadShape::RoundRect }
}

/// The thermal spoke angle KiCad uses for a shape: 45° for a circle or a custom shape with a
/// round anchor, and 90° otherwise.
fn default_spoke_angle(shape: PadShape, anchor: AnchorShape) -> Angle {
    match (shape, anchor) {
        (PadShape::Circle, _) | (PadShape::Custom, AnchorShape::Circle) => Angle(45.0),
        _ => Angle(90.0),
    }
}

/// Reading the single value of a list without decoding it.
pub(crate) trait SingleValue {
    fn single_value(self) -> Result<Value, DecodeError>;
}

impl SingleValue for ListDecoder<'_> {
    fn single_value(mut self) -> Result<Value, DecodeError> {
        let value = self.next_value().cloned().ok_or_else(|| self.missing("a value"))?;
        self.finish()?;
        Ok(value)
    }
}

/// Reads the next value of `d` as a keyword.
fn next_symbol<'a>(d: &mut ListDecoder<'a>, expected: &str) -> Result<&'a Value, DecodeError> {
    d.next_value().ok_or_else(|| d.missing(expected.to_owned()))
}

/// Reads `(net ...)`: a name, or a legacy net number followed by the name.
fn decode_net(d: ListDecoder<'_>, ctx: &Context) -> Result<Option<NetRef>, DecodeError> {
    if d.list().args().len() == 2 {
        let mut d = d;
        let code = next_symbol(&mut d, "a net number")?;
        i64::from_sexpr(code, ctx)?;
        let name: String = d.single(ctx)?;
        return Ok(Some(name).filter(|name| !name.is_empty()).map(NetRef::Name));
    }

    NetRef::decode(d, ctx)
}

/// Reads `(drill ...)` into the pad as KiCad does: `oval`, a width, a height, and an offset of
/// the copper shape.
fn decode_drill(pad: &mut Pad, mut d: ListDecoder<'_>, ctx: &Context) -> Result<(), DecodeError> {
    let mut size = pad.drill.size;
    let mut have_width = false;

    while let Some(value) = d.next_value() {
        match value {
            Value::Atom(atom) if atom.kind() == AtomKind::Number => {
                let length = PcbCoord::from_sexpr(value, ctx)?;

                if have_width {
                    size.y = length;
                } else {
                    size = PcbPoint::new(length, length);
                    have_width = true;
                }
            }
            Value::Atom(atom) if atom.text() == "oval" => pad.drill.shape = DrillShape::Oblong,
            Value::List(_) => {
                let child = ListDecoder::new(value, "offset")?;
                pad.offset = decode_point(child, ctx)?;
            }
            _ => return Err(DecodeError::expected("oval, a size, or an offset", value)),
        }
    }

    pad.drill.size = if pad.kind.has_hole() { size } else { PcbPoint::ORIGIN };
    Ok(())
}

/// Reads `(zone_layer_connections ...)`, which may name only copper layers.
fn decode_zone_layers(d: ListDecoder<'_>, ctx: &Context) -> Result<LayerSet, DecodeError> {
    let layers = LayerSet::decode_names(d.list().args(), ctx)?;

    if layers.iter().any(|layer| !layer.is_copper()) {
        return Err(DecodeError::expected("copper layer names", d.value()));
    }

    Ok(layers)
}

/// Reads one of the overrides that files before version `20240202` wrote as zero when unset.
fn decode_override<T: FromSexpr + Default + PartialEq>(
    d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Option<T>, DecodeError> {
    let value: T = d.single(ctx)?;
    Ok(Some(value)
        .filter(|value| !(ctx.is_before(ZERO_MEANS_UNSET_BEFORE) && *value == T::default())))
}

/// Reads `(pad ...)` as KiCad's `parsePAD` does, normalized as described on [`Pad`].
impl FromSexpr for Pad {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "pad")?;
        let number = String::from_sexpr(next_symbol(&mut d, "a pad number")?, ctx)?;
        let kind_value = next_symbol(&mut d, "a pad type")?;
        let kind = kind_value.as_symbol().and_then(PadKind::from_keyword).ok_or_else(|| {
            DecodeError::expected(
                "thru_hole, smd, connect, non_component, or np_thru_hole",
                kind_value,
            )
        })?;
        let shape = PadShape::from_value(next_symbol(&mut d, "a pad shape")?)?;

        let mut pad = Self::new(kind, shape);
        pad.number = number;
        let mut spoke_angle = None;
        let mut stack = PadstackReader::default();

        for entry in d.entries() {
            let mut child = match entry? {
                // Legacy, ignored: pads are no longer locked.
                entry @ Entry::Flag(_) if entry.name() == "locked" => continue,
                Entry::List(child) => child,
                entry => return Err(entry.unexpected()),
            };

            match child.head() {
                "at" => {
                    pad.position = PcbPoint::decode_from(&mut child, ctx)?;
                    pad.orientation = match child.next_value() {
                        Some(angle) => Angle::from_sexpr(angle, ctx)?,
                        None => Angle::ZERO,
                    };
                    child.finish()?;
                }
                "size" => pad.size = decode_point(child, ctx)?,
                "rect_delta" => pad.delta = decode_point(child, ctx)?,
                "drill" => decode_drill(&mut pad, child, ctx)?,
                "backdrill" => pad.backdrill = LayerDrill::decode(child, ctx)?,
                "tertiary_drill" => pad.tertiary_drill = LayerDrill::decode(child, ctx)?,
                "front_post_machining" => {
                    pad.front_post_machining = Some(PostMachining::decode(child, ctx)?)
                }
                "back_post_machining" => {
                    pad.back_post_machining = Some(PostMachining::decode(child, ctx)?)
                }
                "layers" => pad.layers = LayerSet::decode_names(child.list().args(), ctx)?,
                "net" => pad.net = decode_net(child, ctx)?,
                "pinfunction" => pad.pin_function = child.single(ctx)?,
                "pintype" => pad.pin_type = child.single(ctx)?,
                "sim_electrical_type" => {
                    let value = child.clone().single_value()?;
                    pad.sim_electrical_type = Some(match value.as_symbol() {
                        Some("source") => SimElectricalType::Source,
                        Some("sink") => SimElectricalType::Sink,
                        _ => return Err(DecodeError::expected("sink or source", &value)),
                    });
                }
                "die_length" => pad.die_length = child.single(ctx)?,
                "die_delay" => pad.die_delay = child.single(ctx)?,
                "solder_mask_margin" => pad.solder_mask_margin = decode_override(child, ctx)?,
                "solder_paste_margin" => pad.solder_paste_margin = decode_override(child, ctx)?,
                "solder_paste_margin_ratio" => {
                    pad.solder_paste_margin_ratio = decode_override(child, ctx)?
                }
                "clearance" => pad.clearance = decode_override(child, ctx)?,
                "teardrops" => pad.teardrops = TeardropParameters::from_sexpr(child.value(), ctx)?,
                "zone_connect" => pad.zone_connection = ZoneConnection::decode(child, ctx)?,
                "thermal_width" | "thermal_bridge_width" => {
                    pad.thermal_bridge_width = Some(child.single(ctx)?)
                }
                "thermal_bridge_angle" => spoke_angle = Some(child.single(ctx)?),
                "thermal_gap" => pad.thermal_gap = Some(child.single(ctx)?),
                "roundrect_rratio" => {
                    pad.roundrect_ratio = child.single::<f64>(ctx)?.clamp(0.0, 0.5)
                }
                "chamfer_ratio" => {
                    pad.chamfer_ratio = child.single(ctx)?;

                    if pad.chamfer_ratio > 0.0 {
                        pad.shape = PadShape::ChamferedRect;
                    }
                }
                "chamfer" => {
                    pad.chamfers = Chamfers::decode(child)?;

                    if !pad.chamfers.is_empty() {
                        pad.shape = PadShape::ChamferedRect;
                    }
                }
                "property" => pad.property = PadProperty::decode(child, pad.property)?,
                "options" => {
                    let (clearance, anchor) = decode_options(child, true)?;
                    pad.custom_clearance = clearance.unwrap_or(pad.custom_clearance);
                    pad.anchor = anchor.unwrap_or(pad.anchor);
                }
                "padstack" => {
                    for item in child.children() {
                        let mut item = item?;

                        match item.head() {
                            "mode" => stack.read_mode(item, ctx)?,
                            "layer" => match stack.target(&mut item, ctx)? {
                                LayerTarget::Front => {
                                    let mut layer = PadstackLayer::default();
                                    let clearance =
                                        layer.decode_into(item, true, &mut pad.tenting, ctx)?;
                                    pad.custom_clearance =
                                        clearance.unwrap_or(pad.custom_clearance);
                                    pad.apply_front_layer(layer);
                                }
                                LayerTarget::Other(id) => {
                                    let layer = stack.layers.entry(id).or_default();
                                    layer.decode_into(item, false, &mut pad.tenting, ctx)?;
                                }
                            },
                            _ => return Err(item.unexpected()),
                        }
                    }
                }
                "primitives" => pad.primitives.extend(PadPrimitive::decode_list(child, ctx)?),
                "remove_unused_layers" => {
                    pad.unused_layers = if maybe_absent_bool(Entry::List(child), true, ctx)? {
                        UnusedLayers::RemoveAll
                    } else {
                        UnusedLayers::KeepAll
                    };
                }
                "keep_end_layers" => {
                    pad.unused_layers = if maybe_absent_bool(Entry::List(child), true, ctx)? {
                        UnusedLayers::RemoveExceptEnds
                    } else {
                        UnusedLayers::RemoveAll
                    };
                }
                "tenting" => pad.tenting = Tenting::decode(child)?,
                "zone_layer_connections" => {
                    pad.zone_layer_connections = Some(decode_zone_layers(child, ctx)?)
                }
                "locked" => {
                    maybe_absent_bool(Entry::List(child), true, ctx)?;
                }
                "uuid" | "tstamp" => pad.uuid = decode_uuid(child, ctx)?,
                "custom_property" => pad.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        pad.thermal_bridge_angle =
            spoke_angle.unwrap_or_else(|| default_spoke_angle(pad.shape, pad.anchor));
        pad.normalize(stack);
        Ok(pad)
    }
}

/// Writes `(pad ...)` as KiCad's `PCB_IO_KICAD_SEXPR::format( PAD* )` does.
impl ToSexpr for Pad {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("pad")?
            .with(Atom::string(self.number.as_str()))
            .with(Atom::symbol(self.kind.keyword())?)
            .with(Atom::symbol(self.shape.keyword())?);

        let mut at = point_list("at", &self.position, ctx)?;

        if self.orientation != Angle::ZERO {
            at.push(self.orientation.to_sexpr(ctx)?);
        }

        list.push(at);
        list.push(point_list("size", &self.size, ctx)?);

        if self.delta != PcbPoint::ORIGIN {
            list.push(point_list("rect_delta", &self.delta, ctx)?);
        }

        if self.writes_drill() {
            let offset = self.writes_offset().then_some(&self.offset);
            list.push(encode_drill(&self.drill, offset, ctx)?);
        }

        if let Some(drill) = &self.backdrill {
            list.push(drill.encode("backdrill", ctx)?);
        }

        if let Some(drill) = &self.tertiary_drill {
            list.push(drill.encode("tertiary_drill", ctx)?);
        }

        if let Some(machining) = &self.front_post_machining {
            list.push(machining.encode("front_post_machining", ctx)?);
        }

        if let Some(machining) = &self.back_post_machining {
            list.push(machining.encode("back_post_machining", ctx)?);
        }

        if let Some(property) = self.property.keyword() {
            list.push(List::named("property")?.with(Atom::symbol(property)?));
        }

        if let Some(kind) = self.sim_electrical_type {
            let kind = match kind {
                SimElectricalType::Source => "source",
                SimElectricalType::Sink => "sink",
            };
            list.push(List::named("sim_electrical_type")?.with(Atom::symbol(kind)?));
        }

        list.push(
            self.layers
                .names(false, false)
                .into_iter()
                .fold(List::named("layers")?, |layers, name| layers.with(Atom::string(name))),
        );

        if self.kind == PadKind::ThroughHole {
            let remove = self.unused_layers != UnusedLayers::KeepAll;
            list.push(pair("remove_unused_layers", &remove, ctx)?);

            if remove {
                let keep_ends = self.unused_layers == UnusedLayers::RemoveExceptEnds;
                list.push(pair("keep_end_layers", &keep_ends, ctx)?);

                if let Some(layers) = self.zone_layer_connections {
                    list.push(encode_zone_layers(layers)?);
                }
            }
        }

        if self.shape.is_rounded() {
            list.push(pair("roundrect_rratio", &self.roundrect_ratio, ctx)?);
        }

        if self.shape == PadShape::ChamferedRect {
            list.push(pair("chamfer_ratio", &self.chamfer_ratio, ctx)?);
            list.push(self.chamfers.encode()?);
        }

        if let Some(net) = &self.net {
            list.push(net.encode(ctx)?);
        }

        if !self.pin_function.is_empty() {
            list.push(pair("pinfunction", &self.pin_function, ctx)?);
        }

        if !self.pin_type.is_empty() {
            list.push(pair("pintype", &self.pin_type, ctx)?);
        }

        if self.die_length != PcbCoord::ZERO {
            list.push(pair("die_length", &self.die_length, ctx)?);
        }

        if self.die_delay != Delay::ZERO {
            list.push(pair("die_delay", &self.die_delay, ctx)?);
        }

        if let Some(margin) = self.solder_mask_margin {
            list.push(pair("solder_mask_margin", &margin, ctx)?);
        }

        if let Some(margin) = self.solder_paste_margin {
            list.push(pair("solder_paste_margin", &margin, ctx)?);
        }

        if let Some(ratio) = self.solder_paste_margin_ratio {
            list.push(pair("solder_paste_margin_ratio", &ratio, ctx)?);
        }

        if let Some(clearance) = self.clearance {
            list.push(pair("clearance", &clearance, ctx)?);
        }

        if self.zone_connection != ZoneConnection::Inherited {
            list.push(pair("zone_connect", &self.zone_connection.code(), ctx)?);
        }

        if let Some(width) = self.thermal_bridge_width {
            list.push(pair("thermal_bridge_width", &width, ctx)?);
        }

        if self.thermal_bridge_angle != self.default_thermal_bridge_angle() {
            list.push(pair("thermal_bridge_angle", &self.thermal_bridge_angle, ctx)?);
        }

        if let Some(gap) = self.thermal_gap {
            list.push(pair("thermal_gap", &gap, ctx)?);
        }

        if self.shape == PadShape::Custom {
            list.push(
                List::named("options")?
                    .with(
                        List::named("clearance")?
                            .with(Atom::symbol(self.custom_clearance.keyword())?),
                    )
                    .with(List::named("anchor")?.with(Atom::symbol(self.anchor.keyword())?)),
            );
            list.push(PadPrimitive::encode_list(&self.primitives, ctx)?);
        }

        if self.teardrops != TeardropParameters::default() {
            list.push(self.teardrops.to_sexpr(ctx)?);
        }

        if self.tenting != Tenting::default() {
            list.push(self.tenting.encode()?);
        }

        push_uuid(&mut list, self.uuid, ctx)?;

        if let Some(padstack) = &self.padstack {
            list.push(padstack.encode(self.custom_clearance, ctx)?);
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Builds `(zone_layer_connections ...)`, with the layers front to back as KiCad writes them.
fn encode_zone_layers(layers: LayerSet) -> Result<List, EncodeError> {
    let mut copper: Vec<Layer> = layers.iter().collect();
    copper.sort_by_key(|layer| match *layer {
        Layer::F_CU => 0,
        Layer::B_CU => u8::MAX,
        layer => layer.id(),
    });

    Ok(copper.into_iter().fold(List::named("zone_layer_connections")?, |list, layer| {
        list.with(Atom::string(layer.name()))
    }))
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::padstack::{PadstackLayerId, PadstackMode},
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
        std::collections::BTreeMap,
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);
    const UUID: &str = "(uuid \"11111111-1111-1111-1111-111111111111\")";

    fn decode_in(src: &str, ctx: &Context) -> Result<Pad, DecodeError> {
        Pad::from_sexpr(&parse(src).unwrap(), ctx)
    }

    fn decode(src: &str) -> Pad {
        decode_in(src, &BOARD).unwrap()
    }

    /// Writes `pad` and checks that it reads back the same.
    fn written(pad: &Pad) -> String {
        let value = pad.to_sexpr(&BOARD).unwrap();
        assert_eq!(&Pad::from_sexpr(&value, &BOARD).unwrap(), pad, "{value}");
        value.to_string()
    }

    #[test]
    fn round_trips() {
        for src in [
            format!(
                "(pad \"1\" smd roundrect (at 1 2 90) (size 1 0.5) (layers \"F.Cu\" \"F.Mask\" \
                 \"F.Paste\") (roundrect_rratio 0.15) (net \"GND\") (pinfunction \"A\") (pintype \
                 \"passive\") {UUID})"
            ),
            format!(
                "(pad \"2\" smd custom (at 0 0) (size 0.5 0.5) (layers \"F.Cu\" \"F.Mask\" \
                 \"F.Paste\") (thermal_bridge_angle 30) (options (clearance convexhull) (anchor \
                 rect)) (primitives (gr_poly (pts (xy 0 0) (xy 1 0) (xy 0 1)) (width 0) (fill \
                 yes)) (gr_bbox (start -0.5 -0.5) (end 0.5 0.5) (fill no))) {UUID})"
            ),
            format!(
                "(pad \"3\" thru_hole oval (at 5.08 0 180) (size 1.7 2) (drill oval 1 1.2 (offset \
                 0.1 0)) (layers \"*.Cu\" \"*.Mask\") (remove_unused_layers yes) (keep_end_layers \
                 yes) (zone_layer_connections \"F.Cu\" \"In2.Cu\" \"B.Cu\") (net \"VCC\") \
                 (die_length 1.5) (die_delay 10) (clearance 0.2) (zone_connect 2) \
                 (thermal_bridge_width 0.3) (thermal_gap 0.4) (tenting (front yes) (back none)) \
                 {UUID})"
            ),
            format!(
                "(pad \"4\" smd roundrect (at 0 0) (size 1 1) (layers \"F.Cu\" \"F.Mask\") \
                 (roundrect_rratio 0.1) (chamfer_ratio 0.25) (chamfer top_left bottom_right) \
                 (solder_mask_margin 0.05) (solder_paste_margin -0.02) (solder_paste_margin_ratio \
                 -0.1) {UUID})"
            ),
            format!(
                "(pad \"\" np_thru_hole circle (at 0 0) (size 3 3) (drill 3) (backdrill (size 3.2) \
                 (layers \"B.Cu\" \"In1.Cu\")) (front_post_machining countersink (size 6) (angle \
                 90)) (property pad_prop_mechanical) (sim_electrical_type sink) (layers \"*.Cu\" \
                 \"*.Mask\") (teardrops (best_length_ratio 0.5) (max_length 1) (best_width_ratio \
                 1) (max_width 2) (curved_edges no) (filter_ratio 0.9) (enabled yes) \
                 (allow_two_segments yes) (prefer_zone_connections yes)) {UUID})"
            ),
            format!(
                "(pad \"5\" thru_hole rect (at 0 0) (size 1 1) (drill 0.6) (layers \"*.Cu\" \
                 \"*.Mask\") (remove_unused_layers no) {UUID} (padstack (mode custom) (layer \
                 \"In1.Cu\" (shape circle) (size 1.2 1.2) (zone_connect -1)) (layer \"B.Cu\" \
                 (shape rect) (size 1.5 1.5) (thermal_bridge_angle 45) (zone_connect -1))))"
            ),
            format!(
                "(pad \"6\" thru_hole circle (at 0 0) (size 3 3) (drill 2) (layers \"*.Cu\" \
                 \"*.Mask\") (remove_unused_layers no) (zone_connect 1) {UUID} (padstack (mode \
                 front_inner_back) (layer \"Inner\" (shape circle) (size 4 4) (zone_connect 1)) \
                 (layer \"B.Cu\" (shape circle) (size 3 3) (zone_connect 1))))"
            ),
        ] {
            assert_eq!(written(&decode(&src)), src);
        }
    }

    #[test]
    fn defaults_and_numbers() {
        let pad = decode("(pad \"7\" np_thru_hole circle (layers \"*.Mask\"))");
        assert_eq!(pad.number, "");
        assert_eq!(pad.drill.size, PcbPoint::new(PcbCoord::from_mils(30), PcbCoord::from_mils(30)));

        // Apertures (pads with no copper) have no number either.
        assert_eq!(decode("(pad \"8\" smd rect (layers \"F.Paste\"))").number, "");

        // A circle's spokes default to 45°, others to 90°; neither is written.
        let circle = decode("(pad \"1\" smd circle (layers \"F.Cu\"))");
        assert_eq!(circle.thermal_bridge_angle, Angle(45.0));
        assert!(!written(&circle).contains("thermal_bridge_angle"));
        let rect = decode("(pad \"1\" smd rect (layers \"F.Cu\") (thermal_bridge_angle 45))");
        assert!(written(&rect).contains("(thermal_bridge_angle 45)"));

        // Legacy forms: a bare `locked`, `(locked)`, a net number before the name, `tstamp`, and
        // `thermal_width`.
        let pad = decode(
            "(pad \"1\" smd rect locked (locked yes) (layers \"F.Cu\") (net 3 \"GND\") \
             (tstamp \"11111111-1111-1111-1111-111111111111\") (thermal_width 0.3))",
        );
        assert_eq!(pad.net, Some(NetRef::Name("GND".to_owned())));
        assert!(pad.uuid.is_some());
        assert_eq!(pad.thermal_bridge_width, Some(PcbCoord::from_mm(0.3)));
        assert_eq!(decode("(pad \"1\" smd rect (net 0 \"\"))").net, None);
    }

    #[test]
    fn normalization() {
        // Sizes that are not positive are 1 µm.
        let pad = decode("(pad \"1\" smd rect (size 0 1) (layers \"F.Cu\"))");
        assert_eq!(pad.size, MIN_PAD_SIZE);

        // Surface pads have no drill; a drill shape without a drill or offset is round.
        let pad = decode("(pad \"1\" smd rect (drill oval 1 2) (layers \"F.Cu\"))");
        assert_eq!(pad.drill, Drill::default());
        let pad = decode("(pad \"1\" smd rect (drill oval (offset 0.1 0)) (layers \"F.Cu\"))");
        assert_eq!(pad.drill.shape, DrillShape::Oblong);
        assert!(written(&pad).contains("(drill oval (offset 0.1 0))"));

        // A plated hole always has a drill, and one size means round.
        let pad = decode("(pad \"1\" thru_hole circle (drill 0) (layers \"*.Cu\"))");
        assert_eq!(pad.drill.size, PcbPoint::new(PcbCoord(1), PcbCoord(1)));
        let pad = decode("(pad \"1\" thru_hole circle (layers \"*.Cu\"))");
        assert_eq!(pad.drill.size, PcbPoint::new(PcbCoord(1), PcbCoord(1)));
        let mut pad = decode("(pad \"1\" thru_hole oval (drill oval 1) (layers \"*.Cu\"))");
        assert_eq!(pad.drill.size, PcbPoint::from_mm(1.0, 1.0));
        pad.drill.size.y = PcbCoord::ZERO;
        written(&Pad::from_sexpr(&pad.to_sexpr(&BOARD).unwrap(), &BOARD).unwrap());

        // Properties of other shapes are KiCad's defaults.
        let pad = decode(
            "(pad \"1\" smd rect (layers \"F.Cu\") (roundrect_rratio 0.1) (chamfer_ratio 0) \
             (chamfer) (options (clearance convexhull) (anchor rect)) (primitives (gr_line \
             (start 0 0) (end 1 0) (width 0.1))))",
        );
        let default = Pad::new(PadKind::Smd, PadShape::Rect);
        assert_eq!(
            (pad.roundrect_ratio, pad.anchor, pad.custom_clearance, pad.primitives.len()),
            (default.roundrect_ratio, default.anchor, default.custom_clearance, 0)
        );
        assert_eq!(decode("(pad \"1\" smd roundrect (roundrect_rratio 0.9))").roundrect_ratio, 0.5);

        // Chamfers make a chamfered rectangle.
        let pad = decode("(pad \"1\" smd rect (chamfer bottom_left))");
        assert_eq!(pad.shape, PadShape::ChamferedRect);
        assert!(written(&pad).starts_with("(pad \"1\" smd roundrect"));

        // Only front and back copper is all copper.
        let pad = decode("(pad \"1\" thru_hole circle (layers \"F.Cu\" \"B.Cu\"))");
        assert_eq!(pad.layers, LayerSet::ALL_COPPER);

        // Unused layers are removed only from plated holes, in the order the flags are given.
        let src = "(pad \"1\" smd rect (layers \"F.Cu\") (remove_unused_layers) \
                   (zone_layer_connections \"F.Cu\"))";
        let pad = decode(src);
        assert_eq!((pad.unused_layers, pad.zone_layer_connections), (UnusedLayers::KeepAll, None));
        let tht = |flags: &str| {
            decode(&format!("(pad \"1\" thru_hole circle (layers \"*.Cu\") {flags})")).unused_layers
        };
        assert_eq!(tht("(keep_end_layers yes)"), UnusedLayers::RemoveExceptEnds);
        assert_eq!(tht("(keep_end_layers no)"), UnusedLayers::RemoveAll);
        assert_eq!(
            tht("(keep_end_layers yes) (remove_unused_layers yes)"),
            UnusedLayers::RemoveAll
        );
        assert_eq!(
            tht("(remove_unused_layers yes) (keep_end_layers)"),
            UnusedLayers::RemoveExceptEnds
        );

        // Before version 20240202, zero margins and clearances are unset.
        let old = Context::for_format(FileFormat::Board, 20240201);
        let src = "(pad \"1\" smd rect (solder_mask_margin 0) (solder_paste_margin 0) \
                   (solder_paste_margin_ratio 0) (clearance 0))";
        let pad = decode_in(src, &old).unwrap();
        assert_eq!(
            (pad.solder_mask_margin, pad.solder_paste_margin, pad.solder_paste_margin_ratio),
            (None, None, None)
        );
        assert_eq!(pad.clearance, None);
        assert_eq!(decode(src).clearance, Some(PcbCoord::ZERO));

        // Legacy tenting names the covered sides.
        assert_eq!(
            decode("(pad \"1\" smd rect (tenting front))").tenting,
            Tenting { front: Some(true), back: None }
        );
        assert_eq!(
            decode("(pad \"1\" smd rect (tenting front back none))").tenting,
            Tenting::default()
        );

        // The last known property counts; unknown ones are skipped.
        let pad = decode("(pad \"1\" smd rect (property pad_prop_bga pad_prop_unknown))");
        assert_eq!(pad.property, PadProperty::Bga);
    }

    #[test]
    fn padstacks() {
        // Layers given before the mode, and the front layer, are the pad's own.
        let pad = decode(
            "(pad \"1\" thru_hole circle (size 1 1) (layers \"*.Cu\") (padstack (layer \"B.Cu\" \
             (size 2 2)) (mode custom) (layer \"F.Cu\" (shape rect) (offset 0.1 0)) (layer \
             \"In2.Cu\" (size 3 3))))",
        );
        assert_eq!((pad.shape, pad.size), (PadShape::Rect, PcbPoint::from_mm(2.0, 2.0)));
        assert_eq!(pad.offset, PcbPoint::from_mm(0.1, 0.0));
        let stack = pad.padstack.as_ref().unwrap();
        assert_eq!(stack.mode, PadstackMode::Custom);
        assert_eq!(
            stack.layers.keys().copied().collect::<Vec<_>>(),
            [PadstackLayerId::Copper(Layer::inner_copper(2).unwrap())]
        );

        // The inner layer is offset differently from the front, so the offset is written.
        assert!(written(&pad).contains("(offset 0.1 0)"));

        // Inner layers of a front, inner, and back padstack are one; tenting is the pad's.
        let pad = decode(
            "(pad \"1\" thru_hole circle (layers \"*.Cu\") (padstack (mode front_inner_back) \
             (layer \"In3.Cu\" (size 2 2) (tenting (front no) (back no)))))",
        );
        let stack = pad.padstack.as_ref().unwrap();
        assert_eq!(stack.layers.keys().copied().collect::<Vec<_>>(), [PadstackLayerId::Inner]);
        assert_eq!(pad.tenting, Tenting { front: Some(false), back: Some(false) });

        // A layer gets the pad's values for what its own shape uses, and drops the rest; a shape
        // given after chamfers wins.
        let pad = decode(
            "(pad \"1\" thru_hole rect (roundrect_rratio 0.1) (layers \"*.Cu\") (padstack (mode \
             custom) (layer \"B.Cu\" (shape roundrect)) (layer \"In1.Cu\" (chamfer_ratio 0.3) \
             (shape roundrect))))",
        );
        assert_eq!(pad.roundrect_ratio, 0.25);
        let stack = pad.padstack.as_ref().unwrap();
        let back = &stack.layers[&PadstackLayerId::Copper(Layer::B_CU)];
        assert_eq!(back.roundrect_ratio, Some(0.1));
        let inner = &stack.layers[&PadstackLayerId::Copper(Layer::inner_copper(1).unwrap())];
        assert_eq!((inner.shape, inner.chamfer_ratio), (Some(PadShape::RoundRect), None));
        written(&pad);

        // A layer that inherits a chamfered shape is chamfered, as its written chamfers read.
        let pad = decode(
            "(pad \"1\" smd roundrect (size 1 1) (layers \"F.Cu\") (chamfer_ratio 0.3) (chamfer \
             top_left) (padstack (mode custom) (layer \"B.Cu\" (size 2 2))))",
        );
        assert_eq!(pad.shape, PadShape::ChamferedRect);
        let back = &pad.padstack.as_ref().unwrap().layers[&PadstackLayerId::Copper(Layer::B_CU)];
        assert_eq!((back.shape, back.chamfer_ratio), (Some(PadShape::ChamferedRect), Some(0.3)));
        written(&pad);

        // Chamfers cleared after they were given leave a rounded rectangle, on the front or
        // another layer, as what is written reads back.
        let pad = decode(
            "(pad \"1\" smd roundrect (size 1 1) (layers \"F.Cu\") (chamfer_ratio 0.3) (chamfer \
             top_left) (padstack (mode custom) (layer \"F.Cu\" (chamfer_ratio 0) (chamfer)) \
             (layer \"B.Cu\" (chamfer_ratio 0.2)) (layer \"In1.Cu\" (chamfer_ratio 0.2) \
             (chamfer_ratio 0))))",
        );
        assert_eq!((pad.shape, pad.chamfer_ratio), (PadShape::RoundRect, 0.2));
        let stack = pad.padstack.as_ref().unwrap();
        let back = &stack.layers[&PadstackLayerId::Copper(Layer::B_CU)];
        assert_eq!(back.shape, Some(PadShape::ChamferedRect));
        let inner = &stack.layers[&PadstackLayerId::Copper(Layer::inner_copper(1).unwrap())];
        assert_eq!((inner.shape, inner.chamfer_ratio), (Some(PadShape::RoundRect), None));
        written(&pad);

        // Layers a padstack's mode does not allow are not written.
        let mut pad = decode("(pad \"1\" thru_hole circle (layers \"*.Cu\"))");
        let in1 = PadstackLayerId::Copper(Layer::inner_copper(1).unwrap());

        for (mode, id, allowed) in [
            (PadstackMode::Custom, PadstackLayerId::Inner, false),
            (PadstackMode::Custom, PadstackLayerId::Copper(Layer::F_CU), false),
            (PadstackMode::Custom, PadstackLayerId::Copper(Layer::F_SILKS), false),
            (PadstackMode::Custom, in1, true),
            (PadstackMode::Custom, PadstackLayerId::Copper(Layer::B_CU), true),
            (PadstackMode::FrontInnerBack, in1, false),
            (PadstackMode::FrontInnerBack, PadstackLayerId::Copper(Layer::F_CU), false),
            (PadstackMode::FrontInnerBack, PadstackLayerId::Inner, true),
            (PadstackMode::FrontInnerBack, PadstackLayerId::Copper(Layer::B_CU), true),
        ] {
            let layers = BTreeMap::from([(id, PadstackLayer::default())]);
            pad.padstack = Some(Padstack { mode, layers });
            assert_eq!(pad.to_sexpr(&BOARD).is_ok(), allowed, "{mode:?} {id:?}");
        }

        // A custom layer gets the pad's anchor and primitives.
        let pad = decode(
            "(pad \"1\" smd custom (layers \"F.Cu\") (options (clearance outline) (anchor rect)) \
             (primitives (gr_circle (center 0 0) (end 1 0) (width 0.1) (fill yes))) (padstack \
             (mode custom) (layer \"B.Cu\" (size 2 2))))",
        );
        let back = &pad.padstack.as_ref().unwrap().layers[&PadstackLayerId::Copper(Layer::B_CU)];
        assert_eq!(back.anchor, Some(AnchorShape::Rect));
        assert_eq!(back.primitives.as_ref().map(Vec::len), Some(1));
        written(&pad);
    }

    #[test]
    fn errors() {
        for src in [
            "(pad \"1\" blind circle)",
            "(pad \"1\" smd hexagon)",
            "(pad \"1\" smd)",
            "(pad \"1\" smd rect (zone_connect 7))",
            "(pad \"1\" smd rect (sim_electrical_type ground))",
            "(pad \"1\" smd rect (color red))",
            "(pad \"1\" smd rect hidden)",
            "(pad \"1\" smd rect (zone_layer_connections \"F.Mask\"))",
            "(pad \"1\" smd rect (property (pad_prop_bga)))",
            "(pad \"1\" smd rect (tenting (side yes)))",
            "(pad \"1\" smd rect (tenting (front maybe)))",
            "(pad \"1\" smd rect (chamfer middle))",
            "(pad \"1\" smd rect (options (anchor oval)))",
            "(pad \"1\" smd rect (options (clearance nearby)))",
            "(pad \"1\" smd rect (drill \"1\"))",
            "(pad \"1\" smd rect (layers \"Nowhere\"))",
            "(pad \"1\" smd rect (padstack (mode normal)))",
            "(pad \"1\" smd rect (padstack (mode custom) (layer \"Inner\")))",
            "(pad \"1\" smd rect (padstack (mode custom) (layer \"F.SilkS\")))",
            "(pad \"1\" smd rect (padstack (mode custom) (layer \"B.Cu\" (drill 1))))",
            "(pad \"1\" smd rect (padstack (mode custom) (layer \"B.Cu\") (mode front_inner_back)))",
            "(pad \"1\" smd rect (padstack (size 1 1)))",
        ] {
            assert!(decode_in(src, &BOARD).is_err(), "{src}");
        }

        // A padstack layer's custom-shape clearance is not checked, as in KiCad.
        decode(
            "(pad \"1\" smd rect (padstack (mode custom) (layer \"B.Cu\" (options (clearance x)))))",
        );
    }
}
