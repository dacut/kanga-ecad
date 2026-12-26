//! The bill of materials table, built as KiCad's symbol fields table builds it
//! (`SYMBOL_FIELDS_EDITOR_GRID_DATA_MODEL` and `FIELDS_TABLE_DATA_MODEL_BASE`).

use {
    crate::{
        BomField, BomFormat, BomPreset, FilterScope,
        compare::value_cmp,
        matcher::Matcher,
        refs::{SplitReference, format_ranges, ref_des_prefix, split_reference},
    },
    kanga_kicad_common::{sort_leniently, str_num_cmp},
    kanga_kicad_design::Design,
    kanga_kicad_schematic::SYMBOL_FIELDS,
    std::{
        cmp::Ordering,
        collections::{BTreeSet, HashMap},
    },
};

/// The number of symbols in a row.
pub const QUANTITY: &str = "${QUANTITY}";

/// The row's number, counting from 1 in the order written.
pub const ITEM_NUMBER: &str = "${ITEM_NUMBER}";

/// `DNP` for symbols that are not populated.
pub const DNP: &str = "${DNP}";

/// `Excluded from BOM` for symbols left out of the bill of materials.
pub const EXCLUDE_FROM_BOM: &str = "${EXCLUDE_FROM_BOM}";

/// `Excluded from board` for symbols left off the board.
pub const EXCLUDE_FROM_BOARD: &str = "${EXCLUDE_FROM_BOARD}";

/// `Excluded from simulation` for symbols left out of simulation.
pub const EXCLUDE_FROM_SIM: &str = "${EXCLUDE_FROM_SIM}";

/// `Excluded from position files` for symbols left out of position files.
pub const EXCLUDE_FROM_POS_FILES: &str = "${EXCLUDE_FROM_POS_FILES}";

/// What a table shows for a group whose symbols disagree on a value (KiCad's
/// `INDETERMINATE_STATE`); used only for sorting.
const MIXED: &str = "-- mixed values --";

/// Whether `name` is a generated value rather than a field: a single `${NAME}` or an
/// expression `@{...}` (KiCad's `IsGeneratedField`).
pub fn is_generated_field(name: &str) -> bool {
    if let Some(inner) = name.strip_prefix("${").and_then(|rest| rest.strip_suffix('}')) {
        return inner.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    }

    name.starts_with("@{") && name.ends_with('}') && name.len() >= 3
}

/// The heading KiCad gives a field by default: its name, with `${NAME}` written `NAME` (KiCad's
/// `GetGeneratedFieldDisplayName`).
pub fn default_label(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;

    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];

        match after.find('}') {
            Some(end) => {
                out.push_str(&after[..end]);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(after);
                rest = "";
            }
        }
    }

    out.push_str(rest);
    out
}

/// The columns KiCad's `kicad-cli sch export bom` starts from, before a preset is applied: the
/// fields every symbol has, the quantity and item number, the attributes, the user fields found
/// on the design's symbols (sorted), and the project's template fields.
pub fn available_fields(design: &Design<'_>) -> Vec<BomField> {
    let field = |name: &str, label: String| BomField::new(name, label, false, false);
    let mut fields: Vec<BomField> =
        SYMBOL_FIELDS.iter().map(|name| field(name, (*name).to_owned())).collect();

    for name in [QUANTITY, ITEM_NUMBER, DNP, EXCLUDE_FROM_BOM, EXCLUDE_FROM_BOARD, EXCLUDE_FROM_SIM]
    {
        fields.push(field(name, default_label(name)));
    }

    let user: BTreeSet<&str> = parts(design)
        .flat_map(|symbol| &design.symbols[symbol].symbol.properties)
        .filter(|p| !p.private && !SYMBOL_FIELDS.contains(&p.name.as_str()))
        .map(|p| p.name.as_str())
        .collect();

    for name in &user {
        fields.push(field(name, default_label(name)));
    }

    for name in design.template_field_names() {
        if !user.contains(name.as_str()) {
            fields.push(field(&name, default_label(&name)));
        }
    }

    fields
}

