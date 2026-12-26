//! Uses of placed symbols in the hierarchy.

use {
    crate::{Attributes, Component, DesignSheet, Field, UnitNaming},
    kanga_kicad_common::{Budget, Loan, OverBudget, Point, Property},
    kanga_kicad_project::{Project, strip_virtual_root},
    kanga_kicad_schematic::{
        InstancePath, PlacedPin, PlacedSymbol, Schematic, SymbolInstance, Variant,
    },
    kanga_kicad_symbol::{PinType, Symbol},
    std::{
        borrow::Cow,
        collections::{BTreeMap, BTreeSet, HashMap},
    },
};

/// One use of a placed symbol: the symbol on one use of its sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignSymbol<'a> {
    /// The index in [`Design::sheets`](crate::Design::sheets) of the sheet use it is on.
    pub sheet: usize,

    /// The placed symbol.
    pub symbol: &'a PlacedSymbol,

    /// Its instance data for this use, if it has any.
    pub instance: Option<&'a SymbolInstance>,

    /// The path of this use: the sheet's path followed by the symbol's UUID (KiCad's
    /// `KIID_PATH`, as netlists and boards refer to symbols).
    pub path: InstancePath,

    /// The symbol's definition in its schematic's `lib_symbols`, or `None` if it is missing.
    pub lib_symbol: Option<&'a Symbol>,

    /// The definition the design's variant replaces it with, if the variant names one that is in
    /// the schematic's `lib_symbols` and has the same units, body styles, and pins (KiCad's
    /// `SCH_SYMBOL::GetVariantLibSymbol`). Fields the variant does not set come from it.
    pub variant_lib_symbol: Option<&'a Symbol>,

    /// The reference as recorded, without the unit or any sheet's suffix (KiCad's
    /// `GetBaseRef`): the instance's, else the `Reference` field's, else the prefix and `?`.
    pub base_reference: String,

    /// The reference, without the unit (KiCad's `GetRef`): the base reference and the sheets'
    /// suffix. For a symbol with several units whose units are spread over sheets with different
    /// suffixes, the lowest of their suffixes.
    pub reference: String,

    /// The reference with the unit, for a symbol with several units (`U1A`); otherwise the same
    /// as [`reference`](Self::reference).
    pub unit_reference: String,

    /// The unit used: the instance's, else the symbol's.
    pub unit: i32,

    /// The symbol's own attributes in this use, in the design's variant.
    pub own_attributes: Attributes,

    /// The attributes of this use: the symbol's own combined with those of the sheets it is in.
    pub attributes: Attributes,

    /// The fields in this use, in the design's variant (KiCad's `SCH_SYMBOL::GetFieldText`):
    /// the variant's value, else the variant definition's (if it is not empty), else the
    /// symbol's own. `Reference` is the [base reference](Self::base_reference). Text variables
    /// are not expanded; [`Design::shown_field`](crate::Design::shown_field) expands them.
    pub fields: Vec<Field>,
}

