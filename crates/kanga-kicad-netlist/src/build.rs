//! Building a netlist from a design and its connectivity, as KiCad's `NETLIST_EXPORTER_XML`
//! (`makeDesignHeader`, `makeSymbols`, `makeGroups`, `makeVariants`, `makeLibParts`,
//! `makeLibraries`, and `makeListOfNets`) does.

use {
    crate::{
        Component, ComponentVariant, Flavor, Group, Header, LibPart, LibPin, LibSource, Library,
        NameValue, Net, Netlist, NetlistOptions, Node, Property, SheetInfo, TitleBlock, UnitPins,
        VariantInfo,
    },
    kanga_kicad_common::{Uuid, sort_leniently, str_num_cmp},
    kanga_kicad_connectivity::{Connectivity, NetKind, NetPin},
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_schematic::{Item, SHEET_FILE_FIELD, SHEET_NAME_FIELD},
    kanga_kicad_symbol::{Symbol, unescape},
    std::{
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        ptr,
    },
};

/// The fields every symbol has (KiCad's mandatory fields), in KiCad's order.
const MANDATORY_FIELDS: [&str; 5] = ["Reference", "Value", "Footprint", "Datasheet", "Description"];

/// Library symbol properties KiCad keeps as attributes rather than fields.
const LIBRARY_ATTRIBUTES: [&str; 4] =
    ["ki_keywords", "ki_description", "ki_fp_filters", "ki_locked"];

/// The field naming a symbol's component classes.
const COMPONENT_CLASS_FIELD: &str = "Component Class";

/// The net class of every net (net classes are not yet resolved).
const DEFAULT_NET_CLASS: &str = "Default";

/// A library part's key: its library nickname and name (KiCad's `LIB_ID` order).
type PartKey = (String, String);

pub(crate) fn build(
    design: &Design<'_>,
    connectivity: &Connectivity,
    options: &NetlistOptions,
) -> Netlist {
    let flavor = options.flavor;
    let board = flavor == Flavor::Board;

    // The board netlist lists the design without variants; which symbols it lists still follows
    // the design's variant.
    let base = (board && design.variant.is_some()).then(|| with_variant(design, None));
    let content = base.as_ref().unwrap_or(design);

    let paths = SheetPaths::new(content);
    let variants: Vec<(String, String)> = if board { variant_names(content) } else { Vec::new() };
    let variant_designs: Vec<(&str, Design<'_>)> = variants
        .iter()
        .map(|(name, _)| (name.as_str(), with_variant(content, Some(name))))
        .collect();

    let excluded = |index: usize| {
        design.symbols.get(index).is_some_and(|symbol| match flavor {
            Flavor::Board => symbol.attributes.exclude_from_board,
            Flavor::Bom => symbol.attributes.exclude_from_bom,
            Flavor::Generic => false,
        })
    };

    let mut parts: BTreeMap<PartKey, &Symbol> = BTreeMap::new();
    let mut components = Vec::new();
    let mut listed_references: HashSet<String> = HashSet::new();

    for sheet in 0..content.sheets.len() {
        for (primary, extras) in sheet_symbols(content, sheet, &excluded) {
            let symbol = &content.symbols[primary];

            if symbol.reference.starts_with('#') {
                continue;
            }

            let Some(lib) = symbol.lib_symbol else { continue };

            // The first use of a part with several units stands for the whole part.
            if lib.unit_count() > 1 && !listed_references.insert(symbol.reference.clone()) {
                continue;
            }

            parts.entry(part_key(lib)).or_insert(lib);

            let mut component = component(content, primary, &extras, &paths);

            if board {
                component.variants = component_variants(content, primary, &variant_designs);
            }

            components.push(component);
        }
    }

    let libraries = parts
        .keys()
        .map(|(lib, _)| lib)
        .filter(|lib| !lib.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|lib| {
            let uri = options.library_uris.get(lib)?;
            Some(Library { logical: lib.clone(), uri: uri.clone() })
        })
        .collect();

    Netlist {
        flavor,
        design: header(content, &paths, options),
        components,
        groups: if board { groups(content, &paths) } else { Vec::new() },
        variants: variants
            .into_iter()
            .map(|(name, description)| VariantInfo { name, description })
            .collect(),
        lib_parts: parts.into_iter().map(|(key, lib)| lib_part(key, lib)).collect(),
        libraries,
        nets: nets(content, connectivity, flavor),
    }
}

/// `design`'s project resolved in `variant`, with the same text variables and dates.
fn with_variant<'p>(design: &Design<'p>, variant: Option<&str>) -> Design<'p> {
    let mut options = DesignOptions::default();

    for (name, value) in &design.text_variables {
        options = options.text_variable(name.clone(), value.clone());
    }

    if let Some(date) = &design.current_date {
        options = options.current_date(date.clone());
    }

    if let Some(time) = &design.current_time {
        options = options.current_time(time.clone());
    }

    if let Some(variant) = variant {
        options = options.variant(variant);
    }

    Design::new(design.project, &options)
}

