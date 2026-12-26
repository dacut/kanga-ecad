//! Symbols placed on a sheet.

use {
    crate::instance::{
        InstancePath, PinMapOverride, ProjectInstances, Variant, VariantBase, VariantOwner,
        decode_projects, encode_projects, encode_variants,
    },
    kanga_kicad_common::{CustomProperties, Point, Property, Uuid},
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    kanga_kicad_symbol::{Pin, PinAlternate, Placement, Symbol, Unit},
    std::collections::{BTreeMap, HashMap, VecDeque},
};

/// Before this version, a field value of `~` meant empty.
const TILDE_NOT_EMPTY_VERSION: u32 = 20250318;

/// The fields every placed symbol has, in the order KiCad writes them.
pub const SYMBOL_FIELDS: [&str; 5] =
    ["Reference", "Value", "Footprint", "Datasheet", "Description"];

/// Fields older versions used to enable or disable simulation; KiCad turns them into
/// [`PlacedSymbol::exclude_from_sim`].
const LEGACY_SIM_ENABLE_V7: &str = "Sim.Enable";
const LEGACY_SIM_ENABLE: &str = "Spice_Netlist_Enabled";

/// How a symbol is mirrored, after rotation.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Mirror {
    /// Not mirrored.
    #[default]
    None,

    /// Mirrored about the X axis (flipped vertically). `(mirror x)`.
    X,

    /// Mirrored about the Y axis (flipped horizontally). `(mirror y)`.
    Y,
}

/// How a symbol participates in passing nets through (for net ties and similar).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Passthrough {
    /// The default (not written).
    #[default]
    Default,

    /// `(passthrough block)`.
    Block,

    /// `(passthrough force)`.
    Force,
}

/// A pin of a placed symbol: its UUID and any alternate function selected for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolPin {
    /// The pin number in the library symbol.
    pub number: String,

    /// The pin's UUID.
    pub uuid: Uuid,

    /// The selected alternate function, if any.
    pub alternate: Option<String>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// One use of a symbol in the hierarchy: `(path "/root/sheet" (reference "R1") (unit 1) ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolInstance {
    /// The path of sheets leading to this use.
    pub path: InstancePath,

    /// The reference designator in this use.
    pub reference: String,

    /// The unit used.
    pub unit: i32,

    /// Variants, by name.
    pub variants: BTreeMap<String, Variant>,
}

