//! Bills of materials for small designs held in memory.

use {
    super::*,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_json::Json,
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
};

const LIB_SYMBOLS: &str = r##"(lib_symbols
    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
        (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))))
    (symbol "Device:C" (property "Reference" "C") (property "Value" "C")
        (symbol "C_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))))
    (symbol "Amp:Dual" (property "Reference" "U") (property "Value" "Dual")
        (symbol "Dual_1_1" (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))
        (symbol "Dual_2_1" (pin input line (at 0 0 0) (length 1.27) (name "B") (number "2"))))
    (symbol "power:GND" (power) (property "Reference" "#PWR") (property "Value" "GND")
        (symbol "GND_1_1" (pin power_in line (at 0 0 0) (length 0) (name "~") (number "1")))))"##;

/// A placed symbol: `(id, lib_id, reference, unit, value, footprint, extra fields, attributes)`.
type Part<'a> = (u64, &'a str, &'a str, u32, &'a str, &'a str, &'a [(&'a str, &'a str)], &'a str);

fn schematic(parts: &[Part<'_>]) -> String {
    let root = "00000000-0000-0000-0000-000000000001";
    let symbols: String = parts
        .iter()
        .map(|(id, lib_id, reference, unit, value, footprint, extra, attributes)| {
            let extra: String = extra
                .iter()
                .map(|(name, value)| format!("(property \"{name}\" \"{value}\")"))
                .collect();
            format!(
                "(symbol (lib_id \"{lib_id}\") (at 50 50 0) (unit {unit}) {attributes}
                    (uuid \"00000000-0000-0000-0000-{id:012x}\")
                    (property \"Reference\" \"{reference}\") (property \"Value\" \"{value}\")
                    (property \"Footprint\" \"{footprint}\") (property \"Datasheet\" \"\")
                    (property \"Description\" \"\") {extra}
                    (instances (project \"demo\" (path \"/{root}\" (reference \"{reference}\")
                        (unit {unit})))))\n"
            )
        })
        .collect();

    format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{root}\") (paper \"A4\")
            {LIB_SYMBOLS} {symbols} (sheet_instances (path \"/\" (page \"1\"))))"
    )
}

fn project(parts: &[Part<'_>], project_file: &str) -> Project {
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("demo.kicad_sch", schematic(parts));
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);
    project
}

const NONE: &[(&str, &str)] = &[];

fn parts() -> Vec<Part<'static>> {
    vec![
        (0x10, "Device:R", "R3", 1, "10k", "R:0603", &[("MPN", "RC10K")], ""),
        (0x11, "Device:R", "R1", 1, "10k", "R:0603", &[("MPN", "RC10K")], ""),
        (0x12, "Device:R", "R2", 1, "10k", "R:0603", NONE, "(dnp yes)"),
        (0x13, "Device:R", "R10", 1, "4K7", "R:0603", NONE, ""),
        (0x14, "Device:C", "C1", 1, "100nF", "C:0402", NONE, ""),
        (0x15, "Device:C", "C2", 1, "100nF", "C:0402", NONE, "(in_bom no)"),
        (0x16, "Amp:Dual", "U1", 1, "TL072", "SO8", NONE, ""),
        (0x17, "Amp:Dual", "U1", 2, "TL072", "SO8", &[("Note", "${VALUE} amp")], ""),
        (0x18, "power:GND", "#PWR01", 1, "GND", "", NONE, ""),
    ]
}

fn write(design: &Design<'_>, preset: &BomPreset, format: &BomFormat) -> String {
    Bom::new(design, preset).write(format)
}

#[test]
fn default_fields() {
    let project = project(&parts(), "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let preset = FieldList::default().to_preset(&design);

    // Without grouping fields, each part is a row; the units of U1 share one, and power symbols
    // and parts excluded from the BOM are left out.
    assert_eq!(
        write(&design, &preset, &BomFormat::default()),
        "\"Refs\",\"Value\",\"Footprint\",\"Qty\",\"DNP\"
\"C1\",\"100nF\",\"C:0402\",\"1\",\"\"
\"R1\",\"10k\",\"R:0603\",\"1\",\"\"
\"R2\",\"10k\",\"R:0603\",\"1\",\"DNP\"
\"R3\",\"10k\",\"R:0603\",\"1\",\"\"
\"R10\",\"4K7\",\"R:0603\",\"1\",\"\"
\"U1\",\"TL072\",\"SO8\",\"1\",\"\"
"
    );
}

#[test]
fn grouped() {
    let project = project(&parts(), "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let fields = FieldList::default()
        .with_fields("Reference,Value,QUANTITY,MPN,Note,ITEM_NUMBER", "")
        .with_group_by("Value,Footprint")
        .exclude_dnp(true);
    let preset = fields.to_preset(&design);

    assert_eq!(
        write(&design, &preset, &BomFormat::default()),
        "\"Reference\",\"Value\",\"QUANTITY\",\"MPN\",\"Note\",\"ITEM_NUMBER\"
\"C1\",\"100nF\",\"1\",\"\",\"\",\"1\"
\"R1,R3\",\"10k\",\"2\",\"RC10K\",\"\",\"2\"
\"R10\",\"4K7\",\"1\",\"\",\"\",\"3\"
\"U1\",\"TL072\",\"1\",\"\",\"TL072 amp\",\"4\"
"
    );

    // Sorted by value, descending; TSV; parts excluded from the BOM included.
    let preset = BomPreset {
        sort_field: "Value".to_owned(),
        sort_ascending: false,
        include_excluded_from_bom: true,
        exclude_dnp: false,
        ..preset
    };
    let tsv = write(&design, &preset, &BomFormat::tsv());
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines[0], "Reference\tValue\tQUANTITY\tMPN\tNote\tITEM_NUMBER");
    assert_eq!(
        lines[1..].iter().map(|l| l.split('\t').next().unwrap()).collect::<Vec<_>>(),
        // As in KiCad, `TL072` splits into `T` and `0.072L`, and text before a number sorts
        // after none.
        ["U1", "R1,R2,R3", "R10", "C1,C2"]
    );
}

#[test]
fn ranges_and_delimiters() {
    let references: Vec<String> = (1..=5).map(|n| format!("R{n}")).collect();
    let parts: Vec<Part<'_>> = (1..)
        .zip(&references)
        .map(|(id, reference)| {
            (id, "Device:R", reference.as_str(), 1, r#"1\"k"#, "R:0603", NONE, "")
        })
        .collect();
    let project = project(&parts, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let preset = FieldList::default()
        .with_fields("Reference,Value", "")
        .with_group_by("Value")
        .to_preset(&design);

    assert_eq!(
        write(&design, &preset, &BomFormat::default()),
        "\"Reference\",\"Value\"\n\"R1-R5\",\"1\"\"k\"\n"
    );
    assert_eq!(
        write(&design, &preset, &BomFormat::csv()),
        "\"Reference\",\"Value\"\n\"R1,R2,R3,R4,R5\",\"1\"\"k\"\n"
    );
    assert_eq!(
        write(&design, &preset, &BomFormat::semicolons()),
        "'Reference';'Value'\n'R1,R2,R3,R4,R5';'1\"k'\n"
    );
}

#[test]
fn filters() {
    let project = project(&parts(), "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let references = |filter: &str, scope: FilterScope| {
        let preset = BomPreset {
            filter: filter.to_owned(),
            filter_scope: scope,
            ..FieldList::default().with_fields("Reference", "").to_preset(&design)
        };
        let bom = Bom::new(&design, &preset);
        bom.cells(&BomFormat::default()).into_iter().map(|row| row[0].clone()).collect::<Vec<_>>()
    };

    assert_eq!(references("r1", FilterScope::Reference), ["R1", "R10"]);
    assert_eq!(references("U1B", FilterScope::Reference), ["U1"]);
    assert_eq!(references("c?", FilterScope::Reference), ["C1"]);
    // `Value` is a column, though not shown.
    assert_eq!(references("4k7", FilterScope::All), ["R10"]);
    assert_eq!(references("4k7", FilterScope::Visible), Vec::<String>::new());
    #[cfg(feature = "regex")]
    assert_eq!(references("/^r[0-9]$/", FilterScope::Reference), ["R1", "R2", "R3"]);
}

#[test]
fn attributes_and_presets() {
    let project = project(&parts(), "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let attributes = BomPreset::built_in().into_iter().find(|p| p.name == "Attributes").unwrap();
    // Grouped by value and footprint; a row's differing attributes are joined.
    assert_eq!(
        write(&design, &attributes, &BomFormat::csv()),
        "\"Reference\",\"Value\",\"Do Not Place\",\"Exclude from BOM\",\"Exclude from Board\",\
         \"Exclude from Simulation\",\"Exclude from Position Files\"
\"C1,C2\",\"100nF\",\"\",\"Excluded from BOM\",\"\",\"\",\"\"
\"R1,R2,R3\",\"10k\",\"DNP\",\"\",\"\",\"\",\"\"
\"R10\",\"4K7\",\"\",\"\",\"\",\"\",\"\"
\"U1\",\"TL072\",\"\",\"\",\"\",\"\",\"\"
"
    );

    // Presets in the project file override built-in ones of the same name.
    let custom = BomPreset { name: "Attributes".to_owned(), exclude_dnp: true, ..attributes };
    let format =
        BomFormat { name: "Pipes".to_owned(), field_delimiter: "|".to_owned(), ..BomFormat::csv() };
    let file = format!(
        r#"{{"schematic": {{"bom_presets": [{}], "bom_fmt_presets": [{}]}}}}"#,
        custom.to_json().to_kicad_string(),
        format.to_json().to_kicad_string()
    );
    let project = self::project(&parts(), &file);
    assert_eq!(BomPreset::find(&project.file, "Attributes"), Some(custom));
    assert_eq!(BomFormat::find(&project.file, "Pipes"), Some(format));
    assert_eq!(BomFormat::find(&project.file, "TSV"), Some(BomFormat::tsv()));
    assert_eq!(BomPreset::find(&project.file, "Nope"), None);

    // Entries missing what KiCad requires are skipped.
    let json = Json::parse(r#"{"name": "x", "sort_asc": true}"#).unwrap();
    assert_eq!(BomPreset::from_json(&json), None);
}

#[test]
fn field_lists() {
    let project = project(&parts(), "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let preset = FieldList::default()
        .with_fields("Reference,__Value,*,Footprint", "Ref")
        .with_group_by("__DNP")
        .to_preset(&design);
    let names: Vec<(&str, &str, bool, bool)> = preset
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.label.as_str(), f.show, f.group_by))
        .collect();

    assert_eq!(
        names,
        [
            ("Reference", "Ref", true, false),
            ("Value", "Value", false, false),
            ("Datasheet", "Datasheet", true, false),
            ("Description", "Description", true, false),
            ("${QUANTITY}", "${QUANTITY}", true, false),
            ("${ITEM_NUMBER}", "${ITEM_NUMBER}", true, false),
            ("${DNP}", "${DNP}", true, true),
            ("${EXCLUDE_FROM_BOM}", "${EXCLUDE_FROM_BOM}", true, false),
            ("${EXCLUDE_FROM_BOARD}", "${EXCLUDE_FROM_BOARD}", true, false),
            ("${EXCLUDE_FROM_SIM}", "${EXCLUDE_FROM_SIM}", true, false),
            ("MPN", "MPN", true, false),
            ("Note", "Note", true, false),
            ("Footprint", "Footprint", true, false),
        ]
    );
}

#[test]
fn sorting_by_values_kicad_finds_equal() {
    // `1` equals `1V` and `1V` equals `1x`, but `1` comes before `1x`: not a total order, so
    // sorting must not depend on one. `10k` and `10K` are equal, so their references decide.
    let parts: Vec<Part<'_>> = vec![
        (1, "Device:R", "R3", 1, "10k", "R:0603", NONE, ""),
        (2, "Device:R", "R2", 1, "10K", "R:0603", NONE, ""),
        (3, "Device:R", "R1", 1, "10k", "R:0603", NONE, ""),
        (4, "Device:C", "C3", 1, "1x", "C:0402", NONE, ""),
        (5, "Device:C", "C2", 1, "1V", "C:0402", NONE, ""),
        (6, "Device:C", "C1", 1, "1", "C:0402", NONE, ""),
    ];
    let project = project(&parts, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let preset = BomPreset {
        sort_field: "Value".to_owned(),
        ..FieldList::default().with_fields("Reference,Value", "").to_preset(&design)
    };
    let bom = Bom::new(&design, &preset);
    let references: Vec<String> =
        bom.cells(&BomFormat::default()).into_iter().map(|row| row[0].clone()).collect();

    assert_eq!(references.len(), 6);
    assert_eq!(&references[3..], ["R1", "R2", "R3"]);
}