/// The paths of the sheet uses, by sheet names and by UUIDs (KiCad's `PathHumanReadable` and
/// `PathAsString`).
struct SheetPaths {
    names: Vec<String>,
    tstamps: Vec<String>,
}

impl SheetPaths {
    fn new(design: &Design<'_>) -> Self {
        // With several top-level sheets, the top-level sheet is part of each path.
        let skip = usize::from(design.project.top_level.len() <= 1);
        let mut names = Vec::with_capacity(design.sheets.len());
        let mut tstamps = Vec::with_capacity(design.sheets.len());

        for index in 0..design.sheets.len() {
            let mut chain = Vec::new();
            let mut at = Some(index);

            while let Some(sheet) = at {
                chain.push(sheet);
                at = design.sheets[sheet].parent;
            }

            chain.reverse();

            let mut name = String::from("/");

            for &sheet in chain.iter().skip(skip) {
                name.push_str(&design.sheets[sheet].path.name);
                name.push('/');
            }

            let mut tstamp = String::from("/");

            for uuid in design.sheets[index].path.path.0.iter().skip(skip) {
                tstamp.push_str(&uuid.to_string());
                tstamp.push('/');
            }

            names.push(name);
            tstamps.push(tstamp);
        }

        Self { names, tstamps }
    }
}

/// The variants of the design, by name, with their descriptions (KiCad's
/// `SCHEMATIC::GetVariantNames`): those symbols and sheets have, and those in the project file.
fn variant_names(design: &Design<'_>) -> Vec<(String, String)> {
    let mut variants: BTreeMap<String, String> = BTreeMap::new();

    for schematic in design.project.schematics.values() {
        for item in &schematic.items {
            let names: Vec<&String> = match item {
                Item::Symbol(symbol) => symbol
                    .instances
                    .iter()
                    .flat_map(|project| &project.paths)
                    .flat_map(|instance| instance.variants.keys())
                    .collect(),
                Item::Sheet(sheet) => sheet
                    .instances
                    .iter()
                    .flat_map(|project| &project.paths)
                    .flat_map(|instance| instance.variants.keys())
                    .collect(),
                _ => Vec::new(),
            };

            for name in names {
                variants.entry(name.clone()).or_default();
            }
        }
    }

    let listed = design.project.file.json.pointer(&["schematic", "variants"]);

    for entry in listed.and_then(|v| v.as_array()).into_iter().flatten() {
        let Some(name) = entry.get("name").and_then(|n| n.as_str()) else { continue };
        let description = entry.get("description").and_then(|d| d.as_str()).unwrap_or_default();
        variants.insert(name.to_owned(), description.to_owned());
    }

    variants.into_iter().collect()
}

/// The symbols on sheet use `sheet` that are listed, by reference, each with the other units
/// on the sheet with the same reference: the one with the smallest UUID stands for them.
fn sheet_symbols(
    design: &Design<'_>,
    sheet: usize,
    excluded: &impl Fn(usize) -> bool,
) -> Vec<(usize, Vec<usize>)> {
    let mut entries: Vec<(usize, Vec<usize>)> = Vec::new();
    let reference = |index: usize| design.symbols[index].reference.as_str();

    for (index, symbol) in design.symbols.iter().enumerate() {
        if symbol.sheet != sheet || excluded(index) {
            continue;
        }

        let found = entries
            .binary_search_by(|(at, _)| str_num_cmp(reference(*at), &symbol.reference, true));

        match found {
            Ok(at) => {
                let entry = &mut entries[at];

                if design.symbols[entry.0].symbol.uuid > symbol.symbol.uuid {
                    entry.1.push(entry.0);
                    entry.0 = index;
                } else {
                    entry.1.push(index);
                }
            }
            Err(at) => entries.insert(at, (index, Vec::new())),
        }
    }

    entries
}

