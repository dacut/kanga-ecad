//! The board's settings: `(setup (stackup ...) (pad_to_mask_clearance 0) ... (pcbplotparams ...))`.

use {
    crate::{plot::PlotParams, stackup::Stackup, util::as_written},
    kanga_kicad_board_item::{FrontBack, decode_point},
    kanga_kicad_common::{PcbCoord, PcbPoint},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, pair,
    },
    std::collections::{BTreeMap, BTreeSet},
};

/// A setting for the front and the back of vias.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Sides {
    /// The front's setting.
    pub front: bool,

    /// The back's setting.
    pub back: bool,
}

impl Sides {
    /// Reads `(name (front yes) (back no))`; a side not set is off, as KiCad reads it.
    fn decode(d: ListDecoder<'_>, legacy: bool) -> Result<Self, DecodeError> {
        let sides = FrontBack::decode(d, legacy)?;
        Ok(Self { front: sides.front.unwrap_or(false), back: sides.back.unwrap_or(false) })
    }

    /// Builds `(name (front yes) (back no))`.
    fn encode(self, name: &str, ctx: &Context) -> Result<List, EncodeError> {
        Ok(List::named(name)?
            .with(pair("front", &self.front, ctx)?)
            .with(pair("back", &self.back, ctx)?))
    }
}

/// What drill holes are grouped by for drill symbols.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DrillGroupKey {
    /// `size`.
    Size,
    /// `slot`.
    Slot,
    /// `plating`.
    Plating,
    /// `span`.
    Span,
    /// `operation`.
    Operation,
    /// `hole_function`.
    HoleFunction,
    /// `protection`.
    Protection,
    /// `post_machining`.
    PostMachining,
}

impl DrillGroupKey {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Size, "size"),
        (Self::Slot, "slot"),
        (Self::Plating, "plating"),
        (Self::Span, "span"),
        (Self::Operation, "operation"),
        (Self::HoleFunction, "hole_function"),
        (Self::Protection, "protection"),
        (Self::PostMachining, "post_machining"),
    ];

    fn keyword(self) -> &'static str {
        Self::ALL.iter().find(|(key, _)| *key == self).map_or("size", |(_, name)| name)
    }
}

/// How drill groups are marked by default.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DrillMarkPolicy {
    /// `shapes`.
    Shapes,
    /// `letters`.
    Letters,
    /// `shapes_then_letters`.
    #[default]
    ShapesThenLetters,
    /// `size_text`.
    SizeText,
}

impl DrillMarkPolicy {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Shapes, "shapes"),
        (Self::Letters, "letters"),
        (Self::ShapesThenLetters, "shapes_then_letters"),
        (Self::SizeText, "size_text"),
    ];
}

/// How one drill group is marked: `(mark shape 3)`, `(mark letter "A")`, or `(mark size_text)`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DrillMark {
    /// One of KiCad's drill shapes, by index.
    Shape(i32),
    /// A letter.
    Letter(String),
    /// The drill size as text.
    SizeText,
}

/// The mark of one drill group: `(assignment (key "...") (mark ...) (descr "..."))`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DrillSymbolAssignment {
    /// The mark.
    pub mark: DrillMark,

    /// A description, written when not empty. `(descr "...")`.
    pub description: String,
}

/// How drill holes are marked on drill maps and charts (KiCad's `DRILL_SYMBOL_PROFILE`):
/// `(drill_symbol_profile ...)`, written when it is not the default.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrillSymbolProfile {
    /// The profile's name, written when not empty. `(name "...")`.
    pub name: String,

    /// What holes are grouped by. `(group_by size slot ...)`.
    pub group_by: BTreeSet<DrillGroupKey>,

    /// How groups are marked by default. `(default_marks shapes_then_letters)`.
    pub default_marks: DrillMarkPolicy,

    /// The size of the marks. `(size 1.5)`.
    pub size: PcbCoord,

    /// The line width of the marks. `(width 0.15)`.
    pub width: PcbCoord,

    /// Whether the marks of existing groups are kept. `(freeze_assignments yes)`.
    pub freeze_assignments: bool,

    /// The marks given to groups, by the group's key.
    pub assignments: BTreeMap<String, DrillSymbolAssignment>,
}

impl Default for DrillSymbolProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            group_by: BTreeSet::from([
                DrillGroupKey::Size,
                DrillGroupKey::Slot,
                DrillGroupKey::Plating,
                DrillGroupKey::Span,
                DrillGroupKey::Operation,
                DrillGroupKey::PostMachining,
            ]),
            default_marks: DrillMarkPolicy::ShapesThenLetters,
            size: PcbCoord::from_mm(1.5),
            width: PcbCoord::from_mm(0.15),
            freeze_assignments: true,
            assignments: BTreeMap::new(),
        }
    }
}

