//! Resolving small designs held in memory.

use {
    super::*,
    crate::text::MAX_EXPANSION,
    kanga_kicad_common::{OverBudget, Uuid},
    kanga_kicad_project::{LoadOptions, MemoryFiles},
    kanga_kicad_schematic::InstancePath,
};

/// A UUID ending in `n`.
fn u(n: u64) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

fn uuid(n: u64) -> Uuid {
    u(n).parse().unwrap()
}

fn path(steps: &[u64]) -> InstancePath {
    InstancePath(steps.iter().map(|&n| uuid(n)).collect())
}

/// `(lib_symbols ...)` with a resistor (`Device:R`), a two-unit op amp (`Amp:Dual`), its
/// replacement (`Amp:Dual2`, the same pins), an incompatible one (`Amp:Single`), and a power
/// symbol (`power:GND`).
const LIB_SYMBOLS: &str = r##"(lib_symbols
    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
        (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))))
    (symbol "Amp:Dual" (property "Reference" "U") (property "Value" "Dual")
        (property "Footprint" "Lib:SO8")
        (symbol "Dual_1_1" (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))
        (symbol "Dual_2_1" (pin input line (at 0 0 0) (length 1.27) (name "B") (number "2"))))
    (symbol "Amp:Dual2" (property "Reference" "U") (property "Value" "Dual2")
        (property "Footprint" "Lib:SO8-EP") (property "MPN" "D2")
        (symbol "Dual2_1_1" (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))
        (symbol "Dual2_2_1" (pin input line (at 0 0 0) (length 1.27) (name "B") (number "2"))))
    (symbol "Amp:Single" (property "Reference" "U") (property "Value" "Single")
        (symbol "Single_1_1" (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1"))))
    (symbol "Amp:Named" (body_styles demorgan) (property "Reference" "U") (property "Value" "Named")
        (symbol "Named_1_1" (unit_name "Left")
            (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))
        (symbol "Named_1_2" (unit_name "Right")
            (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))
        (symbol "Named_2_1" (pin input line (at 0 0 0) (length 1.27) (name "B") (number "2"))))
    (symbol "power:GND" (power) (property "Reference" "#PWR") (property "Value" "GND")
        (symbol "GND_1_1" (pin power_in line (at 0 0 0) (length 0) (name "~") (number "1")))))"##;

fn schematic(id: u64, body: &str) -> String {
    format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{}\") (paper \"A4\")\n\
         {LIB_SYMBOLS}\n{body})",
        u(id)
    )
}

/// A sheet box at (`x`, 10) using `file`, with `extra` attributes and instances
/// `(path, page, variants)` in project `demo`.
fn sheet(
    id: u64,
    x: u32,
    name: &str,
    file: &str,
    extra: &str,
    instances: &[(&str, &str, &str)],
) -> String {
    let instances: String = instances
        .iter()
        .map(|(path, page, variants)| format!("(path \"{path}\" (page \"{page}\") {variants})"))
        .collect();

    format!(
        "(sheet (at {x} 10) (size 20 20) {extra} (uuid \"{}\")
            (property \"Sheetname\" \"{name}\") (property \"Sheetfile\" \"{file}\")
            (instances (project \"demo\" {instances})))\n",
        u(id),
    )
}

/// A placed `lib_id` symbol with `fields` (`(name value)`), `extra` attributes, and instances
/// `(path, reference, unit, variants)` in project `demo`.
fn symbol(
    id: u64,
    lib_id: &str,
    fields: &[(&str, &str)],
    extra: &str,
    instances: &[(&str, &str, u32, &str)],
) -> String {
    let fields: String =
        fields.iter().map(|(name, value)| format!("(property \"{name}\" \"{value}\")")).collect();
    let instances: String = instances
        .iter()
        .map(|(path, reference, unit, variants)| {
            format!("(path \"{path}\" (reference \"{reference}\") (unit {unit}) {variants})")
        })
        .collect();

    format!(
        "(symbol (lib_id \"{lib_id}\") (at 50 50 0) (unit 1) {extra} (uuid \"{}\") {fields}
            (instances (project \"demo\" {instances})))\n",
        u(id)
    )
}

fn root_pages() -> &'static str {
    "(sheet_instances (path \"/\" (page \"1\")))"
}

fn project(files: &[(&str, String)]) -> Project {
    let mut memory = MemoryFiles::new();

    for (name, text) in files {
        memory.insert(*name, text.clone());
    }

    if !files.iter().any(|(name, _)| *name == "demo.kicad_pro") {
        memory.insert("demo.kicad_pro", "{}");
    }

    let project = Project::load(&memory, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);
    project
}

/// The root at UUID 1, using `child.kicad_sch` (UUID 2) twice: sheet 0xa (page 2) and 0xb
/// (page 3), with `extra_a` and `extra_b` on the sheet boxes and `variants_a`/`variants_b` on
/// their instances.
fn two_uses(child: &str, extra_a: &str, extra_b: &str, variants: (&str, &str)) -> Project {
    let root = format!(
        "{}{}{}",
        sheet(
            0xa,
            10,
            "A",
            "child.kicad_sch",
            extra_a,
            &[(&format!("/{}", u(1)), "2", variants.0)]
        ),
        sheet(
            0xb,
            40,
            "B",
            "child.kicad_sch",
            extra_b,
            &[(&format!("/{}", u(1)), "3", variants.1)]
        ),
        root_pages(),
    );

    project(&[("demo.kicad_sch", schematic(1, &root)), ("child.kicad_sch", schematic(2, child))])
}

/// Two top-level sheets can have the same UUID, as copies of a file do. What is in each stays in
/// it.
#[test]
fn top_level_sheets_with_the_same_uuid() {
    let root = |name: &str| {
        let top = format!("/{}", u(1));
        // The pages are not in the order of the hierarchy.
        let instances: &[_] = &[(top.as_str(), if name == "x" { "9" } else { "3" }, "")];
        let boxes = sheet(0xa, 10, name, "child.kicad_sch", "", instances);
        schematic(1, &format!("{boxes}{}", root_pages()))
    };
    let entry = |name: &str| {
        format!(r#"{{"uuid": "{}", "name": "{name}", "filename": "{name}.kicad_sch"}}"#, u(1))
    };
    let file =
        format!(r#"{{"schematic": {{"top_level_sheets": [{}, {}]}}}}"#, entry("x"), entry("y"));
    let project = project(&[
        ("demo.kicad_pro", file),
        ("x.kicad_sch", root("x")),
        ("y.kicad_sch", root("y")),
        ("child.kicad_sch", schematic(2, "")),
    ]);

    let design = Design::new(&project, &DesignOptions::default());
    let children: Vec<_> = design
        .sheets
        .iter()
        .filter_map(|sheet| {
            let parent = &design.sheets[sheet.parent?];
            Some((parent.path.file.as_str(), sheet.field("Sheetname")?, sheet.path.page.as_str()))
        })
        .collect();
    assert_eq!(children, [("y.kicad_sch", "y", "3"), ("x.kicad_sch", "x", "9")]);
}

fn a() -> String {
    format!("/{}/{}", u(1), u(0xa))
}

fn b() -> String {
    format!("/{}/{}", u(1), u(0xb))
}

fn references(design: &Design<'_>) -> Vec<String> {
    design.components.iter().map(|c| c.reference.clone()).collect()
}

#[test]
fn reused_sheet() {
    let child = symbol(
        0x10,
        "Device:R",
        &[("Reference", "R1"), ("Value", "10k"), ("Footprint", "R:0603")],
        "",
        &[(&b(), "R2", 1, ""), (&a(), "R1", 1, "")],
    );
    let project = two_uses(&child, "", "", ("", ""));
    let design = Design::new(&project, &DesignOptions::default());

    let sheets: Vec<(&str, Option<usize>, i64)> =
        design.sheets.iter().map(|s| (s.path.name.as_str(), s.parent, s.page_number)).collect();
    assert_eq!(sheets, [("demo", None, 1), ("A", Some(0), 2), ("B", Some(0), 3)]);
    assert!(design.sheets[0].sheet.is_none());
    assert_eq!(design.sheets[1].sheet.map(|s| s.uuid), Some(uuid(0xa)));
    assert_eq!(design.sheets[1].field("Sheetname"), Some("A"));

    let uses: Vec<(&str, &InstancePath, usize)> =
        design.symbols.iter().map(|s| (s.reference.as_str(), &s.path, s.sheet)).collect();
    assert_eq!(uses, [("R1", &path(&[1, 0xa, 0x10]), 1), ("R2", &path(&[1, 0xb, 0x10]), 2)]);
    assert_eq!(design.symbols[1].field("Reference"), Some("R2"));
    assert_eq!(design.symbols[1].footprint(), "R:0603");
    assert!(design.symbols.iter().all(|s| s.is_annotated() && !s.is_power()));

    assert_eq!(references(&design), ["R1", "R2"]);
    assert_eq!(design.component("R2").unwrap().units, [1]);
    assert_eq!(design.symbols_on(2).count(), 1);
}

#[test]
fn units_and_merged_fields() {
    let root = format!(
        "{}{}{}",
        // Unit 2 is first in the file, and has the MPN; unit 1 has the value.
        symbol(
            0x11,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", ""), ("Footprint", "Lib:SO8"), ("MPN", "X1")],
            "",
            &[(&format!("/{}", u(1)), "U1", 2, "")],
        ),
        symbol(
            0x10,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", "TL072"), ("Footprint", "Lib:SO8"), ("MPN", "")],
            "",
            &[(&format!("/{}", u(1)), "U1", 1, "")],
        ),
        root_pages(),
    );

    let project = project(&[("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());

    let units: Vec<(&str, &str, i32)> = design
        .symbols
        .iter()
        .map(|s| (s.reference.as_str(), s.unit_reference.as_str(), s.unit))
        .collect();
    assert_eq!(units, [("U1", "U1B", 2), ("U1", "U1A", 1)]);

    assert_eq!(design.components.len(), 1);
    let component = &design.components[0];
    assert_eq!(component.units, [1, 0]);
    assert_eq!(component.value, "TL072");
    assert_eq!(component.footprint, "Lib:SO8");
    assert_eq!(component.field("MPN"), Some("X1"));
    assert_eq!(component.field("Value"), Some("TL072"));
    assert_eq!(design.units(component).map(|s| s.unit).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn unit_naming() {
    let root = format!(
        "{}{}{}",
        symbol(
            0x10,
            "Amp:Dual",
            &[("Reference", "U1")],
            "",
            &[(&format!("/{}", u(1)), "U1", 2, "")]
        ),
        symbol(
            0x11,
            "Amp:Named",
            &[("Reference", "U2")],
            "",
            &[(&format!("/{}", u(1)), "U2", 1, "")]
        ),
        root_pages(),
    );

    let pro = r#"{"schematic": {"subpart_id_separator": 46, "subpart_first_id": 49}}"#;
    let project =
        project(&[("demo.kicad_pro", pro.to_owned()), ("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());

    let names: Vec<&str> = design.symbols.iter().map(|s| s.unit_reference.as_str()).collect();
    // Unit 1 is named in both body styles; the last name wins, as in KiCad.
    assert_eq!(names, ["U1.2", "U2.Right"]);
}

#[test]
fn attributes_from_sheets() {
    let child = format!(
        "{}{}",
        symbol(
            0x10,
            "Device:R",
            &[("Reference", "R1")],
            "",
            &[(&a(), "R1", 1, ""), (&b(), "R2", 1, "")]
        ),
        symbol(
            0x11,
            "Device:R",
            &[("Reference", "R3")],
            "(in_bom no) (on_board yes) (in_pos_files no)",
            &[(&a(), "R3", 1, ""), (&b(), "R4", 1, "")],
        ),
    );
    let project = two_uses(&child, "(dnp yes)", "(in_bom no) (exclude_from_sim yes)", ("", ""));
    let design = Design::new(&project, &DesignOptions::default());

    let dnp = Attributes { dnp: true, ..Attributes::default() };
    let no_bom_sim =
        Attributes { exclude_from_bom: true, exclude_from_sim: true, ..Attributes::default() };
    assert_eq!(design.sheets[1].attributes, dnp);
    assert_eq!(design.sheets[2].attributes, no_bom_sim);

    let attributes: Vec<(&str, Attributes, Attributes)> = design
        .symbols
        .iter()
        .map(|s| (s.reference.as_str(), s.own_attributes, s.attributes))
        .collect();
    let own = Attributes {
        exclude_from_bom: true,
        exclude_from_pos_files: true,
        ..Attributes::default()
    };

    assert_eq!(
        attributes,
        [
            ("R1", Attributes::default(), dnp),
            ("R3", own, own.or(dnp)),
            ("R2", Attributes::default(), no_bom_sim),
            ("R4", own, own.or(no_bom_sim)),
        ]
    );
}

#[test]
fn variants() {
    let variant = r#"(variant (name "Lite") (dnp yes) (field (name "Value") (value "22k")))"#;
    let swap = r#"(variant (name "Lite") (symbol_override "Amp:Dual2"))"#;
    let bad_swap = r#"(variant (name "Lite") (symbol_override "Amp:Single"))"#;
    let child = format!(
        "{}{}",
        symbol(
            0x10,
            "Device:R",
            &[("Reference", "R1"), ("Value", "10k")],
            "",
            &[(&a(), "R1", 1, variant), (&b(), "R2", 1, "")],
        ),
        symbol(
            0x11,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", "Dual"), ("Footprint", "Lib:SO8"), ("MPN", "")],
            "",
            &[(&a(), "U1", 1, swap), (&b(), "U2", 1, bad_swap)],
        ),
    );
    let sheet_variant = r#"(variant (name "Lite") (in_bom no))"#;
    let project = two_uses(&child, "", "", ("", sheet_variant));

    let base = Design::new(&project, &DesignOptions::default());
    let lite = Design::new(&project, &DesignOptions::default().variant("Lite"));
    let summary = |design: &Design<'_>| -> Vec<(String, String, String, bool, bool)> {
        design
            .symbols
            .iter()
            .map(|s| {
                (
                    s.reference.clone(),
                    s.value().to_owned(),
                    s.footprint().to_owned(),
                    s.attributes.dnp,
                    s.attributes.exclude_from_bom,
                )
            })
            .collect()
    };

    let row =
        |r: &str, v: &str, f: &str, dnp, bom| (r.to_owned(), v.to_owned(), f.to_owned(), dnp, bom);
    assert_eq!(
        summary(&base),
        [
            row("R1", "10k", "", false, false),
            row("U1", "Dual", "Lib:SO8", false, false),
            row("R2", "10k", "", false, false),
            row("U2", "Dual", "Lib:SO8", false, false),
        ]
    );

    // Where the variant sets no value, the compatible replacement's non-empty fields replace the
    // symbol's own; the incompatible replacement is ignored.
    assert_eq!(
        summary(&lite),
        [
            row("R1", "22k", "", true, false),
            row("U1", "Dual2", "Lib:SO8-EP", false, false),
            row("R2", "10k", "", false, true),
            row("U2", "Dual", "Lib:SO8", false, true),
        ]
    );
    assert_eq!(lite.symbols[1].field("MPN"), Some("D2"));
    assert_eq!(lite.symbols[1].variant_lib_symbol.map(|s| s.name.as_str()), Some("Amp:Dual2"));
    assert!(lite.symbols[3].variant_lib_symbol.is_none());
    assert_eq!(lite.symbols[3].lib_symbol.map(|s| s.name.as_str()), Some("Amp:Dual"));
}

#[test]
fn reference_suffixes() {
    // Sheet A's suffix is literal; sheet B's refers to a field, which refers to another.
    let suffix_a = r#"(property "Sheet reference suffix" "_A")"#;
    let suffix_b =
        r#"(property "Sheet reference suffix" "_${CH}") (property "CH" "${N}") (property "N" "B")"#;
    let child = format!(
        "{}{}",
        symbol(
            0x10,
            "Device:R",
            &[("Reference", "R1")],
            "",
            &[(&a(), "R1", 1, ""), (&b(), "R1", 1, "")]
        ),
        symbol(
            0x11,
            "Device:R",
            &[("Reference", "R?")],
            "",
            &[(&a(), "R?", 1, ""), (&b(), "R?", 1, "")]
        ),
    );
    let root = format!(
        "{}{}{}",
        sheet_with_fields(0xa, 10, "A", suffix_a, &[(&format!("/{}", u(1)), "2")]),
        sheet_with_fields(0xb, 40, "B", suffix_b, &[(&format!("/{}", u(1)), "3")]),
        root_pages(),
    );
    let project = project(&[
        ("demo.kicad_sch", schematic(1, &root)),
        ("child.kicad_sch", schematic(2, &child)),
    ]);
    let design = Design::new(&project, &DesignOptions::default());

    let suffixes: Vec<&str> = design.sheets.iter().map(|s| s.ref_suffix.as_str()).collect();
    assert_eq!(suffixes, ["", "_A", "_B"]);

    let refs: Vec<(&str, &str)> =
        design.symbols.iter().map(|s| (s.base_reference.as_str(), s.reference.as_str())).collect();
    // Unannotated references get no suffix.
    assert_eq!(refs, [("R1", "R1_A"), ("R?", "R?"), ("R1", "R1_B"), ("R?", "R?")]);
    assert_eq!(references(&design), ["R1_A", "R?", "R1_B", "R?"]);
}

/// A sheet box using `child.kicad_sch` with extra fields after its mandatory ones.
fn sheet_with_fields(
    id: u64,
    x: u32,
    name: &str,
    fields: &str,
    instances: &[(&str, &str)],
) -> String {
    let instances: String = instances
        .iter()
        .map(|(path, page)| format!("(path \"{path}\" (page \"{page}\"))"))
        .collect();

    format!(
        "(sheet (at {x} 10) (size 20 20) (uuid \"{}\")
            (property \"Sheetname\" \"{name}\") (property \"Sheetfile\" \"child.kicad_sch\") {fields}
            (instances (project \"demo\" {instances})))\n",
        u(id)
    )
}

#[test]
fn package_spread_over_sheets() {
    // U1's unit A is in sheet A (suffix _A, from a.kicad_sch) and unit B in sheet B (_B).
    let unit = |id: u64, sheet: &str, unit: u32| {
        symbol(
            id,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", "TL072")],
            "",
            &[(sheet, "U1", unit, "")],
        )
    };
    let root = format!(
        "{}{}{}",
        sheet_file(0xa, 10, "A", "a.kicad_sch", "_A", "2"),
        sheet_file(0xb, 40, "B", "b.kicad_sch", "_B", "3"),
        root_pages(),
    );
    let project = project(&[
        ("demo.kicad_sch", schematic(1, &root)),
        ("a.kicad_sch", schematic(2, &unit(0x10, &a(), 1))),
        ("b.kicad_sch", schematic(3, &unit(0x11, &b(), 2))),
    ]);
    let design = Design::new(&project, &DesignOptions::default());

    let refs: Vec<(&str, &str)> =
        design.symbols.iter().map(|s| (s.reference.as_str(), s.unit_reference.as_str())).collect();
    assert_eq!(refs, [("U1_A", "U1A_A"), ("U1_A", "U1B_B")]);
    assert_eq!(references(&design), ["U1_A"]);
    assert_eq!(design.components[0].units, [0, 1]);
}

#[test]
fn runaway_suffix() {
    // Each level of X multiplies the text by 32; unbounded, six levels would be 128 GiB.
    let x = "${X}".repeat(32);
    let fields = format!(r#"(property "Sheet reference suffix" "${{X}}") (property "X" "{x}")"#);
    let root =
        sheet_with_fields(0xa, 10, "A", &fields, &[(&format!("/{}", u(1)), "2")]) + root_pages();
    let child = symbol(0x10, "Device:R", &[("Reference", "R1")], "", &[(&a(), "R1", 1, "")]);
    let project = project(&[
        ("demo.kicad_sch", schematic(1, &root)),
        ("child.kicad_sch", schematic(2, &child)),
    ]);
    let design = Design::new(&project, &DesignOptions::default());

    assert_eq!(design.sheets[1].ref_suffix, "");
    assert_eq!(design.symbols[0].reference, "R1");
}

#[test]
fn suffix_ending_in_a_question_mark() {
    // The units of U1 are annotated, though the sheet's suffix makes their reference end in `?`.
    let unit = |id: u64, unit: u32| {
        symbol(
            id,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", "TL072")],
            "",
            &[(&a(), "U1", unit, "")],
        )
    };
    let root = sheet_file(0xa, 10, "A", "a.kicad_sch", "_?", "2") + root_pages();
    let project = project(&[
        ("demo.kicad_sch", schematic(1, &root)),
        ("a.kicad_sch", schematic(2, &(unit(0x10, 1) + &unit(0x11, 2)))),
    ]);
    let design = Design::new(&project, &DesignOptions::default());

    assert_eq!(design.symbols[0].reference, "U1_?");
    assert_eq!(references(&design), ["U1_?"]);
    assert_eq!(design.components[0].units, [0, 1]);
}

fn sheet_file(id: u64, x: u32, name: &str, file: &str, suffix: &str, page: &str) -> String {
    format!(
        "(sheet (at {x} 10) (size 20 20) (uuid \"{}\")
            (property \"Sheetname\" \"{name}\") (property \"Sheetfile\" \"{file}\")
            (property \"Sheet reference suffix\" \"{suffix}\")
            (instances (project \"demo\" (path \"/{}\" (page \"{page}\")))))\n",
        u(id),
        u(1)
    )
}

#[test]
fn what_is_not_a_component() {
    let root = format!(
        "{}{}{}{}{}{}",
        symbol(
            0x10,
            "power:GND",
            &[("Reference", "#PWR01"), ("Value", "GND")],
            "",
            &[(&format!("/{}", u(1)), "#PWR01", 1, "")]
        ),
        symbol(
            0x11,
            "Missing:X",
            &[("Reference", "X1")],
            "",
            &[(&format!("/{}", u(1)), "X1", 1, "")]
        ),
        // Unannotated units are not grouped.
        symbol(
            0x12,
            "Amp:Dual",
            &[("Reference", "U?")],
            "",
            &[(&format!("/{}", u(1)), "U?", 1, "")]
        ),
        symbol(
            0x13,
            "Amp:Dual",
            &[("Reference", "U?")],
            "",
            &[(&format!("/{}", u(1)), "U?", 2, "")]
        ),
        // Duplicate single-unit references stay apart.
        symbol(
            0x14,
            "Device:R",
            &[("Reference", "R1")],
            "",
            &[(&format!("/{}", u(1)), "R1", 1, "")]
        ),
        symbol(
            0x15,
            "Device:R",
            &[("Reference", "R1")],
            "",
            &[(&format!("/{}", u(1)), "R1", 1, "")]
        ),
    ) + root_pages();
    let project = project(&[("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());

    assert!(design.symbols[0].is_power() && design.symbols[0].is_virtual());
    assert!(design.symbols[1].lib_symbol.is_none());
    assert_eq!(design.symbols[1].unit_count(), 0);
    assert!(!design.symbols[2].is_annotated());
    assert_eq!(design.symbols[2].unit_reference, "U?A");

    let components: Vec<(&str, &[usize])> =
        design.components.iter().map(|c| (c.reference.as_str(), c.units.as_slice())).collect();
    assert_eq!(components, [("R1", &[4][..]), ("R1", &[5]), ("U?", &[2]), ("U?", &[3])]);
}

#[test]
fn missing_instance_falls_back_to_the_field() {
    // A symbol with no instances for this project gets one from its field when loading; a
    // symbol in a hand-built project without one uses the field, then the prefix.
    let root = symbol(0x10, "Device:R", &[("Reference", "R7")], "", &[]) + root_pages();
    let project = project(&[("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());
    assert_eq!(design.symbols[0].reference, "R7");
    assert!(design.symbols[0].instance.is_some());

    let mut bare = project.clone();
    for schematic in bare.schematics.values_mut() {
        for item in &mut schematic.items {
            if let kanga_kicad_schematic::Item::Symbol(symbol) = item {
                symbol.instances.clear();
                symbol.property_mut("Reference").unwrap().value.clear();
            }
        }
    }

    let design = Design::new(&bare, &DesignOptions::default());
    assert_eq!(design.symbols[0].reference, "R?");
    assert!(design.symbols[0].instance.is_none());
    assert!(!design.symbols[0].is_annotated());
}

#[test]
fn text_variables() {
    let root_path = format!("/{}", u(1));
    let fields: &[(&str, &str)] = &[
        ("Reference", "R1"),
        ("Value", "${PN}-${MPN}"),
        ("Footprint", "Resistor_SMD:R_0603"),
        ("Datasheet", "${R2:VALUE} ${U1B:Value} ${U9:Value} ${R2:NOPE}"),
        ("Description", r"${SHEETNAME} ${#}/${##} ${TITLE} ${COMMENT2} ${PROJECTNAME} \${PN}"),
        ("MPN", "M1"),
        ("Lib", "${FOOTPRINT_LIBRARY}:${FOOTPRINT_NAME} ${SYMBOL_LIBRARY} ${SYMBOL_NAME} ${DNP}"),
        ("Odd", "${NOPE} ${NET_NAME(1)} ${OP} ${CURRENT_DATE} @{1+${MPN}}"),
    ];
    let root = format!(
        "(title_block (title \"Demo ${{PN}}\") (comment 2 \"second\")) {}{}{}{}",
        symbol(0x10, "Device:R", fields, "(dnp yes)", &[(&root_path, "R1", 1, "")]),
        symbol(
            0x11,
            "Device:R",
            &[("Reference", "R2"), ("Value", "4k7")],
            "",
            &[(&root_path, "R2", 1, "")]
        ),
        symbol(
            0x12,
            "Amp:Dual",
            &[("Reference", "U1"), ("Value", "TL072")],
            "",
            &[(&root_path, "U1", 2, "")]
        ),
        root_pages(),
    );
    let pro = r#"{"text_variables": {"PN": "X"}}"#;
    let project =
        project(&[("demo.kicad_pro", pro.to_owned()), ("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());
    let shown = |name: &str| design.shown_field(0, name).unwrap();

    assert_eq!(shown("Reference"), "R1");
    assert_eq!(shown("Value"), "X-M1");
    assert_eq!(shown("Datasheet"), "4k7 TL072 <Unresolved: U9> <Unresolved: R2:NOPE>");
    assert_eq!(shown("Description"), "demo 1/1 Demo X second demo ${PN}");
    assert_eq!(shown("Lib"), "Resistor_SMD:R_0603 Device R DNP");
    assert_eq!(shown("Odd"), "${NOPE} ${NET_NAME(1)} ${OP} ${CURRENT_DATE} @{1+M1}");
    assert_eq!(design.shown_field(0, "Missing"), None);

    // Options supply the date and override the project's variables.
    let options = DesignOptions::default().current_date("2026-12-02").text_variable("PN", "Y");
    let design = Design::new(&project, &options);
    assert_eq!(design.shown_field(0, "Value").unwrap(), "Y-M1");
    assert!(design.shown_field(0, "Odd").unwrap().contains(" 2026-12-02 "));
    assert_eq!(design.resolve_symbol_text(1, "${REFERENCE}=${VALUE}"), "R2=4k7");
    assert_eq!(
        design.resolve_symbol_text(2, "${REFERENCE} ${UNIT} ${SHORT_REFERENCE}"),
        "U1B B U1"
    );
    assert_eq!(design.resolve_sheet_text(0, "${SHEETPATH} ${VALUE}"), "/ ${VALUE}");

    // What text of its own something has counts once towards the limit.
    let long = "x".repeat(MAX_EXPANSION / 2 + 1);
    let own = |name: &str| (name == "OWN").then(|| long.as_str().into());
    let shown = design.text(Nets::Unknown).resolve_sheet_text_with(0, "${OWN}", own);
    assert!(shown == long);
}

#[test]
fn text_variables_in_sheets() {
    let child = symbol(
        0x10,
        "Device:R",
        &[("Reference", "R1"), ("Value", "${SHEETPATH} ${CH} ${SHEETNAME} ${SHEETFILE}")],
        "",
        &[(&a(), "R1", 1, "")],
    );
    let root = format!(
        "{}{}",
        sheet_with_fields(
            0xa,
            10,
            "Amp ${CH}",
            r#"(property "CH" "L")"#,
            &[(&format!("/{}", u(1)), "2")]
        ),
        root_pages(),
    );
    let project = project(&[
        ("demo.kicad_sch", schematic(1, &root)),
        ("child.kicad_sch", schematic(2, &child)),
    ]);
    let design = Design::new(&project, &DesignOptions::default());

    assert_eq!(design.shown_field(0, "Value").unwrap(), "/Amp L/ L Amp L child.kicad_sch");
}

#[test]
fn runaway_text_variables() {
    // A field referring to itself twice doubles with each level.
    let x = "${X}${X}";
    let root = symbol(
        0x10,
        "Device:R",
        &[("Reference", "R1"), ("Value", "${X}"), ("X", x)],
        "",
        &[(&format!("/{}", u(1)), "R1", 1, "")],
    ) + root_pages();
    let project = project(&[("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());
    let value = design.shown_field(0, "Value").unwrap();
    assert!(value.len() <= 2 * text::MAX_EXPANSION, "{}", value.len());
}

#[test]
fn runaway_title_block() {
    // Each of the title's 1,024 references is to a 4 KiB variable.
    let title = "${X}".repeat(1024);
    let root = format!(
        "(title_block (title \"{title}\")) {}{}",
        symbol(
            0x10,
            "Device:R",
            &[("Reference", "R1"), ("Value", "${TITLE}")],
            "",
            &[(&format!("/{}", u(1)), "R1", 1, "")]
        ),
        root_pages(),
    );
    let pro = format!(r#"{{"text_variables": {{"X": "{}"}}}}"#, "x".repeat(4096));
    let project = project(&[("demo.kicad_pro", pro), ("demo.kicad_sch", schematic(1, &root))]);
    let design = Design::new(&project, &DesignOptions::default());
    let value = design.shown_field(0, "Value").unwrap();
    assert!(value.len() <= 2 * text::MAX_EXPANSION, "{}", value.len());
}

/// What there is no memory for is left out, and the design says so.
#[test]
fn memory() {
    let project = project(&[
        ("demo.kicad_pro", format!(r#"{{"text_variables": {{"LONG": "{}"}}}}"#, "x".repeat(1_000))),
        (
            "demo.kicad_sch",
            schematic(1, &(symbol(10, "Device:R", &[("Value", "1k")], "", &[]) + root_pages())),
        ),
    ]);
    let design = |bytes| Design::new(&project, &DesignOptions::default().max_bytes(bytes));

    let full = design(u64::MAX);
    let needed = full.budget().spent();
    assert_eq!(full.symbols.len(), 1);
    let exact = design(needed);
    assert_eq!((exact.symbols.len(), exact.budget().check()), (1, Ok(())));
    let less = design(needed - 1);
    assert_eq!(less.budget().check(), Err(OverBudget { limit: needed - 1 }));
    assert!(design(1).symbols.is_empty());

    // Text is resolved until there is no memory left for it.
    let tight = design(needed + 2_500);
    let text = tight.text(Nets::Unknown);
    assert_eq!(text.resolve_sheet_text(0, "${LONG}").len(), 1_000);
    assert!(!tight.budget().is_exceeded());
    assert_eq!(text.resolve_sheet_text(0, "${LONG}"), "");
    assert!(tight.budget().is_exceeded());
    // Even short text is not resolved then, as all would look right otherwise.
    assert_eq!(text.resolve_sheet_text(0, "${PROJECTNAME}"), "");

    // Text for files does not count, and so is all there.
    let spent = tight.budget().spent();
    assert_eq!(tight.resolve_sheet_text(0, "${LONG}").len(), 1_000);
    assert_eq!(tight.resolve_symbol_text(0, "${LONG}").len(), 1_000);
    assert_eq!(tight.resolve_project_text("${LONG}").len(), 1_000);
    assert_eq!(tight.budget().spent(), spent);
}

/// Values that are too long to use still count.
#[test]
fn memory_of_long_values() {
    let long = "x".repeat(100_000);
    let file = format!(r#"{{ "text_variables": {{ "LONG": "{long}" }} }}"#);
    let root = r#"(kicad_sch (version 20261123) (generator "eeschema")
        (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
        (sheet_instances (path "/" (page "1"))))"#;
    let files: MemoryFiles =
        [("demo.kicad_pro", file.as_str()), ("demo.kicad_sch", root)].into_iter().collect();
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    let design = Design::new(&project, &DesignOptions::default());

    let before = design.budget().spent();
    assert_eq!(design.text(Nets::Unknown).resolve_sheet_text(0, "${LONG}"), "${LONG}");
    let spent = design.budget().spent() - before;
    assert!((100_000..100_100).contains(&spent), "{spent}");

    // What is shown can be kept, so it counts each time, even if it is as it was written.
    let before = design.budget().spent();
    let texts = [(); 3].map(|()| design.text(Nets::Unknown).resolve_sheet_text(0, &long));
    assert!(texts.iter().all(|text| *text == long));
    assert_eq!(design.budget().spent() - before, 300_000);

    // What is much shorter than it was written has no room for more.
    let empty = "${}".repeat(10_000);
    for (written, shown) in [("A", "A"), ("${#}", "1"), (r"\${A}", "${A}")] {
        let text = design.text(Nets::Unknown);
        let text = text.resolve_sheet_text(0, &format!("{written}{empty}"));
        assert_eq!((text.as_str(), text.capacity()), (shown, shown.len()));
    }
}

/// A symbol's drawings do not count as pins, and what its pins take is only lent.
#[test]
fn memory_of_pins() {
    let items = "(rectangle (start 0 0) (end 1 1))".repeat(1_000);
    let pin = |number: u32| {
        format!(r#"(pin passive line (at 0 0 0) (length 1) (name "A") (number "{number}"))"#)
    };
    let definitions = format!(
        r#"(lib_symbols (symbol "Device:R" (symbol "R_1_1" {items} {} {})))"#,
        pin(1),
        pin(2),
    );
    let root = schematic(1, &(symbol(10, "Device:R", &[], "", &[]) + root_pages()));
    let root = root.replace(LIB_SYMBOLS, &definitions);
    let project = project(&[("demo.kicad_sch", root)]);
    let design = Design::new(&project, &DesignOptions::default());
    let (use_, budget) = (&design.symbols[0], design.budget());
    let definition = use_.lib_symbol.unwrap();
    let before = budget.spent();
    for _ in 0..10 {
        let (pins, _loan) = use_.placed_pins(definition, budget).unwrap();
        assert_eq!(pins.len(), 2);
    }
    let bytes = budget.spent() - before;
    assert!((1..=1_000).contains(&bytes), "{bytes}");
}

/// Sheets refer to those they are in by position, so either all are there or none.
#[test]
fn memory_of_sheets() {
    let sheet = |id: u32, file: &str| {
        format!(
            r#"(sheet (at 50 50) (size 10 10) (uuid "00000000-0000-0000-0000-{id:012}")
                (property "Sheetname" "S{id}" (at 0 0 0))
                (property "Sheetfile" "{file}" (at 0 0 0))
                (property "Note" "{}" (at 0 0 0)))"#,
            "x".repeat(1_000),
        )
    };
    let schematic = |sheets: &str| {
        format!(
            r#"(kicad_sch (version 20261123) (generator "eeschema")
                (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols) {sheets}
                (sheet_instances (path "/" (page "1"))))"#
        )
    };
    let root = schematic(&(sheet(1, "child.kicad_sch") + &sheet(2, "child.kicad_sch")));
    let child = schematic(&sheet(3, "leaf.kicad_sch"));
    let files: MemoryFiles = [
        ("demo.kicad_pro", "{}"),
        ("demo.kicad_sch", root.as_str()),
        ("child.kicad_sch", child.as_str()),
        ("leaf.kicad_sch", schematic("").as_str()),
    ]
    .into_iter()
    .collect();
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();

    let full = Design::new(&project, &DesignOptions::default());
    let parents = |design: &Design<'_>| -> Vec<Option<usize>> {
        design.sheets.iter().map(|sheet| sheet.parent).collect()
    };
    let needed = full.budget().spent();
    assert_eq!(full.sheets.len(), 5);
    for bytes in [needed / 4, needed / 2, needed - 1] {
        let design = Design::new(&project, &DesignOptions::default().max_bytes(bytes));
        assert!(design.budget().is_exceeded());
        assert_eq!(parents(&design), parents(&full), "{bytes}");
    }
    let design = Design::new(&project, &DesignOptions::default().max_bytes(0));
    assert!(design.budget().is_exceeded() && design.sheets.is_empty());
    assert!(full.sheets.iter().skip(1).all(|sheet| sheet.fields.len() == 3));
}
