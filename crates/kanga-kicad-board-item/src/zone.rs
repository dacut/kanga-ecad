//! Zones: copper pours and rule areas, `(zone ...)` (KiCad's `ZONE`).

use {
    crate::{
        NetRef,
        geometry::{OutlinePoint, decode_outline, encode_outline},
        util::{Pt, decode_point, decode_uuid, maybe_absent_bool, push_flag, push_uuid},
    },
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::BTreeMap,
};

/// Before this version, fills were stroked outlines (KiCad 5's strategy) unless a zone said
/// `(filled_areas_thickness no)`.
const UNSTROKED_FILL_VERSION: u32 = 20250210;

/// The version that introduced copper thieving.
const THIEVING_VERSION: u32 = 20260513;

/// How pads connect to a zone's fill.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PadConnection {
    /// With thermal reliefs (the default; not written).
    #[default]
    Thermal,

    /// With thermal reliefs for through-hole pads only, and solidly for others.
    /// `thru_hole_only`.
    ThroughHoleOnly,

    /// Solidly. `yes`.
    Full,

    /// Not at all. `no`.
    None,
}

/// How a zone's outline is drawn: `(hatch edge 0.5)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum HatchStyle {
    /// The outline only. `none`.
    #[default]
    None,

    /// Short hatches along the outline. `edge`.
    Edge,

    /// Hatching across the zone. `full`.
    Full,
}

/// How a zone is filled.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ZoneFillMode {
    /// Solid copper (the default; not written).
    #[default]
    Polygons,

    /// A grid of lines. `(mode hatch)`.
    Hatch,

    /// A pattern of copper thieving shapes. `(mode thieving)`.
    Thieving,
}

/// How a zone's corners are rounded.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CornerSmoothing {
    /// Not at all (not written).
    #[default]
    None,

    /// Cut off. `(smoothing chamfer)`.
    Chamfer,

    /// Rounded. `(smoothing fillet)`.
    Fillet,
}

/// Which isolated islands of fill are removed.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum IslandRemoval {
    /// All of them (`0`).
    #[default]
    Always,

    /// None of them (`1`).
    Never,

    /// Those smaller than [`Zone::island_area_min`] (`2`).
    BelowArea,
}

/// The settings of a hatched fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HatchFill {
    /// The width of the lines.
    pub thickness: PcbCoord,

    /// The gap between them.
    pub gap: PcbCoord,

    /// Their angle.
    pub orientation: Angle,

    /// How much the holes are smoothed, from 0 (not at all) to 3. The value is written only
    /// when above zero.
    pub smoothing_level: i32,

    /// The size of the smoothing, relative to the gap.
    pub smoothing_value: f64,

    /// Whether the border is as thick as the hatch lines (`hatch_thickness`) rather than the
    /// zone's minimum thickness (`min_thickness`).
    pub border_is_hatch_thickness: bool,

    /// The smallest hole kept, relative to a full hole.
    pub min_hole_area: f64,
}

impl Default for HatchFill {
    fn default() -> Self {
        Self {
            thickness: PcbCoord(1_000_000),
            gap: PcbCoord(1_500_000),
            orientation: Angle::ZERO,
            smoothing_level: 0,
            smoothing_value: 0.1,
            border_is_hatch_thickness: true,
            min_hole_area: 0.15,
        }
    }
}

/// The shapes a copper-thieving fill is made of.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ThievingPattern {
    /// Dots. `dots`.
    #[default]
    Dots,
    /// Squares. `squares`.
    Squares,
    /// A grid of lines. `hatch`.
    Hatch,
}

/// The settings of a copper-thieving fill:
/// `(thieving (type dots) (size 0.5) (gap 1) (width 0.3) (stagger no) (orientation 0))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thieving {
    /// The shapes.
    pub pattern: ThievingPattern,
    /// Their size. Values that are not positive are ignored when read, as in KiCad.
    pub size: PcbCoord,
    /// The gap between them. Values that are not positive are ignored when read.
    pub gap: PcbCoord,
    /// The width of the lines of a hatch pattern. Values that are not positive are ignored when
    /// read.
    pub width: PcbCoord,
    /// Whether alternate rows are offset.
    pub stagger: bool,
    /// The pattern's angle.
    pub orientation: Angle,
}

impl Default for Thieving {
    fn default() -> Self {
        Self {
            pattern: ThievingPattern::Dots,
            size: PcbCoord(500_000),
            gap: PcbCoord(1_000_000),
            width: PcbCoord(300_000),
            stagger: false,
            orientation: Angle::ZERO,
        }
    }
}

/// What a rule area's placement rule applies to.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PlacementSource {
    /// The footprints of a schematic sheet. `(sheetname "...")`.
    SheetName(String),
    /// The footprints of a component class. `(component_class "...")`.
    ComponentClass(String),
    /// The items of a group. `(group "...")`.
    Group(String),
}

/// How a rule area copies its layout to the areas linked with it:
/// `(link "uuid" (placement yes) (routing yes) ...)`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RepeatLayout {
    /// The set of linked areas.
    pub link_set: Option<Uuid>,
    /// Whether footprint placement is copied.
    pub placement: bool,
    /// Whether routing is copied.
    pub routing: bool,
    /// Whether only routing connected to the area's footprints is copied.
    pub connected_routing: bool,
    /// Whether other items are copied.
    pub other_items: bool,
    /// Whether the copies are grouped.
    pub group_items: bool,
    /// Whether locked items are copied.
    pub locked_items: bool,
    /// The footprint the copies are placed relative to, or `None` for the area's center.
    pub anchor: Option<Uuid>,
}

impl Default for RepeatLayout {
    fn default() -> Self {
        Self {
            link_set: None,
            placement: true,
            routing: true,
            connected_routing: false,
            other_items: true,
            group_items: false,
            locked_items: true,
            anchor: None,
        }
    }
}