/// A symbol placed on a sheet:
///
/// ```text
/// (symbol (lib_id "Device:R") (at 100 50 0) (unit 1) ... (uuid "...")
///     (property "Reference" "R1" ...) ... (pin "1" (uuid "...")) (instances ...))
/// ```
///
/// Values derived from the project hierarchy (the `Reference` text, the unit, and which
/// instances are kept) are stored as written; KiCad recomputes them when it saves a project.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedSymbol {
    /// The name of the symbol definition in the schematic's `lib_symbols`, when it differs from
    /// [`lib_id`](Self::lib_id). `(lib_name ...)`.
    pub lib_name: Option<String>,

    /// The library identifier, such as `Device:R`.
    pub lib_id: String,

    /// The position.
    pub position: Point,

    /// The rotation: 0, 90, 180, or 270 degrees.
    pub rotation: i32,

    /// The mirroring.
    pub mirror: Mirror,

    /// The unit shown.
    pub unit: i32,

    /// The body style shown.
    pub body_style: i32,

    /// Excluded from simulation.
    pub exclude_from_sim: bool,

    /// Included in the bill of materials.
    pub in_bom: bool,

    /// Placed on the board.
    pub on_board: bool,

    /// Included in position files.
    pub in_pos_files: bool,

    /// Do not populate.
    pub dnp: bool,

    /// The pin map choice.
    pub pin_map_override: PinMapOverride,

    /// Net pass-through behavior.
    pub passthrough: Passthrough,

    /// Locked against editing.
    pub locked: bool,

    /// Whether the fields were placed automatically.
    pub fields_autoplaced: bool,

    /// The symbol's UUID.
    pub uuid: Uuid,

    /// The fields: the [mandatory ones](SYMBOL_FIELDS) first, then user fields.
    pub properties: Vec<Property>,

    /// Per-pin data.
    pub pins: Vec<SymbolPin>,

    /// Uses of this symbol in the hierarchy, by project.
    pub instances: Vec<ProjectInstances<SymbolInstance>>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl PlacedSymbol {
    /// Creates a placed symbol of `lib_id` with KiCad's defaults and empty mandatory fields.
    pub fn new(lib_id: impl Into<String>) -> Self {
        Self {
            lib_name: None,
            lib_id: lib_id.into(),
            position: Point::ORIGIN,
            rotation: 0,
            mirror: Mirror::None,
            unit: 1,
            body_style: 1,
            exclude_from_sim: false,
            in_bom: true,
            on_board: true,
            in_pos_files: true,
            dnp: false,
            pin_map_override: PinMapOverride::default(),
            passthrough: Passthrough::Default,
            locked: false,
            fields_autoplaced: false,
            uuid: Uuid::NIL,
            properties: SYMBOL_FIELDS.iter().map(|name| Property::new(*name, "")).collect(),
            pins: Vec::new(),
            instances: Vec::new(),
            custom_properties: CustomProperties::default(),
        }
    }

    /// Where the symbol is, and how it is turned: by its [rotation](Self::rotation), and then
    /// mirrored.
    pub fn placement(&self) -> Placement {
        let [x1, y1, x2, y2] = match self.rotation.rem_euclid(360) {
            90 => [0, 1, -1, 0],
            180 => [-1, 0, 0, -1],
            270 => [0, -1, 1, 0],
            _ => [1, 0, 0, 1],
        };
        let matrix = match self.mirror {
            Mirror::None => [x1, y1, x2, y2],
            Mirror::X => [x1, y1, -x2, -y2],
            Mirror::Y => [-x1, -y1, x2, y2],
        };
        Placement { matrix, origin: self.position }
    }

    /// The first field named `name`.
    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.name == name)
    }

    /// The first field named `name`, mutably.
    pub fn property_mut(&mut self, name: &str) -> Option<&mut Property> {
        self.properties.iter_mut().find(|p| p.name == name)
    }

    /// The `Reference` field's text.
    pub fn reference(&self) -> Option<&str> {
        self.property("Reference").map(|p| p.value.as_str())
    }

    /// The `Value` field's text.
    pub fn value(&self) -> Option<&str> {
        self.property("Value").map(|p| p.value.as_str())
    }

    fn variant_base(&self) -> VariantBase {
        VariantBase {
            dnp: self.dnp,
            exclude_from_sim: self.exclude_from_sim,
            in_bom: self.in_bom,
            on_board: self.on_board,
            in_pos_files: self.in_pos_files,
        }
    }

    /// Adds a field as KiCad's `parseSchematicSymbol` does: a mandatory field (matched without
    /// regard to case) replaces the existing one, unless that name was already read, in which
    /// case it becomes a user field; a user field with a taken name is renamed `name_1` through
    /// `name_9`, or dropped.
    fn add_field(&mut self, mut property: Property, mandatory_read: &mut [bool; 5]) {
        if let Some(index) =
            SYMBOL_FIELDS.iter().position(|n| n.eq_ignore_ascii_case(&property.name))
            && !mandatory_read[index]
        {
            mandatory_read[index] = true;
            property.name = SYMBOL_FIELDS[index].to_owned();
            self.properties[index] = property;
            return;
        }

        if self.properties.iter().any(|p| p.name == property.name) {
            let base = property.name.clone();

            match (1..=9)
                .map(|n| format!("{base}_{n}"))
                .find(|name| !self.properties.iter().any(|p| &p.name == name))
            {
                Some(name) => property.name = name,
                None => return,
            }
        }

        self.properties.push(property);
    }

    fn set_field_text(&mut self, index: usize, mut text: String, ctx: &Context) {
        if ctx.is_before(TILDE_NOT_EMPTY_VERSION) && text == "~" {
            text.clear();
        }

        self.properties[index].value = text;
    }
}

