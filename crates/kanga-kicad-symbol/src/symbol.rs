//! Symbols and their units.

use {
    crate::{
        DrawItem,
        escape::{escape_filter, unescape},
    },
    kanga_kicad_common::{EmbeddedFiles, FieldNames, Property, SchCoord},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FileFormat, FromSexpr, List,
        ListDecoder, ToSexpr, Value, pair, shorten,
    },
    std::{
        borrow::Cow,
        collections::{BTreeSet, HashMap, hash_map},
    },
};

/// Before this version, a symbol's body styles were not declared; De Morgan was inferred from
/// its drawings.
const DECLARED_BODY_STYLES_VERSION: u32 = 20250827;

/// The names of the fields every symbol has, in the order KiCad writes them.
pub const MANDATORY_FIELDS: [&str; 5] =
    ["Reference", "Value", "Footprint", "Datasheet", "Description"];

/// Whether each mandatory field is visible when KiCad creates it.
const MANDATORY_FIELD_VISIBLE: [bool; 5] = [true, true, false, false, false];

/// Which kind of power symbol a symbol is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Power {
    /// A global power net, such as `GND`. `(power global)`, or the legacy `(power)`.
    Global,

    /// A power net local to its sheet. `(power local)`.
    Local,
}

/// The body styles (alternate drawings) a symbol has.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum BodyStyles {
    /// A single body style (not written).
    #[default]
    Single,

    /// The standard body style and its De Morgan equivalent. `(body_styles demorgan)`.
    DeMorgan,

    /// Named body styles. `(body_styles "A" "B")`. With fewer than two names, there is only one
    /// body style and nothing is written.
    Named(Vec<String>),
}

impl BodyStyles {
    /// The number of body styles.
    pub fn count(&self) -> u32 {
        match self {
            Self::Single => 1,
            Self::DeMorgan => 2,
            Self::Named(names) => u32::try_from(names.len()).unwrap_or(u32::MAX).max(1),
        }
    }
}

/// A footprint associated with a symbol, optionally with a named pin map:
/// `(footprint "Package_SO:SOIC-8" (map "STD-8"))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct AssociatedFootprint {
    /// The footprint's library identifier.
    pub footprint: String,

    /// The name of the pin map to use with it; empty for none.
    pub map: String,
}

/// A named mapping from pin numbers to footprint pad numbers.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct PinMap {
    /// The map's name.
    pub name: String,

    /// `(pin number, pad number)` pairs, in order. Each pin number appears once.
    pub entries: Vec<(String, String)>,
}

impl PinMap {
    /// Sets the pad for `pin`, replacing an existing entry in place, as KiCad does.
    pub fn set_entry(&mut self, pin: String, pad: String) {
        match self.entries.iter_mut().find(|(p, _)| *p == pin) {
            Some(entry) => entry.1 = pad,
            None => self.entries.push((pin, pad)),
        }
    }
}

/// The drawing of one unit in one body style: `(symbol "R_1_1" ...)`.
///
/// Unit 0 and body style 0 mean "common to all units" and "common to all body styles".
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    /// The unit number.
    pub unit: u32,

    /// The body style number.
    pub body_style: u32,

    /// The unit's display name, if it has one. `(unit_name "A")`.
    pub display_name: Option<String>,

    /// The graphics and pins, in order.
    pub items: Vec<DrawItem>,
}

impl Unit {
    /// Creates an empty unit.
    pub fn new(unit: u32, body_style: u32) -> Self {
        Self { unit, body_style, display_name: None, items: Vec::new() }
    }

    /// Whether this is drawn for a unit in a body style, of which 0 stands for all.
    pub fn is_part_of(&self, unit: u32, body_style: u32) -> bool {
        let matches = |own: u32, wanted: u32| own == 0 || wanted == 0 || own == wanted;
        matches(self.unit, unit) && matches(self.body_style, body_style)
    }
}