/// The symbol uses a bill of materials considers: those with a definition that are not power
/// symbols or otherwise virtual (KiCad's `SYMBOL_FILTER_NON_POWER`).
fn parts<'d>(design: &'d Design<'_>) -> impl Iterator<Item = usize> + 'd {
    design.symbols.iter().enumerate().filter_map(|(index, symbol)| {
        (symbol.lib_symbol.is_some() && !symbol.is_power() && !symbol.reference.starts_with('#'))
            .then_some(index)
    })
}

/// A column of the table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BomColumn {
    /// The field it shows.
    pub name: String,

    /// Its heading.
    pub label: String,
}

/// A row of the table: one part, or a group of parts that agree on the grouped fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BomRow {
    /// The symbol uses in the row (indices in [`Design::symbols`]), in reference order. The
    /// units of a symbol with several units are all listed.
    pub symbols: Vec<usize>,

    /// The row's number, from 1.
    pub item_number: usize,
}

/// A bill of materials: the rows of KiCad's symbol fields table for a preset.
#[derive(Clone, Debug)]
pub struct Bom<'d, 'a> {
    design: &'d Design<'a>,

    /// The columns written, in order.
    pub columns: Vec<BomColumn>,

    /// The rows, in order.
    pub rows: Vec<BomRow>,

    /// Every column, written or not, with whether it groups rows.
    all_columns: Vec<BomField>,
    items: HashMap<usize, Item>,
    filter: Option<(Matcher, FilterScope)>,
}

/// A symbol use's reference, as the table splits it.
#[derive(Clone, Debug)]
struct Item {
    split: SplitReference,
    identifier: String,

    /// The sheet suffix the reference composes with (empty if unannotated).
    suffix: String,
    multi_unit: bool,
}

impl<'d, 'a> Bom<'d, 'a> {
    /// The bill of materials `preset` describes for `design` (in its variant), as KiCad builds
    /// it.
    ///
    /// Symbols are grouped into a row when they are units of one part (sharing a reference) or,
    /// with [`group_symbols`](BomPreset::group_symbols), when they agree on every field marked
    /// [`group_by`](BomField::group_by); grouping by `Reference` groups by its letters.
    ///
    /// If the design's [budget](Design::budget) was not enough, symbols are missing here, too, so
    /// check that first. The table itself has no limit.
    pub fn new(design: &'d Design<'a>, preset: &BomPreset) -> Self {
        let mut all_columns = available_fields(design);
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();

        for column in &mut all_columns {
            column.show = false;
            column.group_by = false;
        }

        for field in &preset.fields {
            if field.name.is_empty() || !seen.insert(field.name.as_str()) {
                continue;
            }

            match all_columns.iter().position(|c| c.name == field.name) {
                Some(at) => all_columns[at] = field.clone(),
                None => all_columns.push(field.clone()),
            }

            ordered.push(field.name.as_str());
        }

        // The preset's columns first, in its order.
        all_columns
            .sort_by_key(|c| ordered.iter().position(|n| *n == c.name).unwrap_or(usize::MAX));

        let columns = all_columns
            .iter()
            .filter(|c| c.show)
            .map(|c| BomColumn { name: c.name.clone(), label: c.label.clone() })
            .collect();

        let items = parts(design)
            .map(|index| {
                let symbol = &design.symbols[index];
                let split = split_reference(&symbol.base_reference);
                let suffix = if split.has_number() {
                    symbol.reference.get(symbol.base_reference.len()..).unwrap_or_default()
                } else {
                    ""
                };

                let item = Item {
                    identifier: split.identifier(),
                    split,
                    suffix: suffix.to_owned(),
                    multi_unit: symbol.unit_count() > 1,
                };

                (index, item)
            })
            .collect();

        let filter = (!preset.filter.is_empty())
            .then(|| (Matcher::new(&preset.filter), preset.filter_scope));

        let mut bom = Self { design, columns, rows: Vec::new(), all_columns, items, filter };
        bom.build_rows(preset);
        bom.sort(preset);
        bom
    }

    /// The text of each row's cells, in [`columns`](Self::columns) order, as `format` writes
    /// them (its reference delimiters apply).
    pub fn cells(&self, format: &BomFormat) -> Vec<Vec<String>> {
        self.rows
            .iter()
            .map(|row| {
                self.columns
                    .iter()
                    .map(|column| self.export_value(row, &column.name, format))
                    .collect()
            })
            .collect()
    }

