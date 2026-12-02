//! Items found only on boards: targets, grid items, drill maps, and generators.

use {
    crate::util::as_written_g10,
    kanga_kicad_board_item::{
        OutlinePoint, Via, decode_outline, decode_point, decode_uuid, encode_outline, point_list,
        push_flag, push_uuid,
    },
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, PcbPoint, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder,
        ToSexpr, Value, number::format_general, pair,
    },
};

/// A layer alignment target, as for photo-plotting (KiCad's `PCB_TARGET`): `(target plus (at x y)
/// (size 5) (width 0.1) (layer "Edge.Cuts"))`.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Whether the target is an `x` rather than a `plus`.
    pub cross: bool,

    /// The target's center. `(at x y)`.
    pub position: PcbPoint,

    /// The target's size. `(size 5)`.
    pub size: PcbCoord,

    /// The line width; 0.2 mm if not given, or zero, as KiCad does not write a zero width.
    /// `(width 0.2)`.
    pub width: PcbCoord,

    /// The layer. `Edge.Cuts` if not given.
    pub layer: Layer,

    /// The target's UUID.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(target ...)` as KiCad's `parsePCB_TARGET` does.
impl FromSexpr for Target {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "target")?;
        let mut target = Self {
            cross: false,
            position: PcbPoint::ORIGIN,
            size: PcbCoord::from_mm(5.0),
            width: PcbCoord::from_mm(0.2),
            layer: Layer::EDGE_CUTS,
            uuid: None,
            custom_properties: CustomProperties::default(),
        };

        for entry in d.entries() {
            let entry = entry?;

            let Entry::List(child) = entry else {
                match entry.name() {
                    "x" => target.cross = true,
                    "plus" => target.cross = false,
                    _ => return Err(entry.unexpected()),
                }
                continue;
            };

            match child.head() {
                "at" => target.position = decode_point(child, ctx)?,
                "size" => target.size = child.single(ctx)?,
                // KiCad does not write a zero width, which reads back as the default.
                "width" => {
                    target.width = Some(child.single::<PcbCoord>(ctx)?)
                        .filter(|width| *width != PcbCoord::ZERO)
                        .unwrap_or(PcbCoord::from_mm(0.2));
                }
                "layer" => target.layer = child.single(ctx)?,
                "uuid" | "tstamp" => target.uuid = decode_uuid(child, ctx)?,
                "custom_property" => target.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(target)
    }
}

/// Writes `(target ...)` as KiCad does.
impl ToSexpr for Target {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("target")?
            .with(Atom::symbol(if self.cross { "x" } else { "plus" })?)
            .with(point_list("at", &self.position, ctx)?)
            .with(pair("size", &self.size, ctx)?);

        if self.width != PcbCoord::ZERO {
            list.push(pair("width", &self.width, ctx)?);
        }