/// A library symbol's library nickname and name, from its name (`Device:R`).
fn part_key(lib: &Symbol) -> PartKey {
    match lib.name.split_once(':') {
        Some((nickname, name)) => (nickname.to_owned(), name.to_owned()),
        None => (String::new(), lib.name.clone()),
    }
}

fn is_mandatory(name: &str) -> bool {
    MANDATORY_FIELDS.contains(&name)
}

/// The component for symbol use `primary`, with `extras` the other units on its sheet.
fn component(
    design: &Design<'_>,
    primary: usize,
    extras: &[usize],
    paths: &SheetPaths,
) -> Component {
    let use_ = &design.symbols[primary];
    let shown = |index: usize, name: &str| design.shown_field(index, name).unwrap_or_default();
    let multi_unit = use_.unit_count() > 1;

    let (value, footprint, datasheet, description, mut fields) = if multi_unit {
        unit_fields(design, primary)
    } else {
        let fields = use_
            .symbol
            .properties
            .iter()
            .filter(|p| !is_mandatory(&p.name) && !p.private)
            .map(|p| (p.name.clone(), shown(primary, &p.name)))
            .collect();

        (
            shown(primary, "Value"),
            shown(primary, "Footprint"),
            shown(primary, "Datasheet"),
            shown(primary, "Description"),
            fields,
        )
    };

    for (name, text) in
        [("Footprint", &footprint), ("Datasheet", &datasheet), ("Description", &description)]
    {
        match fields.iter_mut().find(|(n, _)| n == name) {
            Some(field) => field.1 = text.clone(),
            None => fields.push((name.to_owned(), text.clone())),
        }
    }

    let lib = use_.lib_symbol;
    let lib_source = match use_.symbol.lib_name.as_deref().filter(|n| !n.is_empty()) {
        Some(name) => {
            LibSource { lib: String::new(), part: name.to_owned(), description: String::new() }
        }
        None => {
            let (lib, part) = match use_.symbol.lib_id.split_once(':') {
                Some((lib, part)) => (lib.to_owned(), part.to_owned()),
                None => (String::new(), use_.symbol.lib_id.clone()),
            };
            LibSource { lib, part, description: String::new() }
        }
    };
    let lib_source = LibSource {
        description: lib
            .and_then(|l| l.property("Description"))
            .map(|p| p.value.clone())
            .unwrap_or_default(),
        ..lib_source
    };

    Component {
        reference: use_.reference.clone(),
        value: unescape(&value),
        footprint: unescape(&footprint),
        datasheet: unescape(&datasheet),
        description: unescape(&description),
        fields: fields
            .into_iter()
            .map(|(name, value)| NameValue { name: unescape(&name), value: unescape(&value) })
            .collect(),
        lib_source,
        properties: properties(design, primary),
        variants: Vec::new(),
        keywords: lib.map(|l| l.keywords.clone()).unwrap_or_default(),
        footprint_filters: lib
            .map(|l| l.footprint_filters.join(" ").trim().to_owned())
            .unwrap_or_default(),
        duplicate_pin_numbers_are_jumpers: lib.is_some_and(|l| l.duplicate_pin_numbers_are_jumpers),
        jumper_pin_groups: lib
            .map(|l| l.jumper_pin_groups.iter().map(|g| g.iter().cloned().collect()).collect())
            .unwrap_or_default(),
        sheet_names: paths.names[use_.sheet].clone(),
        sheet_tstamps: paths.tstamps[use_.sheet].clone(),
        component_classes: component_classes(design, primary),
        tstamps: extras
            .iter()
            .chain([&primary])
            .map(|&index| design.symbols[index].symbol.uuid.to_string())
            .collect(),
        units: component_units(design, primary, extras),
    }
}