    /// The table as text in `format` (KiCad's `FIELDS_TABLE_DATA_MODEL_BASE::Export`): a line of
    /// headings, then a line for each row.
    pub fn write(&self, format: &BomFormat) -> String {
        let mut out = String::new();

        if self.columns.is_empty() {
            return out;
        }

        if format.include_byte_order_mark {
            out.push('\u{feff}');
        }

        let write_line = |out: &mut String, cells: &[String]| {
            for (at, cell) in cells.iter().enumerate() {
                let mut cell = cell.clone();

                if !format.keep_line_breaks {
                    cell.retain(|c| c != '\r' && c != '\n');
                }

                if !format.keep_tabs {
                    cell.retain(|c| c != '\t');
                }

                let delimiter = &format.string_delimiter;

                if !delimiter.is_empty() {
                    cell = cell.replace(delimiter.as_str(), &delimiter.repeat(2));
                }

                out.push_str(delimiter);
                out.push_str(&cell);
                out.push_str(delimiter);
                out.push_str(if at + 1 == cells.len() { "\n" } else { &format.field_delimiter });
            }
        };

        let labels: Vec<String> = self.columns.iter().map(|c| c.label.clone()).collect();
        write_line(&mut out, &labels);

        for row in self.cells(format) {
            write_line(&mut out, &row);
        }

        out
    }

    /// KiCad's `RebuildRows`: the parts that pass the filter and the attribute checks, grouped.
    fn build_rows(&mut self, preset: &BomPreset) {
        let mut rows: Vec<Vec<usize>> = Vec::new();
        let mut indices: Vec<usize> = self.items.keys().copied().collect();
        indices.sort_unstable();

        for index in indices {
            let attributes = self.design.symbols[index].attributes;

            if !self.matches_filter(index)
                || (preset.exclude_dnp && attributes.dnp)
                || (!preset.include_excluded_from_bom && attributes.exclude_from_bom)
            {
                continue;
            }

            if !preset.group_symbols && !self.items[&index].multi_unit {
                rows.push(vec![index]);
                continue;
            }

            // As in KiCad, only each row's first symbol is compared, so a part whose units
            // differ in a grouped field can be split across rows.
            let found = rows.iter().position(|row| {
                self.unit_match(index, row[0])
                    || (preset.group_symbols && self.group_match(index, row[0]))
            });

            match found {
                Some(at) => rows[at].push(index),
                None => rows.push(vec![index]),
            }
        }

        self.rows = rows.into_iter().map(|symbols| BomRow { symbols, item_number: 0 }).collect();
    }

    /// KiCad's `Sort`: each row's symbols by reference, then the rows by the sort column (and by
    /// reference among equals), numbered in that order.
    fn sort(&mut self, preset: &BomPreset) {
        let sorted: Vec<Vec<usize>> = self
            .rows
            .iter()
            .map(|row| {
                let mut symbols = row.symbols.clone();
                sort_leniently(&mut symbols, |a, b| self.cmp_items(*a, *b));
                symbols
            })
            .collect();

        for (row, symbols) in self.rows.iter_mut().zip(sorted) {
            row.symbols = symbols;
        }

        let sort_column = if self.all_columns.iter().any(|c| c.name == preset.sort_field) {
            preset.sort_field.clone()
        } else {
            "Reference".to_owned()
        };

        let keys: Vec<String> = self
            .rows
            .iter()
            .map(|row| self.display_value(row, &sort_column).trim().to_owned())
            .collect();
        let mut order: Vec<usize> = (0..self.rows.len()).collect();

        // KiCad's value comparison is not a total order (`1` equals `1V`, which equals `1x`, but
        // `1` comes before `1x`), so the rows are sorted with a sort that tolerates that. Values
        // it finds equal are ordered by reference, as identical ones are.
        sort_leniently(&mut order, |&a, &b| {
            let (lhs, rhs) = (&self.rows[a], &self.rows[b]);
            let (first_a, first_b) = (lhs.symbols[0], rhs.symbols[0]);

            let ordering = if keys[a] == keys[b] || sort_column == "Reference" {
                self.cmp_items(first_a, first_b)
            } else {
                value_cmp(&keys[a], &keys[b]).then_with(|| self.cmp_items(first_a, first_b))
            };

            if preset.sort_ascending { ordering } else { ordering.reverse() }
        });

        let mut rows: Vec<BomRow> = order.into_iter().map(|at| self.rows[at].clone()).collect();

        for (at, row) in rows.iter_mut().enumerate() {
            row.item_number = at + 1;
        }

        self.rows = rows;
    }