impl DesignSymbol<'_> {
    /// The field named `name`, if the symbol has it.
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|f| f.name == name).map(|f| f.value.as_str())
    }

    /// The `Value` field.
    pub fn value(&self) -> &str {
        self.field("Value").unwrap_or_default()
    }

    /// The `Footprint` field.
    pub fn footprint(&self) -> &str {
        self.field("Footprint").unwrap_or_default()
    }

    /// The `Datasheet` field.
    pub fn datasheet(&self) -> &str {
        self.field("Datasheet").unwrap_or_default()
    }

    /// The `Description` field.
    pub fn description(&self) -> &str {
        self.field("Description").unwrap_or_default()
    }

    /// The number of units in the symbol's definition, or 0 if the definition is missing.
    pub fn unit_count(&self) -> u32 {
        self.lib_symbol.map_or(0, Symbol::unit_count)
    }

    /// Whether the symbol is a power symbol.
    pub fn is_power(&self) -> bool {
        self.lib_symbol.is_some_and(|symbol| symbol.power.is_some())
    }

    /// Whether the reference starts with `#`, as power symbols' and other symbols' that are not
    /// parts do. KiCad leaves these out of netlists and bills of materials.
    pub fn is_virtual(&self) -> bool {
        self.base_reference.starts_with('#')
    }

    /// Whether the symbol has been given a reference in this use: its instance has one that does
    /// not end in `?` (KiCad's `IsAnnotated`).
    pub fn is_annotated(&self) -> bool {
        self.instance.is_some_and(|i| !i.reference.is_empty() && !i.reference.ends_with('?'))
    }

    /// The pins of the placed symbol with a definition, as [`PlacedSymbol::placed_pins`] gives
    /// them, and the loan of what they take from `budget`, to keep as long as they are.
    pub fn placed_pins<'p, 'b>(
        &'p self,
        definition: &'p Symbol,
        budget: &'b Budget,
    ) -> Result<(Vec<PlacedPin<'p>>, Loan<'b>), OverBudget> {
        let items = definition.units.iter().flat_map(|unit| &unit.items);
        let pins = items.filter(|item| item.as_pin().is_some()).count();

        // While they are found, there are also lists of the UUIDs and functions for each number.
        let count = pins.saturating_add(self.symbol.pins.len());
        let loan = budget.lend(count.saturating_mul(4 * size_of::<PlacedPin<'_>>()))?;
        Ok((self.symbol.placed_pins(definition), loan))
    }
}

/// Resolves the symbols on every sheet use, in hierarchy order and, within a sheet, file order.
pub(crate) fn resolve_symbols<'a>(
    project: &'a Project,
    sheets: &[DesignSheet<'a>],
    variant: Option<&str>,
    naming: &UnitNaming,
    budget: &Budget,
) -> Vec<DesignSymbol<'a>> {
    let mut symbols = Vec::new();

    'sheets: for (index, sheet) in sheets.iter().enumerate() {
        let Some(schematic) = sheet.schematic else { continue };

        for symbol in schematic.symbols() {
            let symbol = resolve_symbol(project, schematic, index, sheet, symbol, variant, budget);
            let added = symbol.and_then(|symbol| budget.push(&mut symbols, symbol));
            if let Err(OverBudget { .. }) = added {
                break 'sheets;
            }
        }
    }

    let package_suffixes = package_suffixes(sheets, &symbols);

    for (index, symbol) in symbols.iter_mut().enumerate() {
        let suffix = package_suffixes.get(&index).copied();
        if compose_references(symbol, &sheets[symbol.sheet], suffix, naming, budget).is_err() {
            break;
        }
    }

    symbols
}

fn resolve_symbol<'a>(
    project: &Project,
    schematic: &'a Schematic,
    index: usize,
    sheet: &DesignSheet<'a>,
    symbol: &'a PlacedSymbol,
    variant: Option<&str>,
    budget: &Budget,
) -> Result<DesignSymbol<'a>, OverBudget> {
    let instance = find_symbol_instance(project, symbol, &sheet.path.path);
    let lib_name = symbol.lib_name.as_deref().filter(|name| !name.is_empty());
    let lib_symbol = schematic.lib_symbol(lib_name.unwrap_or(&symbol.lib_id));
    let variant_data: Option<&Variant> = variant.and_then(|name| instance?.variants.get(name));

    let variant_lib_symbol =
        variant_lib_symbol(schematic, symbol, lib_symbol, variant_data, budget)?;
    let (reference, is_prefix) = base_reference(symbol, instance, lib_symbol);
    let own_attributes = symbol_attributes(symbol, variant_data);

    // Definitions give some of the text, and can be used by many symbols. Most of it is also in the
    // component that the symbol is part of.
    budget.spend_all([
        size_of::<Component>(),
        size_of_val(sheet.path.path.0.as_slice()) + size_of_val(&symbol.uuid),
    ])?;
    budget.spend_each(4, reference.len() + usize::from(is_prefix))?;
    let base_reference = if is_prefix {
        reference.chars().map(|c| if c == '~' { ' ' } else { c }).chain(['?']).collect()
    } else {
        reference.to_owned()
    };
    let fields = symbol.properties.iter().map(|property| {
        let value = field_text(property, &base_reference, variant_data, variant_lib_symbol);
        budget.spend_each(2, size_of::<Field>() + property.name.len() + value.len())?;
        Ok(Field {
            name: property.name.clone(),
            value: value.to_owned(),
            private: property.private,
        })
    });
    let fields = fields.collect::<Result<_, _>>()?;

    let path = InstancePath(sheet.path.path.0.iter().copied().chain([symbol.uuid]).collect());

    Ok(DesignSymbol {
        sheet: index,
        symbol,
        instance,
        path,
        lib_symbol,
        variant_lib_symbol,
        reference: base_reference.clone(),
        unit_reference: base_reference.clone(),
        base_reference,
        unit: instance.map_or(symbol.unit, |instance| instance.unit),
        own_attributes,
        attributes: own_attributes.or(sheet.attributes),
        fields,
    })
}

/// The definition `variant` replaces `symbol`'s with, if it names one in `schematic`'s
/// `lib_symbols` that is compatible with `lib_symbol` (KiCad's `GetVariantLibSymbol`). This fails
/// if `budget` is not enough to compare them.
pub(crate) fn variant_lib_symbol<'a>(
    schematic: &'a Schematic,
    symbol: &PlacedSymbol,
    lib_symbol: Option<&Symbol>,
    variant: Option<&Variant>,
    budget: &Budget,
) -> Result<Option<&'a Symbol>, OverBudget> {
    let candidate = variant
        .and_then(|data| data.symbol_override.as_deref())
        .filter(|id| *id != symbol.lib_id)
        .and_then(|id| schematic.lib_symbol(id));

    match (candidate, lib_symbol) {
        (Some(candidate), Some(base)) if !is_compatible(base, candidate, budget)? => Ok(None),
        _ => Ok(candidate),
    }
}