/// The fields of a part with several units: for each field, the first unit's (by unit number,
/// then UUID) that is not empty, from all sheets (KiCad's `addSymbolFields`).
#[allow(clippy::type_complexity)]
fn unit_fields(
    design: &Design<'_>,
    primary: usize,
) -> (String, String, String, String, Vec<(String, String)>) {
    type Rank = (i32, Uuid);

    let reference = design.symbols[primary].reference.to_lowercase();
    let mut mandatory: [Option<(Rank, String)>; 4] = Default::default();
    let mut fields: Vec<(String, String, (bool, Rank))> = Vec::new();

    for (index, use_) in design.symbols.iter().enumerate() {
        if use_.reference.to_lowercase() != reference {
            continue;
        }

        let rank = (use_.unit, use_.symbol.uuid);

        for (slot, name) in
            mandatory.iter_mut().zip(["Value", "Footprint", "Datasheet", "Description"])
        {
            let text = design.shown_field(index, name).unwrap_or_default();

            if !text.is_empty() && slot.as_ref().is_none_or(|(old, _)| rank < *old) {
                *slot = Some((rank, text));
            }
        }

        for property in &use_.symbol.properties {
            if is_mandatory(&property.name) || property.private {
                continue;
            }

            let text = design.shown_field(index, &property.name).unwrap_or_default();
            let field_rank = (text.is_empty(), rank);

            match fields.iter_mut().find(|(name, _, _)| *name == property.name) {
                Some(field) if field_rank < field.2 => {
                    field.1 = text;
                    field.2 = field_rank;
                }
                Some(_) => {}
                None => fields.push((property.name.clone(), text, field_rank)),
            }
        }
    }

    let [value, footprint, datasheet, description] =
        mandatory.map(|slot| slot.map(|(_, text)| text).unwrap_or_default());
    (value, footprint, datasheet, description, fields.into_iter().map(|(n, v, _)| (n, v)).collect())
}

/// A component's properties: its fields, its sheet's fields, and its attributes.
fn properties(design: &Design<'_>, index: usize) -> Vec<Property> {
    let use_ = &design.symbols[index];
    let sheet = &design.sheets[use_.sheet];
    let mut properties: Vec<Property> = use_
        .symbol
        .properties
        .iter()
        .filter(|p| !is_mandatory(&p.name) && !p.private)
        .map(|p| Property {
            name: p.name.clone(),
            value: Some(design.shown_field(index, &p.name).unwrap_or_default()),
        })
        .collect();

    if sheet.sheet.is_some() {
        for field in &sheet.fields {
            properties.push(Property {
                name: field.name.clone(),
                value: Some(design.resolve_sheet_text(use_.sheet, &field.value)),
            });
        }
    } else {
        // A top-level sheet's fields: its name and file.
        properties.push(Property {
            name: SHEET_NAME_FIELD.to_owned(),
            value: Some(sheet.path.name.clone()),
        });
        properties.push(Property {
            name: SHEET_FILE_FIELD.to_owned(),
            value: Some(file_name(&sheet.path.file).to_owned()),
        });
    }

    let flags = [
        ("exclude_from_bom", use_.attributes.exclude_from_bom),
        ("exclude_from_sim", use_.attributes.exclude_from_sim),
        ("exclude_from_board", use_.attributes.exclude_from_board),
        ("exclude_from_pos_files", use_.own_attributes.exclude_from_pos_files),
        ("dnp", use_.attributes.dnp),
    ];

    for (name, set) in flags {
        if set {
            properties.push(Property { name: name.to_owned(), value: None });
        }
    }

    properties
}