/// A symbol definition, as found in a symbol library or the `(lib_symbols ...)` section of a
/// schematic.
///
/// Items are kept in the order they were read. KiCad sorts fields and drawing items when it
/// saves, so a file saved by KiCad is reproduced exactly, but edited symbols may be reordered the
/// next time KiCad saves them.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    /// The symbol's name. In a schematic's `lib_symbols`, this includes the library nickname, as
    /// in `Device:R`.
    pub name: String,

    /// For a derived symbol, the name of the symbol it extends. Derived symbols only override
    /// fields; their graphics and settings come from the parent.
    pub extends: Option<String>,

    /// Whether this is a power symbol.
    pub power: Option<Power>,

    /// The body styles.
    pub body_styles: BodyStyles,

    /// Whether pin numbers are shown. `(pin_numbers (hide yes))` when not.
    pub show_pin_numbers: bool,

    /// Whether pin names are shown.
    pub show_pin_names: bool,

    /// How far pin names are drawn inside the body; zero draws them outside, above the pin.
    pub pin_name_offset: SchCoord,

    /// Whether the symbol is excluded from simulation.
    pub exclude_from_sim: bool,

    /// Whether the symbol appears in the bill of materials.
    pub in_bom: bool,

    /// Whether the symbol is placed on the board.
    pub on_board: bool,

    /// Whether the symbol appears in position files.
    pub in_pos_files: bool,

    /// Whether pins sharing a number are connected as jumpers.
    pub duplicate_pin_numbers_are_jumpers: bool,

    /// Groups of pins that are internally connected, by name.
    pub jumper_pin_groups: Vec<BTreeSet<String>>,

    /// The fields: the [mandatory ones](MANDATORY_FIELDS) first, then user fields.
    pub properties: Vec<Property>,

    /// Whether units must be used together (not interchangeable). Written as a `ki_locked`
    /// property.
    pub locked_units: bool,

    /// Search keywords, separated by spaces. Written as a `ki_keywords` property.
    pub keywords: String,

    /// Footprint name patterns, such as `SOIC*`. Written as a `ki_fp_filters` property.
    pub footprint_filters: Vec<String>,

    /// Footprints this symbol is designed for.
    pub associated_footprints: Vec<AssociatedFootprint>,

    /// Pin-to-pad maps.
    pub pin_maps: Vec<PinMap>,

    /// The drawings, by unit and body style.
    pub units: Vec<Unit>,

    /// Whether fonts used by the symbol are embedded in it.
    pub embedded_fonts: bool,

    /// Embedded files: `(embedded_files ...)`, written when there are any.
    pub embedded_files: EmbeddedFiles,
}

impl Symbol {
    /// The default pin name offset, 20 mils.
    pub const DEFAULT_PIN_NAME_OFFSET: SchCoord = SchCoord::from_mils(20);