/// What a rule area (KiCad's former "keepout") keeps out and places.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleArea {
    /// Whether tracks are kept out. `(tracks not_allowed)`.
    pub no_tracks: bool,
    /// Whether vias are kept out. `(vias not_allowed)`.
    pub no_vias: bool,
    /// Whether pads are kept out. `(pads not_allowed)`.
    pub no_pads: bool,
    /// Whether zone fills are kept out. `(copperpour not_allowed)`.
    pub no_copper_pour: bool,
    /// Whether footprints are kept out. `(footprints not_allowed)`.
    pub no_footprints: bool,
    /// Whether the area is a placement rule. `(placement (enabled yes) ...)`.
    pub placement_enabled: bool,
    /// What the placement rule applies to.
    pub placement_source: PlacementSource,
    /// How the area repeats its layout in linked areas, if it is linked.
    pub repeat: Option<RepeatLayout>,
}

impl Default for RuleArea {
    fn default() -> Self {
        Self {
            no_tracks: true,
            no_vias: true,
            no_pads: true,
            no_copper_pour: false,
            no_footprints: false,
            placement_enabled: false,
            placement_source: PlacementSource::SheetName(String::new()),
            repeat: None,
        }
    }
}

/// What a teardrop zone joins.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TeardropType {
    /// A track to a pad or via. `padvia`.
    PadVia,
    /// Two tracks. `track_end`.
    TrackEnd,
}

/// One polygon of a zone's fill: `(filled_polygon (layer "F.Cu") (pts ...))`.
#[derive(Clone, Debug, PartialEq)]
pub struct FilledPolygon {
    /// The layer.
    pub layer: Layer,

    /// Whether the polygon is an island (unconnected to the zone's net). `(island yes)`.
    pub island: bool,

    /// The outline.
    pub points: Vec<OutlinePoint>,
}

/// A copper zone or rule area on a board or in a footprint (KiCad's `ZONE`).
///
/// Properties a file leaves out take KiCad's built-in zone defaults. (KiCad uses the board's
/// default zone settings, from its project file, instead; KiCad writes all of them, so this
/// matters only for files written by other programs.)
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    /// The net of a copper zone. Rule areas and zones without copper layers have none.
    ///
    /// Files before version `20251028` wrote the net's number and also its name,
    /// `(net 3) (net_name "GND")`. KiCad goes by the name, so that is read.
    pub net: Option<NetRef>,

    /// Whether the zone is locked. `(locked yes)`.
    pub locked: bool,

    /// The layers.
    pub layers: LayerSet,

    /// The zone's UUID. KiCad gives a zone without one (or with one it cannot read) a random
    /// UUID when loading it. Teardrops are written without one, so it is not read for them.
    pub uuid: Option<Uuid>,

    /// The zone's name. `(name "...")`. Teardrops are written without one, so it is not read for
    /// them.
    pub name: String,

    /// How the outline is drawn.
    pub hatch_style: HatchStyle,

    /// The spacing of the outline's hatches.
    pub hatch_pitch: PcbCoord,

    /// Which zone is filled first where zones overlap; higher is first.
    pub priority: u32,

    /// What a teardrop zone joins; `None` for other zones.
    pub teardrop: Option<TeardropType>,

    /// How pads connect to the fill.
    pub pad_connection: PadConnection,

    /// The clearance around the fill.
    pub clearance: PcbCoord,

    /// The narrowest copper the fill may have.
    pub min_thickness: PcbCoord,

    /// What a rule area keeps out, or `None` for a copper zone.
    pub rule_area: Option<RuleArea>,

    /// Whether the zone has been filled. `(fill yes ...)`.
    pub filled: bool,

    /// How the zone is filled.
    pub fill_mode: ZoneFillMode,

    /// The gap of thermal reliefs (not written for teardrops).
    pub thermal_gap: PcbCoord,

    /// The width of thermal-relief spokes (not written for teardrops).
    pub thermal_bridge_width: PcbCoord,

    /// How the fill's corners are rounded. Rule areas are not smoothed.
    pub smoothing: CornerSmoothing,

    /// The size of the corner smoothing.
    pub corner_radius: PcbCoord,

    /// Which islands are removed.
    pub island_removal: IslandRemoval,

    /// The smallest island kept by [`IslandRemoval::BelowArea`], in square millimeters scaled as
    /// a length (so `10 mm²` is `PcbCoord::from_mm(10.0)`), as the file writes it. It is written
    /// only for that mode, so it is read as the default of 10 mm² for others.
    pub island_area_min: PcbCoord,

    /// The settings of a hatched fill, written for [`ZoneFillMode::Hatch`].
    pub hatch: HatchFill,

    /// The settings of copper thieving, written for [`ZoneFillMode::Thieving`].
    pub thieving: Thieving,

    /// The offset of the hatch pattern on each layer that sets one.
    /// `(property (layer "F.Cu") (hatch_position (xy x y)))`.
    pub hatch_positions: BTreeMap<Layer, Pt>,

    /// The outline, then any holes. `(polygon (pts ...))` each.
    pub outline: Vec<Vec<OutlinePoint>>,

    /// The fill, by layer in layer order.
    pub filled_polygons: Vec<FilledPolygon>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Default for Zone {
    fn default() -> Self {
        Self {
            net: None,
            locked: false,
            layers: LayerSet::of(&[Layer::F_CU]),
            uuid: None,
            name: String::new(),
            hatch_style: HatchStyle::Edge,
            hatch_pitch: PcbCoord(500_000),
            priority: 0,
            teardrop: None,
            pad_connection: PadConnection::Thermal,
            clearance: PcbCoord(500_000),
            min_thickness: PcbCoord(250_000),
            rule_area: None,
            filled: false,
            fill_mode: ZoneFillMode::Polygons,
            thermal_gap: PcbCoord(500_000),
            thermal_bridge_width: PcbCoord(500_000),
            smoothing: CornerSmoothing::None,
            corner_radius: PcbCoord::ZERO,
            island_removal: IslandRemoval::Always,
            island_area_min: PcbCoord(10_000_000),
            hatch: HatchFill::default(),
            thieving: Thieving::default(),
            hatch_positions: BTreeMap::new(),
            outline: Vec::new(),
            filled_polygons: Vec::new(),
            custom_properties: CustomProperties::default(),
        }
    }
}

