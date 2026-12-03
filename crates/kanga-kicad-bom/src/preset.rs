//! What a bill of materials contains and how it is written: KiCad's `BOM_PRESET` and
//! `BOM_FMT_PRESET`, as kept in the project file.

use {kanga_kicad_json::Json, kanga_kicad_project::ProjectFile, std::collections::BTreeMap};

/// One column of a bill of materials: a field (or generated value such as `${QUANTITY}`), its
/// heading, and whether it is shown and grouped by.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct BomField {
    /// The field's name: a symbol field, or a generated value such as `${QUANTITY}`,
    /// `${ITEM_NUMBER}`, `${DNP}`, or `${FOOTPRINT_LIBRARY}`.
    pub name: String,

    /// The column's heading.
    pub label: String,

    /// Whether the column is written.
    pub show: bool,

    /// Whether symbols must agree on this field to share a row.
    pub group_by: bool,
}

impl BomField {
    /// A field with a heading.
    pub fn new(
        name: impl Into<String>,
        label: impl Into<String>,
        show: bool,
        group_by: bool,
    ) -> Self {
        Self { name: name.into(), label: label.into(), show, group_by }
    }

    fn from_json(json: &Json) -> Option<Self> {
        Some(Self {
            name: json.get("name")?.as_str()?.to_owned(),
            label: json.get("label")?.as_str()?.to_owned(),
            show: json.get("show")?.as_bool()?,
            group_by: json.get("group_by")?.as_bool()?,
        })
    }

    fn to_json(&self) -> Json {
        object([
            ("name", Json::String(self.name.clone())),
            ("label", Json::String(self.label.clone())),
            ("show", Json::Bool(self.show)),
            ("group_by", Json::Bool(self.group_by)),
        ])
    }
}

/// What a filter is matched against.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FilterScope {
    /// The reference, with the unit (`U1A`).
    #[default]
    Reference,

    /// Every column shown.
    Visible,

    /// Every column.
    All,
}

impl FilterScope {
    const KEYWORDS: [(Self, &'static str); 3] =
        [(Self::Reference, "reference"), (Self::Visible, "visible"), (Self::All, "all")];

    /// The scope's name in the project file and on KiCad's command line.
    pub fn keyword(self) -> &'static str {
        Self::KEYWORDS.iter().find(|(scope, _)| *scope == self).map_or("reference", |(_, k)| k)
    }

    /// The scope named `keyword`, if there is one.
    pub fn from_keyword(keyword: &str) -> Option<Self> {
        Self::KEYWORDS.iter().find(|(_, k)| *k == keyword).map(|(scope, _)| *scope)
    }
}

/// What a bill of materials contains (KiCad's `BOM_PRESET`).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BomPreset {
    /// The preset's name.
    pub name: String,

    /// The columns, in order. Fields that are not listed are not written.
    pub fields: Vec<BomField>,

    /// The field rows are sorted by; the reference if it is not a column.
    pub sort_field: String,

    /// Whether rows are sorted in ascending order.
    pub sort_ascending: bool,

    /// Only symbols matching this are included (see [`FilterScope`]); empty for all. Matching
    /// ignores case, and takes wildcards (`*` and `?`) and, written as `/pattern/` or
    /// `^pattern$`, regular expressions.
    pub filter: String,

    /// What the filter is matched against.
    pub filter_scope: FilterScope,

    /// Whether symbols that agree on every grouped field share a row.
    pub group_symbols: bool,

    /// Whether symbols that are not populated are left out.
    pub exclude_dnp: bool,

    /// Whether symbols excluded from the bill of materials are included anyway.
    pub include_excluded_from_bom: bool,
}

impl Default for BomPreset {
    /// An empty preset, sorted by reference and grouping symbols.
    fn default() -> Self {
        Self {
            name: String::new(),
            fields: Vec::new(),
            sort_field: "Reference".to_owned(),
            sort_ascending: true,
            filter: String::new(),
            filter_scope: FilterScope::Reference,
            group_symbols: true,
            exclude_dnp: false,
            include_excluded_from_bom: false,
        }
    }
}