/// Reads `(symbol ...)` on a sheet as KiCad's `parseSchematicSymbol` does.
impl FromSexpr for PlacedSymbol {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "symbol")?;
        let mut symbol = Self::new("");
        let mut mandatory_read = [false; 5];

        let mut instances = Vec::new();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "lib_name" => {
                    symbol.lib_name = Some(child.single::<String>(ctx)?.replace("{slash}", "/"))
                }
                "lib_id" => symbol.lib_id = child.single::<String>(ctx)?.replace("{slash}", "/"),

                "at" => {
                    symbol.position = Point::decode_from(&mut child, ctx)?;
                    let angle_value = child.peek().unwrap_or(child.value());
                    let angle = child.next::<f64>(ctx)?.trunc() as i64;

                    if !matches!(angle, 0 | 90 | 180 | 270) {
                        return Err(DecodeError::expected("0, 90, 180, or 270", angle_value));
                    }

                    symbol.rotation = angle as i32;
                    child.finish()?;
                }

                "mirror" => {
                    let axis_value = child.peek().unwrap_or(child.value());
                    symbol.mirror = match child.single::<String>(ctx)?.as_str() {
                        "x" => Mirror::X,
                        "y" => Mirror::Y,
                        _ => return Err(DecodeError::expected("x or y", axis_value)),
                    };
                }

                "unit" => symbol.unit = child.single(ctx)?,
                "body_style" | "convert" => symbol.body_style = child.single(ctx)?,
                "exclude_from_sim" => symbol.exclude_from_sim = child.single(ctx)?,
                "in_bom" => symbol.in_bom = child.single(ctx)?,
                "on_board" => symbol.on_board = child.single(ctx)?,
                "in_pos_files" => symbol.in_pos_files = child.single(ctx)?,
                "dnp" => symbol.dnp = child.single(ctx)?,
                "pin_map_override" => symbol.pin_map_override = child.decode(ctx)?,
                "locked" => symbol.locked = child.single(ctx)?,

                "passthrough" => {
                    let mode_value = child.peek().unwrap_or(child.value());
                    symbol.passthrough =
                        match child.single::<String>(ctx)?.to_ascii_lowercase().as_str() {
                            "default" => Passthrough::Default,
                            "block" => Passthrough::Block,
                            "force" => Passthrough::Force,
                            _ => {
                                return Err(DecodeError::expected(
                                    "default, block or force",
                                    mode_value,
                                ));
                            }
                        };
                }

                "fields_autoplaced" => {
                    symbol.fields_autoplaced |= Entry::List(child).bool_or(true, ctx)?;
                }

                "uuid" => symbol.uuid = child.single(ctx)?,

                // Legacy instance data from KiCad 6 development.
                "default_instance" => {
                    for part in child.children() {
                        let part = part?;

                        match part.head() {
                            "reference" => {
                                part.single::<String>(ctx)?;
                            }
                            "unit" => {
                                part.single::<i32>(ctx)?;
                            }
                            "value" => symbol.set_field_text(1, part.single(ctx)?, ctx),
                            "footprint" => symbol.set_field_text(2, part.single(ctx)?, ctx),
                            _ => return Err(part.unexpected()),
                        }
                    }
                }

                // Read after the rest, below.
                "instances" => instances.push(child),

                "property" => {
                    let property: Property = child.decode(ctx)?;

                    // Legacy simulation switches become the symbol's exclusion flag.
                    if property.name == LEGACY_SIM_ENABLE_V7 {
                        symbol.exclude_from_sim = property.value == "0";
                    } else if property.name == LEGACY_SIM_ENABLE {
                        symbol.exclude_from_sim = property.value == "N";
                    } else {
                        symbol.add_field(property, &mut mandatory_read);
                    }
                }

                "pin" => {
                    let mut pin = SymbolPin { number: child.next(ctx)?, ..SymbolPin::default() };

                    for part in child.children() {
                        let part = part?;

                        match part.head() {
                            "alternate" => pin.alternate = Some(part.single(ctx)?),
                            "uuid" => pin.uuid = part.single(ctx)?,
                            "custom_property" => pin.custom_properties.decode_entry(part, ctx)?,
                            _ => return Err(part.unexpected()),
                        }
                    }

                    symbol.pins.push(pin);
                }

                "custom_property" => symbol.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // Instances are read last, so that their variants are compared with the item's final
        // attributes wherever the list is.
        for child in instances {
            let base = symbol.variant_base();
            let mut legacy_text = Vec::new();

            let projects = decode_projects(child, ctx, |mut path| {
                let mut instance =
                    SymbolInstance { path: path.next(ctx)?, unit: 1, ..SymbolInstance::default() };

                for part in path.children() {
                    let part = part?;

                    match part.head() {
                        "reference" => instance.reference = part.single(ctx)?,
                        "unit" => instance.unit = part.single(ctx)?,

                        // Older files repeated the value and footprint per instance;
                        // KiCad applies them to the symbol's fields.
                        "value" => legacy_text.push((1, part.single(ctx)?)),
                        "footprint" => legacy_text.push((2, part.single(ctx)?)),

                        "variant" => {
                            let (name, variant) =
                                Variant::decode(part, base, VariantOwner::Symbol, ctx)?;
                            instance.variants.insert(name, variant);
                        }

                        _ => return Err(part.unexpected()),
                    }
                }

                Ok(Some(instance))
            })?;

            for (index, text) in legacy_text {
                symbol.set_field_text(index, text, ctx);
            }

            symbol.instances.extend(projects);
        }

        // KiCad keeps the library name only when it differs from the library identifier.
        if symbol.lib_name.as_deref().is_some_and(|name| name.is_empty() || name == symbol.lib_id) {
            symbol.lib_name = None;
        }

        Ok(symbol)
    }
}