/// The text of the next value of `d`, a symbol, number, or string.
fn next_text(d: &mut ListDecoder<'_>, ctx: &Context) -> Result<String, DecodeError> {
    d.next(ctx)
}

/// Reads `(drill_symbol_profile ...)` as KiCad's `parseDrillSymbolProfile` does: groups not
/// listed are off, unknown keywords are ignored, and unknown settings are skipped.
impl FromSexpr for DrillSymbolProfile {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "drill_symbol_profile")?;
        let mut profile = Self { group_by: BTreeSet::new(), ..Self::default() };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "name" => profile.name = child.single(ctx)?,
                "group_by" => {
                    while let Some(value) = child.next_value() {
                        let text = String::from_sexpr(value, ctx)?;

                        if let Some((key, _)) =
                            DrillGroupKey::ALL.iter().find(|(_, name)| *name == text)
                        {
                            profile.group_by.insert(*key);
                        }
                    }
                }
                "default_marks" => {
                    let text: String = child.single(ctx)?;

                    if let Some((policy, _)) =
                        DrillMarkPolicy::ALL.iter().find(|(_, name)| *name == text)
                    {
                        profile.default_marks = *policy;
                    }
                }
                "size" => profile.size = child.single(ctx)?,
                "width" => profile.width = child.single(ctx)?,
                "freeze_assignments" => profile.freeze_assignments = child.single(ctx)?,
                "assignment" => {
                    let (key, assignment) = decode_assignment(child, ctx)?;

                    if !key.is_empty() {
                        profile.assignments.insert(key, assignment);
                    }
                }
                _ => {}
            }
        }

        Ok(profile)
    }
}

/// Reads `(assignment (key "...") (mark ...) (descr "..."))`.
fn decode_assignment(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(String, DrillSymbolAssignment), DecodeError> {
    let mut key = String::new();
    let mut assignment =
        DrillSymbolAssignment { mark: DrillMark::Shape(0), description: String::new() };

    for child in d.children() {
        let mut child = child?;

        match child.head() {
            "key" => key = child.single(ctx)?,
            "mark" => {
                // An unknown mode is a shape, as in KiCad.
                assignment.mark = match next_text(&mut child, ctx)?.as_str() {
                    "letter" => DrillMark::Letter(next_text(&mut child, ctx)?),
                    "size_text" => DrillMark::SizeText,
                    _ => DrillMark::Shape(child.next(ctx)?),
                };
                child.finish()?;
            }
            "descr" => assignment.description = child.single(ctx)?,
            _ => {}
        }
    }

    Ok((key, assignment))
}

/// Writes `(drill_symbol_profile ...)` as KiCad's `formatDrillSymbolProfile` does.
impl ToSexpr for DrillSymbolProfile {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("drill_symbol_profile")?;

        if !self.name.is_empty() {
            list.push(pair("name", &self.name, ctx)?);
        }

        let mut group_by = List::named("group_by")?;

        for key in &self.group_by {
            group_by.push(Atom::symbol(key.keyword())?);
        }

        let policy = DrillMarkPolicy::ALL
            .iter()
            .find(|(policy, _)| *policy == self.default_marks)
            .map_or("shapes", |(_, name)| name);

        list.push(group_by);
        list.push(List::named("default_marks")?.with(Atom::symbol(policy)?));
        list.push(pair("size", &self.size, ctx)?);
        list.push(pair("width", &self.width, ctx)?);
        list.push(pair("freeze_assignments", &self.freeze_assignments, ctx)?);

        for (key, assignment) in &self.assignments {
            let mark = match &assignment.mark {
                DrillMark::Shape(index) => List::named("mark")?
                    .with(Atom::symbol("shape")?)
                    .with(Atom::number(index.to_string())?),
                DrillMark::Letter(letter) => List::named("mark")?
                    .with(Atom::symbol("letter")?)
                    .with(Atom::string(letter.as_str())),
                DrillMark::SizeText => List::named("mark")?.with(Atom::symbol("size_text")?),
            };
            let mut entry = List::named("assignment")?.with(pair("key", key, ctx)?).with(mark);

            if !assignment.description.is_empty() {
                entry.push(pair("descr", &assignment.description, ctx)?);
            }

            list.push(entry);
        }

        Ok(list.into())
    }
}