impl BomPreset {
    /// KiCad's built-in presets: "Default Editing", "Grouped By Value", "Grouped By Value and
    /// Footprint", and "Attributes".
    pub fn built_in() -> Vec<Self> {
        let field =
            |name: &str, label: &str, show, group_by| BomField::new(name, label, show, group_by);
        let preset = |name: &str, fields, include_excluded_from_bom| Self {
            name: name.to_owned(),
            fields,
            include_excluded_from_bom,
            ..Self::default()
        };

        vec![
            preset(
                "Default Editing",
                vec![
                    field("Reference", "Reference", true, false),
                    field("${QUANTITY}", "Qty", true, false),
                    field("Value", "Value", true, true),
                    field("${DNP}", "DNP", true, true),
                    field("${EXCLUDE_FROM_BOM}", "Exclude from BOM", true, true),
                    field("${EXCLUDE_FROM_BOARD}", "Exclude from Board", true, true),
                    field("${EXCLUDE_FROM_SIM}", "Exclude from Simulation", true, true),
                    field("${EXCLUDE_FROM_POS_FILES}", "Exclude from Position Files", true, true),
                    field("Footprint", "Footprint", true, true),
                    field("Datasheet", "Datasheet", true, false),
                ],
                true,
            ),
            preset(
                "Grouped By Value",
                vec![
                    field("Reference", "Reference", true, false),
                    field("Value", "Value", true, true),
                    field("Datasheet", "Datasheet", true, false),
                    field("Footprint", "Footprint", true, false),
                    field("${QUANTITY}", "Qty", true, false),
                    field("${DNP}", "DNP", true, true),
                ],
                false,
            ),
            preset(
                "Grouped By Value and Footprint",
                vec![
                    field("Reference", "Reference", true, false),
                    field("Value", "Value", true, true),
                    field("Datasheet", "Datasheet", true, false),
                    field("Footprint", "Footprint", true, true),
                    field("${QUANTITY}", "Qty", true, false),
                    field("${DNP}", "DNP", true, true),
                ],
                false,
            ),
            preset(
                "Attributes",
                vec![
                    field("Reference", "Reference", true, false),
                    field("Value", "Value", true, true),
                    field("Datasheet", "Datasheet", false, false),
                    field("Footprint", "Footprint", false, true),
                    field("${DNP}", "Do Not Place", true, false),
                    field("${EXCLUDE_FROM_BOM}", "Exclude from BOM", true, false),
                    field("${EXCLUDE_FROM_BOARD}", "Exclude from Board", true, false),
                    field("${EXCLUDE_FROM_SIM}", "Exclude from Simulation", true, false),
                    field("${EXCLUDE_FROM_POS_FILES}", "Exclude from Position Files", true, false),
                ],
                true,
            ),
        ]
    }

    /// The preset named `name`: one of the project's (`schematic.bom_presets`), or else a
    /// built-in one, as `kicad-cli sch export bom --preset` finds it.
    pub fn find(file: &ProjectFile, name: &str) -> Option<Self> {
        let project = Self::project_presets(file).into_iter().rev().find(|p| p.name == name);
        project.or_else(|| Self::built_in().into_iter().find(|p| p.name == name))
    }

    /// The project's own presets (`schematic.bom_presets`). Entries KiCad could not read are
    /// skipped.
    pub fn project_presets(file: &ProjectFile) -> Vec<Self> {
        list(file, "bom_presets").filter_map(Self::from_json).collect()
    }

    /// The settings last used in KiCad's symbol fields table (`schematic.bom_settings`), if
    /// recorded.
    pub fn project_settings(file: &ProjectFile) -> Option<Self> {
        Self::from_json(file.json.pointer(&["schematic", "bom_settings"])?)
    }

    /// Reads a preset as KiCad's `from_json` does, or `None` if a required entry is missing.
    pub fn from_json(json: &Json) -> Option<Self> {
        let fields = match json.get("fields_ordered") {
            Some(fields) => {
                fields.as_array()?.iter().map(BomField::from_json).collect::<Option<_>>()?
            }
            None => Vec::new(),
        };

        Some(Self {
            name: json.get("name")?.as_str()?.to_owned(),
            fields,
            sort_field: json.get("sort_field")?.as_str()?.to_owned(),
            sort_ascending: json.get("sort_asc")?.as_bool()?,
            filter: json.get("filter_string")?.as_str()?.to_owned(),
            // nlohmann reads an unknown name as the first scope.
            filter_scope: json.get("filter_scope").map_or(
                Some(FilterScope::Reference),
                |scope| {
                    Some(scope.as_str().and_then(FilterScope::from_keyword).unwrap_or_default())
                },
            )?,
            group_symbols: json.get("group_symbols")?.as_bool()?,
            exclude_dnp: json.get("exclude_dnp")?.as_bool()?,
            include_excluded_from_bom: json
                .get("include_excluded_from_bom")
                .and_then(Json::as_bool)
                .unwrap_or(false),
        })
    }

    /// The preset as KiCad writes it in the project file.
    pub fn to_json(&self) -> Json {
        object([
            ("name", Json::String(self.name.clone())),
            ("fields_ordered", Json::Array(self.fields.iter().map(BomField::to_json).collect())),
            ("sort_field", Json::String(self.sort_field.clone())),
            ("sort_asc", Json::Bool(self.sort_ascending)),
            ("filter_string", Json::String(self.filter.clone())),
            ("filter_scope", Json::String(self.filter_scope.keyword().to_owned())),
            ("group_symbols", Json::Bool(self.group_symbols)),
            ("exclude_dnp", Json::Bool(self.exclude_dnp)),
            ("include_excluded_from_bom", Json::Bool(self.include_excluded_from_bom)),
        ])
    }
}

