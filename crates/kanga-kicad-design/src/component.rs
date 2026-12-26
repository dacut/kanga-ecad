//! Components: the parts a design is built from, each one or more units of a symbol.

use {
    crate::{DesignSymbol, Field},
    kanga_kicad_common::{Uuid, sort_leniently, str_num_cmp},
    kanga_kicad_schematic::SYMBOL_FIELDS,
    std::collections::HashMap,
};

/// A component: the symbol uses that share a reference and stand for one part.
///
/// The units of a symbol with several units are one component when they share a reference;
/// every other symbol use is a component of its own.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Component {
    /// The reference (KiCad's `GetRef`), such as `U1`.
    pub reference: String,

    /// The indices in [`Design::symbols`](crate::Design::symbols) of its units, by unit and
    /// then UUID.
    pub units: Vec<usize>,

    /// The `Value`.
    pub value: String,

    /// The `Footprint`.
    pub footprint: String,

    /// The `Datasheet`.
    pub datasheet: String,

    /// The `Description`.
    pub description: String,

    /// The fields other than those every symbol has, leaving out private ones, in the order
    /// they were first found.
    pub fields: Vec<Field>,
}

impl Component {
    /// The field named `name`: one of [`fields`](Self::fields), or one of the fields every
    /// symbol has (except `Reference`).
    pub fn field(&self, name: &str) -> Option<&str> {
        match name {
            "Value" => Some(&self.value),
            "Footprint" => Some(&self.footprint),
            "Datasheet" => Some(&self.datasheet),
            "Description" => Some(&self.description),
            _ => self.fields.iter().find(|f| f.name == name).map(|f| f.value.as_str()),
        }
    }
}

/// Groups `symbols` into components, as KiCad's netlist exporters do.
///
/// Symbols whose definition is missing and those whose reference starts with `#` are left out.
/// The units of a symbol with several units are grouped by reference, unless they are
/// unannotated (their reference, before any sheet suffix, ends in `?`).
/// Components are ordered by the first sheet use one of their units is on, then by reference
/// (KiCad's `StrNumCmp`, ignoring case).
pub(crate) fn group_components(symbols: &[DesignSymbol<'_>]) -> Vec<Component> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut by_reference: HashMap<&str, usize> = HashMap::new();

    for (index, symbol) in symbols.iter().enumerate() {
        if symbol.lib_symbol.is_none() || symbol.is_virtual() {
            continue;
        }

        // A sheet's suffix may end in `?` too; only the reference itself marks it unannotated.
        let shared = symbol.unit_count() > 1 && !symbol.base_reference.ends_with('?');

        match by_reference.get(symbol.reference.as_str()).filter(|_| shared) {
            Some(&group) => groups[group].push(index),
            None => {
                if shared {
                    by_reference.insert(&symbol.reference, groups.len());
                }

                groups.push(vec![index]);
            }
        }
    }

    let rank = |index: usize| (symbols[index].unit, symbols[index].symbol.uuid);

    let mut components: Vec<(usize, Component)> = groups
        .into_iter()
        .map(|mut units| {
            let first_sheet = units.iter().map(|&i| symbols[i].sheet).min().unwrap_or_default();
            let component = merge_fields(symbols, &units);
            units.sort_by_key(|&i| rank(i));
            (first_sheet, Component { units, ..component })
        })
        .collect();

    sort_leniently(&mut components, |(sheet_a, a), (sheet_b, b)| {
        sheet_a.cmp(sheet_b).then_with(|| str_num_cmp(&a.reference, &b.reference, true))
    });

    components.into_iter().map(|(_, component)| component).collect()
}

/// The component's fields, as KiCad's `NETLIST_EXPORTER_XML::addSymbolFields` chooses them: of
/// a symbol with several units, each field from the lowest unit (then UUID) where it is not
/// empty.
fn merge_fields(symbols: &[DesignSymbol<'_>], units: &[usize]) -> Component {
    type Rank = (i32, Uuid);

    let mut component = Component {
        reference: units.first().map(|&i| symbols[i].reference.clone()).unwrap_or_default(),
        ..Component::default()
    };

    let mut mandatory: [Option<Rank>; 4] = [None; 4];
    let mut ranks: Vec<(bool, Rank)> = Vec::new();
    let mut by_name: HashMap<&str, usize> = HashMap::new();

    for &index in units {
        let symbol = &symbols[index];
        let rank = (symbol.unit, symbol.symbol.uuid);
        let slots = [
            (symbol.value(), &mut component.value),
            (symbol.footprint(), &mut component.footprint),
            (symbol.datasheet(), &mut component.datasheet),
            (symbol.description(), &mut component.description),
        ];

        for ((candidate, slot), best) in slots.into_iter().zip(&mut mandatory) {
            if !candidate.is_empty() && best.is_none_or(|best| rank < best) {
                *slot = candidate.to_owned();
                *best = Some(rank);
            }
        }

        for field in &symbol.fields {
            if field.private || SYMBOL_FIELDS.contains(&field.name.as_str()) {
                continue;
            }

            // An empty value ranks after any text, so it never hides another unit's.
            let field_rank = (field.value.is_empty(), rank);

            match by_name.get(field.name.as_str()).copied() {
                Some(at) if field_rank < ranks[at] => {
                    component.fields[at].value = field.value.clone();
                    ranks[at] = field_rank;
                }
                Some(_) => {}
                None => {
                    by_name.insert(&field.name, ranks.len());
                    component.fields.push(field.clone());
                    ranks.push(field_rank);
                }
            }
        }
    }

    component
}