/// The board's design settings kept in the board file (part of KiCad's `BOARD_DESIGN_SETTINGS`):
/// `(setup ...)`.
///
/// Settings that KiCad now keeps in the project file (track widths, clearances, via sizes, text
/// defaults, and so on), which older boards had here, are read and dropped, as KiCad does not
/// write them back to the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    /// The physical stackup, if the board has one.
    pub stackup: Option<Stackup>,

    /// The solder mask expansion around pads. `(pad_to_mask_clearance 0)`.
    pub pad_to_mask_clearance: PcbCoord,

    /// The narrowest solder mask web, written when not zero. `(solder_mask_min_width 0.1)`.
    pub solder_mask_min_width: PcbCoord,

    /// The solder paste margin, written when not zero. `(pad_to_paste_clearance 0)`.
    pub pad_to_paste_clearance: PcbCoord,

    /// The solder paste margin as a fraction of pad size, written when not zero.
    /// `(pad_to_paste_clearance_ratio 0)`.
    pub pad_to_paste_clearance_ratio: f64,

    /// `(allow_soldermask_bridges_in_footprints no)`.
    pub allow_soldermask_bridges_in_footprints: bool,

    /// Whether vias are tented by default. `(tenting (front yes) (back yes))`.
    pub tenting: Sides,

    /// Whether vias are covered by default. `(covering (front no) (back no))`.
    pub covering: Sides,

    /// Whether vias are plugged by default. `(plugging (front no) (back no))`.
    pub plugging: Sides,

    /// Whether vias are capped by default. `(capping no)`.
    pub capping: bool,

    /// Whether vias are filled by default. `(filling no)`.
    pub filling: bool,

    /// Zone settings by layer: the offset of a hatched fill's pattern.
    /// `(zone_defaults (property (layer "F.Cu") (hatch_position (xy 0 0))))`, written when there
    /// are any. KiCad does not write a layer without an offset, so it is not kept.
    pub zone_defaults: BTreeMap<Layer, PcbPoint>,

    /// The auxiliary origin, written when not zero. `(aux_axis_origin x y)`.
    pub aux_axis_origin: PcbPoint,

    /// The grid origin, written when not zero. `(grid_origin x y)`.
    pub grid_origin: PcbPoint,

    /// How drill holes are marked, written when not the default.
    pub drill_symbol_profile: DrillSymbolProfile,

    /// The plot settings. `(pcbplotparams ...)`.
    pub plot_params: PlotParams,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            stackup: None,
            pad_to_mask_clearance: PcbCoord::ZERO,
            solder_mask_min_width: PcbCoord::ZERO,
            pad_to_paste_clearance: PcbCoord::ZERO,
            pad_to_paste_clearance_ratio: 0.0,
            allow_soldermask_bridges_in_footprints: false,
            tenting: Sides { front: true, back: true },
            covering: Sides::default(),
            plugging: Sides::default(),
            capping: false,
            filling: false,
            zone_defaults: BTreeMap::new(),
            aux_axis_origin: PcbPoint::ORIGIN,
            grid_origin: PcbPoint::ORIGIN,
            drill_symbol_profile: DrillSymbolProfile::default(),
            plot_params: PlotParams::default(),
        }
    }
}

/// Settings KiCad reads from older boards' `(setup ...)` into the project, and does not write
/// back to the board.
const PROJECT_SETTINGS: &[&str] = &[
    "last_trace_width",
    "user_trace_width",
    "trace_clearance",
    "zone_clearance",
    "zone_45_only",
    "clearance_min",
    "trace_min",
    "via_size",
    "via_drill",
    "via_min_annulus",
    "via_min_size",
    "through_hole_min",
    "via_min_drill",
    "hole_to_hole_min",
    "user_via",
    "uvia_size",
    "uvia_drill",
    "uvias_allowed",
    "blind_buried_vias_allowed",
    "uvia_min_size",
    "uvia_min_drill",
    "user_diff_pair",
    "segment_width",
    "edge_width",
    "mod_edge_width",
    "pcb_text_width",
    "mod_text_width",
    "pcb_text_size",
    "mod_text_size",
    "defaults",
    "pad_size",
    "pad_drill",
    "visible_elements",
    "max_error",
    "filled_areas_thickness",
];