    /// Creates a symbol with KiCad's defaults and its mandatory fields, all empty.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            extends: None,
            power: None,
            body_styles: BodyStyles::Single,
            show_pin_numbers: true,
            show_pin_names: true,
            pin_name_offset: Self::DEFAULT_PIN_NAME_OFFSET,
            exclude_from_sim: false,
            in_bom: true,
            on_board: true,
            in_pos_files: true,
            duplicate_pin_numbers_are_jumpers: false,
            jumper_pin_groups: Vec::new(),
            properties: (0..MANDATORY_FIELDS.len()).map(mandatory_field).collect(),
            locked_units: false,
            keywords: String::new(),
            footprint_filters: Vec::new(),
            associated_footprints: Vec::new(),
            pin_maps: Vec::new(),
            units: Vec::new(),
            embedded_fonts: false,
            embedded_files: EmbeddedFiles::default(),
        }
    }

    /// The name without any library nickname: `R` for `Device:R`. Units are named after this.
    pub fn item_name(&self) -> &str {
        item_name(&self.name)
    }

    /// The first property named `name`.
    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|p| p.name == name)
    }

    /// The first property named `name`, mutably.
    pub fn property_mut(&mut self, name: &str) -> Option<&mut Property> {
        self.properties.iter_mut().find(|p| p.name == name)
    }

    /// The `Reference` field's text, such as `R` or `U`.
    pub fn reference(&self) -> Option<&str> {
        self.property("Reference").map(|p| p.value.as_str())
    }

    /// The `Value` field's text.
    pub fn value(&self) -> Option<&str> {
        self.property("Value").map(|p| p.value.as_str())
    }

    /// The `Description` field's text.
    pub fn description(&self) -> Option<&str> {
        self.property("Description").map(|p| p.value.as_str())
    }

    /// The unit with this unit number and body style.
    pub fn unit(&self, unit: u32, body_style: u32) -> Option<&Unit> {
        self.units.iter().find(|u| u.unit == unit && u.body_style == body_style)
    }

    /// All pins in all units.
    pub fn pins(&self) -> impl Iterator<Item = &crate::Pin> {
        self.units.iter().flat_map(|u| &u.items).filter_map(DrawItem::as_pin)
    }

    /// The number of units: the highest unit number, at least 1.
    pub fn unit_count(&self) -> u32 {
        self.units.iter().map(|u| u.unit).max().unwrap_or(0).max(1)
    }

    /// The name of a unit, which follows the reference in `U1A`: its display name if it has one,
    /// and otherwise its letters: `A` to `Z`, then `AA`, `AB`, and so on.
    pub fn unit_name(&self, unit: u32) -> Cow<'_, str> {
        // KiCad keeps one name per unit, so a later body style's name replaces an earlier one's.
        let mut units = self.units.iter().rev().filter(|u| u.unit == unit);
        let name = units.find_map(|u| u.display_name.as_deref());
        name.map_or_else(|| unit_letters(unit).into(), Cow::from)
    }
}

/// A unit's letters (KiCad's `LetterSubReference` from `A`).
fn unit_letters(unit: u32) -> String {
    let mut unit = unit.max(1);
    let mut letters = Vec::new();

    while unit > 0 {
        let index = (unit - 1) % 26;
        letters.push(char::from(b'A' + index as u8));
        unit = (unit - index) / 26;
    }

    letters.iter().rev().collect()
}

fn item_name(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, item)| item)
}

fn mandatory_field(index: usize) -> Property {
    let mut property = Property::new(MANDATORY_FIELDS[index], "");
    property.hidden = !MANDATORY_FIELD_VISIBLE[index];
    property
}

/// KiCad escaped `/` in older symbol names.
fn unescape_slash(name: String) -> String {
    if name.contains("{slash}") { name.replace("{slash}", "/") } else { name }
}

/// Reads `(symbol ...)` as KiCad's `parseLibSymbol` does.
impl FromSexpr for Symbol {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let ctx = &ctx.with_format(FileFormat::SymbolLibrary);
        let mut d = ListDecoder::new(value, "symbol")?;
        let mut symbol = Self::new(unescape_slash(d.next(ctx)?));
        let mut fields = FieldCollector::new();
        let mut first_unit = None;

        for child in d.children() {
            let child = child?;

            match child.head() {
                "power" => symbol.power = Some(decode_power(child)?),
                "body_styles" => symbol.body_styles = decode_body_styles(child)?,
                "pin_names" => decode_pin_names(&mut symbol, child, ctx)?,
                "pin_numbers" => decode_pin_numbers(&mut symbol, child, ctx)?,
                "associated_footprints" => {
                    symbol.associated_footprints = decode_footprints(child, ctx)?
                }
                "pin_maps" => symbol.pin_maps = decode_pin_maps(child, ctx)?,
                "exclude_from_sim" => symbol.exclude_from_sim = child.single(ctx)?,
                "in_bom" => symbol.in_bom = child.single(ctx)?,
                "on_board" => symbol.on_board = child.single(ctx)?,
                "in_pos_files" => symbol.in_pos_files = child.single(ctx)?,
                "duplicate_pin_numbers_are_jumpers" => {
                    symbol.duplicate_pin_numbers_are_jumpers = child.single(ctx)?;
                }
                "jumper_pin_groups" => symbol.jumper_pin_groups = decode_jumper_groups(child)?,
                "property" => fields.add(child.decode(ctx)?),
                "extends" => symbol.extends = Some(unescape_slash(child.single(ctx)?)),
                "symbol" => symbol.units.push(decode_unit(child, &symbol.name, ctx)?),
                "embedded_fonts" => symbol.embedded_fonts = child.single(ctx)?,
                "embedded_files" => {
                    symbol.embedded_files = EmbeddedFiles::from_sexpr(child.value(), ctx)?
                }

                // Items outside a unit belong to unit 1, body style 1.
                head if DrawItem::HEADS.contains(&head) => {
                    let item = child.decode(ctx)?;

                    // Units are only ever added at the end, so the first one stays the first.
                    let is_first = |u: &Unit| u.unit == 1 && u.body_style == 1;
                    let index = first_unit
                        .or_else(|| symbol.units.iter().position(is_first))
                        .unwrap_or_else(|| {
                            symbol.units.push(Unit::new(1, 1));
                            symbol.units.len() - 1
                        });

                    first_unit = Some(index);
                    symbol.units[index].items.push(item);
                }

                _ => return Err(child.unexpected()),
            }
        }