/// Writes `(symbol ...)` as KiCad's `saveSymbol` does.
impl ToSexpr for PlacedSymbol {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        // What reading accepts, so that the symbol can be read back.
        if !matches!(self.rotation, 0 | 90 | 180 | 270) {
            return Err(EncodeError::Invalid(format!(
                "symbol rotation {} is not 0, 90, 180, or 270",
                self.rotation
            )));
        }

        let mut list = List::named("symbol")?;

        if let Some(lib_name) = &self.lib_name {
            list.push(pair("lib_name", lib_name, ctx)?);
        }

        list.push(pair("lib_id", &self.lib_id, ctx)?);

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        at.push(Atom::from(self.rotation));
        list.push(at);

        match self.mirror {
            Mirror::X => list.push(List::named("mirror")?.with(Atom::symbol("x")?)),
            Mirror::Y => list.push(List::named("mirror")?.with(Atom::symbol("y")?)),
            Mirror::None => {}
        }

        list.push(pair("unit", &self.unit, ctx)?);
        list.push(pair("body_style", &self.body_style, ctx)?);
        list.push(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?);
        list.push(pair("in_bom", &self.in_bom, ctx)?);
        list.push(pair("on_board", &self.on_board, ctx)?);
        list.push(pair("in_pos_files", &self.in_pos_files, ctx)?);
        list.push(pair("dnp", &self.dnp, ctx)?);
        self.pin_map_override.encode_into(&mut list, ctx)?;

        match self.passthrough {
            Passthrough::Block => {
                list.push(List::named("passthrough")?.with(Atom::symbol("block")?))
            }
            Passthrough::Force => {
                list.push(List::named("passthrough")?.with(Atom::symbol("force")?))
            }
            Passthrough::Default => {}
        }

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        if self.fields_autoplaced {
            list.push(pair("fields_autoplaced", &true, ctx)?);
        }

        list.push(pair("uuid", &self.uuid, ctx)?);

        for property in &self.properties {
            list.push(property.to_sexpr(ctx)?);
        }

        for pin in &self.pins {
            let mut pin_list = List::named("pin")?
                .with(pin.number.to_sexpr(ctx)?)
                .with(pair("uuid", &pin.uuid, ctx)?);
            pin.custom_properties.encode_into(&mut pin_list, ctx)?;

            if let Some(alternate) = pin.alternate.as_deref().filter(|alt| !alt.is_empty()) {
                pin_list.push(pair("alternate", alternate, ctx)?);
            }

            list.push(pin_list);
        }