/// Reads `(property (layer "...") (hatch_position (xy x y)))` of the zone defaults.
fn decode_zone_default(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(Layer, Option<PcbPoint>), DecodeError> {
    let mut layer = None;
    let mut offset = None;

    for child in d.children() {
        let mut child = child?;

        match child.head() {
            "layer" => layer = Some(child.single(ctx)?),
            "hatch_position" => {
                let xy = child.next_value().ok_or_else(|| child.missing("`(xy x y)`"))?;
                offset = Some(decode_point(ListDecoder::new(xy, "xy")?, ctx)?);
                child.finish()?;
            }
            _ => return Err(child.unexpected()),
        }
    }

    let layer = layer.ok_or_else(|| DecodeError::expected("`(layer ...)`", d.value()))?;
    Ok((layer, offset))
}

impl Setup {
    /// Reads `(setup ...)` as KiCad's `parseSetup` does.
    pub(crate) fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let mut setup = Self::default();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "stackup" => setup.stackup = Some(Stackup::from_sexpr(child.value(), ctx)?),
                "drill_symbol_profile" => {
                    setup.drill_symbol_profile =
                        DrillSymbolProfile::from_sexpr(child.value(), ctx)?;
                }
                "pad_to_mask_clearance" => setup.pad_to_mask_clearance = child.single(ctx)?,
                "solder_mask_min_width" => setup.solder_mask_min_width = child.single(ctx)?,
                "pad_to_paste_clearance" => setup.pad_to_paste_clearance = child.single(ctx)?,
                "pad_to_paste_clearance_ratio" => {
                    setup.pad_to_paste_clearance_ratio = as_written(child.single(ctx)?);
                }
                "allow_soldermask_bridges_in_footprints" => {
                    setup.allow_soldermask_bridges_in_footprints = child.single(ctx)?;
                }
                "tenting" => setup.tenting = Sides::decode(child, true)?,
                "covering" => setup.covering = Sides::decode(child, false)?,
                "plugging" => setup.plugging = Sides::decode(child, false)?,
                "capping" => setup.capping = child.single(ctx)?,
                "filling" => setup.filling = child.single(ctx)?,
                "aux_axis_origin" => setup.aux_axis_origin = decode_point(child, ctx)?,
                "grid_origin" => setup.grid_origin = decode_point(child, ctx)?,
                "zone_defaults" => {
                    let mut seen = BTreeSet::new();

                    for property in child.children() {
                        let property = property?;

                        if property.head() != "property" {
                            return Err(property.unexpected());
                        }

                        // The first entry for a layer is kept, as in KiCad.
                        let (layer, offset) = decode_zone_default(property, ctx)?;

                        if seen.insert(layer)
                            && let Some(offset) = offset
                        {
                            setup.zone_defaults.insert(layer, offset);
                        }
                    }
                }
                "pcbplotparams" => {
                    setup.plot_params = PlotParams::from_sexpr(child.value(), ctx)?;

                    // The legacy setting is now the via tenting.
                    if let Some(on_mask) = setup.plot_params.legacy_vias_on_mask.take() {
                        setup.tenting = Sides { front: !on_mask, back: !on_mask };
                    }
                }
                head if PROJECT_SETTINGS.contains(&head) => while child.next_value().is_some() {},
                _ => return Err(child.unexpected()),
            }
        }

        Ok(setup)
    }
}

/// Writes `(setup ...)` as KiCad's `formatSetup` does.
impl ToSexpr for Setup {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("setup")?;

        if let Some(stackup) = &self.stackup {
            list.push(stackup.to_sexpr(ctx)?);
        }

        list.push(pair("pad_to_mask_clearance", &self.pad_to_mask_clearance, ctx)?);

        if self.solder_mask_min_width != PcbCoord::ZERO {
            list.push(pair("solder_mask_min_width", &self.solder_mask_min_width, ctx)?);
        }

        if self.pad_to_paste_clearance != PcbCoord::ZERO {
            list.push(pair("pad_to_paste_clearance", &self.pad_to_paste_clearance, ctx)?);
        }

        if self.pad_to_paste_clearance_ratio != 0.0 {
            list.push(pair(
                "pad_to_paste_clearance_ratio",
                &self.pad_to_paste_clearance_ratio,
                ctx,
            )?);
        }

        list.push(pair(
            "allow_soldermask_bridges_in_footprints",
            &self.allow_soldermask_bridges_in_footprints,
            ctx,
        )?);
        list.push(self.tenting.encode("tenting", ctx)?);
        list.push(self.covering.encode("covering", ctx)?);
        list.push(self.plugging.encode("plugging", ctx)?);
        list.push(pair("capping", &self.capping, ctx)?);
        list.push(pair("filling", &self.filling, ctx)?);