        fields.finish(&mut symbol);

        // Older files did not declare De Morgan body styles; KiCad infers them from drawings.
        if ctx.is_before(DECLARED_BODY_STYLES_VERSION)
            && symbol.body_styles.count() == 1
            && symbol.units.iter().any(|u| u.body_style > 1 && !u.items.is_empty())
        {
            symbol.body_styles = BodyStyles::DeMorgan;
        }

        // The declared body styles win over drawings for others, which KiCad discards.
        let count = symbol.body_styles.count();
        symbol.units.retain(|u| u.body_style <= count);

        Ok(symbol)
    }
}

/// Sorts properties into KiCad's model: mandatory fields (in a fixed order, with canonical
/// names), special `ki_*` keys, then user fields with duplicates renamed.
struct FieldCollector {
    mandatory: [Option<Property>; 5],
    user: Vec<Property>,
    names: FieldNames,
    keywords: Option<String>,
    footprint_filters: Option<Vec<String>>,
    locked: bool,
}

impl FieldCollector {
    fn new() -> Self {
        Self {
            mandatory: Default::default(),
            user: Vec::new(),
            names: FieldNames::new(MANDATORY_FIELDS),
            keywords: None,
            footprint_filters: None,
            locked: false,
        }
    }

    fn add(&mut self, mut property: Property) {
        if let Some(index) =
            MANDATORY_FIELDS.iter().position(|name| name.eq_ignore_ascii_case(&property.name))
        {
            // A later field replaces an earlier one entirely.
            property.name = MANDATORY_FIELDS[index].to_owned();
            self.mandatory[index] = Some(property);
            return;
        }

        match property.name.as_str() {
            "ki_keywords" => self.keywords = Some(property.value),
            "ki_locked" => self.locked = true,

            // In KiCad 7 and earlier, the description was a key rather than a field. KiCad sets
            // the Description field's text from it.
            "ki_description" => {
                self.mandatory[4].get_or_insert_with(|| mandatory_field(4)).value = property.value;
            }

            "ki_fp_filters" => {
                let filters = property
                    .value
                    .split([' ', '\t', '\r', '\n'])
                    .filter(|filter| !filter.is_empty())
                    .map(unescape)
                    .collect();
                self.footprint_filters = Some(filters);
            }

            _ => {
                if let Some(name) = self.names.take(property.name) {
                    property.name = name;
                    self.user.push(property);
                }
            }
        }
    }

    fn finish(self, symbol: &mut Symbol) {
        symbol.properties = self
            .mandatory
            .into_iter()
            .enumerate()
            .map(|(i, field)| field.unwrap_or_else(|| mandatory_field(i)))
            .chain(self.user)
            .collect();

        symbol.keywords = self.keywords.unwrap_or_default();
        symbol.footprint_filters = self.footprint_filters.unwrap_or_default();
        symbol.locked_units = self.locked;
    }
}