        let base = self.variant_base();
        encode_projects(&mut list, &self.instances, ctx, |instance| {
            let mut path = List::named("path")?
                .with(instance.path.to_sexpr(ctx)?)
                .with(pair("reference", &instance.reference, ctx)?)
                .with(pair("unit", &instance.unit, ctx)?);
            encode_variants(&mut path, &instance.variants, base, VariantOwner::Symbol, ctx)?;
            Ok(Some(path))
        })?;

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// A pin of a symbol's definition, with what is recorded for it where the symbol is placed.
#[derive(Clone, Copy, Debug)]
pub struct PlacedPin<'a> {
    /// The part of the definition that the pin is in.
    pub part: &'a Unit,

    /// The pin in the definition.
    pub pin: &'a Pin,

    /// The pin's UUID. If it is not recorded, this is made up, and always the same.
    pub uuid: Uuid,

    /// The selected alternate function, if any.
    pub alternate: Option<&'a str>,
}

impl PlacedPin<'_> {
    /// The alternate function in use, if one is selected that the pin has.
    pub fn function(&self) -> Option<&PinAlternate> {
        self.pin.alternates.get(self.alternate?)
    }
}

impl PlacedSymbol {
    /// The pins of this symbol's definition, of all units in the body style in use, in the order of
    /// the definition.
    ///
    /// What is recorded for pins only has their number. Several can have the same, and are recorded
    /// in this order. If only some of those are, the first records are for pins of the symbol's
    /// [`unit`](Self::unit). That some uses of its sheet can have another unit does not matter: a
    /// pin has the same UUID in all of them.
    ///
    /// All pins with a number have the alternate function that is selected for one of them.
    pub fn placed_pins<'a>(&'a self, definition: &'a Symbol) -> Vec<PlacedPin<'a>> {
        let mut records: HashMap<&str, VecDeque<Uuid>> = HashMap::new();
        // The same as `alternate_of` gives, without searching for each of what can be many pins.
        let mut alternates: HashMap<&str, &str> = HashMap::new();
        for pin in &self.pins {
            records.entry(&pin.number).or_default().push_back(pin.uuid);
            if let Some(name) = pin.alternate.as_deref().filter(|name| !name.is_empty()) {
                alternates.insert(&pin.number, name);
            }
        }

        let unit = u32::try_from(self.unit).unwrap_or(0);
        let body_style = u32::try_from(self.body_style).unwrap_or(0);
        let parts = definition.units.iter().filter(|part| part.is_part_of(0, body_style));
        let pins: Vec<(&Unit, &Pin)> = parts
            .flat_map(|part| part.items.iter().filter_map(move |i| Some((part, i.as_pin()?))))
            .collect();

        let mut unrecorded: HashMap<&str, usize> = HashMap::new();
        for (_, pin) in &pins {
            *unrecorded.entry(&pin.number).or_default() += 1;
        }
        unrecorded.retain(|number, count| {
            *count = count.saturating_sub(records.get(number).map_or(0, VecDeque::len));
            *count > 0
        });

        // Where there are enough records, the order is that of the definition.
        let is_in_use = |part: &Unit| part.is_part_of(unit, body_style);
        let mut uuids = vec![None; pins.len()];
        for in_use in [true, false] {
            for (uuid, (part, pin)) in uuids.iter_mut().zip(&pins) {
                let number = pin.number.as_str();
                let comes_now = !unrecorded.contains_key(number) || is_in_use(part) == in_use;
                if uuid.is_none() && comes_now {
                    *uuid = records.get_mut(number).and_then(VecDeque::pop_front);
                }
            }
        }

        let mut seen: HashMap<&str, u32> = HashMap::new();
        pins.into_iter()
            .zip(uuids)
            .map(|((part, pin), uuid)| {
                let count = seen.entry(&pin.number).or_default();
                *count += 1;
                let uuid = uuid.filter(|uuid| !uuid.is_nil()).unwrap_or_else(|| {
                    self.uuid.derive(pin.number.bytes().chain([0]).chain(count.to_be_bytes()))
                });
                let alternate = alternates.get(pin.number.as_str()).copied();
                PlacedPin { part, pin, uuid, alternate }
            })
            .collect()
    }