        if !self.zone_defaults.is_empty() {
            let mut defaults = List::named("zone_defaults")?;

            for (layer, offset) in &self.zone_defaults {
                let mut xy = List::named("xy")?;
                offset.encode_into(&mut xy, ctx)?;
                defaults.push(
                    List::named("property")?
                        .with(pair("layer", layer, ctx)?)
                        .with(List::named("hatch_position")?.with(xy)),
                );
            }

            list.push(defaults);
        }

        for (name, origin) in
            [("aux_axis_origin", &self.aux_axis_origin), ("grid_origin", &self.grid_origin)]
        {
            if *origin != PcbPoint::ORIGIN {
                let mut entry = List::named(name)?;
                origin.encode_into(&mut entry, ctx)?;
                list.push(entry);
            }
        }

        if self.drill_symbol_profile != DrillSymbolProfile::default() {
            list.push(self.drill_symbol_profile.to_sexpr(ctx)?);
        }

        list.push(self.plot_params.to_sexpr(ctx)?);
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

    fn decode(src: &str) -> Result<Setup, DecodeError> {
        let value = parse(src).unwrap();
        Setup::decode(ListDecoder::new(&value, "setup").unwrap(), &BOARD)
    }

    fn written(setup: &Setup) -> String {
        let value = setup.to_sexpr(&BOARD).unwrap();
        let reread = Setup::decode(ListDecoder::new(&value, "setup").unwrap(), &BOARD).unwrap();
        assert_eq!(&reread, setup, "{value}");
        value.to_string()
    }

    #[test]
    fn round_trips() {
        let setup = decode(
            "(setup (pad_to_mask_clearance 0.05) (solder_mask_min_width 0.1) \
             (pad_to_paste_clearance -0.02) (pad_to_paste_clearance_ratio -0.1) \
             (allow_soldermask_bridges_in_footprints yes) (tenting front) (covering (front yes)) \
             (capping yes) (zone_defaults (property (layer \"F.Cu\") (hatch_position (xy 1 2))) \
             (property (layer \"B.Cu\"))) (aux_axis_origin 10 20) (drill_symbol_profile (name \
             \"P\") (group_by size bogus) (default_marks letters) (size 2) (width 0.2) \
             (freeze_assignments no) (assignment (key \"k2\") (mark letter \"B\") (descr \"d\")) \
             (assignment (key \"k1\") (mark shape 3)) (assignment (mark size_text))))",
        )
        .unwrap();
        assert_eq!(setup.tenting, Sides { front: true, back: false });
        assert_eq!(setup.drill_symbol_profile.assignments.len(), 2);

        let text = written(&setup);
        assert!(text.contains(
            "(zone_defaults (property (layer \"F.Cu\") (hatch_position (xy 1 2)))) (aux_axis_origin \
             10 20) (drill_symbol_profile (name \"P\") (group_by size) (default_marks letters) (size \
             2) (width 0.2) (freeze_assignments no) (assignment (key \"k1\") (mark shape 3)) \
             (assignment (key \"k2\") (mark letter \"B\") (descr \"d\")))"
        ), "{text}");
    }

    #[test]
    fn defaults_and_legacy() {
        let setup = decode(
            "(setup (last_trace_width 0.25) (user_via 0.6 0.3) (defaults (edge_clearance 0.01)) \
             (pcbplotparams (viasonmask yes)))",
        )
        .unwrap();
        assert_eq!(setup.tenting, Sides { front: false, back: false });
        assert_eq!(setup.drill_symbol_profile, DrillSymbolProfile::default());
        let text = written(&Setup::default());
        assert!(text.starts_with(
            "(setup (pad_to_mask_clearance 0) (allow_soldermask_bridges_in_footprints no) (tenting \
             (front yes) (back yes)) (covering (front no) (back no)) (plugging (front no) (back \
             no)) (capping no) (filling no) (pcbplotparams "
        ), "{text}");

        // Numbers with more digits than KiCad writes are kept as written.
        let setup = decode(
            "(setup (pad_to_paste_clearance_ratio -0.123456789012) (stackup (layer \"dielectric 1\" \
             (type \"core\") (material \"FR4\") (epsilon_r 4.123456789012))) (pcbplotparams \
             (dashed_line_dash_ratio 12.00000000001)))",
        )
        .unwrap();
        assert_eq!(setup.pad_to_paste_clearance_ratio, -0.1234567890);
        assert_eq!(setup.plot_params.dashed_line_dash_ratio, 12.0);
        written(&setup);

        assert!(decode("(setup (bogus 1))").is_err());
        assert!(decode("(setup (zone_defaults (property (hatch_position (xy 0 0)))))").is_err());
    }
}