/// A symbol's attributes in a variant (KiCad's `SCH_SYMBOL::GetDNP` and the like): the
/// variant's, if the instance has it, else the symbol's own.
pub(crate) fn symbol_attributes(symbol: &PlacedSymbol, variant: Option<&Variant>) -> Attributes {
    match variant {
        Some(data) => Attributes {
            dnp: data.dnp,
            exclude_from_bom: !data.in_bom,
            exclude_from_board: !data.on_board,
            exclude_from_pos_files: !data.in_pos_files,
            exclude_from_sim: data.exclude_from_sim,
        },
        None => Attributes {
            dnp: symbol.dnp,
            exclude_from_bom: !symbol.in_bom,
            exclude_from_board: !symbol.on_board,
            exclude_from_pos_files: !symbol.in_pos_files,
            exclude_from_sim: symbol.exclude_from_sim,
        },
    }
}

/// A field's text in a variant, as written (KiCad's `SCH_SYMBOL::GetFieldText`): the variant's
/// value, else the replacement definition's if it is not empty, else the symbol's own.
/// `Reference` is the base reference.
pub(crate) fn field_text<'a>(
    property: &'a Property,
    base_reference: &'a str,
    variant: Option<&'a Variant>,
    replacement: Option<&'a Symbol>,
) -> &'a str {
    if property.name == "Reference" {
        return base_reference;
    }

    variant
        .and_then(|data| data.fields.get(&property.name))
        .or_else(|| {
            replacement?
                .property(&property.name)
                .map(|field| &field.value)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or(&property.value)
}

/// The instance of `symbol` for the sheet use `path`, preferring the project's own.
pub(crate) fn find_symbol_instance<'a>(
    project: &Project,
    symbol: &'a PlacedSymbol,
    path: &InstancePath,
) -> Option<&'a SymbolInstance> {
    let matching = |name: Option<&str>| {
        symbol
            .instances
            .iter()
            .filter(move |project| name.is_none_or(|name| project.name == name))
            .flat_map(|project| &project.paths)
            .find(|instance| strip_virtual_root(&instance.path) == path.0)
    };

    matching(Some(&project.name)).or_else(|| matching(None))
}

/// KiCad's `refFor` without composing: the instance's reference, else the `Reference` field's,
/// else the prefix, as [`prefix`] gives it, to which `?` is added. Whether that is so is given too.
fn base_reference<'a>(
    symbol: &'a PlacedSymbol,
    instance: Option<&'a SymbolInstance>,
    lib_symbol: Option<&'a Symbol>,
) -> (&'a str, bool) {
    let field = symbol.reference().unwrap_or_default();

    match instance.map(|instance| instance.reference.as_str()).filter(|r| !r.is_empty()) {
        Some(reference) => (reference, false),
        None if !field.is_empty() => (field, false),
        None => {
            let prefix = lib_symbol.and_then(Symbol::reference).map(prefix).unwrap_or_default();
            (if prefix.is_empty() { "U" } else { prefix }, true)
        }
    }
}

/// A reference's prefix, as KiCad's `UpdatePrefix` takes it: without trailing digits, `?`, or
/// `*`, with `~` read as a space, and trimmed. Any `~` that is left in it still has to be replaced.
fn prefix(reference: &str) -> &str {
    let is_space = |c: char| c == '~' || c.is_whitespace();
    reference
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '?' || c == '*')
        .trim_matches(is_space)
}

/// For each symbol with several units whose package is spread over sheet uses with different
/// suffixes, the lowest of those suffixes, where it is not the symbol's own (KiCad's
/// `SCHEMATIC::updatePackageSuffixes`). Packages with a unit used twice are left alone.
fn package_suffixes<'s>(
    sheets: &'s [DesignSheet<'_>],
    symbols: &[DesignSymbol<'_>],
) -> HashMap<usize, &'s str> {
    let mut groups: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    let mut units: BTreeMap<(&str, &str), BTreeSet<i32>> = BTreeMap::new();
    let mut repeated: BTreeSet<(&str, &str)> = BTreeSet::new();

    for (index, symbol) in symbols.iter().enumerate() {
        let Some(instance) = symbol.instance else { continue };

        if symbol.unit_count() < 2
            || instance.reference.is_empty()
            || instance.reference.ends_with('?')
        {
            continue;
        }

        let key = (instance.reference.as_str(), symbol.symbol.lib_id.as_str());

        if !units.entry(key).or_default().insert(instance.unit) {
            repeated.insert(key);
        }

        groups.entry(key).or_default().push(index);
    }

    let mut out = HashMap::new();

    for (key, members) in &groups {
        if repeated.contains(key) {
            continue;
        }

        let suffix = |index: &usize| sheets[symbols[*index].sheet].ref_suffix.as_str();
        let Some(lowest) = members.iter().map(suffix).min() else { continue };

        for member in members {
            if suffix(member) != lowest {
                out.insert(*member, lowest);
            }
        }
    }

    out
}