impl Zone {
    /// Whether the zone is on any copper layer.
    pub fn is_on_copper(&self) -> bool {
        !(self.layers & LayerSet::ALL_COPPER).is_empty()
    }

    /// The number of corners of the outline and its holes.
    pub fn corner_count(&self) -> usize {
        self.outline.iter().map(Vec::len).sum()
    }
}

/// Reads a symbol from `d`'s single value.
fn keyword<'a>(d: ListDecoder<'a>, ctx: &Context) -> Result<(Value, String), DecodeError> {
    let value: Value = d.single(ctx)?;
    let text = value.as_symbol().map(str::to_owned).unwrap_or_default();
    Ok((value, text))
}

/// Reads `allowed` or `not_allowed`, returning whether it is `not_allowed`.
fn not_allowed(d: ListDecoder<'_>, ctx: &Context) -> Result<bool, DecodeError> {
    match keyword(d, ctx)? {
        (_, text) if text == "allowed" => Ok(false),
        (_, text) if text == "not_allowed" => Ok(true),
        (value, _) => Err(DecodeError::expected("allowed or not_allowed", &value)),
    }
}

impl Zone {
    fn decode_fill(&mut self, mut d: ListDecoder<'_>, ctx: &Context) -> Result<(), DecodeError> {
        for entry in d.entries() {
            let entry = entry?;

            let child = match entry {
                Entry::Flag(flag) if flag.name() == "yes" => {
                    self.filled = true;
                    continue;
                }
                Entry::List(child) => child,
                entry => return Err(entry.unexpected()),
            };

            match child.head() {
                "yes" => {
                    child.finish()?;
                    self.filled = true;
                }
                "mode" => {
                    self.fill_mode = match keyword(child, ctx)? {
                        (_, text) if text == "hatch" => ZoneFillMode::Hatch,
                        (value, text) if text == "thieving" => {
                            if ctx.is_before(THIEVING_VERSION) {
                                return Err(DecodeError::invalid(
                                    "thieving fills need file version 20260513 or later",
                                    &value,
                                ));
                            }
                            ZoneFillMode::Thieving
                        }
                        (_, text) if text == "segment" || text == "polygon" => {
                            ZoneFillMode::Polygons
                        }
                        (value, _) => {
                            return Err(DecodeError::expected(
                                "segment, hatch, polygon or thieving",
                                &value,
                            ));
                        }
                    };
                }
                "hatch_thickness" => self.hatch.thickness = child.single(ctx)?,
                "hatch_gap" => self.hatch.gap = child.single(ctx)?,
                "hatch_orientation" => self.hatch.orientation = child.single(ctx)?,
                // KiCad reads a double and keeps its integer part.
                "hatch_smoothing_level" => {
                    self.hatch.smoothing_level = child.single::<f64>(ctx)? as i32
                }
                "hatch_smoothing_value" => self.hatch.smoothing_value = child.single(ctx)?,
                "hatch_border_algorithm" => {
                    self.hatch.border_is_hatch_thickness = match keyword(child, ctx)? {
                        (_, text) if text == "hatch_thickness" => true,
                        (_, text) if text == "min_thickness" => false,
                        (value, _) => {
                            return Err(DecodeError::expected(
                                "hatch_thickness or min_thickness",
                                &value,
                            ));
                        }
                    };
                }
                "hatch_min_hole_area" => self.hatch.min_hole_area = child.single(ctx)?,
                "thieving" => {
                    if ctx.is_before(THIEVING_VERSION) {
                        return Err(DecodeError::invalid(
                            "thieving fills need file version 20260513 or later",
                            child.value(),
                        ));
                    }

                    self.decode_thieving(child, ctx)?;
                }
                "arc_segments" => {
                    child.single::<i64>(ctx)?;
                }
                "thermal_gap" => self.thermal_gap = child.single(ctx)?,
                "thermal_bridge_width" => self.thermal_bridge_width = child.single(ctx)?,
                "smoothing" => {
                    let smoothing = match keyword(child, ctx)? {
                        (_, text) if text == "none" => CornerSmoothing::None,
                        (_, text) if text == "chamfer" => CornerSmoothing::Chamfer,
                        (_, text) if text == "fillet" => CornerSmoothing::Fillet,
                        (value, _) => {
                            return Err(DecodeError::expected("none, chamfer, or fillet", &value));
                        }
                    };

                    // Cleared for rule areas once all of the zone has been read.
                    self.smoothing = smoothing;
                }
                "radius" => self.corner_radius = child.single(ctx)?,
                "island_removal_mode" => {
                    self.island_removal = match child.single::<i64>(ctx)? {
                        0 => IslandRemoval::Always,
                        1 => IslandRemoval::Never,
                        2 => IslandRemoval::BelowArea,
                        _ => self.island_removal,
                    };
                }
                "island_area_min" => self.island_area_min = child.single(ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }

    fn decode_thieving(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        for child in d.children() {
            let child = child?;

            match child.head() {
                "type" => {
                    self.thieving.pattern = match keyword(child, ctx)? {
                        (_, text) if text == "dots" => ThievingPattern::Dots,
                        (_, text) if text == "squares" => ThievingPattern::Squares,
                        (_, text) if text == "hatch" => ThievingPattern::Hatch,
                        (value, _) => {
                            return Err(DecodeError::expected("dots, squares or hatch", &value));
                        }
                    };
                }
                "size" | "gap" | "width" => {
                    let head = child.head();
                    let value: PcbCoord = child.single(ctx)?;

                    if value > PcbCoord::ZERO {
                        let field = match head {
                            "size" => &mut self.thieving.size,
                            "gap" => &mut self.thieving.gap,
                            _ => &mut self.thieving.width,
                        };
                        *field = value;
                    }
                }
                "stagger" => self.thieving.stagger = child.single(ctx)?,
                "orientation" => self.thieving.orientation = child.single(ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }

    fn decode_placement(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        let area = self.rule_area.get_or_insert_with(RuleArea::default);

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "sheetname" => {
                    area.placement_source = PlacementSource::SheetName(child.single(ctx)?)
                }
                "component_class" => {
                    area.placement_source = PlacementSource::ComponentClass(child.single(ctx)?)
                }
                "group" => area.placement_source = PlacementSource::Group(child.single(ctx)?),
                "enabled" => area.placement_enabled = child.single(ctx)?,
                "link" => {
                    let mut repeat = RepeatLayout::default();
                    let link: String = child.next(ctx)?;
                    // KiCad writes neither the link nor the anchor when nil.
                    repeat.link_set = link.parse().ok().filter(|uuid: &Uuid| !uuid.is_nil());

                    for option in child.children() {
                        let option = option?;

                        match option.head() {
                            "placement" => repeat.placement = option.single(ctx)?,
                            "routing" => repeat.routing = option.single(ctx)?,
                            "connected_routing" => repeat.connected_routing = option.single(ctx)?,
                            "other_items" => repeat.other_items = option.single(ctx)?,
                            "group_items" => repeat.group_items = option.single(ctx)?,
                            "locked_items" => repeat.locked_items = option.single(ctx)?,
                            "anchor" => {
                                repeat.anchor =
                                    decode_uuid(option, ctx)?.filter(|uuid| !uuid.is_nil())
                            }
                            _ => return Err(option.unexpected()),
                        }
                    }

                    area.repeat = Some(repeat);
                }
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }

    fn decode_keepout(&mut self, mut d: ListDecoder<'_>, ctx: &Context) -> Result<(), DecodeError> {
        let area = self.rule_area.get_or_insert_with(RuleArea::default);

        // Older files do not have these.
        area.no_pads = false;
        area.no_footprints = false;

        for child in d.children() {
            let child = child?;

            match child.head() {
                "tracks" => area.no_tracks = not_allowed(child, ctx)?,
                "vias" => area.no_vias = not_allowed(child, ctx)?,
                "copperpour" => area.no_copper_pour = not_allowed(child, ctx)?,
                "pads" => area.no_pads = not_allowed(child, ctx)?,
                "footprints" => area.no_footprints = not_allowed(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }

    /// Reads `(filled_polygon ...)`, returning whether it had no layer. A legacy one without a
    /// layer is put on the zone's first layer once all of the zone has been read.
    fn decode_filled_polygon(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<bool, DecodeError> {
        let mut layer = None;
        let mut island = false;
        let mut points = None;

        for child in d.children() {
            let child = child?;

            match child.head() {
                "layer" if layer.is_none() && points.is_none() => layer = Some(child.single(ctx)?),
                "island" if points.is_none() => {
                    island = maybe_absent_bool(Entry::List(child), true, ctx)?
                }
                "pts" if points.is_none() => points = Some(decode_outline(child, ctx)?),
                _ => return Err(child.unexpected()),
            }
        }

        let points = points.ok_or_else(|| d.missing("`(pts ...)`"))?;
        self.filled_polygons.push(FilledPolygon {
            layer: layer.unwrap_or(Layer::F_CU),
            island,
            points,
        });
        Ok(layer.is_none())
    }
}

/// Reads `(zone ...)` as KiCad's `parseZONE` does.
///
/// Fills from before KiCad 6 are dropped rather than migrated: KiCad converts a stroked fill
/// (KiCad 5's strategy, in files before version `20250210` without `(filled_areas_thickness
/// no)`) by growing it by half the minimum thickness, and a segment fill (`fill_segments`) by
/// merging the segments' outlines, which both need polygon operations. KiCad refills such zones
/// when they are next filled.
impl FromSexpr for Zone {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "zone")?;
        let mut zone = Zone { hatch_style: HatchStyle::None, ..Zone::default() };
        let mut stroked_fill = ctx.is_before(UNSTROKED_FILL_VERSION);
        let mut legacy_net_name = None;
        let mut legacy_segments = false;
        let mut unlayered_fills = Vec::new();

        for entry in d.entries() {
            let mut child = match entry? {
                // Legacy bare `locked`.
                entry @ Entry::Flag(_) if entry.name() == "locked" => {
                    zone.locked = true;
                    continue;
                }
                Entry::List(child) => child,
                entry => return Err(entry.unexpected()),
            };

            match child.head() {
                "net" => zone.net = NetRef::decode(child, ctx)?,
                "net_name" => legacy_net_name = Some(child.single::<String>(ctx)?),
                "layer" => zone.layers = LayerSet::of(&[child.single(ctx)?]),
                "layers" => zone.layers = LayerSet::decode_names(child.list().args(), ctx)?,
                "property" => {
                    let mut layer = None;
                    let mut position = None;

                    for item in child.children() {
                        let mut item = item?;

                        match item.head() {
                            "layer" => layer = Some(item.single(ctx)?),
                            "hatch_position" => {
                                let xy =
                                    item.next_value().ok_or_else(|| item.missing("`(xy ...)`"))?;
                                position = Some(decode_point(ListDecoder::new(xy, "xy")?, ctx)?);
                                item.finish()?;
                            }
                            _ => return Err(item.unexpected()),
                        }
                    }

                    let layer: Layer = layer.ok_or_else(|| child.missing("`(layer ...)`"))?;

                    // KiCad keeps the first property for a layer.
                    if let Some(position) = position {
                        zone.hatch_positions.entry(layer).or_insert(position);
                    }
                }
                "uuid" | "tstamp" => zone.uuid = decode_uuid(child, ctx)?,
                "hatch" => {
                    let style: Value = child.next(ctx)?;
                    zone.hatch_style = match style.as_symbol() {
                        Some("none") => HatchStyle::None,
                        Some("edge") => HatchStyle::Edge,
                        Some("full") => HatchStyle::Full,
                        _ => return Err(DecodeError::expected("none, edge, or full", &style)),
                    };
                    zone.hatch_pitch = child.next(ctx)?;
                    child.finish()?;
                }
                "priority" => zone.priority = child.single(ctx)?,
                "connect_pads" => {
                    for item in child.entries() {
                        match item? {
                            Entry::Flag(flag) => {
                                zone.pad_connection = match flag.name() {
                                    "yes" => PadConnection::Full,
                                    "no" => PadConnection::None,
                                    "thru_hole_only" => PadConnection::ThroughHoleOnly,
                                    _ => return Err(flag.unexpected()),
                                };
                            }
                            Entry::List(item) if item.head() == "clearance" => {
                                zone.clearance = item.single(ctx)?
                            }
                            Entry::List(item) => return Err(item.unexpected()),
                        }
                    }
                }
                "min_thickness" => zone.min_thickness = child.single(ctx)?,
                "filled_areas_thickness" => {
                    if !child.single::<bool>(ctx)? {
                        stroked_fill = false;
                    }
                }
                "fill" => zone.decode_fill(child, ctx)?,
                "placement" => zone.decode_placement(child, ctx)?,
                "keepout" => zone.decode_keepout(child, ctx)?,
                "polygon" => {
                    let pts = ListDecoder::new(
                        child.next_value().ok_or_else(|| child.missing("`(pts ...)`"))?,
                        "pts",
                    )?;
                    let points = decode_outline(pts, ctx)?;
                    child.finish()?;

                    if !points.is_empty() {
                        zone.outline.push(points);
                    }
                }
                "filled_polygon" => {
                    if zone.decode_filled_polygon(child, ctx)? {
                        unlayered_fills.push(zone.filled_polygons.len() - 1);
                    }
                }
                "fill_segments" => {
                    for segment in child.children() {
                        let mut segment = segment?;

                        if segment.head() != "pts" {
                            return Err(segment.unexpected());
                        }

                        for _ in 0..2 {
                            let xy = segment
                                .next_value()
                                .ok_or_else(|| segment.missing("`(xy ...)`"))?;
                            decode_point(ListDecoder::new(xy, "xy")?, ctx)?;
                        }

                        segment.finish()?;
                    }

                    legacy_segments = true;
                }
                "name" => zone.name = child.single(ctx)?,
                "attr" => {
                    for attr in child.children() {
                        let mut attr = attr?;

                        if attr.head() != "teardrop" {
                            return Err(attr.unexpected());
                        }

                        for item in attr.children() {
                            let item = item?;

                            if item.head() != "type" {
                                return Err(item.unexpected());
                            }

                            zone.teardrop = Some(match keyword(item, ctx)? {
                                (_, text) if text == "padvia" => TeardropType::PadVia,
                                (_, text) if text == "track_end" => TeardropType::TrackEnd,
                                (value, _) => {
                                    return Err(DecodeError::expected(
                                        "padvia or track_end",
                                        &value,
                                    ));
                                }
                            });
                        }
                    }
                }
                "locked" => zone.locked = child.single(ctx)?,
                "custom_property" => zone.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // KiCad puts a legacy fill without a layer on the zone's first layer as of reading it;
        // waiting for all of the zone keeps the fill whatever order the zone's children are in.
        if !unlayered_fills.is_empty() {
            let first_layer =
                zone.layers.iter().next().ok_or_else(|| d.missing("`(layer ...)`"))?;

            for index in unlayered_fills {
                if let Some(polygon) = zone.filled_polygons.get_mut(index) {
                    polygon.layer = first_layer;
                }
            }
        }

        // Smoothing has meaning only for filled zones. KiCad ignores it in a rule area as of
        // reading it, but writes `keepout` first, so a rule area loses it on being saved.
        if zone.rule_area.is_some() {
            zone.smoothing = CornerSmoothing::None;
            zone.corner_radius = PcbCoord::ZERO;
        }

        // KiCad 5's stroked fills and segment fills need polygon operations to migrate.
        let has_fill = zone.filled_polygons.iter().any(|polygon| !polygon.points.is_empty());

        if has_fill {
            if stroked_fill && zone.rule_area.is_none() && zone.min_thickness > PcbCoord::ZERO {
                zone.filled_polygons.clear();
            }
        } else if legacy_segments {
            zone.filled_polygons.clear();
        }

        // Settings KiCad writes only where they apply do not survive saving elsewhere.
        if zone.island_removal != IslandRemoval::BelowArea {
            zone.island_area_min = Zone::default().island_area_min;
        }

        if zone.teardrop.is_some() {
            zone.uuid = None;
            zone.name.clear();
        }

        // KiCad writes the fill layer by layer, for the zone's layers only.
        let layers = zone.layers;
        zone.filled_polygons.retain(|polygon| layers.contains(polygon.layer));
        zone.filled_polygons.sort_by_key(|polygon| polygon.layer);

        // Rule areas and zones off copper have no net. Otherwise, a legacy net name wins over the
        // net number: KiCad uses the net of that name, adding it if the board has none.
        if !zone.is_on_copper() || zone.rule_area.is_some() {
            zone.net = None;
        } else if let Some(name) = legacy_net_name.filter(|name| !name.is_empty()) {
            zone.net = Some(NetRef::Name(name));
        }

        Ok(zone)
    }
}

/// Writes `(zone ...)` as KiCad's writer does, for a footprint library (see
/// [`LayerSet::names`]).
impl ToSexpr for Zone {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("zone")?;

        if let Some(net) =
            self.net.as_ref().filter(|_| self.is_on_copper() && self.rule_area.is_none())
        {
            list.push(net.encode(ctx)?);
        }

        push_flag(&mut list, "locked", self.locked, ctx)?;

        if self.layers.len() > 1 {
            let mut layers = List::named("layers")?;

            for name in self.layers.names(self.is_on_copper(), true) {
                layers.push(Atom::string(name));
            }

            list.push(layers);
        } else {
            let layer =
                self.layers.iter().next().map_or_else(|| "UNDEFINED".to_owned(), Layer::name);
            list.push(List::named("layer")?.with(Atom::string(layer)));
        }

        if self.teardrop.is_none() {
            push_uuid(&mut list, self.uuid, ctx)?;

            if !self.name.is_empty() {
                list.push(pair("name", &self.name, ctx)?);
            }
        }

        let hatch = match self.hatch_style {
            HatchStyle::None => "none",
            HatchStyle::Edge => "edge",
            HatchStyle::Full => "full",
        };
        list.push(
            List::named("hatch")?.with(Atom::symbol(hatch)?).with(self.hatch_pitch.to_sexpr(ctx)?),
        );

        if self.priority > 0 {
            list.push(pair("priority", &self.priority, ctx)?);
        }

        if let Some(teardrop) = self.teardrop {
            let kind = match teardrop {
                TeardropType::PadVia => "padvia",
                TeardropType::TrackEnd => "track_end",
            };
            let teardrop =
                List::named("teardrop")?.with(List::named("type")?.with(Atom::symbol(kind)?));
            list.push(List::named("attr")?.with(teardrop));
        }

        let mut connect = List::named("connect_pads")?;

        match self.pad_connection {
            PadConnection::Thermal => {}
            PadConnection::ThroughHoleOnly => connect.push(Atom::symbol("thru_hole_only")?),
            PadConnection::Full => connect.push(Atom::symbol("yes")?),
            PadConnection::None => connect.push(Atom::symbol("no")?),
        }

        list.push(connect.with(pair("clearance", &self.clearance, ctx)?));
        list.push(pair("min_thickness", &self.min_thickness, ctx)?);

        if let Some(area) = &self.rule_area {
            let allowed = |no: bool| Atom::symbol(if no { "not_allowed" } else { "allowed" });
            list.push(
                List::named("keepout")?
                    .with(List::named("tracks")?.with(allowed(area.no_tracks)?))
                    .with(List::named("vias")?.with(allowed(area.no_vias)?))
                    .with(List::named("pads")?.with(allowed(area.no_pads)?))
                    .with(List::named("copperpour")?.with(allowed(area.no_copper_pour)?))
                    .with(List::named("footprints")?.with(allowed(area.no_footprints)?)),
            );

            let mut placement =
                List::named("placement")?.with(pair("enabled", &area.placement_enabled, ctx)?);
            placement.push(match &area.placement_source {
                PlacementSource::SheetName(name) => pair("sheetname", name, ctx)?,
                PlacementSource::ComponentClass(name) => pair("component_class", name, ctx)?,
                PlacementSource::Group(name) => pair("group", name, ctx)?,
            });

            if let Some(repeat) = &area.repeat
                && let Some(link_set) = repeat.link_set.filter(|link| !link.is_nil())
            {
                let mut link = List::named("link")?
                    .with(link_set.to_sexpr(ctx)?)
                    .with(pair("placement", &repeat.placement, ctx)?)
                    .with(pair("routing", &repeat.routing, ctx)?)
                    .with(pair("connected_routing", &repeat.connected_routing, ctx)?)
                    .with(pair("other_items", &repeat.other_items, ctx)?)
                    .with(pair("group_items", &repeat.group_items, ctx)?)
                    .with(pair("locked_items", &repeat.locked_items, ctx)?);

                if let Some(anchor) = repeat.anchor.filter(|anchor| !anchor.is_nil()) {
                    link.push(pair("anchor", &anchor, ctx)?);
                }

                placement.push(link);
            }

            list.push(placement);
        }

        let mut fill = List::named("fill")?;

        if self.filled {
            fill.push(Atom::symbol("yes")?);
        }

        match self.fill_mode {
            ZoneFillMode::Polygons => {}
            ZoneFillMode::Hatch => fill.push(List::named("mode")?.with(Atom::symbol("hatch")?)),
            ZoneFillMode::Thieving => {
                fill.push(List::named("mode")?.with(Atom::symbol("thieving")?))
            }
        }

        if self.teardrop.is_none() {
            fill.push(pair("thermal_gap", &self.thermal_gap, ctx)?);
            fill.push(pair("thermal_bridge_width", &self.thermal_bridge_width, ctx)?);
        }

        if self.smoothing != CornerSmoothing::None {
            let smoothing =
                if self.smoothing == CornerSmoothing::Chamfer { "chamfer" } else { "fillet" };
            fill.push(List::named("smoothing")?.with(Atom::symbol(smoothing)?));

            if self.corner_radius != PcbCoord::ZERO {
                fill.push(pair("radius", &self.corner_radius, ctx)?);
            }
        }

        let island_mode = match self.island_removal {
            IslandRemoval::Always => 0,
            IslandRemoval::Never => 1,
            IslandRemoval::BelowArea => 2,
        };
        fill.push(pair("island_removal_mode", &island_mode, ctx)?);

        if self.island_removal == IslandRemoval::BelowArea {
            fill.push(pair("island_area_min", &self.island_area_min, ctx)?);
        }

        match self.fill_mode {
            ZoneFillMode::Hatch => {
                fill.push(pair("hatch_thickness", &self.hatch.thickness, ctx)?);
                fill.push(pair("hatch_gap", &self.hatch.gap, ctx)?);
                fill.push(pair("hatch_orientation", &self.hatch.orientation.0, ctx)?);

                if self.hatch.smoothing_level > 0 {
                    fill.push(pair("hatch_smoothing_level", &self.hatch.smoothing_level, ctx)?);
                    fill.push(pair("hatch_smoothing_value", &self.hatch.smoothing_value, ctx)?);
                }

                let border = if self.hatch.border_is_hatch_thickness {
                    "hatch_thickness"
                } else {
                    "min_thickness"
                };
                fill.push(List::named("hatch_border_algorithm")?.with(Atom::symbol(border)?));
                fill.push(pair("hatch_min_hole_area", &self.hatch.min_hole_area, ctx)?);
            }
            ZoneFillMode::Thieving => {
                let pattern = match self.thieving.pattern {
                    ThievingPattern::Dots => "dots",
                    ThievingPattern::Squares => "squares",
                    ThievingPattern::Hatch => "hatch",
                };
                fill.push(
                    List::named("thieving")?
                        .with(List::named("type")?.with(Atom::symbol(pattern)?))
                        .with(pair("size", &self.thieving.size, ctx)?)
                        .with(pair("gap", &self.thieving.gap, ctx)?)
                        .with(pair("width", &self.thieving.width, ctx)?)
                        .with(pair("stagger", &self.thieving.stagger, ctx)?)
                        .with(pair("orientation", &self.thieving.orientation.0, ctx)?),
                );
            }
            ZoneFillMode::Polygons => {}
        }

        list.push(fill);

        for (layer, position) in &self.hatch_positions {
            let mut xy = List::named("xy")?;
            position.encode_into(&mut xy, ctx)?;
            list.push(
                List::named("property")?
                    .with(pair("layer", layer, ctx)?)
                    .with(List::named("hatch_position")?.with(xy)),
            );
        }

        for points in self.outline.iter().filter(|points| !points.is_empty()) {
            list.push(List::named("polygon")?.with(encode_outline(points, ctx)?));
        }

        for layer in self.layers.iter() {
            for polygon in self.filled_polygons.iter().filter(|polygon| polygon.layer == layer) {
                let mut filled = List::named("filled_polygon")?.with(pair("layer", &layer, ctx)?);
                push_flag(&mut filled, "island", polygon.island, ctx)?;
                list.push(filled.with(encode_outline(&polygon.points, ctx)?));
            }
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);
    const FOOTPRINT: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    fn decode(src: &str, ctx: &Context) -> Zone {
        Zone::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    fn encode(zone: &Zone, ctx: &Context) -> String {
        zone.to_sexpr(ctx).unwrap().to_string()
    }

    #[test]
    fn round_trips() {
        let copper = "(zone (net \"GND\") (layers \"F.Cu\" \"B.Cu\") (uuid \"11111111-1111-1111-1111-111111111111\") \
                      (name \"pour\") (hatch edge 0.5) (priority 2) (connect_pads yes (clearance 0.3)) \
                      (min_thickness 0.25) (fill yes (mode hatch) (thermal_gap 0.5) (thermal_bridge_width 0.5) \
                      (smoothing fillet) (radius 1) (island_removal_mode 2) (island_area_min 10) \
                      (hatch_thickness 1) (hatch_gap 1.5) (hatch_orientation 45) (hatch_smoothing_level 1) \
                      (hatch_smoothing_value 0.1) (hatch_border_algorithm hatch_thickness) \
                      (hatch_min_hole_area 0.3)) (property (layer \"F.Cu\") (hatch_position (xy 1 2))) \
                      (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))) (polygon (pts (xy 1 1) (xy 2 1) (xy 2 2))) \
                      (filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 9 0) (xy 9 9))) (filled_polygon \
                      (layer \"B.Cu\") (island yes) (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let keepout = "(zone (layers \"F.Cu\" \"B.Cu\") (hatch full 0.5) (connect_pads (clearance 0)) (min_thickness \
                       0.25) (keepout (tracks not_allowed) (vias allowed) (pads not_allowed) (copperpour \
                       allowed) (footprints allowed)) (placement (enabled yes) (component_class \"Power\") \
                       (link \"11111111-1111-1111-1111-111111111111\" (placement yes) (routing no) \
                       (connected_routing no) (other_items yes) (group_items no) (locked_items yes) (anchor \
                       \"22222222-2222-2222-2222-222222222222\"))) (fill (thermal_gap 0.5) (thermal_bridge_width \
                       0.5) (island_removal_mode 0)) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let teardrop = "(zone (net \"A\") (layer \"F.Cu\") (hatch none 0.1) (priority 30000) (attr (teardrop \
                        (type padvia))) (connect_pads yes (clearance 0)) (min_thickness 0.0254) (fill yes \
                        (island_removal_mode 1)) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let thieving = "(zone (layer \"F.Cu\") (hatch edge 0.5) (connect_pads no (clearance 0.5)) (min_thickness \
                        0.25) (fill (mode thieving) (thermal_gap 0.5) (thermal_bridge_width 0.5) \
                        (island_removal_mode 0) (thieving (type squares) (size 0.5) (gap 1) (width 0.3) (stagger \
                        yes) (orientation 45))) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";

        for (src, ctx) in
            [(copper, &BOARD), (keepout, &FOOTPRINT), (teardrop, &BOARD), (thieving, &BOARD)]
        {
            assert_eq!(encode(&decode(src, ctx), ctx), src);
        }
    }

    #[test]
    fn normalization() {
        // Fill is written layer by layer, for the zone's layers; rule areas and zones off copper
        // have no net; legacy forms are read.
        let src = "(zone locked (net 3) (net_name \"GND\") (layers \"F.Cu\" \"In1.Cu\") (tstamp 0) \
                   (filled_areas_thickness no) (fill yes (mode segment) (arc_segments 16)) \
                   (filled_polygon (layer \"In1.Cu\") (pts (xy 0 0))) (filled_polygon (layer \"B.Cu\") (pts \
                   (xy 1 1))) (filled_polygon (layer \"F.Cu\") (pts (xy 2 2))))";
        let zone = decode(src, &Context::for_format(FileFormat::Board, 20221018));
        assert!(zone.locked && zone.filled);
        assert_eq!(zone.net, Some(NetRef::Name("GND".into())));
        let numbered = decode("(zone (net 3) (net_name \"\") (layer \"F.Cu\"))", &BOARD);
        assert_eq!(numbered.net, Some(NetRef::Number(3)));
        let layers: Vec<_> = zone.filled_polygons.iter().map(|p| p.layer).collect();
        assert_eq!(layers, [Layer::F_CU, Layer::inner_copper(1).unwrap()]);
        assert_eq!(zone.fill_mode, ZoneFillMode::Polygons);

        let off_copper = decode("(zone (net \"GND\") (layer \"F.SilkS\"))", &BOARD);
        assert_eq!(off_copper.net, None);
        let area =
            decode("(zone (net \"GND\") (layer \"F.Cu\") (keepout (tracks allowed)))", &BOARD);
        assert_eq!(area.net, None);
        let area = area.rule_area.unwrap();
        assert!(!area.no_tracks && area.no_vias && !area.no_pads);

        // Rule areas are not smoothed, whichever comes first.
        for src in [
            "(zone (keepout) (fill (smoothing chamfer) (radius 1)))",
            "(zone (fill (smoothing chamfer) (radius 1)) (keepout))",
        ] {
            let smoothed = decode(src, &BOARD);
            assert_eq!(
                (smoothed.smoothing, smoothed.corner_radius),
                (CornerSmoothing::None, PcbCoord::ZERO)
            );
            let written = smoothed.to_sexpr(&BOARD).unwrap();
            assert_eq!(Zone::from_sexpr(&written, &BOARD).unwrap(), smoothed);
        }
    }

    #[test]
    fn nil_links_are_none() {
        let src = "(zone (layer \"F.Cu\") (placement (enabled no) (sheetname \"\") (link \
                   \"00000000-0000-0000-0000-000000000000\" (anchor \"00000000-0000-0000-0000-000000000000\"))))";
        let zone = decode(src, &BOARD);
        let repeat = zone.rule_area.as_ref().unwrap().repeat.unwrap();
        assert_eq!((repeat.link_set, repeat.anchor), (None, None));
    }

    #[test]
    fn legacy_fills_are_dropped() {
        let stroked =
            "(zone (layer \"F.Cu\") (min_thickness 0.25) (filled_polygon (pts (xy 0 0) (xy 1 0))))";
        let old = Context::for_format(FileFormat::Board, 20221018);
        assert!(decode(stroked, &old).filled_polygons.is_empty());
        assert_eq!(decode(stroked, &BOARD).filled_polygons.len(), 1);

        let segments = "(zone (layer \"F.Cu\") (fill_segments (pts (xy 0 0) (xy 1 0))))";
        assert!(decode(segments, &old).filled_polygons.is_empty());
    }

    #[test]
    fn unlayered_fills_go_on_the_first_layer() {
        let unstroked = Context::for_format(FileFormat::Board, 20221018);

        for src in [
            "(zone (layer \"B.Cu\") (filled_areas_thickness no) (filled_polygon (pts (xy 0 0) (xy 1 0) \
             (xy 0 1))))",
            "(zone (filled_areas_thickness no) (filled_polygon (pts (xy 0 0) (xy 1 0) (xy 0 1))) \
             (layer \"B.Cu\"))",
        ] {
            let zone = decode(src, &unstroked);
            let layers: Vec<_> = zone.filled_polygons.iter().map(|p| p.layer).collect();
            assert_eq!(layers, [Layer::B_CU]);
            let written = zone.to_sexpr(&BOARD).unwrap();
            assert_eq!(Zone::from_sexpr(&written, &BOARD).unwrap(), zone);
        }

        let no_layers = "(zone (layers) (filled_polygon (pts (xy 0 0))))";
        let error = Zone::from_sexpr(&parse(no_layers).unwrap(), &BOARD).unwrap_err();
        assert!(error.to_string().contains("layer"), "{error}");
    }

    #[test]
    fn errors() {
        let bad = |src: &str, ctx: &Context| Zone::from_sexpr(&parse(src).unwrap(), ctx).is_err();
        let old = Context::for_format(FileFormat::Board, 20260101);
        assert!(bad("(zone (fill (mode thieving)))", &old));
        assert!(bad("(zone (fill (thieving (type dots))))", &old));
        assert!(!bad("(zone (fill (mode thieving)))", &BOARD));
        assert!(bad("(zone (hatch dotted 0.5))", &BOARD));
        assert!(bad("(zone (connect_pads maybe))", &BOARD));
        assert!(bad("(zone (keepout (tracks forbidden)))", &BOARD));
        assert!(bad("(zone (fill (smoothing round)))", &BOARD));
        assert!(bad("(zone (attr (teardrop (type both))))", &BOARD));
        assert!(bad("(zone (property (hatch_position (xy 0 0))))", &BOARD));
        assert!(bad("(zone (filled_polygon (layer \"F.Cu\")))", &BOARD));
        assert!(bad("(zone (polygon))", &BOARD));
        assert!(bad("(zone (outline))", &BOARD));
    }
}
