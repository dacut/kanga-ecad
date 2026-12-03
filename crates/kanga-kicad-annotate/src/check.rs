//! Checking annotation, as KiCad's `SCH_REFERENCE_LIST::CheckAnnotation` does (for the
//! electrical rules check, and before exports).

use {
    crate::reference::Reference,
    kanga_kicad_common::sort_leniently,
    kanga_kicad_design::Design,
    std::{cmp::Ordering, collections::BTreeMap, fmt},
};

/// What is wrong with a symbol's annotation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProblemKind {
    /// A symbol has no reference number (KiCad's `ERCE_UNANNOTATED`). KiCad reports only the
    /// first.
    Unannotated,

    /// A symbol uses a unit its definition does not have (`ERCE_EXTRA_UNITS`).
    ExtraUnits,

    /// Two symbols have the same reference and unit, or symbols sharing a reference have
    /// different numbers of units (`ERCE_DUPLICATE_REFERENCE`).
    DuplicateReference,

    /// Units sharing a reference have different values (`ERCE_DIFFERENT_UNIT_VALUE`).
    DifferentUnitValue,
}

/// A problem with the annotation, with KiCad's message for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    /// What is wrong.
    pub kind: ProblemKind,

    /// KiCad's description, such as `Duplicate items R1`.
    pub message: String,

    /// The symbol uses involved (indices in [`Design::symbols`]).
    pub symbols: Vec<usize>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message.trim_end())
    }
}

/// Checks the annotation of every symbol in `design` that is not a power symbol, as KiCad's
/// `SCHEMATIC::CheckAnnotateAll` does: the first symbol without a reference number (or using a
/// unit its symbol lacks), then duplicate references, references shared by symbols with
/// different numbers of units, and units with different values.
pub fn check_annotation(design: &Design<'_>) -> Vec<Problem> {
    let mut references: Vec<Reference> = (0..design.symbols.len())
        .filter(|&s| {
            let use_ = &design.symbols[s];
            !use_.is_power() && !use_.reference.starts_with('#')
        })
        .map(|s| Reference::new(design, s))
        .collect();

    sort_leniently(&mut references, sort_by_reference_and_value);

    for reference in &mut references {
        reference.split();

        if !has_number(reference) {
            reference.suffix.clear();
        }
    }

    let mut problems = Vec::new();
    let unit_name =
        |reference: &Reference, unit: i32| design.unit_name_of(reference.symbol, unit, true);
    let number_text =
        |r: &Reference| if r.number >= 0 { r.number_text.clone() } else { "?".to_owned() };

    for reference in &references {
        if reference.is_new {
            let message = if reference.unit > 0 && reference.unit_count > 1 {
                format!(
                    "Item not annotated: {}{} (unit {})",
                    reference.prefix,
                    number_text(reference),
                    reference.unit
                )
            } else {
                format!("Item not annotated: {}{}", reference.prefix, number_text(reference))
            };

            problems.push(problem(ProblemKind::Unannotated, message, &[reference]));
            break;
        }

        let has_definition = design.symbols[reference.symbol].lib_symbol.is_some();

        if has_definition && i64::from(reference.unit_count.max(1)) < i64::from(reference.unit) {
            let message = format!(
                "Error: symbol {}{}{} (unit {}) exceeds units defined ({})",
                reference.prefix,
                number_text(reference),
                unit_name(reference, reference.unit),
                reference.unit,
                reference.unit_count
            );

            problems.push(problem(ProblemKind::ExtraUnits, message, &[reference]));
            break;
        }
    }

    let same_base = |a: &Reference, b: &Reference| {
        a.compare_ref(b).is_eq() && a.number == b.number && a.suffix == b.suffix
    };

    let check_package = |first: &Reference, second: &Reference, problems: &mut Vec<Problem>| {
        if first.unit == second.unit {
            let multi = design.symbols[first.symbol].lib_symbol.is_some() && first.unit_count > 1;
            let message = format!(
                "Duplicate items {}{}{}{}\n",
                first.prefix,
                number_text(first),
                if multi { unit_name(first, first.unit) } else { String::new() },
                first.suffix
            );
            problems.push(problem(ProblemKind::DuplicateReference, message, &[first, second]));
            return;
        }

        let both_defined = design.symbols[first.symbol].lib_symbol.is_some()
            && design.symbols[second.symbol].lib_symbol.is_some();

        if both_defined && first.unit_count != second.unit_count {
            let message = format!(
                "Differing unit counts for item {}{}{}{} and {}{}{}{}\n",
                first.prefix,
                number_text(first),
                unit_name(first, first.unit),
                first.suffix,
                second.prefix,
                number_text(second),
                unit_name(first, second.unit),
                second.suffix
            );
            problems.push(problem(ProblemKind::DuplicateReference, message, &[first, second]));
            return;
        }

        // KiCad names the second unit with the first symbol's definition, in both messages.
        if first.compare_value(second).is_ne() {
            let message = format!(
                "Different values for {}{}{} ({}) and {}{}{} ({})",
                first.prefix,
                first.number,
                unit_name(first, first.unit) + &first.suffix,
                first.value,
                second.prefix,
                second.number,
                unit_name(first, second.unit) + &second.suffix,
                second.value
            );
            problems.push(problem(ProblemKind::DifferentUnitValue, message, &[first, second]));
        }
    };

    // As in KiCad, unannotated references take part too, so two `R?`s are also duplicates.
    for pair in references.windows(2) {
        if same_base(&pair[0], &pair[1]) {
            check_package(&pair[0], &pair[1], &mut problems);
        }
    }

    // Different splits of the same reference can name the same package.
    let mut composed: BTreeMap<String, BTreeMap<i32, usize>> = BTreeMap::new();

    for (at, reference) in references.iter().enumerate() {
        if reference.is_new {
            continue;
        }

        let key = format!("{}{}{}", reference.prefix, reference.number_text, reference.suffix);
        let units = composed.entry(key).or_default();
        let first = units.get(&reference.unit).or_else(|| units.values().next()).copied();

        if let Some(first) = first
            && !same_base(&references[first], reference)
        {
            check_package(&references[first], reference, &mut problems);
        }

        units.entry(reference.unit).or_insert(at);
    }

    problems
}

/// KiCad's `sortByRefAndValue`.
fn sort_by_reference_and_value(a: &Reference, b: &Reference) -> Ordering {
    a.compare_ref(b)
        .then_with(|| a.suffix.cmp(&b.suffix))
        .then_with(|| a.compare_value(b))
        .then(a.unit.cmp(&b.unit))
        .then(a.sheet_number.cmp(&b.sheet_number))
        .then(a.x.cmp(&b.x))
        .then(a.y.cmp(&b.y))
        .then(a.uuid.cmp(&b.uuid))
}

/// Whether the reference has a number once split, so that its sheet suffix counts
/// (`SCH_REFERENCE::hasRef`).
fn has_number(reference: &Reference) -> bool {
    !reference.is_new && reference.number >= 0
}

fn problem(kind: ProblemKind, message: String, references: &[&Reference]) -> Problem {
    Problem { kind, message, symbols: references.iter().map(|r| r.symbol).collect() }
}