/// How each variant changes symbol use `index` (in the design without variants).
fn component_variants(
    base: &Design<'_>,
    index: usize,
    variants: &[(&str, Design<'_>)],
) -> Vec<ComponentVariant> {
    let use_ = &base.symbols[index];
    let mut out = Vec::new();

    for (name, variant) in variants {
        let Some(effective) = variant.symbols.get(index) else { continue };
        let mut properties = Vec::new();
        let mut flag = |name: &str, base: bool, effective: bool| {
            if base != effective {
                properties.push(Property {
                    name: name.to_owned(),
                    value: Some(if effective { "1" } else { "0" }.to_owned()),
                });
            }
        };

        flag("dnp", use_.attributes.dnp, effective.attributes.dnp);
        flag(
            "exclude_from_bom",
            use_.attributes.exclude_from_bom,
            effective.attributes.exclude_from_bom,
        );
        flag(
            "exclude_from_sim",
            use_.attributes.exclude_from_sim,
            effective.attributes.exclude_from_sim,
        );
        flag(
            "exclude_from_pos_files",
            use_.own_attributes.exclude_from_pos_files,
            effective.own_attributes.exclude_from_pos_files,
        );

        let own = use_.instance.and_then(|instance| instance.variants.get(*name));
        let override_ = own.and_then(|v| v.symbol_override.as_deref());

        if let Some(symbol) = override_ {
            properties.push(Property {
                name: "symbol_override".to_owned(),
                value: Some(symbol.to_owned()),
            });
        }

        let mut fields = Vec::new();

        if let Some(own) = own.filter(|v| !v.fields.is_empty() || v.symbol_override.is_some()) {
            let resolve = |text: &str| unescape(&variant.resolve_symbol_text(index, text));

            for (field, value) in &own.fields {
                if *value != use_.field(field).unwrap_or_default() {
                    fields.push(NameValue { name: unescape(field), value: resolve(value) });
                }
            }

            if override_.is_some() {
                for property in &use_.symbol.properties {
                    if own.fields.contains_key(&property.name) {
                        continue;
                    }

                    let base_value = use_.field(&property.name).unwrap_or_default();
                    let value = effective.field(&property.name).unwrap_or_default();

                    if value != base_value {
                        fields.push(NameValue {
                            name: unescape(&property.name),
                            value: resolve(value),
                        });
                    }
                }

                // Fields only the replacement symbol has.
                for property in effective.variant_lib_symbol.iter().flat_map(|lib| &lib.properties)
                {
                    let on_symbol = is_mandatory(&property.name)
                        || use_.symbol.properties.iter().any(|p| p.name == property.name);

                    if on_symbol
                        || own.fields.contains_key(&property.name)
                        || property.value.is_empty()
                    {
                        continue;
                    }

                    fields.push(NameValue {
                        name: unescape(&property.name),
                        value: resolve(&property.value),
                    });
                }
            }
        }

        if !properties.is_empty() || !fields.is_empty() {
            out.push(ComponentVariant { name: (*name).to_owned(), properties, fields });
        }
    }

    out
}

/// The component classes of symbol use `index` and the other units of its part, sorted.
fn component_classes(design: &Design<'_>, index: usize) -> Vec<String> {
    let use_ = &design.symbols[index];
    let mut classes = BTreeSet::new();
    let mut add = |at: usize| {
        if let Some(class) = design.shown_field(at, COMPONENT_CLASS_FIELD).filter(|c| !c.is_empty())
        {
            classes.insert(class);
        }
    };

    add(index);

    if use_.unit_count() > 1 {
        let reference = use_.reference.to_lowercase();

        for (other, symbol) in design.symbols.iter().enumerate() {
            if symbol.reference.to_lowercase() == reference && symbol.unit != use_.unit {
                add(other);
            }
        }
    }

    classes.into_iter().collect()
}

/// The units of a component's part, with their pins, from the library symbol each placed unit
/// uses (KiCad's `GetUnitPinInfo`).
fn component_units(design: &Design<'_>, primary: usize, extras: &[usize]) -> Vec<UnitPins> {
    let Some(lib) = design.symbols[primary].lib_symbol else { return Vec::new() };
    let mut by_unit: HashMap<i32, &Symbol> = HashMap::new();

    for &index in [primary].iter().chain(extras) {
        let use_ = &design.symbols[index];

        if let Some(unit_lib) = use_.lib_symbol.filter(|_| use_.unit > 0) {
            by_unit.entry(use_.unit).or_insert(unit_lib);
        }
    }

    let defaults = unit_pins(lib);

    defaults
        .into_iter()
        .enumerate()
        .map(|(at, default)| {
            let unit = i32::try_from(at + 1).unwrap_or(i32::MAX);

            by_unit
                .get(&unit)
                .and_then(|unit_lib| unit_pins(unit_lib).into_iter().nth(at))
                .unwrap_or(default)
        })
        .collect()
}

/// A library symbol's units, each with its name and the numbers of its pins (and those common to
/// all units), by position.
fn unit_pins(lib: &Symbol) -> Vec<UnitPins> {
    let count = lib.unit_count().max(1);

    (1..=count)
        .map(|unit| {
            let name = lib
                .units
                .iter()
                .find(|u| u.unit == unit && u.display_name.is_some())
                .and_then(|u| u.display_name.clone())
                .unwrap_or_else(|| letter_sub_reference(unit));

            let mut pins: Vec<(i64, i64, &str)> = lib
                .units
                .iter()
                .filter(|u| u.unit == 0 || u.unit == unit)
                .flat_map(|u| u.items.iter().filter_map(|item| item.as_pin()))
                .map(|pin| (pin.position.x.to_i64(), -pin.position.y.to_i64(), pin.number.as_str()))
                .collect();
            sort_leniently(&mut pins, |a, b| (a.0, a.1).cmp(&(b.0, b.1)));

            let mut seen = HashSet::new();
            let pins = pins
                .into_iter()
                .filter(|(_, _, number)| !number.is_empty() && seen.insert(*number))
                .map(|(_, _, number)| number.to_owned())
                .collect();

            UnitPins { name, pins }
        })
        .collect()
}

/// A unit's letters (KiCad's `LetterSubReference` from `A`): `A` … `Z`, then `AA`, `AB`, ….
fn letter_sub_reference(unit: u32) -> String {
    let mut unit = unit.max(1);
    let mut letters = Vec::new();

    loop {
        let index = (unit - 1) % 26;
        letters.push(char::from(b'A' + u8::try_from(index).unwrap_or(0)));
        unit = (unit - index) / 26;

        if unit == 0 {
            break;
        }
    }

    letters.iter().rev().collect()
}

/// A library part, as listed (KiCad's `makeLibParts`).
fn lib_part((lib, part): PartKey, symbol: &Symbol) -> LibPart {
    let field = |name: &str| symbol.property(name).map(|p| p.value.clone()).unwrap_or_default();
    let mut fields: Vec<NameValue> = MANDATORY_FIELDS
        .iter()
        .map(|name| NameValue { name: (*name).to_owned(), value: field(name) })
        .collect();

    for property in &symbol.properties {
        if !is_mandatory(&property.name) && !LIBRARY_ATTRIBUTES.contains(&property.name.as_str()) {
            fields.push(NameValue { name: property.name.clone(), value: property.value.clone() });
        }
    }

    let mut pins: Vec<&kanga_kicad_symbol::Pin> = symbol.pins().collect();
    sort_leniently(&mut pins, |a, b| str_num_cmp(&a.number, &b.number, true));
    pins.dedup_by(|b, a| a.number == b.number);

    LibPart {
        lib,
        part,
        description: field("Description"),
        docs: field("Datasheet"),
        footprints: symbol.footprint_filters.iter().filter(|f| !f.is_empty()).cloned().collect(),
        fields,
        pins: pins
            .into_iter()
            .map(|pin| LibPin {
                num: pin.number.clone(),
                name: pin.name.clone(),
                pin_type: pin.electrical_type.keyword().to_owned(),
            })
            .collect(),
    }
}

/// The header: the source, the project's text variables, and the sheets.
fn header(design: &Design<'_>, paths: &SheetPaths, options: &NetlistOptions) -> Header {
    let variables: &BTreeMap<String, String> = &design.text_variables;
    let expand = |text: &str| expand_variables(text, variables);

    let sheets = design
        .sheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| {
            let block = sheet.schematic.map(|s| s.title_block.clone()).unwrap_or_default();

            SheetInfo {
                number: index + 1,
                name: paths.names[index].clone(),
                tstamps: paths.tstamps[index].clone(),
                title_block: TitleBlock {
                    title: expand(&block.title),
                    company: expand(&block.company),
                    rev: expand(&block.revision),
                    date: expand(&block.date),
                    source: file_name(&sheet.path.file).to_owned(),
                    comments: block.comments.iter().map(|c| expand(c)).collect(),
                },
            }
        })
        .collect();

    Header {
        source: options.source.clone(),
        date: options.date.clone(),
        tool: options.tool.clone(),
        text_variables: variables
            .iter()
            .map(|(name, value)| NameValue { name: name.clone(), value: value.clone() })
            .collect(),
        sheets,
    }
}

/// `text` with the project's text variables (`${NAME}`) replaced (KiCad's `ExpandTextVars` with
/// only a project); others are kept as written.
fn expand_variables(text: &str, variables: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];

        match after.find('}') {
            Some(end) => {
                let name = &after[..end];

                match variables.get(name) {
                    Some(value) => out.push_str(value),
                    None => out.push_str(&rest[start..start + 3 + end]),
                }

                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }

    out.push_str(rest);
    out
}

/// The file name of `path`, without directories.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The groups of each sheet use (KiCad's `makeGroups`).
fn groups(design: &Design<'_>, paths: &SheetPaths) -> Vec<Group> {
    let mut uses: HashMap<&str, usize> = HashMap::new();

    for sheet in &design.sheets {
        *uses.entry(sheet.path.file.as_str()).or_default() += 1;
    }

    let mut out = Vec::new();

    for (index, sheet) in design.sheets.iter().enumerate() {
        let Some(schematic) = sheet.schematic else { continue };
        let prefix = &paths.tstamps[index];

        for item in &schematic.items {
            let Item::Group(group) = item else { continue };
            let name = if uses.get(sheet.path.file.as_str()).copied().unwrap_or(0) > 1 {
                format!("{} ({})", group.name, paths.names[index])
            } else {
                group.name.clone()
            };

            let mut members = Vec::new();

            for member in &group.members {
                let found = schematic.items.iter().find(|item| item.uuid() == Some(member));

                match found {
                    Some(Item::Symbol(_) | Item::Group(_)) => {
                        members.push(format!("{prefix}{member}"))
                    }
                    Some(Item::Sheet(_)) => {
                        let mut path = sheet.path.path.clone();
                        path.0.push(*member);

                        for (at, descendant) in design.sheets.iter().enumerate() {
                            if !descendant.path.path.0.starts_with(&path.0) {
                                continue;
                            }

                            for symbol in design.symbols_on(at) {
                                members
                                    .push(format!("{}{}", paths.tstamps[at], symbol.symbol.uuid));
                            }
                        }
                    }
                    _ => {}
                }
            }

            out.push(Group {
                name,
                uuid: format!("{prefix}{}", group.uuid),
                lib_id: group.lib_id.clone().unwrap_or_default(),
                members,
            });
        }
    }

    out
}

/// The nets with pins of listed symbols, by name (KiCad's `makeListOfNets`).
///
/// Pins are left out by the attributes in `design`, which for [`Flavor::Board`] is the design
/// without variants: KiCad filters nodes by its export variant, which is empty for the board
/// netlist, though it filters components by the selected variant.
fn nets(design: &Design<'_>, connectivity: &Connectivity, flavor: Flavor) -> Vec<Net> {
    let mut named: Vec<(String, &kanga_kicad_connectivity::Net)> = connectivity
        .nets
        .iter()
        .map(|net| {
            let name = if flavor == Flavor::Board { net.name.clone() } else { unescape(&net.name) };
            (name, net)
        })
        .collect();
    sort_leniently(&mut named, |a, b| str_num_cmp(&a.0, &b.0, false));

    let mut out = Vec::new();

    for (position, (name, net)) in named.into_iter().enumerate() {
        if net.kind != NetKind::Net {
            continue;
        }

        let reference =
            |pin: &NetPin| design.symbols.get(pin.symbol).map_or("", |s| s.reference.as_str());
        let mut pins: Vec<&NetPin> = net
            .pins
            .iter()
            .filter(|pin| {
                design.symbols.get(pin.symbol).is_some_and(|symbol| match flavor {
                    Flavor::Board => !symbol.attributes.exclude_from_board,
                    Flavor::Bom => !symbol.attributes.exclude_from_bom,
                    Flavor::Generic => true,
                })
            })
            .collect();

        sort_leniently(&mut pins, |a, b| {
            reference(a).cmp(reference(b)).then_with(|| a.number.cmp(&b.number))
        });
        pins.dedup_by(|b, a| reference(a) == reference(b) && a.number == b.number);

        // Pins of one symbol at one place with one name are stacked; a net of only those is as
        // good as a net of one pin. As in KiCad, which compares the pins' parent objects, the
        // symbol is the placed symbol, shared by every use of its sheet.
        let stacked = pins.windows(2).all(|pair| {
            let symbol = |pin: &NetPin| design.symbols.get(pin.symbol).map(|s| s.symbol);
            let same_symbol = match (symbol(pair[0]), symbol(pair[1])) {
                (Some(a), Some(b)) => ptr::eq(a, b),
                _ => false,
            };
            same_symbol && pair[0].position == pair[1].position && pair[0].name == pair[1].name
        });
        let no_connect = net.no_connect && (pins.len() == 1 || stacked);

        let nodes: Vec<Node> = pins
            .iter()
            .filter(|pin| !reference(pin).starts_with('#'))
            .map(|pin| {
                let mut pin_type = pin.pin_type.keyword().to_owned();

                if no_connect {
                    pin_type.push_str("+no_connect");
                }

                Node {
                    reference: reference(pin).to_owned(),
                    pin: pin.number.clone(),
                    pin_function: (!pin.name.is_empty())
                        .then(|| format!("{}_{}", pin.name, pin.number)),
                    pin_type,
                }
            })
            .collect();

        if !nodes.is_empty() {
            out.push(Net { code: position + 1, name, class: DEFAULT_NET_CLASS.to_owned(), nodes });
        }
    }

    out
}