/// Fills in the references with the unit and suffixes (KiCad's `refFor`).
fn compose_references(
    symbol: &mut DesignSymbol<'_>,
    sheet: &DesignSheet<'_>,
    package_suffix: Option<&str>,
    naming: &UnitNaming,
    budget: &Budget,
) -> Result<(), OverBudget> {
    let on_path = symbol.instance.is_some();
    let compose = on_path && !symbol.base_reference.ends_with('?');
    let multi_unit = symbol.unit_count() > 1;
    let own_suffix = if compose { sheet.ref_suffix.as_str() } else { "" };

    // The suffixes of sheets and the names of units can be long. The reference is also in the
    // component.
    let suffix = package_suffix.filter(|_| multi_unit && compose).unwrap_or(own_suffix);
    let base = symbol.base_reference.as_str();
    let [separator, unit] = if multi_unit && on_path {
        unit_name(symbol.lib_symbol, symbol.unit, naming, true)
    } else {
        Default::default()
    };
    let with_unit = [base, &separator, &unit, if multi_unit { own_suffix } else { suffix }];

    budget.spend_each(2, base.len() + suffix.len())?;
    budget.spend_all(with_unit.map(str::len))?;
    (symbol.reference, symbol.unit_reference) = ([base, suffix].concat(), with_unit.concat());
    Ok(())
}

/// The name of the symbol's unit in its reference (KiCad's `SCH_SYMBOL::SubReference`), after the
/// separator before it, if that is asked for. This is the unit's display name if the definition
/// gives one (the last, if its body styles give several), else from the project's settings.
pub(crate) fn unit_name<'a>(
    lib_symbol: Option<&'a Symbol>,
    unit: i32,
    naming: &UnitNaming,
    with_separator: bool,
) -> [Cow<'a, str>; 2] {
    // KiCad keeps one name per unit, so a later body style's name replaces an earlier one's.
    let display_name = lib_symbol.and_then(|lib| {
        lib.units
            .iter()
            .rev()
            .filter(|named| i64::from(named.unit) == i64::from(unit))
            .find_map(|named| named.display_name.as_deref())
    });

    match display_name {
        Some(name) => {
            let separator = naming.separator.filter(|_| with_separator);
            [separator.map(String::from).unwrap_or_default().into(), name.into()]
        }
        // This is short, and includes the separator.
        None => ["".into(), naming.unit_name(unit, with_separator).into()],
    }
}

/// Whether `candidate` can stand in for `base` in a variant (KiCad's
/// `ValidateVariantSymbolCompatibility` finds no problems): at least as many units, the body
/// styles `base` uses, and the same pins (number, unit, body style, position, and type).
fn is_compatible(base: &Symbol, candidate: &Symbol, budget: &Budget) -> Result<bool, OverBudget> {
    if candidate.unit_count() < base.unit_count() {
        return Ok(false);
    }

    let base_styles = base.body_styles.count();

    if base_styles > 1 && candidate.body_styles.count() < base_styles {
        return Ok(false);
    }

    type PinKey<'a> = (&'a str, u32, u32, Point, PinType);

    fn pins(symbol: &Symbol) -> impl Iterator<Item = PinKey<'_>> {
        symbol.units.iter().flat_map(|unit| {
            unit.items.iter().filter_map(|item| item.as_pin()).map(move |pin| {
                (pin.number.as_str(), unit.unit, unit.body_style, pin.position, pin.electrical_type)
            })
        })
    }

    // Every pin must have an identical counterpart, and nothing may be left over.
    let count = pins(candidate).count();

    if count != pins(base).count() {
        return Ok(false);
    }

    let _loan = budget.lend(count.saturating_mul(4 * size_of::<(PinKey<'_>, usize)>()))?;
    let mut unmatched: HashMap<PinKey<'_>, usize> = HashMap::with_capacity(count);

    for pin in pins(candidate) {
        *unmatched.entry(pin).or_default() += 1;
    }

    Ok(pins(base).all(|pin| {
        let left = unmatched.get_mut(&pin).filter(|left| **left > 0);
        left.map(|left| *left -= 1).is_some()
    }))
}