/// How a bill of materials is written (KiCad's `BOM_FMT_PRESET`).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BomFormat {
    /// The format's name.
    pub name: String,

    /// What separates fields (`,` for CSV).
    pub field_delimiter: String,

    /// What surrounds each field (`"` for CSV); doubled where it appears in a field. May be empty.
    pub string_delimiter: String,

    /// What separates references in a row (`,`).
    pub ref_delimiter: String,

    /// What joins the ends of a run of consecutive references (`-` gives `R1-R4`); empty to list
    /// them all.
    pub ref_range_delimiter: String,

    /// Whether tabs in fields are kept, rather than removed.
    pub keep_tabs: bool,

    /// Whether line breaks in fields are kept, rather than removed.
    pub keep_line_breaks: bool,

    /// Whether the output starts with a UTF-8 byte order mark.
    pub include_byte_order_mark: bool,
}

impl Default for BomFormat {
    /// CSV, as `kicad-cli` writes it by default: comma-separated, quoted, and with reference
    /// ranges (`R1-R4`).
    fn default() -> Self {
        Self { ref_range_delimiter: "-".to_owned(), ..Self::csv() }
    }
}

impl BomFormat {
    /// KiCad's built-in "CSV" format.
    pub fn csv() -> Self {
        Self {
            name: "CSV".to_owned(),
            field_delimiter: ",".to_owned(),
            string_delimiter: "\"".to_owned(),
            ref_delimiter: ",".to_owned(),
            ref_range_delimiter: String::new(),
            keep_tabs: false,
            keep_line_breaks: false,
            include_byte_order_mark: false,
        }
    }

    /// KiCad's built-in "TSV" format.
    pub fn tsv() -> Self {
        Self {
            name: "TSV".to_owned(),
            field_delimiter: "\t".to_owned(),
            string_delimiter: String::new(),
            ..Self::csv()
        }
    }

    /// KiCad's built-in "Semicolons" format.
    pub fn semicolons() -> Self {
        Self {
            name: "Semicolons".to_owned(),
            field_delimiter: ";".to_owned(),
            string_delimiter: "'".to_owned(),
            ..Self::csv()
        }
    }

    /// KiCad's built-in formats.
    pub fn built_in() -> Vec<Self> {
        vec![Self::csv(), Self::tsv(), Self::semicolons()]
    }

    /// The format named `name`: one of the project's (`schematic.bom_fmt_presets`), or else a
    /// built-in one, as `kicad-cli sch export bom --format-preset` finds it.
    pub fn find(file: &ProjectFile, name: &str) -> Option<Self> {
        let project = Self::project_presets(file).into_iter().rev().find(|p| p.name == name);
        project.or_else(|| Self::built_in().into_iter().find(|p| p.name == name))
    }

    /// The project's own formats (`schematic.bom_fmt_presets`). Entries KiCad could not read are
    /// skipped.
    pub fn project_presets(file: &ProjectFile) -> Vec<Self> {
        list(file, "bom_fmt_presets").filter_map(Self::from_json).collect()
    }

    /// The format last used in KiCad's symbol fields table (`schematic.bom_fmt_settings`), if
    /// recorded.
    pub fn project_settings(file: &ProjectFile) -> Option<Self> {
        Self::from_json(file.json.pointer(&["schematic", "bom_fmt_settings"])?)
    }

    /// Reads a format as KiCad's `from_json` does, or `None` if a required entry is missing.
    pub fn from_json(json: &Json) -> Option<Self> {
        let text = |key: &str| Some(json.get(key)?.as_str()?.to_owned());

        Some(Self {
            name: text("name")?,
            field_delimiter: text("field_delimiter")?,
            string_delimiter: text("string_delimiter")?,
            ref_delimiter: text("ref_delimiter")?,
            ref_range_delimiter: text("ref_range_delimiter")?,
            keep_tabs: json.get("keep_tabs")?.as_bool()?,
            keep_line_breaks: json.get("keep_line_breaks")?.as_bool()?,
            include_byte_order_mark: json
                .get("include_byte_order_mark")
                .and_then(Json::as_bool)
                .unwrap_or(false),
        })
    }

    /// The format as KiCad writes it in the project file.
    pub fn to_json(&self) -> Json {
        object([
            ("name", Json::String(self.name.clone())),
            ("field_delimiter", Json::String(self.field_delimiter.clone())),
            ("string_delimiter", Json::String(self.string_delimiter.clone())),
            ("ref_delimiter", Json::String(self.ref_delimiter.clone())),
            ("ref_range_delimiter", Json::String(self.ref_range_delimiter.clone())),
            ("keep_tabs", Json::Bool(self.keep_tabs)),
            ("keep_line_breaks", Json::Bool(self.keep_line_breaks)),
            ("include_byte_order_mark", Json::Bool(self.include_byte_order_mark)),
        ])
    }
}

/// The entries of the array `schematic.<key>` in `file`.
fn list<'f>(file: &'f ProjectFile, key: &str) -> impl Iterator<Item = &'f Json> + 'f {
    file.json.pointer(&["schematic", key]).and_then(Json::as_array).into_iter().flatten()
}

fn object<const N: usize>(entries: [(&str, Json); N]) -> Json {
    Json::Object(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}