    /// The name of the alternate function selected for the pins with a number, if any. KiCad uses
    /// the last one recorded.
    pub fn alternate_of(&self, number: &str) -> Option<&str> {
        let pins = self.pins.iter().rev().filter(|pin| pin.number == number);
        pins.filter_map(|pin| pin.alternate.as_deref()).find(|name| !name.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_sexpr::{FileFormat, parse},
        kanga_kicad_symbol::DrawItem,
    };

    const CTX: Context =
        Context::for_format(FileFormat::Schematic, kanga_kicad_common::SCHEMATIC_VERSION);

    const SRC: &str = r#"(symbol (lib_id "Device:R") (at 100.33 50.8 90) (mirror y) (unit 1) (body_style 1)
        (exclude_from_sim no) (in_bom yes) (on_board yes) (in_pos_files yes) (dnp no) (fields_autoplaced yes)
        (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e")
        (property "Reference" "R1" (at 0 0 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))
        (property "Value" "10k" (at 0 0 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))
        (property "Footprint" "" (at 0 0 0) (hide yes) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))
        (property "Datasheet" "" (at 0 0 0) (hide yes) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))
        (property "Description" "" (at 0 0 0) (hide yes) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27))))
        (pin "1" (uuid "00000000-0000-0000-0000-000000000001"))
        (pin "2" (uuid "00000000-0000-0000-0000-000000000002") (alternate "ALT"))
        (instances (project "demo" (path "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e" (reference "R1") (unit 1)
            (variant (name "Lite") (dnp yes))))))"#;

    #[test]
    fn round_trip() {
        let value = parse(SRC).unwrap();
        let symbol = PlacedSymbol::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(symbol.lib_id, "Device:R");
        assert_eq!((symbol.rotation, symbol.mirror), (90, Mirror::Y));
        assert_eq!(symbol.reference(), Some("R1"));
        assert_eq!(symbol.pins[1].alternate.as_deref(), Some("ALT"));
        assert!(symbol.instances[0].paths[0].variants["Lite"].dnp);
        assert_eq!(symbol.to_sexpr(&CTX).unwrap(), value);
    }

    #[test]
    fn placed_pins() {
        let mut definition = Symbol::new("Device:R");
        for (unit, numbers) in [(1, ["1", "2"]), (2, ["1", "3"])] {
            let mut part = Unit::new(unit, 0);
            part.items.extend(numbers.map(|number| DrawItem::Pin(Pin::new("", number))));
            definition.units.push(part);
        }

        let symbol = PlacedSymbol::from_sexpr(&parse(SRC).unwrap(), &CTX).unwrap();
        let pins = symbol.placed_pins(&definition);
        let of = |index: usize| (pins[index].part.unit, pins[index].pin.number.as_str());
        assert_eq!([of(0), of(1), of(2), of(3)], [(1, "1"), (1, "2"), (2, "1"), (2, "3")]);
        assert_eq!([pins[0].uuid, pins[1].uuid], [symbol.pins[0].uuid, symbol.pins[1].uuid]);
        assert_eq!([pins[0].alternate, pins[1].alternate], [None, Some("ALT")]);

        // Those that are not recorded always get the same UUID, but each their own.
        assert!(pins[2].uuid != pins[0].uuid && pins[2].uuid != pins[3].uuid);
        assert_eq!(pins[2].uuid.0[6] >> 4, 8);
        assert_eq!(symbol.placed_pins(&definition)[2].uuid, pins[2].uuid);
    }

    #[test]
    fn pins_with_the_same_number() {
        let mut definition = Symbol::new("Device:R");
        for unit in [1, 2] {
            let mut part = Unit::new(unit, 0);
            part.items.push(DrawItem::Pin(Pin::new("", "2")));
            definition.units.push(part);
        }

        // Only one is recorded, so it is the one of the unit in use.
        let mut symbol = PlacedSymbol::from_sexpr(&parse(SRC).unwrap(), &CTX).unwrap();
        let recorded = symbol.pins[1].uuid;
        let found = |symbol: &PlacedSymbol| -> Vec<(Uuid, Option<String>)> {
            let pins = symbol.placed_pins(&definition);
            pins.iter().map(|pin| (pin.uuid, pin.alternate.map(str::to_owned))).collect()
        };
        for (unit, index) in [(1, 0), (2, 1)] {
            symbol.unit = unit;
            let pins = found(&symbol);
            assert_eq!(pins[index].0, recorded);
            assert_ne!(pins[1 - index].0, recorded);
            assert!(pins.iter().all(|(_, alternate)| alternate.as_deref() == Some("ALT")));
        }

        // With one for each, they are in the order of the definition.
        let other = SymbolPin { uuid: symbol.pins[0].uuid, ..symbol.pins[1].clone() };
        symbol.pins.push(other);
        let uuids: Vec<Uuid> = found(&symbol).into_iter().map(|(uuid, _)| uuid).collect();
        assert_eq!(uuids, [recorded, symbol.pins[0].uuid]);

        // The last alternate function counts.
        symbol.pins[2].alternate = Some("OTHER".to_owned());
        assert_eq!(symbol.alternate_of("2"), Some("OTHER"));
        assert!(found(&symbol).iter().all(|(_, name)| name.as_deref() == Some("OTHER")));
    }

    #[test]
    fn unreadable_rotations_are_not_written() {
        let mut symbol = PlacedSymbol::from_sexpr(&parse(SRC).unwrap(), &CTX).unwrap();
        symbol.rotation = 45;
        assert!(matches!(symbol.to_sexpr(&CTX), Err(EncodeError::Invalid(_))));
    }

    #[test]
    fn variants_compare_with_final_attributes() {
        // Instances before `(dnp yes)`: the variant, which sets only a field, inherits it.
        let src = r#"(symbol (lib_id "Device:R") (at 0 0 0) (unit 1)
            (instances (project "demo" (path "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e" (reference "R1")
                (unit 1) (variant (name "Lite") (field (name "Value") (value "1k"))))))
            (dnp yes) (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7f")
            (property "Reference" "R1" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Value" "10k" (at 0 0 0) (effects (font (size 1.27 1.27)))))"#;
        let symbol = PlacedSymbol::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert!(symbol.instances[0].paths[0].variants["Lite"].dnp);

        let written = symbol.to_sexpr(&CTX).unwrap().to_string();
        let variant = &written[written.find("(variant").unwrap()..];
        assert!(!variant.contains("(dnp"), "{variant}");
    }

    #[test]
    fn legacy_forms() {
        let old = Context::for_format(FileFormat::Schematic, 20221126);
        let src = r#"(symbol (lib_id "Device:R") (at 0 0 0) (convert 2) (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e")
            (property "reference" "R5" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Sim.Enable" "0" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "MPN" "a" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "MPN" "b" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (instances (project "p" (path "/" (reference "R5") (unit 1) (value "4k7") (footprint "~")))))"#;
        let symbol = PlacedSymbol::from_sexpr(&parse(src).unwrap(), &old).unwrap();

        let names: Vec<_> = symbol.properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["Reference", "Value", "Footprint", "Datasheet", "Description", "MPN", "MPN_1"]
        );
        assert_eq!(symbol.reference(), Some("R5"));
        assert_eq!(symbol.value(), Some("4k7"));
        assert_eq!(symbol.property("Footprint").unwrap().value, "");
        assert!(symbol.exclude_from_sim);
        assert_eq!(symbol.body_style, 2);
    }

    #[test]
    fn errors() {
        let bad = |src: &str| PlacedSymbol::from_sexpr(&parse(src).unwrap(), &CTX).is_err();
        assert!(bad("(symbol (at 0 0 45))"));
        assert!(bad("(symbol (mirror z))"));
        assert!(bad("(symbol (passthrough sideways))"));
        assert!(bad("(symbol (pin \"1\" (net \"x\")))"));
        assert!(bad("(symbol (wire))"));
    }
}
