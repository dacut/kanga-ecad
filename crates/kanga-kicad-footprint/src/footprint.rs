//! Footprints: `(footprint "Library:Name" ...)` (KiCad's `FOOTPRINT`).

use {
    crate::{
        drawing::Drawing,
        lib_id::LibId,
        model::{ExtrudedBody, Model3D, decode_model},
        transform::{Placement, normalize_180, normalize_360},
        variant::{FootprintVariant, VariantEntry},
    },
    kanga_kicad_board_item::{
        BoardPoint, Constraint, FootprintTextKind, Group, OutlinePoint, Shape, Text, Zone,
        decode_point, decode_uuid, maybe_absent_bool, point_list, push_flag, push_uuid,
    },
    kanga_kicad_common::{Angle, CustomProperties, EmbeddedFiles, PcbCoord, PcbPoint, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_pad::{Pad, ZoneConnection},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FileFormat, FromSexpr, List,
        ListDecoder, ToSexpr, Value, pair,
    },
    std::collections::{BTreeSet, HashSet},
};

/// The name of a footprint's reference designator field.
pub const REFERENCE_FIELD: &str = "Reference";

/// The name of a footprint's value field.
pub const VALUE_FIELD: &str = "Value";

/// The name of a footprint's datasheet field.
pub const DATASHEET_FIELD: &str = "Datasheet";

/// The name of a footprint's description field.
pub const DESCRIPTION_FIELD: &str = "Description";

/// The fields every footprint has, in order, with the layer and visibility KiCad gives them.
const MANDATORY_FIELDS: [(&str, Layer, bool); 4] = [
    (REFERENCE_FIELD, Layer::F_SILKS, true),
    (VALUE_FIELD, Layer::F_FAB, true),
    (DATASHEET_FIELD, Layer::F_FAB, false),
    (DESCRIPTION_FIELD, Layer::F_FAB, false),
];

/// Before this version, footprint properties other than fields were written as properties, and
/// fields were hidden unless their effects said otherwise.
const FIELDS_VERSION: u32 = 20230620;

/// Before this version, a margin or clearance of zero meant none was set.
const ZERO_MEANS_UNSET_BEFORE: u32 = 20240202;

/// From this version, footprint zones and points are written relative to the footprint, rather
/// than where they are on the board.
const FOOTPRINT_FRAME_VERSION: u32 = 20260616;

/// A footprint's field: `(property "Name" "value" (at ...) (layer ...) ...)` (KiCad's
/// `PCB_FIELD`).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The field's name, such as `Reference` or a user-defined name.
    pub name: String,

    /// The field's value ([`Text::text`]) and how it is shown. The position is relative to the
    /// footprint; the angle, as KiCad writes it, includes the footprint's orientation.
    pub text: Text,
}

impl Field {
    /// A visible field with an empty value on `layer`, as KiCad creates fields.
    pub fn new(name: impl Into<String>, layer: Layer) -> Self {
        Self { name: name.into(), text: Text::new(String::new(), layer) }
    }

    /// A mandatory field, as a new footprint has it.
    fn mandatory(&(name, layer, visible): &(&str, Layer, bool)) -> Self {
        let mut field = Self::new(name, layer);
        field.text.hidden = !visible;
        field
    }

    /// Builds `(property "Name" "value" ...)`.
    fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let mut list = List::named("property")?
            .with(self.name.to_sexpr(ctx)?)
            .with(self.text.text.to_sexpr(ctx)?);
        self.text.encode_attributes(&mut list, ctx)?;
        Ok(list)
    }
}

/// How a footprint is treated in fabrication outputs and checks: `(attr smd ...)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct FootprintAttributes {
    /// A through-hole part. `through_hole`.
    pub through_hole: bool,

    /// A surface-mount part. `smd`.
    pub smd: bool,

    /// On the board only, with no symbol in the schematic. `board_only`.
    pub board_only: bool,

    /// Left out of position files. `exclude_from_pos_files` (legacy files' `virtual` also sets
    /// [`exclude_from_bom`](Self::exclude_from_bom)).
    pub exclude_from_pos_files: bool,

    /// Left out of the bill of materials. `exclude_from_bom`.
    pub exclude_from_bom: bool,

    /// Left out of simulation. `exclude_from_sim`.
    pub exclude_from_sim: bool,

    /// Not placed. `dnp`.
    pub dnp: bool,

    /// Not checked for a missing courtyard. `allow_missing_courtyard`.
    pub allow_missing_courtyard: bool,

    /// Pads may share a solder mask opening. `allow_soldermask_bridges`.
    pub allow_soldermask_bridges: bool,
}

impl FootprintAttributes {
    /// Whether any attribute is set; KiCad writes `(attr ...)` only then.
    fn any(&self) -> bool {
        *self != Self::default()
    }

    /// The footprint's flags that design variants override, as a variant with no name.
    fn variant_base(&self) -> FootprintVariant {
        FootprintVariant {
            dnp: self.dnp,
            exclude_from_bom: self.exclude_from_bom,
            exclude_from_sim: self.exclude_from_sim,
            exclude_from_pos_files: self.exclude_from_pos_files,
            ..FootprintVariant::default()
        }
    }

    /// Reads the tokens of `(attr ...)` onto the attributes.
    fn decode_onto(&mut self, mut d: ListDecoder<'_>) -> Result<(), DecodeError> {
        while let Some(value) = d.next_value() {
            match value.as_symbol() {
                // Legacy, before version 20200826.
                Some("virtual") => {
                    self.exclude_from_pos_files = true;
                    self.exclude_from_bom = true;
                }
                Some("through_hole") => self.through_hole = true,
                Some("smd") => self.smd = true,
                Some("board_only") => self.board_only = true,
                Some("exclude_from_pos_files") => self.exclude_from_pos_files = true,
                Some("exclude_from_bom") => self.exclude_from_bom = true,
                Some("exclude_from_sim") => self.exclude_from_sim = true,
                Some("allow_missing_courtyard") => self.allow_missing_courtyard = true,
                Some("dnp") => self.dnp = true,
                Some("allow_soldermask_bridges") => self.allow_soldermask_bridges = true,
                _ => {
                    return Err(DecodeError::expected(
                        "through_hole, smd, virtual, board_only, exclude_from_pos_files, \
                         exclude_from_bom, exclude_from_sim, dnp, allow_missing_courtyard, or \
                         allow_soldermask_bridges",
                        value,
                    ));
                }
            }
        }

        Ok(())
    }

    /// Builds `(attr ...)`, in KiCad's order.
    fn encode(&self) -> Result<List, EncodeError> {
        let mut list = List::named("attr")?;

        for (set, name) in [
            (self.smd, "smd"),
            (self.through_hole, "through_hole"),
            (self.board_only, "board_only"),
            (self.exclude_from_pos_files, "exclude_from_pos_files"),
            (self.exclude_from_bom, "exclude_from_bom"),
            (self.exclude_from_sim, "exclude_from_sim"),
            (self.allow_missing_courtyard, "allow_missing_courtyard"),
            (self.dnp, "dnp"),
            (self.allow_soldermask_bridges, "allow_soldermask_bridges"),
        ] {
            if set {
                list.push(Atom::symbol(name)?);
            }
        }

        Ok(list)
    }
}

/// A unit of a multi-unit part and the pads that belong to it, for swapping units:
/// `(unit (name "A") (pins "1" "2" "3"))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct FootprintUnit {
    /// The unit's name.
    pub name: String,

    /// The numbers of the unit's pads.
    pub pins: Vec<String>,
}