fn decode_power(mut d: ListDecoder<'_>) -> Result<Power, DecodeError> {
    let Some(value) = d.next_value() else { return Ok(Power::Global) };

    let power = match value.as_symbol() {
        Some("global") => Power::Global,
        Some("local") => Power::Local,
        _ => return Err(DecodeError::expected("global or local", value)),
    };

    d.finish()?;
    Ok(power)
}

fn decode_body_styles(mut d: ListDecoder<'_>) -> Result<BodyStyles, DecodeError> {
    let mut demorgan = false;
    let mut names = Vec::new();

    while let Some(value) = d.next_value() {
        match value.as_atom() {
            Some(atom) if atom.as_symbol() == Some("demorgan") => demorgan = true,
            Some(atom) if atom.kind() != AtomKind::Number => names.push(atom.text().to_owned()),
            _ => return Err(DecodeError::expected("a body style name", value)),
        }
    }

    Ok(if !names.is_empty() {
        BodyStyles::Named(names)
    } else if demorgan {
        BodyStyles::DeMorgan
    } else {
        BodyStyles::Single
    })
}

fn decode_pin_names(
    symbol: &mut Symbol,
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(), DecodeError> {
    for entry in d.entries() {
        match entry? {
            // A bare `hide` predates version 20241004.
            Entry::Flag(flag) if flag.name() == "hide" => symbol.show_pin_names = false,
            Entry::List(child) if child.head() == "offset" => {
                symbol.pin_name_offset = child.single(ctx)?
            }
            Entry::List(child) if child.head() == "hide" => {
                symbol.show_pin_names = !child.single::<bool>(ctx)?;
            }
            entry => return Err(entry.unexpected()),
        }
    }

    Ok(())
}

fn decode_pin_numbers(
    symbol: &mut Symbol,
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(), DecodeError> {
    for entry in d.entries() {
        match entry? {
            Entry::Flag(flag) if flag.name() == "hide" => symbol.show_pin_numbers = false,
            Entry::List(child) if child.head() == "hide" => {
                symbol.show_pin_numbers = !child.single::<bool>(ctx)?;
            }
            entry => return Err(entry.unexpected()),
        }
    }

    Ok(())
}

fn decode_footprints(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Vec<AssociatedFootprint>, DecodeError> {
    let mut footprints = Vec::new();

    for child in d.children() {
        let mut child = child?;

        if child.head() != "footprint" {
            return Err(child.unexpected());
        }

        let mut footprint = AssociatedFootprint { footprint: child.next(ctx)?, map: String::new() };

        for map in child.children() {
            let map = map?;

            match map.head() {
                "map" => footprint.map = map.single(ctx)?,
                _ => return Err(map.unexpected()),
            }
        }

        footprints.push(footprint);
    }

    Ok(footprints)
}

fn decode_pin_maps(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Vec<PinMap>, DecodeError> {
    let mut maps: Vec<PinMap> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();

    for child in d.children() {
        let mut child = child?;

        if child.head() != "pin_map" {
            return Err(child.unexpected());
        }

        let mut map = PinMap { name: child.next(ctx)?, entries: Vec::new() };
        let mut by_pin: HashMap<String, usize> = HashMap::new();

        for entry in child.children() {
            let mut entry = entry?;

            if entry.head() != "entry" {
                return Err(entry.unexpected());
            }

            let pin = entry.next(ctx)?;
            let pad = entry.next(ctx)?;
            entry.finish()?;

            // As `PinMap::set_entry` does, but without going through all entries for each.
            match by_pin.entry(pin) {
                hash_map::Entry::Occupied(known) => map.entries[*known.get()].1 = pad,
                hash_map::Entry::Vacant(new) => {
                    map.entries.push((new.key().clone(), pad));
                    new.insert(map.entries.len() - 1);
                }
            }
        }

        // A map with a name already seen replaces the earlier one in place.
        match by_name.get(&map.name) {
            Some(&index) => maps[index] = map,
            None => {
                by_name.insert(map.name.clone(), maps.len());
                maps.push(map);
            }
        }
    }

    Ok(maps)
}

/// Reads `(jumper_pin_groups ("1" "2") ...)`. As in KiCad, names must be quoted, each group is a
/// sorted set, blank names are dropped, and empty groups are skipped.
fn decode_jumper_groups(mut d: ListDecoder<'_>) -> Result<Vec<BTreeSet<String>>, DecodeError> {
    let mut groups = Vec::new();

    while let Some(value) = d.next_value() {
        let Some(list) = value.as_list() else {
            return Err(DecodeError::expected("a list of pin names", value));
        };

        let mut names = BTreeSet::new();

        for item in &list.items {
            match item.as_string() {
                Some(name) if !name.is_empty() => {
                    names.insert(name.to_owned());
                }
                Some(_) => {}
                None => return Err(DecodeError::expected("a quoted pin name", item)),
            }
        }

        if !names.is_empty() {
            groups.push(names);
        }
    }

    Ok(groups)
}

/// Reads a unit, `(symbol "R_1_1" ...)`, whose name is the symbol's item name followed by
/// `_unit_bodystyle`.
fn decode_unit(
    mut d: ListDecoder<'_>,
    symbol_name: &str,
    ctx: &Context,
) -> Result<Unit, DecodeError> {
    let name_value = d.peek().unwrap_or(d.value());
    let name = unescape_slash(d.next(ctx)?);
    let prefix = item_name(symbol_name);
    let invalid = |what: &str| {
        let name = shorten(&name);
        DecodeError::invalid(format!("invalid symbol unit {what} in `{name}`"), name_value)
    };

    // As in KiCad, the character after the prefix is skipped without checking it, and empty
    // parts between underscores are ignored.
    let suffix = name
        .strip_prefix(prefix)
        .and_then(|rest| rest.get(rest.chars().next().map_or(0, char::len_utf8)..))
        .ok_or_else(|| invalid("name prefix"))?;
    // Not all are collected, as there can be any number of them.
    let mut parts = suffix.split('_').filter(|part| !part.is_empty());
    let (Some(unit), Some(body_style), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid("name suffix"));
    };
    let unit = unit.trim_start().parse().map_err(|_| invalid("number"))?;
    let body_style = body_style.trim_start().parse().map_err(|_| invalid("body style number"))?;

    let mut result = Unit::new(unit, body_style);

    for child in d.children() {
        let child = child?;

        match child.head() {
            "unit_name" => result.display_name = Some(child.single(ctx)?),
            head if DrawItem::HEADS.contains(&head) => result.items.push(child.decode(ctx)?),
            _ => return Err(child.unexpected()),
        }
    }

    Ok(result)
}

/// A hidden library key field, as KiCad's `saveDcmInfoAsFields` writes it.
fn key_field(name: &str, value: String, hidden: bool) -> Property {
    let mut property = Property::new(name, value);
    property.hidden = hidden;
    property
}

/// Writes `(symbol ...)` as KiCad's `SaveSymbol` does.
impl ToSexpr for Symbol {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let ctx = &ctx.with_format(FileFormat::SymbolLibrary);
        let mut list = List::named("symbol")?.with(self.name.to_sexpr(ctx)?);

        if let Some(parent) = &self.extends {
            list.push(pair("extends", parent, ctx)?);
            self.encode_fields(&mut list, false, ctx)?;
        } else {
            self.encode_root_settings(&mut list, ctx)?;
            self.encode_fields(&mut list, true, ctx)?;

            for unit in &self.units {
                list.push(self.encode_unit(unit, ctx)?);
            }
        }

        list.push(pair("embedded_fonts", &self.embedded_fonts, ctx)?);

        if !self.embedded_files.is_empty() {
            list.push(self.embedded_files.to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

impl Symbol {
    fn encode_root_settings(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        if let Some(power) = self.power {
            let kind = match power {
                Power::Global => "global",
                Power::Local => "local",
            };
            list.push(List::named("power")?.with(Atom::symbol(kind)?));
        }

        if self.body_styles.count() > 1 {
            let mut styles = List::named("body_styles")?;

            match &self.body_styles {
                BodyStyles::DeMorgan => styles.push(Atom::symbol("demorgan")?),
                BodyStyles::Named(names) => {
                    for name in names {
                        styles.push(Atom::string(name.as_str()));
                    }
                }
                BodyStyles::Single => {}
            }

            list.push(styles);
        }

        if !self.show_pin_numbers {
            list.push(List::named("pin_numbers")?.with(pair("hide", &true, ctx)?));
        }

        let custom_offset = self.pin_name_offset != Self::DEFAULT_PIN_NAME_OFFSET;

        if custom_offset || !self.show_pin_names {
            let mut pin_names = List::named("pin_names")?;

            if custom_offset {
                pin_names.push(pair("offset", &self.pin_name_offset, ctx)?);
            }

            if !self.show_pin_names {
                pin_names.push(pair("hide", &true, ctx)?);
            }

            list.push(pin_names);
        }

        list.push(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?);
        list.push(pair("in_bom", &self.in_bom, ctx)?);
        list.push(pair("on_board", &self.on_board, ctx)?);
        list.push(pair("in_pos_files", &self.in_pos_files, ctx)?);
        list.push(pair(
            "duplicate_pin_numbers_are_jumpers",
            &self.duplicate_pin_numbers_are_jumpers,
            ctx,
        )?);

        if !self.jumper_pin_groups.is_empty() {
            let mut groups = List::named("jumper_pin_groups")?;

            for group in &self.jumper_pin_groups {
                let mut names = List::new();

                for name in group {
                    names.push(Atom::string(name.as_str()));
                }

                groups.push(names);
            }

            list.push(groups);
        }

        Ok(())
    }

    /// Writes the fields, the library keys, and the footprint data.
    fn encode_fields(
        &self,
        list: &mut List,
        is_root: bool,
        ctx: &Context,
    ) -> Result<(), EncodeError> {
        for property in &self.properties {
            list.push(property.to_sexpr(ctx)?);
        }

        if is_root && self.locked_units {
            list.push(key_field("ki_locked", String::new(), false).to_sexpr(ctx)?);
        }

        if !self.keywords.is_empty() {
            list.push(key_field("ki_keywords", self.keywords.clone(), true).to_sexpr(ctx)?);
        }

        if !self.footprint_filters.is_empty() {
            let filters: Vec<String> = self
                .footprint_filters
                .iter()
                .map(|filter| {
                    escape_filter(filter).ok_or_else(|| {
                        EncodeError::Invalid(format!(
                            "footprint filter {filter:?} cannot be written"
                        ))
                    })
                })
                .collect::<Result<_, _>>()?;
            list.push(key_field("ki_fp_filters", filters.join(" "), true).to_sexpr(ctx)?);
        }

        if !self.associated_footprints.is_empty() {
            let mut footprints = List::named("associated_footprints")?;

            for footprint in &self.associated_footprints {
                let mut entry = List::named("footprint")?.with(footprint.footprint.to_sexpr(ctx)?);

                if !footprint.map.is_empty() {
                    entry.push(pair("map", &footprint.map, ctx)?);
                }

                footprints.push(entry);
            }

            list.push(footprints);
        }

        if !self.pin_maps.is_empty() {
            let mut maps = List::named("pin_maps")?;

            for map in &self.pin_maps {
                let mut map_list = List::named("pin_map")?.with(map.name.to_sexpr(ctx)?);

                for (pin, pad) in &map.entries {
                    map_list.push(
                        List::named("entry")?.with(pin.to_sexpr(ctx)?).with(pad.to_sexpr(ctx)?),
                    );
                }

                maps.push(map_list);
            }

            list.push(maps);
        }

        Ok(())
    }

    fn encode_unit(&self, unit: &Unit, ctx: &Context) -> Result<List, EncodeError> {
        let name = format!("{}_{}_{}", self.item_name(), unit.unit, unit.body_style);
        let mut list = List::named("symbol")?.with(Atom::string(name));

        if let Some(display_name) = &unit.display_name {
            list.push(pair("unit_name", display_name, ctx)?);
        }

        for item in &unit.items {
            list.push(item.to_sexpr(ctx)?);
        }

        Ok(list)
    }
}
