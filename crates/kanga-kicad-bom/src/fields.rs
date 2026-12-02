//! Presets from lists of field names, as `kicad-cli sch export bom` builds them from its
//! `--fields`, `--labels`, and `--group-by` options.

use {
    crate::{
        BomField, BomPreset, FilterScope, available_fields, default_label, is_generated_field,
    },
    kanga_kicad_design::Design,
};

/// The options of `kicad-cli sch export bom` that describe the table, with its defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct FieldList {
    /// The fields, in order (`--fields`). Generated values may be given without `${}`
    /// (`QUANTITY`); a name starting with `__` is a column that is not written; `*` stands for
    /// every field not otherwise listed.
    pub fields: Vec<String>,

    /// The headings, matching `fields` (`--labels`). Missing or empty ones default to the
    /// field's name.
    pub labels: Vec<String>,

    /// The fields symbols must agree on to share a row (`--group-by`).
    pub group_by: Vec<String>,

    /// The field rows are sorted by (`--sort-field`).
    pub sort_field: String,

    /// Whether rows are sorted in ascending order (`--sort-asc`).
    pub sort_ascending: bool,

    /// Only symbols matching this are included (`--filter`).
    pub filter: String,

    /// What the filter is matched against (`--filter-scope`).
    pub filter_scope: FilterScope,

    /// Whether symbols agreeing on the grouped fields share a row.
    pub group_symbols: bool,

    /// Whether symbols that are not populated are left out (`--exclude-dnp`).
    pub exclude_dnp: bool,
}

impl Default for FieldList {
    /// `kicad-cli`'s defaults: references, value, footprint, quantity, and DNP, headed `Refs`,
    /// `Value`, `Footprint`, `Qty`, and `DNP`, sorted by reference.
    fn default() -> Self {
        let list = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect();

        Self {
            fields: list(&["Reference", "Value", "Footprint", "QUANTITY", "DNP"]),
            labels: list(&["Refs", "Value", "Footprint", "Qty", "DNP"]),
            group_by: Vec::new(),
            sort_field: "Reference".to_owned(),
            sort_ascending: true,
            filter: String::new(),
            filter_scope: FilterScope::Reference,
            group_symbols: true,
            exclude_dnp: false,
        }
    }
}

impl FieldList {
    /// These options with `fields` and `labels` (comma-separated, as on the command line).
    pub fn with_fields(mut self, fields: &str, labels: &str) -> Self {
        self.fields = split_list(fields);
        self.labels = split_list(labels);
        self
    }

    /// These options with `group_by` (comma-separated).
    pub fn with_group_by(mut self, group_by: &str) -> Self {
        self.group_by = split_list(group_by);
        self
    }

    /// These options leaving out symbols that are not populated, or not.
    pub fn exclude_dnp(mut self, exclude: bool) -> Self {
        self.exclude_dnp = exclude;
        self
    }

    /// The preset these options describe for `design`, as KiCad's `JobExportBom` builds it.
    pub fn to_preset(&self, design: &Design<'_>) -> BomPreset {
        let available = available_fields(design);
        let normalize = |name: &str| normalize_field_name(name, &available);
        let mut preset = BomPreset::default();
        let mut label_index = 0;

        for raw in &self.fields {
            let name = normalize(raw);

            if name.is_empty() {
                label_index += 1;
                continue;
            }

            // Every field not otherwise listed, before or after.
            if name == "*" {
                for field in &available {
                    let present = preset.fields.iter().any(|f| f.name == field.name);
                    // As in KiCad, a later hidden `__Name` does not count, so the wildcard shows
                    // that field (and the hidden entry, a duplicate, is ignored).
                    let later = self.fields.iter().any(|other| normalize(other) == field.name);

                    if !present && !later {
                        preset.fields.push(BomField::new(&field.name, &field.name, true, false));
                    }
                }

                continue;
            }

            let (hidden, name) = match name.strip_prefix("__") {
                Some(rest) => (true, normalize(rest)),
                None => (false, name),
            };

            let label = match self.labels.get(label_index).filter(|l| !l.is_empty()) {
                Some(label) => label.clone(),
                None if is_generated_field(&name) => default_label(&name),
                None => name.clone(),
            };

            preset.fields.push(BomField::new(name, label, !hidden, false));
            label_index += 1;
        }

        for raw in &self.group_by {
            let name = normalize(raw.strip_prefix("__").unwrap_or(raw));

            if name.is_empty() {
                continue;
            }

            match preset.fields.iter_mut().find(|f| f.name == name) {
                Some(field) => field.group_by = true,
                None => {
                    let label = default_label(&name);
                    preset.fields.push(BomField::new(name, label, false, true));
                }
            }
        }

        preset.sort_ascending = self.sort_ascending;
        preset.sort_field = normalize(&self.sort_field);
        preset.filter = self.filter.clone();
        preset.filter_scope = self.filter_scope;
        preset.group_symbols = self.group_symbols;
        preset.exclude_dnp = self.exclude_dnp;
        preset
    }
}

/// `kicad-cli`'s `normalizeFieldName`: a bare generated value (`QUANTITY`) becomes `${QUANTITY}`
/// when the table has that column.
fn normalize_field_name(name: &str, available: &[BomField]) -> String {
    if name.is_empty() || is_generated_field(name) {
        return name.to_owned();
    }

    let wrapped = format!("${{{name}}}");

    if is_generated_field(&wrapped) && available.iter().any(|f| f.name == wrapped) {
        wrapped
    } else {
        name.to_owned()
    }
}

/// A comma-separated list, as `kicad-cli` splits its options (`wxStringTokenizer`): empty
/// items in the middle are kept, but not one at the end.
fn split_list(text: &str) -> Vec<String> {
    let mut items: Vec<String> = text.split(',').map(str::to_owned).collect();

    if items.last().is_some_and(String::is_empty) {
        items.pop();
    }

    items
}