    /// KiCad's `cmpRowItems`: by reference (`StrNumCmp`, ignoring case), then by sheet suffix.
    fn cmp_items(&self, a: usize, b: usize) -> Ordering {
        let (a, b) = (&self.items[&a], &self.items[&b]);
        str_num_cmp(&a.identifier, &b.identifier, true).then_with(|| a.suffix.cmp(&b.suffix))
    }

    /// KiCad's `unitMatch`: two annotated uses with the same reference and suffix (units of one
    /// part).
    fn unit_match(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.items[&a], &self.items[&b]);
        a.split.number.is_some()
            && a.split.prefix == b.split.prefix
            && a.split.number == b.split.number
            && a.suffix == b.suffix
    }

    /// KiCad's `groupMatch`: whether two uses agree on every grouped column (references by their
    /// letters). False if no column is grouped.
    fn group_match(&self, a: usize, b: usize) -> bool {
        let mut grouped = false;

        for column in self.all_columns.iter().filter(|c| c.group_by) {
            let name = column.name.as_str();

            let same = if name == "Reference" {
                ref_des_prefix(&self.items[&a].identifier)
                    == ref_des_prefix(&self.items[&b].identifier)
            } else {
                self.resolved_value(a, name) == self.resolved_value(b, name)
            };

            if !same {
                return false;
            }

            grouped = true;
        }

        grouped
    }

    /// KiCad's `MatchesFilter`.
    fn matches_filter(&self, index: usize) -> bool {
        let Some((matcher, scope)) = &self.filter else { return true };

        if *scope == FilterScope::Reference {
            return matcher.find(&self.full_reference(index).to_lowercase());
        }

        self.all_columns
            .iter()
            .filter(|c| *scope == FilterScope::All || c.show)
            .any(|c| matcher.find(&self.resolved_value(index, &c.name).to_lowercase()))
    }

    /// The reference with its unit and own sheet's suffix (KiCad's `SCH_REFERENCE::GetFullRef`).
    fn full_reference(&self, index: usize) -> String {
        let item = &self.items[&index];
        let symbol = &self.design.symbols[index];
        let mut text = item.split.full();

        if item.multi_unit {
            text.push_str(&self.design.unit_name(index));
        }

        if item.split.has_number() {
            text.push_str(&self.design.sheets[symbol.sheet].ref_suffix);
        }

        text
    }

    /// The field's value for one symbol use as stored in the table (KiCad's
    /// `getLiveFieldValueForVariant`): the field's text as written in the design's variant, `1`
    /// or `0` for an attribute (the symbol's own), the name itself for a generated value, or
    /// `None` if the symbol has no such field.
    fn stored_value(&self, index: usize, name: &str) -> Option<String> {
        let symbol = &self.design.symbols[index];
        let flag = |on: bool| Some(if on { "1" } else { "0" }.to_owned());

        match name {
            DNP => return flag(symbol.own_attributes.dnp),
            // KiCad's table has no variant form of this one.
            EXCLUDE_FROM_BOARD => return flag(!symbol.symbol.on_board),
            EXCLUDE_FROM_BOM => return flag(symbol.own_attributes.exclude_from_bom),
            EXCLUDE_FROM_SIM => return flag(symbol.own_attributes.exclude_from_sim),
            EXCLUDE_FROM_POS_FILES => return flag(symbol.own_attributes.exclude_from_pos_files),
            _ => {}
        }

        if let Some(property) = symbol.symbol.property(name) {
            return (!property.private).then(|| symbol.field(name).unwrap_or_default().to_owned());
        }

        is_generated_field(name).then(|| name.to_owned())
    }

    /// The value shown for one symbol use (KiCad's `GetGroupedValue` with variables resolved):
    /// attributes as text (with those sheets force on), generated values computed, and text
    /// variables resolved.
    fn resolved_value(&self, index: usize, name: &str) -> String {
        let symbol = &self.design.symbols[index];
        let value = self.stored_value(index, name).unwrap_or_default();
        let sheet = self.design.sheets[symbol.sheet].attributes;

        let attribute = |own: bool, forced: bool, text: &str| {
            if own || forced { text.to_owned() } else { String::new() }
        };

        match name {
            DNP => return attribute(value == "1", sheet.dnp, "DNP"),
            EXCLUDE_FROM_BOARD => {
                return attribute(value == "1", sheet.exclude_from_board, "Excluded from board");
            }
            EXCLUDE_FROM_BOM => {
                return attribute(value == "1", sheet.exclude_from_bom, "Excluded from BOM");
            }
            EXCLUDE_FROM_SIM => {
                return attribute(value == "1", sheet.exclude_from_sim, "Excluded from simulation");
            }
            EXCLUDE_FROM_POS_FILES => {
                return attribute(value == "1", false, "Excluded from position files");
            }
            _ => {}
        }

        if is_generated_field(name) {
            // A field may itself be named like a generated value.
            return match symbol.symbol.property(name) {
                Some(property) if property.private => String::new(),
                Some(_) => self.design.shown_field(index, name).unwrap_or_default(),
                None => self.design.resolve_symbol_text(index, name),
            };
        }

        if value.contains("${") || value.contains("@{") {
            self.design.resolve_symbol_text(index, &value)
        } else {
            value
        }
    }

    /// A row's value as the table shows it, for sorting: the references (as ranges), the
    /// quantity, the item number, or the value its symbols share (or [`MIXED`]).
    fn display_value(&self, row: &BomRow, name: &str) -> String {
        self.grouped_value(row, name, ", ", "-", false)
    }

    /// A row's value as written (KiCad's `GetExportValue`): differing values are joined by `,`.
    fn export_value(&self, row: &BomRow, name: &str, format: &BomFormat) -> String {
        self.grouped_value(row, name, &format.ref_delimiter, &format.ref_range_delimiter, true)
    }

    /// KiCad's `GetGroupedValue`.
    fn grouped_value(
        &self,
        row: &BomRow,
        name: &str,
        ref_delimiter: &str,
        range_delimiter: &str,
        export: bool,
    ) -> String {
        if name == "Reference" || name == QUANTITY || name == ITEM_NUMBER {
            // Other units of the same part count once.
            let mut parts: Vec<usize> = row.symbols.clone();
            sort_leniently(&mut parts, |a, b| self.cmp_items(*a, *b));
            parts.dedup_by(|b, a| self.unit_match(*a, *b));

            return match name {
                "Reference" => {
                    let references: Vec<(String, String)> = parts
                        .iter()
                        .map(|p| (self.items[p].identifier.clone(), self.items[p].suffix.clone()))
                        .collect();
                    format_ranges(&references, ref_delimiter, range_delimiter)
                }
                QUANTITY => parts.len().to_string(),
                _ => row.item_number.to_string(),
            };
        }

        let values = row.symbols.iter().map(|&index| self.resolved_value(index, name));

        if export {
            let distinct: BTreeSet<String> = values.filter(|v| !v.is_empty()).collect();
            return distinct.into_iter().collect::<Vec<_>>().join(",");
        }

        let mut values = values;
        let first = values.next().unwrap_or_default();

        if values.any(|value| value != first) { MIXED.to_owned() } else { first }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_fields() {
        assert!(is_generated_field("${QUANTITY}"));
        assert!(is_generated_field("${SIM.TYPE}"));
        assert!(is_generated_field("@{1+2}"));
        assert!(!is_generated_field("Value"));
        assert!(!is_generated_field("${A B}"));
        assert!(!is_generated_field("x${A}"));
        assert_eq!(default_label("${QUANTITY}"), "QUANTITY");
        assert_eq!(default_label("Value"), "Value");
    }
}