impl FootprintUnit {
    /// Reads `(unit ...)` as KiCad's footprint parser does, skipping what it does not know.
    fn decode(d: &ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let mut unit = Self::default();

        for child in d.list().args() {
            let Ok(mut child) = ListDecoder::any(child) else { continue };

            match child.head() {
                "name" => unit.name = child.single(ctx)?,
                "pins" => {
                    while let Some(pin) = child.next_value() {
                        match pin.as_atom() {
                            Some(atom) if atom.kind() != AtomKind::Symbol => {
                                unit.pins.push(atom.text().to_owned());
                            }
                            _ => return Err(DecodeError::expected("a pin number", pin)),
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(unit)
    }

    /// Builds `(unit (name "...") (pins "..." ...))`.
    fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let pins = self.pins.iter().try_fold(List::named("pins")?, |pins, pin| {
            Ok::<_, EncodeError>(pins.with(pin.to_sexpr(ctx)?))
        })?;
        Ok(List::named("unit")?.with(pair("name", &self.name, ctx)?).with(pins))
    }
}

/// A footprint: the pads, graphics, and other items that place a part on a board, read and
/// written as KiCad's board parser (`parseFOOTPRINT`) and writer do.
///
/// This is a footprint as it appears on a board (`(footprint ...)` in a `.kicad_pcb`). A
/// footprint library file (`.kicad_mod`) is a [`FootprintFile`](crate::FootprintFile).
///
/// # Coordinates
///
/// Items are relative to the footprint, which is at [`position`](Self::position), turned by
/// [`orientation`](Self::orientation) and scaled by [`scale`](Self::scale) on the board. As in
/// KiCad's files, the angles of pads, text, and fields include the footprint's orientation (the
/// angle on the board), while other items' angles do not. Files before version `20260616` gave
/// footprint zones and points where they are on the board; they are converted to the footprint's
/// own frame when read, as KiCad does.
///
/// # Normalization
///
/// What is read is made what KiCad writes, so that reading what is written gives the same
/// footprint:
///
/// - The layer is `F.Cu` unless it is `B.Cu`, and the orientation is in `(-180°, 180°]`.
/// - The four mandatory fields come first, created if missing; `fp_text reference` and
///   `fp_text value` from older files become the reference and value fields, and hidden
///   footprint text becomes a field named `Field{n}`. Text and field angles are in `[0°, 360°)`.
/// - Group members that are not items of the footprint are dropped, and groups and constraints
///   left without members are dropped.
/// - Zones without an outline, models without a file, an extruded body that is not above the
///   board, and net-tie pad groups that are all empty are dropped.
/// - Variant field values that match the footprint's own are dropped (they are not written).
/// - The data of embedded files is dropped: on a board, it is kept with the board's own files.
///
/// Items of each kind are kept in the order read, and written grouped by kind as KiCad writes
/// them. Files saved by KiCad already have them in KiCad's order.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// The library footprint this was made from.
    pub lib_id: LibId,

    /// Whether the footprint is locked. `(locked yes)`.
    pub locked: bool,

    /// Whether the footprint has been placed. `(placed yes)`.
    pub placed: bool,

    /// The side of the board: [`Layer::F_CU`] or [`Layer::B_CU`].
    pub layer: Layer,

    /// The footprint's UUID. KiCad gives a footprint without one a random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// Where the footprint is on the board.
    pub position: PcbPoint,

    /// The footprint's rotation on the board.
    pub orientation: Angle,

    /// The footprint's scale along its own x and y axes. `(scale 1 1)`.
    pub scale: [f64; 2],

    /// The library's description of the footprint. `(descr "...")`.
    pub description: String,

    /// Keywords for finding the footprint. `(tags "...")`.
    pub keywords: String,

    /// The height of the part, for 3D views; zero for none.
    pub height: PcbCoord,

    /// The fields: `Reference`, `Value`, `Datasheet`, and `Description`, in that order, then any
    /// others.
    pub fields: Vec<Field>,

    /// The component classes the footprint was given, by name. `(component_classes ...)`.
    pub component_classes: BTreeSet<String>,

    /// The symbol's footprint filters. `(property ki_fp_filters "...")`.
    pub filters: String,

    /// The path of the schematic symbol the footprint belongs to; empty for none.
    pub path: String,

    /// The name of the schematic sheet of the footprint's symbol. `(sheetname "...")`.
    pub sheet_name: String,

    /// The file of the schematic sheet of the footprint's symbol. `(sheetfile "...")`.
    pub sheet_file: String,

    /// The units of a multi-unit part. `(units ...)`.
    pub units: Vec<FootprintUnit>,

    /// The solder mask margin of the footprint's pads, if set here.
    pub solder_mask_margin: Option<PcbCoord>,

    /// The solder paste margin of the footprint's pads, if set here.
    pub solder_paste_margin: Option<PcbCoord>,

    /// The solder paste margin of the footprint's pads as a fraction of their size, if set here.
    pub solder_paste_margin_ratio: Option<f64>,

    /// The clearance of the footprint's pads, if set here.
    pub clearance: Option<PcbCoord>,

    /// How zones connect to the footprint's pads. `(zone_connect n)`.
    pub zone_connection: ZoneConnection,

    /// How the footprint is treated in outputs and checks.
    pub attributes: FootprintAttributes,

    /// The copper layers of a footprint with a stackup of its own, or `None` to use the board's.
    /// `(stackup (layer "F.Cu") ...)`.
    pub stackup: Option<LayerSet>,

    /// Layers whose items are shown only in the footprint editor. `(private_layers ...)`.
    pub private_layers: LayerSet,

    /// Groups of pads that may connect different nets, each written as a list of pad numbers
    /// such as `"1, 2"`. `(net_tie_pad_groups ...)`.
    pub net_tie_pad_groups: Vec<String>,

    /// Whether pads with the same number are connected, as jumpers.
    pub duplicate_pad_numbers_are_jumpers: bool,

    /// Groups of pads, by number, that are connected, as jumpers. `(jumper_pad_groups ...)`.
    pub jumper_pad_groups: Vec<BTreeSet<String>>,

    /// The graphic items.
    pub drawings: Vec<Drawing>,

    /// Points. `(point ...)`.
    pub points: Vec<BoardPoint>,

    /// The pads.
    pub pads: Vec<Pad>,

    /// Zones and rule areas.
    pub zones: Vec<Zone>,

    /// Groups of the footprint's items.
    pub groups: Vec<Group>,

    /// Geometric constraints between the footprint's items.
    pub constraints: Vec<Constraint>,

    /// How the footprint differs in design variants, sorted by name without regard to case.
    pub variants: Vec<FootprintVariant>,

    /// Whether fonts are embedded. `(embedded_fonts no)`.
    pub embedded_fonts: bool,

    /// Embedded files. On a board, these are written without their data, which is with the
    /// board's own files.
    pub embedded_files: EmbeddedFiles,

    /// A 3D body extruded from the footprint's outline. `(model (type extruded) ...)`.
    pub body: Option<ExtrudedBody>,

    /// 3D model files. `(model "..." ...)`.
    pub models: Vec<Model3D>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Default for Footprint {
    fn default() -> Self {
        Self::new(LibId::default())
    }
}

/// Reads a length that older files wrote as zero when unset.
fn margin<T: FromSexpr + Default + PartialEq>(
    d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Option<T>, DecodeError> {
    let value: T = d.single(ctx)?;
    Ok(Some(value)
        .filter(|value| !(ctx.is_before(ZERO_MEANS_UNSET_BEFORE) && *value == T::default())))
}

impl Footprint {
    /// An empty footprint made from `lib_id`, on the front at the origin, with the mandatory
    /// fields.
    pub fn new(lib_id: LibId) -> Self {
        Self {
            lib_id,
            locked: false,
            placed: false,
            layer: Layer::F_CU,
            uuid: None,
            position: PcbPoint::ORIGIN,
            orientation: Angle::ZERO,
            scale: [1.0, 1.0],
            description: String::new(),
            keywords: String::new(),
            height: PcbCoord::ZERO,
            fields: MANDATORY_FIELDS.iter().map(Field::mandatory).collect(),
            component_classes: BTreeSet::new(),
            filters: String::new(),
            path: String::new(),
            sheet_name: String::new(),
            sheet_file: String::new(),
            units: Vec::new(),
            solder_mask_margin: None,
            solder_paste_margin: None,
            solder_paste_margin_ratio: None,
            clearance: None,
            zone_connection: ZoneConnection::Inherited,
            attributes: FootprintAttributes::default(),
            stackup: None,
            private_layers: LayerSet::EMPTY,
            net_tie_pad_groups: Vec::new(),
            duplicate_pad_numbers_are_jumpers: false,
            jumper_pad_groups: Vec::new(),
            drawings: Vec::new(),
            points: Vec::new(),
            pads: Vec::new(),
            zones: Vec::new(),
            groups: Vec::new(),
            constraints: Vec::new(),
            variants: Vec::new(),
            embedded_fonts: false,
            embedded_files: EmbeddedFiles::default(),
            body: None,
            models: Vec::new(),
            custom_properties: CustomProperties::default(),
        }
    }

    /// The field named `name`, if there is one.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// The field named `name`, if there is one, for changing.
    pub fn field_mut(&mut self, name: &str) -> Option<&mut Field> {
        self.fields.iter_mut().find(|field| field.name == name)
    }

    /// The reference designator, such as `R1`.
    pub fn reference(&self) -> &str {
        self.field(REFERENCE_FIELD).map_or("", |field| &field.text.text)
    }

    /// The value, such as `10k`.
    pub fn value(&self) -> &str {
        self.field(VALUE_FIELD).map_or("", |field| &field.text.text)
    }

    /// The placement, for converting to the footprint's frame.
    fn placement(&self) -> Placement {
        Placement { position: self.position, orientation: self.orientation, scale: self.scale }
    }

    /// The UUIDs of the footprint's own items, as group members can name them (KiCad's
    /// `RunOnChildren` without recursing).
    fn item_uuids(&self) -> HashSet<Uuid> {
        let fields = self.fields.iter().map(|field| field.text.uuid);
        let pads = self.pads.iter().map(|pad| pad.uuid);
        let zones = self.zones.iter().map(|zone| zone.uuid);
        let groups = self.groups.iter().map(|group| group.uuid);
        let body = self.body.iter().map(|body| body.uuid);
        let constraints = self.constraints.iter().map(|constraint| constraint.uuid);
        let points = self.points.iter().map(|point| point.uuid);
        let drawings = self.drawings.iter().map(Drawing::uuid);

        fields
            .chain(pads)
            .chain(zones)
            .chain(groups)
            .chain(body)
            .chain(constraints)
            .chain(points)
            .chain(drawings)
            .flatten()
            .collect()
    }

    /// Reads `(footprint ...)` or the legacy `(module ...)` as KiCad's `parseFOOTPRINT` does,
    /// with `ctx` giving the version of the file it is in.
    pub(crate) fn decode(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::any(value)?;

        if !matches!(d.head(), "footprint" | "module") {
            return Err(DecodeError::expected("`(footprint ...)`", value));
        }

        let name = d.next_value().ok_or_else(|| d.missing("a footprint name"))?;
        let name = match name.as_atom() {
            Some(atom) => atom.text(),
            None => return Err(DecodeError::expected("a footprint name", name)),
        };
        let mut footprint = Self::new(LibId::parse(name));

        // A footprint may give its own version; the greater one applies, as in KiCad.
        let mut ctx = ctx.with_format(FileFormat::Footprint);

        let version = d.list().items.iter().find(|v| v.as_list().is_some_and(|l| l.is("version")));

        if let Some(version) = version {
            let version: u32 = ListDecoder::new(version, "version")?.single(&ctx)?;
            ctx = ctx.with_version(version.max(ctx.version));
        }

        let ctx = &ctx;

        for entry in d.entries() {
            let entry = entry?;

            match entry.name() {
                "locked" => footprint.locked = maybe_absent_bool(entry, true, ctx)?,
                "placed" => footprint.placed = maybe_absent_bool(entry, true, ctx)?,
                _ => match entry {
                    Entry::List(child) => footprint.decode_child(child, ctx)?,
                    Entry::Flag(_) => return Err(entry.unexpected()),
                },
            }
        }

        footprint.finish_decoding();
        Ok(footprint)
    }

    /// Reads one child list of `(footprint ...)`.
    fn decode_child(
        &mut self,
        mut child: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        match child.head() {
            // Read first, in `decode`.
            "version" => {}

            // The program that wrote the file; read by the footprint file.
            "generator" | "generator_version" => {
                child.single::<String>(ctx)?;
            }

            "layer" => {
                // Footprints are on the front or back; KiCad puts others on the front.
                let layer: Layer = child.single(ctx)?;
                self.layer = if layer == Layer::B_CU { Layer::B_CU } else { Layer::F_CU };
            }
            "stackup" => self.stackup = Some(decode_stackup(child, ctx)?),

            // Legacy, ignored.
            "tedit" | "autoplace_cost90" | "autoplace_cost180" => {
                child.single::<Value>(ctx)?;
            }
            "thermal_width" | "thermal_gap" => {
                child.single::<PcbCoord>(ctx)?;
            }

            "uuid" | "tstamp" => self.uuid = decode_uuid(child, ctx)?,
            "at" => {
                self.position = PcbPoint::decode_from(&mut child, ctx)?;

                if let Some(angle) = child.next_atom::<Angle>(ctx)? {
                    self.orientation = normalize_180(angle);
                }

                child.finish()?;
            }
            "transform" => {
                let (mut position, mut orientation, mut scale) =
                    (PcbPoint::ORIGIN, Angle::ZERO, [1.0, 1.0]);

                for part in child.children() {
                    let mut part = part?;

                    match part.head() {
                        "translate" => position = decode_point(part, ctx)?,
                        "rotate" => orientation = part.single(ctx)?,
                        "scale" => {
                            let factors: [f64; 2] = [part.next(ctx)?, part.next(ctx)?];
                            part.finish()?;

                            // KiCad ignores scales that would make the footprint degenerate.
                            scale = factors.map(|f| if f.is_finite() && f > 0.0 { f } else { 1.0 });
                        }
                        _ => return Err(part.unexpected()),
                    }
                }

                (self.position, self.orientation, self.scale) =
                    (position, normalize_180(orientation), scale);
            }

            "descr" => self.description = child.single(ctx)?,
            "tags" => self.keywords = child.single(ctx)?,
            "height" => self.height = child.single(ctx)?,
            "property" => self.decode_property(child, ctx)?,
            "path" => self.path = child.single(ctx)?,
            "sheetname" => self.sheet_name = child.single(ctx)?,
            "sheetfile" => self.sheet_file = child.single(ctx)?,
            "units" => {
                let units: Vec<FootprintUnit> = child
                    .list()
                    .args()
                    .iter()
                    .filter_map(|unit| ListDecoder::new(unit, "unit").ok())
                    .map(|unit| FootprintUnit::decode(&unit, ctx))
                    .collect::<Result<_, _>>()?;

                if !units.is_empty() {
                    self.units = units;
                }
            }

            "private_layers" => {
                let mut layers = LayerSet::EMPTY;

                while let Some(value) = child.next_value() {
                    let name = value
                        .as_atom()
                        .ok_or_else(|| DecodeError::expected("a layer name", value))?;
                    let layer = Layer::from_name(name.text())
                        .ok_or_else(|| DecodeError::expected("a layer name", value))?;
                    layers.insert(layer);
                }

                self.private_layers = layers;
            }
            "net_tie_pad_groups" => {
                while let Some(value) = child.next_value() {
                    let group = value
                        .as_atom()
                        .ok_or_else(|| DecodeError::expected("pad numbers", value))?;
                    self.net_tie_pad_groups.push(group.text().to_owned());
                }
            }
            "duplicate_pad_numbers_are_jumpers" => {
                self.duplicate_pad_numbers_are_jumpers = child.single(ctx)?;
            }
            "jumper_pad_groups" => {
                while let Some(value) = child.next_value() {
                    let group = value
                        .as_list()
                        .filter(|list| list.head().is_none())
                        .ok_or_else(|| DecodeError::expected("a list of pad names", value))?;
                    let mut names = BTreeSet::new();

                    for name in &group.items {
                        match name.as_atom() {
                            Some(atom) if atom.kind() == AtomKind::String => {
                                names.insert(atom.text().to_owned());
                            }
                            _ => return Err(DecodeError::expected("a pad name", name)),
                        }
                    }

                    // A blank name can never be a pad's.
                    names.remove("");

                    if !names.is_empty() {
                        self.jumper_pad_groups.push(names);
                    }
                }
            }

            "solder_mask_margin" => self.solder_mask_margin = margin(child, ctx)?,
            "solder_paste_margin" => self.solder_paste_margin = margin(child, ctx)?,
            "solder_paste_margin_ratio" | "solder_paste_ratio" => {
                self.solder_paste_margin_ratio = margin(child, ctx)?;
            }
            "clearance" => self.clearance = margin(child, ctx)?,
            "zone_connect" => self.zone_connection = ZoneConnection::decode(child, ctx)?,
            "attr" => self.attributes.decode_onto(child)?,

            "fp_text" => self.decode_text(child.value(), ctx)?,
            "pad" => self.pads.push(child.decode(ctx)?),
            "model" => {
                if let Some(model) = decode_model(child.value(), &mut self.body, ctx)? {
                    self.models.push(model);
                }
            }
            "zone" => {
                let mut zone: Zone = child.decode(ctx)?;

                // KiCad drops zones without an outline.
                if zone.outline.iter().all(Vec::is_empty) {
                    return Ok(());
                }

                // Only the outline moves; KiCad writes and reads the fill where it is on the
                // board in every version.
                if ctx.is_before(FOOTPRINT_FRAME_VERSION) {
                    let placement = self.placement();

                    for point in zone.outline.iter_mut().flatten() {
                        match point {
                            OutlinePoint::Point(p) => *p = placement.to_footprint(*p),
                            OutlinePoint::Arc { start, mid, end } => {
                                for p in [start, mid, end] {
                                    *p = placement.to_footprint(*p);
                                }
                            }
                        }
                    }
                }

                self.zones.push(zone);
            }
            "group" => self.groups.push(child.decode(ctx)?),
            "constraint" => self.constraints.push(child.decode(ctx)?),
            "point" => {
                let mut point: BoardPoint = child.decode(ctx)?;

                if ctx.is_before(FOOTPRINT_FRAME_VERSION) {
                    point.position = self.placement().to_footprint(point.position);
                }

                self.points.push(point);
            }
            "embedded_fonts" => self.embedded_fonts = child.single(ctx)?,
            "embedded_files" => {
                // KiCad warns about embedded files it cannot read and goes on without them.
                if let Ok(files) = child.decode::<EmbeddedFiles>(ctx) {
                    for (name, file) in files.files {
                        self.embedded_files.add(name, file);
                    }
                }
            }
            "component_classes" => {
                for class in child.children() {
                    let class = class?;

                    if class.head() != "class" {
                        return Err(class.unexpected());
                    }

                    self.component_classes.insert(class.single(ctx)?);
                }
            }
            "variant" => {
                VariantEntry::decode(child, ctx)?
                    .apply(&mut self.variants, &self.attributes.variant_base());
            }
            "custom_property" => self.custom_properties.decode_entry(child, ctx)?,

            head => match Drawing::decode(head, child.value(), ctx) {
                Some(drawing) => self.drawings.push(drawing?),
                None => return Err(child.unexpected()),
            },
        }

        Ok(())
    }

    /// Reads `(property "name" "value" ...)` as KiCad's footprint parser does.
    fn decode_property(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        let name: String = d.next(ctx)?;
        let value: String = d.next(ctx)?;
        let legacy = ctx.is_before(FIELDS_VERSION);

        // Before KiCad 8, some footprint properties were not fields.
        let target = match name.as_str() {
            _ if !legacy => return self.decode_field(name, value, d, ctx),
            // Symbol properties that do not belong to footprints.
            "ki_keywords" | "ki_locked" => None,
            "ki_description" => self.field_mut(DESCRIPTION_FIELD).map(|field| &mut field.text.text),
            "Sheetfile" | "Sheet file" => Some(&mut self.sheet_file),
            "Sheetname" | "Sheet name" => Some(&mut self.sheet_name),
            _ => return self.decode_field(name, value, d, ctx),
        };

        if let Some(target) = target {
            *target = value;
        }

        d.finish()
    }

    /// Reads the field named `name` with `value`, and its attributes in `d`.
    fn decode_field(
        &mut self,
        name: String,
        value: String,
        d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        // Fields written before KiCad 8 were hidden unless their effects said otherwise.
        let hidden = ctx.is_before(FIELDS_VERSION);
        let fab = if self.layer == Layer::B_CU { Layer::B_FAB } else { Layer::F_FAB };

        // `ki_fp_filters` is the symbol's filters, and `Footprint` (before KiCad 9) repeated the
        // footprint's ID; neither is a field.
        let mut discarded = Text::new(String::new(), fab);
        let (text, new_field) = match name.as_str() {
            "ki_fp_filters" => {
                self.filters.clone_from(&value);
                (&mut discarded, false)
            }
            "Footprint" => (&mut discarded, false),
            _ => match self.fields.iter_mut().find(|field| field.name == name) {
                Some(field) => (&mut field.text, false),
                None => (&mut discarded, true),
            },
        };

        text.hidden = hidden;
        text.decode_attributes(d, ctx)?;

        // Set after the attributes, which would read `%R` and `%V` in it as variables.
        text.text = value;

        if new_field {
            self.fields.push(Field { name, text: discarded });
        }

        Ok(())
    }

    /// Reads `(fp_text ...)`: the reference and value of older files become those fields, and
    /// hidden text becomes a field, as in KiCad.
    fn decode_text(&mut self, value: &Value, ctx: &Context) -> Result<(), DecodeError> {
        let (kind, text) = Text::decode_with_kind(value, ctx)?;

        let index = match kind {
            FootprintTextKind::Reference => 0,
            FootprintTextKind::Value => 1,
            FootprintTextKind::User if text.hidden => {
                // KiCad names the field after the number of fields, even when a field already has
                // that name; the next unused number is taken here, so that neither field is lost
                // when the footprint is read again.
                let name = (self.fields.len()..)
                    .map(|n| format!("Field{n}"))
                    .find(|name| self.field(name).is_none())
                    .unwrap_or_default();
                self.fields.push(Field { name, text });
                return Ok(());
            }
            FootprintTextKind::User => {
                self.drawings.push(Drawing::Text(text));
                return Ok(());
            }
        };

        if let Some(field) = self.fields.get_mut(index) {
            field.text = text;
        }

        Ok(())
    }

    /// Makes what was read what KiCad writes.
    fn finish_decoding(&mut self) {
        for field in &mut self.fields {
            field.text.angle = normalize_360(field.text.angle);
        }

        for drawing in &mut self.drawings {
            if let Drawing::Text(text) = drawing {
                text.angle = normalize_360(text.angle);
            }
        }

        // Items that are not written are dropped first, so that groups do not keep them.
        self.constraints.retain(|constraint| !constraint.members.is_empty());
        self.models.retain(|model| !model.filename.is_empty());

        if self.body.as_ref().is_some_and(|body| body.height <= PcbCoord::ZERO) {
            self.body = None;
        }

        self.resolve_groups();

        if self.net_tie_pad_groups.iter().all(String::is_empty) {
            self.net_tie_pad_groups.clear();
        }

        // Variant fields that match the footprint's are not written.
        let fields = &self.fields;

        for variant in &mut self.variants {
            variant.fields.retain(|name, value| {
                let base_value =
                    fields.iter().find(|field| &field.name == name).map_or("", |f| &f.text.text);
                value != base_value
            });
        }
    }

    /// Drops group members that are not the footprint's items, and groups left without any, as
    /// KiCad's `resolveGroups` and group writer do.
    fn resolve_groups(&mut self) {
        loop {
            let items = self.item_uuids();

            for group in &mut self.groups {
                group.members.retain(|member| items.contains(member));
                group.members.sort_by_cached_key(Uuid::to_string);
                group.members.dedup();
            }

            let count = self.groups.len();
            self.groups.retain(|group| !group.members.is_empty());

            if self.groups.len() == count {
                break;
            }
        }
    }

    /// Makes the footprint what KiCad writes to a footprint library, and reads from one: no
    /// library nickname, UUID, placement, lock, symbol path, component classes, nets, or pin
    /// functions and types.
    pub(crate) fn normalize_for_library(&mut self) {
        self.lib_id.library.clear();
        self.locked = false;
        self.uuid = None;
        self.position = PcbPoint::ORIGIN;
        self.orientation = Angle::ZERO;
        self.scale = [1.0, 1.0];
        self.path.clear();
        self.component_classes.clear();

        for pad in &mut self.pads {
            pad.net = None;
            pad.pin_function.clear();
            pad.pin_type.clear();
        }

        for drawing in &mut self.drawings {
            if let Drawing::Shape(shape) = drawing {
                shape.net = None;
            }
        }

        for zone in &mut self.zones {
            zone.net = None;
        }
    }

    /// Builds `(footprint ...)`. A footprint library file passes its version and generator,
    /// and leaves out the placement and the items of a board.
    pub(crate) fn encode(
        &self,
        header: Option<(&str, Option<&str>)>,
        ctx: &Context,
    ) -> Result<List, EncodeError> {
        let library = header.is_some();
        let ctx = &ctx.with_format(FileFormat::Footprint);
        let name = if library { self.lib_id.name.clone() } else { self.lib_id.to_string() };
        let mut list = List::named("footprint")?.with(name.to_sexpr(ctx)?);

        if let Some((generator, generator_version)) = header {
            list.push(pair("version", &ctx.version, ctx)?);
            list.push(pair("generator", generator, ctx)?);

            if let Some(version) = generator_version {
                list.push(pair("generator_version", version, ctx)?);
            }
        }

        push_flag(&mut list, "locked", self.locked && !library, ctx)?;
        push_flag(&mut list, "placed", self.placed, ctx)?;
        list.push(pair("layer", &self.layer, ctx)?);

        if !library {
            push_uuid(&mut list, self.uuid, ctx)?;
            list.push(
                List::named("transform")?
                    .with(point_list("translate", &self.position, ctx)?)
                    .with(pair("rotate", &self.orientation, ctx)?)
                    .with(
                        List::named("scale")?
                            .with(self.scale[0].to_sexpr(ctx)?)
                            .with(self.scale[1].to_sexpr(ctx)?),
                    ),
            );
        }

        if !self.description.is_empty() {
            list.push(pair("descr", &self.description, ctx)?);
        }

        if !self.keywords.is_empty() {
            list.push(pair("tags", &self.keywords, ctx)?);
        }

        if self.height != PcbCoord::ZERO {
            list.push(pair("height", &self.height, ctx)?);
        }

        self.encode_fields(&mut list, ctx)?;

        if !self.component_classes.is_empty() && !library {
            let classes = self
                .component_classes
                .iter()
                .try_fold(List::named("component_classes")?, |classes, class| {
                    Ok::<_, EncodeError>(classes.with(pair("class", class, ctx)?))
                })?;
            list.push(classes);
        }

        if !self.filters.is_empty() {
            list.push(
                List::named("property")?
                    .with(Atom::symbol("ki_fp_filters")?)
                    .with(self.filters.to_sexpr(ctx)?),
            );
        }

        if !self.path.is_empty() && !library {
            list.push(pair("path", &self.path, ctx)?);
        }

        if !self.sheet_name.is_empty() {
            list.push(pair("sheetname", &self.sheet_name, ctx)?);
        }

        if !self.sheet_file.is_empty() {
            list.push(pair("sheetfile", &self.sheet_file, ctx)?);
        }

        if !self.units.is_empty() {
            let units = self.units.iter().try_fold(List::named("units")?, |units, unit| {
                Ok::<_, EncodeError>(units.with(unit.encode(ctx)?))
            })?;
            list.push(units);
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

        if self.attributes.any() {
            list.push(self.attributes.encode()?);
        }

        if let Some(stackup) = self.stackup {
            let layers = stackup.iter().try_fold(List::named("stackup")?, |layers, layer| {
                Ok::<_, EncodeError>(layers.with(pair("layer", &layer, ctx)?))
            })?;
            list.push(layers);
        }

        if !self.private_layers.is_empty() {
            let layers = self
                .private_layers
                .iter()
                .try_fold(List::named("private_layers")?, |l, layer| {
                    Ok::<_, EncodeError>(l.with(layer.to_sexpr(ctx)?))
                })?;
            list.push(layers);
        }

        if self.net_tie_pad_groups.iter().any(|group| !group.is_empty()) {
            let groups = self
                .net_tie_pad_groups
                .iter()
                .fold(List::named("net_tie_pad_groups")?, |l, group| l.with(Atom::string(group)));
            list.push(groups);
        }

        list.push(pair(
            "duplicate_pad_numbers_are_jumpers",
            &self.duplicate_pad_numbers_are_jumpers,
            ctx,
        )?);

        if !self.jumper_pad_groups.is_empty() {
            let mut groups = List::named("jumper_pad_groups")?;

            for group in &self.jumper_pad_groups {
                groups.push(group.iter().fold(List::new(), |l, name| l.with(Atom::string(name))));
            }

            list.push(groups);
        }

        self.encode_items(&mut list, library, ctx)?;

        let base = self.attributes.variant_base();
        let field_value = |name: &str| self.field(name).map_or("", |field| &field.text.text);

        for variant in &self.variants {
            list.push(variant.encode(&base, field_value, ctx)?);
        }

        list.push(pair("embedded_fonts", &self.embedded_fonts, ctx)?);

        if !self.embedded_files.is_empty() {
            let mut files = self.embedded_files.clone();

            // On a board, the data is written with the board's files.
            if !library {
                for file in files.files.values_mut() {
                    file.data.clear();
                }
            }

            list.push(files.to_sexpr(ctx)?);
        }

        if let Some(body) = self.body.as_ref().filter(|body| body.height > PcbCoord::ZERO) {
            list.push(body.to_sexpr(ctx)?);
        }

        for model in self.models.iter().filter(|model| !model.filename.is_empty()) {
            list.push(model.to_sexpr(ctx)?);
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list)
    }

    /// Writes the fields: the mandatory ones first (as a new footprint has them, if missing),
    /// then the others in order.
    fn encode_fields(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        for mandatory in &MANDATORY_FIELDS {
            match self.field(mandatory.0) {
                Some(field) => list.push(field.encode(ctx)?),
                None => list.push(Field::mandatory(mandatory).encode(ctx)?),
            }
        }

        for field in &self.fields {
            if !MANDATORY_FIELDS.iter().any(|(name, _, _)| field.name == *name) {
                list.push(field.encode(ctx)?);
            }
        }

        Ok(())
    }

    /// Writes the items, grouped by kind as KiCad writes them. A footprint library has no nets
    /// or pin functions.
    fn encode_items(
        &self,
        list: &mut List,
        library: bool,
        ctx: &Context,
    ) -> Result<(), EncodeError> {
        for drawing in &self.drawings {
            match drawing {
                Drawing::Shape(shape) if library && shape.net.is_some() => {
                    let shape = Shape { net: None, ..shape.clone() };
                    list.push(shape.to_sexpr(ctx)?);
                }
                drawing => list.push(drawing.to_sexpr(ctx)?),
            }
        }

        for point in &self.points {
            list.push(point.to_sexpr(ctx)?);
        }

        for pad in &self.pads {
            if library
                && (pad.net.is_some() || !pad.pin_function.is_empty() || !pad.pin_type.is_empty())
            {
                let mut pad = pad.clone();
                pad.net = None;
                pad.pin_function.clear();
                pad.pin_type.clear();
                list.push(pad.to_sexpr(ctx)?);
            } else {
                list.push(pad.to_sexpr(ctx)?);
            }
        }

        for zone in &self.zones {
            if library && zone.net.is_some() {
                let zone = Zone { net: None, ..zone.clone() };
                list.push(zone.to_sexpr(ctx)?);
            } else {
                list.push(zone.to_sexpr(ctx)?);
            }
        }

        // KiCad writes neither groups nor constraints without members.
        for group in self.groups.iter().filter(|group| !group.members.is_empty()) {
            list.push(group.to_sexpr(ctx)?);
        }

        for constraint in self.constraints.iter().filter(|c| !c.members.is_empty()) {
            list.push(constraint.to_sexpr(ctx)?);
        }

        Ok(())
    }
}

/// Reads `(stackup (layer "F.Cu") ...)`, which must give an even number of contiguous copper
/// layers and no technical layers, as KiCad requires.
fn decode_stackup(mut d: ListDecoder<'_>, ctx: &Context) -> Result<LayerSet, DecodeError> {
    let value = d.value();
    let mut layers = LayerSet::EMPTY;

    for child in d.children() {
        let child = child?;

        if child.head() != "layer" {
            return Err(child.unexpected());
        }

        layers.insert(child.single(ctx)?);
    }

    let copper = LayerSet::from_bits(layers.bits() & LayerSet::ALL_COPPER.bits());
    let count = u8::try_from(copper.len()).unwrap_or(u8::MAX);

    if count % 2 != 0 {
        return Err(DecodeError::invalid(
            format!("a footprint stackup has an odd number of copper layers ({count})"),
            value,
        ));
    }

    if copper != LayerSet::copper(count) {
        return Err(DecodeError::invalid(
            "a footprint stackup's copper layers are not contiguous",
            value,
        ));
    }

    let technical = [
        Layer::F_SILKS,
        Layer::B_SILKS,
        Layer::F_MASK,
        Layer::B_MASK,
        Layer::F_ADHES,
        Layer::B_ADHES,
        Layer::F_PASTE,
        Layer::B_PASTE,
        Layer::F_CRTYD,
        Layer::B_CRTYD,
        Layer::F_FAB,
        Layer::B_FAB,
    ];

    if technical.iter().any(|layer| layers.contains(*layer)) {
        return Err(DecodeError::invalid(
            "a footprint stackup cannot give technical layers, which footprints always have",
            value,
        ));
    }

    Ok(layers)
}

/// Reads a footprint on a board: `(footprint ...)` in a `.kicad_pcb`. The context's version is
/// the board file's.
impl FromSexpr for Footprint {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut footprint = Self::decode(value, ctx)?;

        // On a board, the data of embedded files is with the board's own files.
        for file in footprint.embedded_files.files.values_mut() {
            file.data.clear();
        }

        Ok(footprint)
    }
}

/// Writes a footprint as KiCad writes it on a board.
impl ToSexpr for Footprint {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        Ok(self.encode(None, ctx)?.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{FootprintFile, model::BodyLayer},
        kanga_kicad_board_item::NetRef,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::parse,
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    fn decode_at(src: &str, version: u32) -> Footprint {
        Footprint::from_sexpr(&parse(src).unwrap(), &BOARD.with_version(version)).unwrap()
    }

    fn decode(src: &str) -> Footprint {
        decode_at(src, BOARD_VERSION)
    }

    /// Writes `footprint` and checks that it reads back the same.
    fn written(footprint: &Footprint) -> String {
        let value = footprint.to_sexpr(&BOARD).unwrap();
        assert_eq!(&Footprint::from_sexpr(&value, &BOARD).unwrap(), footprint, "{value}");
        value.to_string()
    }

    const UUID: &str = "11111111-1111-1111-1111-111111111111";

    #[test]
    fn round_trips() {
        let field = |name: &str, value: &str, layer: &str, hide: &str| {
            format!(
                "(property \"{name}\" \"{value}\" (at 0 0 0) (layer \"{layer}\"){hide} (effects \
                 (font (size 1.27 1.27))))"
            )
        };
        let src = format!(
            "(footprint \"Lib:R\" (locked yes) (placed yes) (layer \"B.Cu\") (uuid \"{UUID}\") \
             (transform (translate 10 20) (rotate -90) (scale 1 1)) (descr \"A resistor\") (tags \
             \"R res\") (height 0.5) {} {} {} {} {} (component_classes (class \"a\") (class \
             \"b\")) (property ki_fp_filters \"R_*\") (path \"/{UUID}\") (sheetname \"Root\") \
             (sheetfile \"x.kicad_sch\") (units (unit (name \"A\") (pins \"1\" \"2\"))) \
             (solder_mask_margin 0.05) (solder_paste_margin -0.01) (solder_paste_margin_ratio \
             -0.1) (clearance 0.2) (zone_connect 2) (attr smd board_only dnp) (stackup (layer \
             \"F.Cu\") (layer \"B.Cu\")) (private_layers \"F.SilkS\" \"User.1\") \
             (net_tie_pad_groups \"1, 2\") (duplicate_pad_numbers_are_jumpers yes) \
             (jumper_pad_groups (\"1\" \"2\")) (fp_line (start 0 0) (end 1 0) (stroke (width \
             0.1) (type solid)) (layer \"B.SilkS\") (uuid \"{UUID}\")) (pad \"1\" smd rect (at 0 \
             0) (size 1 1) (layers \"B.Cu\") (net \"GND\") (uuid \"{UUID}\")) (group \"\" (uuid \
             \"22222222-2222-2222-2222-222222222222\") (members \"{UUID}\")) (variant (name \
             \"V\") (dnp no) (field (name \"Value\") (value \"1k\"))) (embedded_fonts no) \
             (embedded_files (file (name \"a.pdf\") (type datasheet) (checksum \"00\"))) (model \
             (type extruded) (hide no) (overall_height 1) (body_pcb_gap 0) (layer auto) \
             (material plastic) (color unspecified) (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) \
             (rotate (xyz 0 0 0))) (model \"r.step\" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) \
             (rotate (xyz 0 0 0))) (custom_property \"k\" \"v\"))",
            field("Reference", "R1", "B.SilkS", ""),
            field("Value", "10k", "B.Fab", ""),
            field("Datasheet", "", "B.Fab", " (hide yes)"),
            field("Description", "", "B.Fab", " (hide yes)"),
            field("MPN", "X", "B.Fab", " (hide yes)"),
        );

        let footprint = decode(&src);
        assert_eq!(footprint.lib_id, LibId::new("Lib", "R"));
        assert_eq!((footprint.reference(), footprint.value()), ("R1", "10k"));
        assert_eq!(footprint.fields.len(), 5);
        assert_eq!(footprint.orientation, Angle(-90.0));
        assert_eq!(footprint.pads[0].net, Some(NetRef::Name("GND".to_owned())));
        assert_eq!(footprint.body.as_ref().map(|body| body.layer), Some(BodyLayer::Auto));
        assert_eq!(written(&footprint), src);
    }

    #[test]
    fn defaults_and_fields() {
        // Missing mandatory fields are created, and written first.
        let footprint = decode(
            "(footprint \"R\" (property \"MPN\" \"X\") (property \"Value\" \"10k\" (layer \
             \"F.SilkS\")))",
        );
        let names: Vec<_> = footprint.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Reference", "Value", "Datasheet", "Description", "MPN"]);
        let value = footprint.field(VALUE_FIELD).unwrap();
        assert_eq!((value.text.layer, value.text.hidden), (Layer::F_SILKS, false));
        let datasheet = footprint.field(DATASHEET_FIELD).unwrap();
        assert_eq!((datasheet.text.layer, datasheet.text.hidden), (Layer::F_FAB, true));
        assert_eq!(datasheet.text.effects.font.size.height, PcbCoord::from_mm(1.27));

        // A new field is on the fabrication layer of the footprint's side; `%R` is kept in field
        // values, and the angle of field text is normalized.
        let footprint =
            decode("(footprint \"R\" (layer \"B.Cu\") (property \"Note\" \"%R\" (at 1 2 -90)))");
        let note = footprint.field("Note").unwrap();
        assert_eq!((note.text.layer, note.text.text.as_str()), (Layer::B_FAB, "%R"));
        assert_eq!(note.text.angle, Angle(270.0));
        written(&footprint);

        // `Footprint` is not a field; the filters are kept apart.
        let footprint = decode(
            "(footprint \"R\" (property \"Footprint\" \"Lib:R\") (property ki_fp_filters \
             \"R_*\" (effects (font (size 1 1)))))",
        );
        assert_eq!((footprint.fields.len(), footprint.filters.as_str()), (4, "R_*"));
        assert!(written(&footprint).contains("(property ki_fp_filters \"R_*\")"));

        // A footprint not on the back is on the front.
        assert_eq!(decode("(footprint \"R\" (layer \"F.SilkS\"))").layer, Layer::F_CU);
        assert_eq!(decode("(footprint \"R\" (at 1 2 270))").orientation, Angle(-90.0));
    }

    #[test]
    fn legacy_forms() {
        let footprint = decode_at(
            "(module \"Lib:R\" locked (layer \"F.Cu\") (tedit 5F0C) (tstamp \
             \"11111111-1111-1111-1111-111111111111\") (at 10 20 90) (autoplace_cost90 0) \
             (fp_text reference \"R1\" (at 0 -1 90) (layer \"F.SilkS\") (effects (font (size 1 \
             1)))) (fp_text value \"10k\" (at 0 1) (layer \"F.Fab\") hide (effects (font (size 1 \
             1)))) (fp_text user \"secret\" (at 0 0) (layer \"F.Fab\") hide (effects (font (size \
             1 1)))) (fp_text user \"%R\" (at 0 0) (layer \"F.Fab\") (effects (font (size 1 1)))) \
             (property \"Sheetfile\" \"x.kicad_sch\") (property \"ki_description\" \"A part\") \
             (property \"ki_keywords\" \"r\") (property \"MPN\" \"X\") (attr virtual) \
             (solder_mask_margin 0) (thermal_gap 0.5) (zone (polygon (pts (xy 10 19) (xy 11 \
             19) (xy 10 18)))) (zone (polygon (pts))))",
            20221018,
        );
        assert!(footprint.locked);
        assert_eq!(
            (footprint.position, footprint.orientation),
            (PcbPoint::from_mm(10.0, 20.0), Angle(90.0))
        );
        assert_eq!((footprint.reference(), footprint.value()), ("R1", "10k"));
        assert!(footprint.field(VALUE_FIELD).unwrap().text.hidden);
        assert_eq!(footprint.field("Field4").unwrap().text.text, "secret");
        assert_eq!(footprint.field(DESCRIPTION_FIELD).unwrap().text.text, "A part");
        assert!(footprint.field("ki_keywords").is_none());
        // Fields from before KiCad 8 are hidden unless their effects show them.
        assert!(footprint.field("MPN").unwrap().text.hidden);
        assert_eq!(footprint.sheet_file, "x.kicad_sch");
        assert!(
            footprint.attributes.exclude_from_bom && footprint.attributes.exclude_from_pos_files
        );
        assert_eq!(footprint.solder_mask_margin, None);

        assert!(
            matches!(&footprint.drawings[..], [Drawing::Text(text)] if text.text == "${REFERENCE}")
        );

        // The zone was given on the board, and is converted to the footprint's frame; the empty
        // one is dropped.
        assert_eq!(footprint.zones.len(), 1);
        let corners: Vec<_> = footprint.zones[0].outline[0]
            .iter()
            .map(|point| match point {
                OutlinePoint::Point(p) => *p,
                OutlinePoint::Arc { .. } => unreachable!(),
            })
            .collect();
        let mm = PcbPoint::from_mm;
        assert_eq!(corners, [mm(1.0, 0.0), mm(1.0, 1.0), mm(2.0, 0.0)]);
        written(&footprint);

        // Points before version 20260616 are on the board too.
        let footprint = decode_at(
            "(footprint \"R\" (at 1 0) (point (at 3 0) (size 1) (layer \"F.Fab\")))",
            20260101,
        );
        assert_eq!(footprint.points[0].position, mm(2.0, 0.0));
        let footprint =
            decode("(footprint \"R\" (at 1 0) (point (at 3 0) (size 1) (layer \"F.Fab\")))");
        assert_eq!(footprint.points[0].position, mm(3.0, 0.0));

        // Without a version, zero is an explicit margin.
        let value = parse("(footprint \"R\" (clearance 0))").unwrap();
        let footprint = Footprint::from_sexpr(&value, &Context::default()).unwrap();
        assert_eq!(footprint.clearance, Some(PcbCoord::ZERO));

        // Hidden text takes a field name that is not already used.
        let footprint = decode_at(
            "(footprint \"R\" (property \"Field5\" \"mine\") (fp_text user \"secret\" (at 0 0) \
             (layer \"F.Fab\") hide (effects (font (size 1 1)))))",
            20221018,
        );
        assert_eq!(footprint.field("Field5").unwrap().text.text, "mine");
        assert_eq!(footprint.field("Field6").unwrap().text.text, "secret");
        written(&footprint);

        // Normalized angles are kept as they are written.
        let footprint = decode_at(
            "(footprint \"R\" (at 0 0 270.1) (property \"Reference\" \"R1\" (at 0 0 -359.9) \
             (layer \"F.SilkS\") (effects (font (size 1 1)))))",
            20221018,
        );
        assert_eq!(footprint.orientation, Angle(-89.9));
        assert_eq!(footprint.field(REFERENCE_FIELD).unwrap().text.angle, Angle(0.1));
        written(&footprint);
    }

    /// Drawings are written as footprint items whatever the context's format.
    #[test]
    fn drawings_outside_footprints() {
        let footprint = decode(
            "(footprint \"R\" (fp_line (start 0 0) (end 1 0) (stroke (width 0.1) (type solid)) \
             (layer \"F.SilkS\")) (fp_text user \"x\" (at 0 0) (layer \"F.SilkS\") (effects \
             (font (size 1 1)))))",
        );
        let heads: Vec<_> = footprint
            .drawings
            .iter()
            .map(|drawing| {
                let value = drawing.to_sexpr(&Context::default()).unwrap();
                value.as_list().unwrap().head().unwrap().to_owned()
            })
            .collect();
        assert_eq!(heads, ["fp_line", "fp_text"]);
    }

    #[test]
    fn groups_and_cleanup() {
        let pad =
            format!("(pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (uuid \"{UUID}\"))");
        let footprint = decode(&format!(
            "(footprint \"R\" {pad} (group \"a\" (uuid \"22222222-2222-2222-2222-222222222222\") \
             (members \"{UUID}\" \"33333333-3333-3333-3333-333333333333\")) (group \"b\" (uuid \
             \"44444444-4444-4444-4444-444444444444\") (members \
             \"55555555-5555-5555-5555-555555555555\")) (group \"c\" (uuid \
             \"66666666-6666-6666-6666-666666666666\") (members \
             \"44444444-4444-4444-4444-444444444444\")) (net_tie_pad_groups \"\") (model \"\") \
             (model (type extruded) (overall_height 0)) (variant (name \"V\") (field (name \
             \"Value\") (value \"\"))))"
        ));

        // Only the pad is an item of the footprint; "c" held only "b", which held nothing.
        assert_eq!(footprint.groups.len(), 1);
        assert_eq!(footprint.groups[0].members, [UUID.parse::<Uuid>().unwrap()]);
        assert!(footprint.net_tie_pad_groups.is_empty());
        assert!(footprint.models.is_empty() && footprint.body.is_none());
        assert!(footprint.variants[0].fields.is_empty());
        written(&footprint);

        // A group of items that are not written goes with them.
        let footprint = decode(&format!(
            "(footprint \"R\" (model (type extruded) (uuid \"{UUID}\") (overall_height 0)) \
             (constraint (type parallel) (uuid \"22222222-2222-2222-2222-222222222222\")) (group \"\" \
             (uuid \"33333333-3333-3333-3333-333333333333\") (members \"{UUID}\" \
             \"22222222-2222-2222-2222-222222222222\")))"
        ));
        assert!(footprint.groups.is_empty() && footprint.constraints.is_empty());

        // Embedded files of a footprint on a board are written without their data.
        let footprint = decode(
            "(footprint \"R\" (embedded_files (file (name \"a\") (type other) (data |KLUv|) \
             (checksum \"0\"))))",
        );
        assert!(footprint.embedded_files.files["a"].data.is_empty());
    }

    #[test]
    fn library_files() {
        let src = format!(
            "(footprint \"Lib:R\" (version 20250114) (generator \"pcbnew\") (generator_version \
             \"9.0\") (locked yes) (layer \"F.Cu\") (uuid \"{UUID}\") (at 1 2) (path \"/x\") \
             (component_classes (class \"a\")) (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \
             \"F.Cu\") (net 1 \"GND\") (pinfunction \"A\") (pintype \"passive\")) (embedded_files \
             (file (name \"a\") (type other) (data |KLUv|) (checksum \"0\"))))"
        );
        let file = FootprintFile::parse(&src).unwrap();
        assert_eq!((file.version, file.generator.as_str()), (20250114, "pcbnew"));
        assert_eq!(file.generator_version.as_deref(), Some("9.0"));

        let footprint = &file.footprint;
        assert_eq!(footprint.lib_id, LibId::new("", "R"));
        assert!(!footprint.locked && footprint.uuid.is_none() && footprint.path.is_empty());
        assert_eq!(footprint.position, PcbPoint::ORIGIN);
        assert!(footprint.component_classes.is_empty());
        assert_eq!(footprint.pads[0].net, None);
        assert!(footprint.pads[0].pin_function.is_empty());
        assert_eq!(footprint.embedded_files.files["a"].data, "KLUv");

        let text = file.to_kicad_string().unwrap();
        assert!(text.starts_with(
            "(footprint \"R\"\n\t(version 20261031)\n\t(generator \"pcbnew\")\n\t\
             (generator_version \"9.0\")\n\t(layer \"F.Cu\")\n\t(property"
        ));
        assert_eq!(
            FootprintFile::parse(&text).unwrap(),
            FootprintFile { version: BOARD_VERSION, ..file.clone() }
        );

        // A footprint from a board written to a library loses what libraries do not have.
        let board = decode(&format!(
            "(footprint \"Lib:R\" (locked yes) (uuid \"{UUID}\") (at 1 2) (pad \"1\" smd rect \
             (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"GND\") (pinfunction \"A\")))"
        ));
        let text = FootprintFile::new(board).to_kicad_string().unwrap();
        for absent in ["locked", "uuid", "transform", "net", "pinfunction", "Lib:"] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }
    }

    #[test]
    fn errors() {
        for src in [
            "(footprint)",
            "(footprint (layer \"F.Cu\"))",
            "(symbol \"R\")",
            "(footprint \"R\" hidden)",
            "(footprint \"R\" (gr_line (start 0 0) (end 1 0)))",
            "(footprint \"R\" (attr sideways))",
            "(footprint \"R\" (stackup (layer \"F.Cu\")))",
            "(footprint \"R\" (stackup (layer \"F.Cu\") (layer \"In2.Cu\")))",
            "(footprint \"R\" (stackup (layer \"F.Cu\") (layer \"B.Cu\") (layer \"F.SilkS\")))",
            "(footprint \"R\" (jumper_pad_groups (one two)))",
            "(footprint \"R\" (units (unit (pins one))))",
            "(footprint \"R\" (private_layers \"Nowhere\"))",
            "(footprint \"R\" (zone_connect 7))",
            "(footprint \"R\" (transform (shear 1)))",
            "(footprint \"R\" (component_classes (kind \"a\")))",
        ] {
            assert!(Footprint::from_sexpr(&parse(src).unwrap(), &BOARD).is_err(), "{src}");
        }

        // A malformed embedded file list is skipped, as KiCad does.
        let footprint = decode("(footprint \"R\" (embedded_files (file (type font))))");
        assert!(footprint.embedded_files.is_empty());

        for src in [
            "(footprint \"R\")",
            "(footprint \"R\" (version 20200101))",
            "(footprint \"R\" (version 29990101))",
            "(symbol \"R\" (version 20261031))",
        ] {
            assert!(FootprintFile::parse(src).is_err(), "{src}");
        }
    }
}