        list.push(pair("layer", &self.layer, ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// The geometry of a [`GridItem`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridGeometry {
    /// A rectangular grid. `xy`.
    Cartesian {
        /// Half the grid's width and height, not negative. `(extent w h)`.
        extent: PcbPoint,
        /// The spacing in each direction, at least one unit. `(spacing x y)`.
        spacing: PcbPoint,
    },

    /// A polar grid. `polar`.
    Polar {
        /// The radius, not negative. `(extent r phi)`.
        radius_extent: PcbCoord,
        /// The angle covered, at least 0.001°. `(extent r phi)`.
        phi_extent: Angle,
        /// The radial spacing, at least one unit. `(spacing r phi)`.
        radius_spacing: PcbCoord,
        /// The angular spacing, at least 0.001°. `(spacing r phi)`.
        phi_spacing: Angle,
    },
}

/// A local grid (KiCad's `PCB_GRID_ITEM`): `(grid_item xy (at x y) (extent w h) (spacing x y)
/// (priority 1) (affects (cursor yes) (routing yes) (placement yes)) (uuid "..."))`.
#[derive(Clone, Debug, PartialEq)]
pub struct GridItem {
    /// The grid's geometry.
    pub geometry: GridGeometry,

    /// The grid's origin. `(at x y)`.
    pub position: PcbPoint,

    /// The grid's rotation, written when not zero. `(angle a)`.
    pub angle: Angle,

    /// Which grid wins where grids overlap: higher wins, and it is at least 1. `(priority 1)`. A
    /// negative priority wraps around, as in KiCad.
    pub priority: u32,

    /// Every how many lines a major line is drawn, written when not zero. `(tick_interval n)`.
    pub tick_interval: u32,

    /// Whether the grid guides the cursor. `(affects (cursor yes) ...)`.
    pub affects_cursor: bool,

    /// Whether the router uses the grid.
    pub affects_routing: bool,

    /// Whether placement uses the grid.
    pub affects_placement: bool,

    /// Whether the grid is locked. `(locked yes)`.
    pub locked: bool,

    /// The grid's UUID.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads an unsigned value as KiCad does (`static_cast<unsigned>( parseInt() )`): a negative
/// number wraps around, and so does a number past the range of an `int`, so that what is written
/// reads back the same.
fn unsigned(d: ListDecoder<'_>, ctx: &Context) -> Result<u32, DecodeError> {
    Ok(d.single::<i64>(ctx)? as i32 as u32)
}

/// An angle as a grid item keeps one: its magnitude, at least 0.001°, as it is written.
fn grid_angle(degrees: f64) -> Angle {
    Angle(as_written_g10(degrees.abs().max(0.001)))
}

/// Reads `(grid_item ...)` as KiCad's `parsePCB_GRID_ITEM` does: the type comes before the extent
/// and spacing, which it changes the meaning of.
impl FromSexpr for GridItem {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "grid_item")?;
        let mut polar = false;
        let mut extent = PcbPoint::from_mm(5.0, 5.0);
        let mut spacing = PcbPoint::from_mm(1.0, 1.0);
        let (mut radius_extent, mut radius_spacing) = (extent.x, spacing.x);
        let (mut phi_extent, mut phi_spacing) = (Angle(360.0), Angle(10.0));
        let mut item = Self {
            geometry: GridGeometry::Cartesian { extent, spacing },
            position: PcbPoint::ORIGIN,
            angle: Angle::ZERO,
            priority: 1,
            tick_interval: 0,
            affects_cursor: true,
            affects_routing: true,
            affects_placement: true,
            locked: false,
            uuid: None,
            custom_properties: CustomProperties::default(),
        };

        for entry in d.entries() {
            let entry = entry?;

            let Entry::List(mut child) = entry else {
                match entry.name() {
                    "xy" => polar = false,
                    "polar" => polar = true,
                    _ => return Err(entry.unexpected()),
                }
                continue;
            };

            match child.head() {
                "at" => item.position = decode_point(child, ctx)?,
                "spacing" | "extent" if polar => {
                    let spacing = child.head() == "spacing";
                    let radius: PcbCoord = child.next(ctx)?;
                    let phi: f64 = child.next(ctx)?;
                    child.finish()?;

                    if spacing {
                        (radius_spacing, phi_spacing) = (radius.max(PcbCoord(1)), grid_angle(phi));
                    } else {
                        (radius_extent, phi_extent) =
                            (PcbCoord(radius.0.saturating_abs()), grid_angle(phi));
                    }
                }
                "spacing" => {
                    let point = decode_point(child, ctx)?;
                    spacing = PcbPoint::new(point.x.max(PcbCoord(1)), point.y.max(PcbCoord(1)));
                }
                "extent" => {
                    let point = decode_point(child, ctx)?;
                    extent = PcbPoint::new(
                        PcbCoord(point.x.0.saturating_abs()),
                        PcbCoord(point.y.0.saturating_abs()),
                    );
                }
                "angle" => item.angle = Angle(as_written_g10(child.single(ctx)?)),
                "priority" => item.priority = unsigned(child, ctx)?.max(1),
                "tick_interval" => item.tick_interval = unsigned(child, ctx)?,
                "affects" => {
                    item.affects_cursor = false;
                    item.affects_routing = false;
                    item.affects_placement = false;

                    for flag in child.children() {
                        let flag = flag?;
                        let target = match flag.head() {
                            "cursor" => &mut item.affects_cursor,
                            "routing" => &mut item.affects_routing,
                            "placement" => &mut item.affects_placement,
                            _ => return Err(flag.unexpected()),
                        };
                        *target = flag.single(ctx)?;
                    }
                }
                "locked" => item.locked = child.single(ctx)?,
                "uuid" => item.uuid = decode_uuid(child, ctx)?,
                "custom_property" => item.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        item.geometry = if polar {
            GridGeometry::Polar { radius_extent, phi_extent, radius_spacing, phi_spacing }
        } else {
            GridGeometry::Cartesian { extent, spacing }
        };

        Ok(item)
    }
}

/// Writes `(grid_item ...)` as KiCad does.
impl ToSexpr for GridItem {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("grid_item")?;

        match self.geometry {
            GridGeometry::Cartesian { extent, spacing } => {
                list.push(Atom::symbol("xy")?);
                list.push(point_list("at", &self.position, ctx)?);
                list.push(point_list("extent", &extent, ctx)?);
                list.push(point_list("spacing", &spacing, ctx)?);
            }
            GridGeometry::Polar { radius_extent, phi_extent, radius_spacing, phi_spacing } => {
                list.push(Atom::symbol("polar")?);
                list.push(point_list("at", &self.position, ctx)?);
                list.push(
                    List::named("extent")?
                        .with(radius_extent.to_sexpr(ctx)?)
                        .with(phi_extent.to_sexpr(ctx)?),
                );
                list.push(
                    List::named("spacing")?
                        .with(radius_spacing.to_sexpr(ctx)?)
                        .with(phi_spacing.to_sexpr(ctx)?),
                );
            }
        }

        if self.angle.0 != 0.0 {
            list.push(pair("angle", &self.angle, ctx)?);
        }

        list.push(pair("priority", &self.priority, ctx)?);

        if self.tick_interval > 0 {
            list.push(pair("tick_interval", &self.tick_interval, ctx)?);
        }

        list.push(
            List::named("affects")?
                .with(pair("cursor", &self.affects_cursor, ctx)?)
                .with(pair("routing", &self.affects_routing, ctx)?)
                .with(pair("placement", &self.affects_placement, ctx)?),
        );
        push_flag(&mut list, "locked", self.locked, ctx)?;
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Whether drawings that document the board, such as drill maps and drill charts, may be on
/// `layer` (KiCad's `DocumentationLayers`): the drawing, comment, ECO, fabrication, and user
/// layers.
pub(crate) fn is_documentation_layer(layer: Layer) -> bool {
    matches!(
        layer,
        Layer::DWGS_USER
            | Layer::CMTS_USER
            | Layer::ECO1_USER
            | Layer::ECO2_USER
            | Layer::F_FAB
            | Layer::B_FAB
    ) || layer.is_user()
}

/// The holes a drill map shows: `(span "F.Cu" "B.Cu" [backdrill] [npth])`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DrillSpan {
    /// The layer the holes start from.
    pub start: Layer,
    /// The layer the holes end at.
    pub end: Layer,
    /// Whether the holes are back drills.
    pub backdrill: bool,
    /// Whether the holes are not plated.
    pub non_plated: bool,
}

/// A map of the board's drill holes (KiCad's `PCB_DRILL_MAP`): `(drill_map (uuid "...") (layer
/// "F.Fab") (offset 0 0) (size 1.5) (span all) (outline_slots yes) (guide_cross no))`.
///
/// It must be on a documentation layer, as KiCad requires.
#[derive(Clone, Debug, PartialEq)]
pub struct DrillMap {
    /// The map's UUID.
    pub uuid: Option<Uuid>,

    /// Whether the map is locked. `(locked yes)`.
    pub locked: bool,

    /// The layer.
    pub layer: Layer,

    /// An offset applied to every mark. `(offset x y)`.
    pub offset: PcbPoint,

    /// The size of the marks, at least one unit. `(size 1.5)`.
    pub size: PcbCoord,

    /// The holes shown, or `None` for all. `(span all)`.
    pub span: Option<DrillSpan>,

    /// Whether slots are outlined. `(outline_slots yes)`.
    pub outline_slots: bool,

    /// Whether a guide cross is drawn. `(guide_cross no)`.
    pub guide_cross: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(drill_map ...)` as KiCad's `parsePCB_DRILL_MAP` does; unknown settings are skipped.
impl FromSexpr for DrillMap {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "drill_map")?;
        let mut map = Self {
            uuid: None,
            locked: false,
            layer: Layer::F_CU,
            offset: PcbPoint::ORIGIN,
            size: PcbCoord::from_mm(1.5),
            span: None,
            outline_slots: true,
            guide_cross: false,
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "uuid" => map.uuid = decode_uuid(child, ctx)?,
                "locked" => map.locked = child.single(ctx)?,
                "layer" => map.layer = child.single(ctx)?,
                "offset" => map.offset = decode_point(child, ctx)?,
                "size" => map.size = child.single::<PcbCoord>(ctx)?.max(PcbCoord(1)),
                "span" => {
                    let first = child.next_value().ok_or_else(|| child.missing("a span"))?;

                    if first.as_symbol() == Some("all") {
                        child.finish()?;
                        map.span = None;
                        continue;
                    }

                    let start = Layer::from_sexpr(first, ctx)?;
                    let end: Layer = child.next(ctx)?;
                    let (mut backdrill, mut non_plated) = (false, false);

                    while let Some(flag) = child.next_value() {
                        match flag.as_symbol() {
                            Some("backdrill") => backdrill = true,
                            Some("npth") => non_plated = true,
                            _ => {}
                        }
                    }

                    map.span = Some(DrillSpan { start, end, backdrill, non_plated });
                }
                "outline_slots" => map.outline_slots = child.single(ctx)?,
                "guide_cross" => map.guide_cross = child.single(ctx)?,
                "custom_property" => map.custom_properties.decode_entry(child, ctx)?,
                _ => {}
            }
        }

        if !is_documentation_layer(map.layer) {
            return Err(DecodeError::invalid(
                "a drill map must be on a documentation layer",
                value,
            ));
        }

        Ok(map)
    }
}

/// Writes `(drill_map ...)` as KiCad does.
impl ToSexpr for DrillMap {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("drill_map")?;
        push_uuid(&mut list, self.uuid, ctx)?;
        push_flag(&mut list, "locked", self.locked, ctx)?;
        list.push(pair("layer", &self.layer, ctx)?);
        list.push(point_list("offset", &self.offset, ctx)?);
        list.push(pair("size", &self.size, ctx)?);

        let span = match &self.span {
            None => List::named("span")?.with(Atom::symbol("all")?),
            Some(span) => {
                let mut list = List::named("span")?
                    .with(span.start.to_sexpr(ctx)?)
                    .with(span.end.to_sexpr(ctx)?);

                if span.backdrill {
                    list.push(Atom::symbol("backdrill")?);
                }

                if span.non_plated {
                    list.push(Atom::symbol("npth")?);
                }

                list
            }
        };

        list.push(span);
        list.push(pair("outline_slots", &self.outline_slots, ctx)?);
        list.push(pair("guide_cross", &self.guide_cross, ctx)?);
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// A value of a generator's property.
#[derive(Clone, Debug, PartialEq)]
pub enum GeneratorValue {
    /// `yes` or `no`.
    Bool(bool),

    /// A number, written with ten significant digits.
    Number(f64),

    /// A quoted string.
    String(String),

    /// A point, in board units. `(xy x y)`.
    Point(PcbPoint),

    /// An outline. `(pts ...)`.
    Outline(Vec<OutlinePoint>),

    /// Cells of a table, by column and row. `(cells (ij 0 1) ...)`.
    Cells(Vec<(i32, i32)>),
}

/// An item that generates and owns others, such as a tuning pattern, via stack, or via stitching
/// (KiCad's `PCB_GENERATOR`): `(generated (uuid "...") (type tuning_pattern) (name "...") (layer
/// "F.Cu") ... (members "..."))`.
///
/// Each type of generator keeps its own settings, which it writes as properties. KiCad reads
/// them into the generator and writes them back from it; here they are kept as written, so
/// settings that the generator would drop or fill in are not.
#[derive(Clone, Debug, PartialEq)]
pub struct Generator {
    /// The generator's UUID. Files from versions `20231007` to `20231215` wrote `(id ...)`.
    pub uuid: Uuid,

    /// The generator's type, such as `tuning_pattern`. `(type ...)`.
    pub generator_type: String,

    /// The generator's name. `(name "...")`.
    pub name: String,

    /// The layer. `F.Cu` if not given. For tuning patterns, KiCad sets it to the layer of their
    /// tracks.
    pub layer: Layer,

    /// Whether the generator is locked. `(locked yes)`.
    pub locked: bool,

    /// The generator's settings, by name, in the order KiCad writes them (sorted). A setting
    /// given twice keeps its first value, as in KiCad.
    pub properties: Vec<(String, GeneratorValue)>,

    /// The vias the generator makes its own from, by name. `(templates (template (name "via")
    /// (via ...)))`.
    pub templates: Vec<(String, Via)>,

    /// The UUIDs of the items the generator owns, sorted as KiCad writes them.
    /// `(members "..." ...)`.
    pub members: Vec<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Generator {
    /// Whether KiCad drops the generator when it owns nothing: tuning patterns and via stacks
    /// with no members are left over from earlier versions' bugs.
    pub fn is_ghost(&self) -> bool {
        self.members.is_empty()
            && matches!(self.generator_type.as_str(), "tuning_pattern" | "via_stack")
    }
}

/// Reads a generator property's value as KiCad's `parseGENERATOR` does.
fn decode_property_value(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<GeneratorValue, DecodeError> {
    let value = d.next_value().ok_or_else(|| d.missing("a value"))?;
    d.finish()?;

    Ok(match value {
        Value::Atom(atom) => match (atom.kind(), atom.text()) {
            (AtomKind::Symbol, "yes") => GeneratorValue::Bool(true),
            (AtomKind::Symbol, "no") => GeneratorValue::Bool(false),
            (AtomKind::Number, _) => {
                GeneratorValue::Number(as_written_g10(f64::from_sexpr(value, ctx)?))
            }
            (AtomKind::String, text) => GeneratorValue::String(text.to_owned()),
            _ => return Err(DecodeError::expected("a number, string, yes, no, or a list", value)),
        },
        Value::List(_) => {
            let mut inner = ListDecoder::any(value)?;

            match inner.head() {
                "xy" => GeneratorValue::Point(decode_point(inner, ctx)?),
                "pts" => GeneratorValue::Outline(decode_outline(inner, ctx)?),
                "cells" => {
                    let mut cells = Vec::new();

                    for cell in inner.children() {
                        let mut cell = cell?;

                        if cell.head() != "ij" {
                            return Err(cell.unexpected());
                        }

                        let column: i32 = cell.next(ctx)?;
                        let row: i32 = cell.next(ctx)?;
                        cell.finish()?;
                        cells.push((column, row));
                    }

                    GeneratorValue::Cells(cells)
                }
                _ => return Err(DecodeError::expected("xy, pts, or cells", value)),
            }
        }
    })
}

/// Reads `(generated ...)` as KiCad's `parseGENERATOR` does. Members are kept as written; the
/// board drops those it does not have.
impl FromSexpr for Generator {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "generated")?;

        let first = d.next_value().ok_or_else(|| d.missing("`(uuid ...)`"))?;
        let mut id = ListDecoder::any(first)?;

        if !matches!(id.head(), "uuid" | "id") {
            return Err(id.unexpected());
        }

        let uuid_value = id.next_value().ok_or_else(|| id.missing("a UUID"))?;
        id.finish()?;
        // KiCad gives a generator whose UUID it cannot read a random one.
        let uuid = String::from_sexpr(uuid_value, ctx)?.parse().unwrap_or(Uuid::NIL);

        let mut generator = Self {
            uuid,
            generator_type: String::new(),
            name: String::new(),
            layer: Layer::F_CU,
            locked: false,
            properties: Vec::new(),
            templates: Vec::new(),
            members: Vec::new(),
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "type" => generator.generator_type = child.single(ctx)?,
                "name" => generator.name = child.single(ctx)?,
                "locked" => {
                    generator.locked = child.next_value().and_then(Value::as_symbol) == Some("yes");
                    child.finish()?;
                }
                "layer" => generator.layer = child.single(ctx)?,
                "members" => {
                    while let Some(member) = child.next_value() {
                        if let Ok(uuid) = String::from_sexpr(member, ctx)?.parse() {
                            generator.members.push(uuid);
                        }
                    }
                }
                "templates" => {
                    for template in child.children() {
                        let mut template = template?;

                        if template.head() != "template" {
                            return Err(template.unexpected());
                        }

                        let (mut name, mut via) = (String::new(), None);

                        for item in template.children() {
                            let item = item?;

                            match item.head() {
                                "name" => name = item.single(ctx)?,
                                "via" => via = Some(Via::from_sexpr(item.value(), ctx)?),
                                _ => return Err(item.unexpected()),
                            }
                        }

                        if let Some(via) = via {
                            generator.templates.push((name, via));
                        }
                    }
                }
                "custom_property" => generator.custom_properties.decode_entry(child, ctx)?,
                name => {
                    let name = name.to_owned();
                    let value = decode_property_value(child, ctx)?;

                    if !generator.properties.iter().any(|(existing, _)| *existing == name) {
                        generator.properties.push((name, value));
                    }
                }
            }
        }

        generator.properties.sort_by(|a, b| a.0.cmp(&b.0));
        generator.members.sort_by_cached_key(Uuid::to_string);
        Ok(generator)
    }
}

/// Writes `(generated ...)` as KiCad does.
impl ToSexpr for Generator {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("generated")?
            .with(pair("uuid", &self.uuid, ctx)?)
            .with(List::named("type")?.with(Atom::symbol(self.generator_type.as_str())?))
            .with(pair("name", &self.name, ctx)?)
            .with(pair("layer", &self.layer, ctx)?);

        push_flag(&mut list, "locked", self.locked, ctx)?;

        for (name, value) in &self.properties {
            let entry = List::named(name)?;

            list.push(match value {
                GeneratorValue::Bool(flag) => entry.with(flag.to_sexpr(ctx)?),
                GeneratorValue::Number(number) => {
                    entry.with(Atom::number(format_general(*number, 10)?)?)
                }
                GeneratorValue::String(text) => entry.with(Atom::string(text.as_str())),
                GeneratorValue::Point(point) => entry.with(point_list("xy", point, ctx)?),
                GeneratorValue::Outline(points) => entry.with(encode_outline(points, ctx)?),
                GeneratorValue::Cells(cells) => {
                    let mut list = List::named("cells")?;

                    for (column, row) in cells {
                        list.push(
                            List::named("ij")?
                                .with(Atom::number(column.to_string())?)
                                .with(Atom::number(row.to_string())?),
                        );
                    }

                    entry.with(list)
                }
            });
        }

        if !self.templates.is_empty() {
            let mut templates = List::named("templates")?;

            for (name, via) in &self.templates {
                templates.push(
                    List::named("template")?
                        .with(pair("name", name, ctx)?)
                        .with(via.to_sexpr(ctx)?),
                );
            }

            list.push(templates);
        }

        let mut members = List::named("members")?;

        for member in &self.members {
            members.push(Atom::string(member.to_string()));
        }

        list.push(members);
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

    fn round_trip<T: FromSexpr + ToSexpr + PartialEq + std::fmt::Debug>(src: &str) -> T {
        let item = T::from_sexpr(&parse(src).unwrap(), &BOARD).unwrap();
        let written = item.to_sexpr(&BOARD).unwrap();
        assert_eq!(T::from_sexpr(&written, &BOARD).unwrap(), item);
        assert_eq!(written.to_string(), src);
        item
    }

    const UUID: &str = "11111111-1111-1111-1111-111111111111";

    #[test]
    fn targets() {
        round_trip::<Target>(&format!(
            "(target x (at 1 2) (size 3) (width 0.1) (layer \"Dwgs.User\") (uuid \"{UUID}\"))"
        ));
        let target =
            Target::from_sexpr(&parse("(target (at 0 0) (width 0))").unwrap(), &BOARD).unwrap();
        assert_eq!(
            target.to_sexpr(&BOARD).unwrap().to_string(),
            "(target plus (at 0 0) (size 5) (width 0.2) (layer \"Edge.Cuts\"))"
        );
    }

    #[test]
    fn grid_items() {
        round_trip::<GridItem>(&format!(
            "(grid_item xy (at 1 2) (extent 5 5) (spacing 1 1) (angle 30) (priority 2) \
             (tick_interval 5) (affects (cursor yes) (routing no) (placement yes)) (locked yes) \
             (uuid \"{UUID}\"))"
        ));
        let polar = round_trip::<GridItem>(
            "(grid_item polar (at 0 0) (extent 10 180) (spacing 1 15) (priority 1) (affects \
             (cursor yes) (routing yes) (placement yes)))",
        );
        assert!(matches!(polar.geometry, GridGeometry::Polar { .. }));

        // Negative values wrap around, as in KiCad, and read back the same.
        let wrapped = GridItem::from_sexpr(
            &parse("(grid_item xy (priority -1) (tick_interval -2))").unwrap(),
            &BOARD,
        )
        .unwrap();
        assert_eq!((wrapped.priority, wrapped.tick_interval), (u32::MAX, u32::MAX - 1));
        let reread = GridItem::from_sexpr(&wrapped.to_sexpr(&BOARD).unwrap(), &BOARD).unwrap();
        assert_eq!(reread, wrapped);

        let clamped = GridItem::from_sexpr(
            &parse("(grid_item polar (extent -3 0) (spacing 0 -5) (priority 0))").unwrap(),
            &BOARD,
        )
        .unwrap();
        assert_eq!(
            clamped.geometry,
            GridGeometry::Polar {
                radius_extent: PcbCoord::from_mm(3.0),
                phi_extent: Angle(0.001),
                radius_spacing: PcbCoord(1),
                phi_spacing: Angle(5.0),
            }
        );
        assert_eq!(clamped.priority, 1);
    }

    #[test]
    fn drill_maps() {
        round_trip::<DrillMap>(&format!(
            "(drill_map (uuid \"{UUID}\") (locked yes) (layer \"F.Fab\") (offset 1 2) (size 2) \
             (span \"F.Cu\" \"In1.Cu\" backdrill npth) (outline_slots no) (guide_cross yes))"
        ));
        round_trip::<DrillMap>(
            "(drill_map (layer \"User.1\") (offset 0 0) (size 1.5) (span all) (outline_slots yes) \
             (guide_cross no))",
        );
        assert!(
            DrillMap::from_sexpr(&parse("(drill_map (layer \"F.Cu\"))").unwrap(), &BOARD).is_err()
        );
    }

    #[test]
    fn generators() {
        let generator = round_trip::<Generator>(&format!(
            "(generated (uuid \"{UUID}\") (type via_stitch) (name \"Via Stitching\") (layer \
             \"F.Cu\") (locked yes) (cells (cells (ij 0 1))) (flag no) (net_name \"GND\") (origin \
             (xy 0 0)) (outline (pts (xy 0 0) (xy 1 0) (xy 1 1))) (pitch 2.5) (templates \
             (template (name \"via\") (via (at 0 0) (size 0.6) (drill 0.3) (layers \"F.Cu\" \
             \"B.Cu\") (net \"\")))) (members \"{UUID}\"))"
        ));
        assert_eq!(generator.templates.len(), 1);

        // Properties are sorted, the first of a repeated one kept; members sorted; legacy `id`.
        let generator = Generator::from_sexpr(
            &parse(&format!(
                "(generated (id \"{UUID}\") (type tuning_pattern) (name \"t\") (z 1) (a 2) (a 3) \
                 (members \"22222222-2222-2222-2222-222222222222\" \"{UUID}\"))"
            ))
            .unwrap(),
            &BOARD,
        )
        .unwrap();
        assert_eq!(generator.properties[0], ("a".to_owned(), GeneratorValue::Number(2.0)));
        assert_eq!(generator.members[0].to_string(), UUID);
        assert!(!generator.is_ghost());

        for bad in ["(generated (type x))", "(generated (uuid \"x\") (p sym))"] {
            assert!(Generator::from_sexpr(&parse(bad).unwrap(), &BOARD).is_err(), "{bad}");
        }
    }
}
