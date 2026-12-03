//! Annotating small designs held in memory, including KiCad's reannotation cases
//! (`qa/tests/eeschema/test_sch_reference_list.cpp`), whose schematics are in a format older
//! than this workspace reads and are rebuilt here with the values KiCad sees in them.

use {
    super::*,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
};

const ROOT: &str = "e63e39d7-6ac0-4ffd-8aa3-1841a4541b55";

/// Two three-unit parts (two comparators and their power unit) from different libraries, and a
/// resistor.
const LIB_SYMBOLS: &str = r#"(lib_symbols
    (symbol "Comparator:LM2903" (property "Reference" "U") (property "Value" "LM2903")
        (symbol "LM2903_1_1" (pin output line (at 0 0 0) (length 2.54) (name "~") (number "1")))
        (symbol "LM2903_2_1" (pin output line (at 0 0 0) (length 2.54) (name "~") (number "7")))
        (symbol "LM2903_3_1" (pin power_in line (at 0 0 0) (length 2.54) (name "V+") (number "8"))))
    (symbol "Device:Opamp_Dual" (property "Reference" "U") (property "Value" "Opamp_Dual")
        (symbol "Opamp_Dual_1_1" (pin output line (at 0 0 0) (length 2.54) (name "~") (number "1")))
        (symbol "Opamp_Dual_2_1" (pin output line (at 0 0 0) (length 2.54) (name "~") (number "7")))
        (symbol "Opamp_Dual_3_1" (pin power_in line (at 0 0 0) (length 2.54) (name "V+") (number "8"))))
    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
        (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1")))))"#;

/// A placed symbol: UUID, library, reference, unit, value, and position.
type Placed<'a> = (&'a str, &'a str, &'a str, u32, &'a str, f64, f64);

fn load_project(symbols: &[Placed<'_>], project_file: &str) -> Project {
    let symbols: String = symbols
        .iter()
        .map(|(uuid, lib_id, reference, unit, value, x, y)| {
            format!(
                "(symbol (lib_id \"{lib_id}\") (at {x} {y} 0) (unit {unit}) (uuid \"{uuid}\")
                    (property \"Reference\" \"{reference}\") (property \"Value\" \"{value}\")
                    (instances (project \"demo\" (path \"/{ROOT}\" (reference \"{reference}\")
                        (unit {unit})))))\n"
            )
        })
        .collect();
    let schematic = format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{ROOT}\") (paper \"A4\")
            {LIB_SYMBOLS} {symbols} (sheet_instances (path \"/\" (page \"1\"))))"
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("demo.kicad_sch", schematic);
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);
    project
}

const LM: &str = "Comparator:LM2903";
const U1: [Placed<'static>; 3] = [
    ("e09508cd-85e8-48bb-9bcb-9bab32279ab6", LM, "U1", 1, "LM2903", 99.06, 60.96),
    ("e0a3a04a-2f9e-4cce-bac0-1a7c08ef4522", LM, "U1", 2, "LM2903", 129.54, 59.69),
    ("4beb5b03-60d3-49da-ad35-51f275a031d5", LM, "U1", 3, "LM2903", 157.48, 59.69),
];
const A: &str = "cf058f25-2bad-4c49-a0c4-f059825c427f";
const B: &str = "e6c8127f-e282-4128-8744-05f7893bc3ec";
const C: &str = "db066797-b21c-4c1c-9591-8c7c549f8087";

fn u99() -> [Placed<'static>; 3] {
    [
        (A, LM, "U99", 1, "LM2903", 99.06, 120.65),
        (B, LM, "U99", 2, "LM2903", 129.54, 119.38),
        (C, LM, "U99", 3, "LM2903", 157.48, 119.38),
    ]
}

/// The design for KiCad's reannotation case `case`.
fn case(case: u32) -> Vec<Placed<'static>> {
    let mut symbols = U1.to_vec();

    match case {
        // Same value and library: U2 has units A and C.
        1 => symbols.extend([
            ("d43a1d25-d37a-467a-8b09-10cf2e2ace09", LM, "U2", 1, "LM2903", 99.06, 92.71),
            ("3f20a749-efe3-4804-8fef-435caaa8dacb", LM, "U2", 3, "LM2903", 157.48, 91.44),
        ]),
        // Same value, other library.
        2 => symbols.extend([
            (
                "a2689e5c-8ccd-4e2c-8098-087f3c734022",
                "Device:Opamp_Dual",
                "U2",
                1,
                "LM2903",
                99.06,
                90.17,
            ),
            (
                "9c6c5675-d78d-4a6d-b00f-22547ffb1790",
                "Device:Opamp_Dual",
                "U2",
                3,
                "LM2903",
                157.48,
                88.9,
            ),
        ]),
        // Same library, other value.
        3 => symbols.extend([
            ("d43a1d25-d37a-467a-8b09-10cf2e2ace09", LM, "U2", 1, "SomeOtherValue", 99.06, 92.71),
            ("3f20a749-efe3-4804-8fef-435caaa8dacb", LM, "U2", 3, "SomeOtherValue", 157.48, 91.44),
        ]),
        // An unannotated unit.
        4 => {
            symbols.extend([
                ("02fad080-98cd-46ab-9ee4-13a74595ac68", LM, "U2", 1, "LM2903", 97.79, 88.9),
                ("549455c3-ab6e-454e-94b0-5ca9e521ae0b", LM, "U?", 2, "LM2903", 128.27, 88.9),
            ]);
            return symbols;
        }
        // Two packages both annotated U2.
        5 => {
            symbols.extend([
                (A, LM, "U2", 1, "LM2903", 99.06, 120.65),
                ("d43a1d25-d37a-467a-8b09-10cf2e2ace09", LM, "U2", 1, "LM2903", 99.06, 92.71),
                ("cd562bae-2426-44e6-8196-59eee5439809", LM, "U2", 2, "LM2903", 129.54, 92.71),
                (B, LM, "U2", 2, "LM2903", 129.54, 119.38),
                ("3f20a749-efe3-4804-8fef-435caaa8dacb", LM, "U2", 3, "LM2903", 157.48, 91.44),
                (C, LM, "U2", 3, "LM2903", 157.48, 119.38),
            ]);
            return symbols;
        }
        _ => {}
    }

    symbols.extend(u99());
    symbols
}

/// Annotates again the symbols with UUIDs `selected`, as KiCad's test does (numbering after
/// `start`), and returns the references shown afterwards for `uuids`.
fn reannotate(
    symbols: &[Placed<'_>],
    selected: &[&str],
    start: i64,
    uuids: &[&str],
) -> Vec<String> {
    let mut project = load_project(symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let find = |design: &Design<'_>, uuid: &str| {
        design.symbols.iter().position(|s| s.symbol.uuid.to_string() == uuid).unwrap()
    };

    let scope = Scope::Symbols(selected.iter().map(|uuid| find(&design, uuid)).collect());
    let options = AnnotateOptions::default()
        .scope(scope)
        .reset(true)
        .numbering(Numbering::FirstFree { start });
    annotate(&design, &options).unwrap().apply(&mut project);

    let design = Design::new(&project, &DesignOptions::default());
    uuids.iter().map(|uuid| design.symbols[find(&design, uuid)].unit_reference.clone()).collect()
}

#[test]
fn kicad_reannotation_cases() {
    let abc = [A, B, C];

    for n in 1..=3 {
        assert_eq!(reannotate(&case(n), &abc, 1, &abc), ["U3A", "U3B", "U3C"], "case {n}, all");
        assert_eq!(
            reannotate(&case(n), &[B, C], 1, &abc),
            ["U99A", "U3B", "U3C"],
            "case {n}, B and C"
        );
    }

    // Unit B alone joins U2 where U2's B is free and of the same symbol and value.
    assert_eq!(reannotate(&case(1), &[B], 1, &abc), ["U99A", "U2B", "U99C"]);
    assert_eq!(reannotate(&case(2), &[B], 1, &abc), ["U99A", "U3B", "U99C"]);
    assert_eq!(reannotate(&case(3), &[B], 1, &abc), ["U99A", "U3B", "U99C"]);

    let unannotated = "549455c3-ab6e-454e-94b0-5ca9e521ae0b";
    assert_eq!(reannotate(&case(4), &[unannotated], 1, &[unannotated]), ["U2B"]);

    let cd56 = "cd562bae-2426-44e6-8196-59eee5439809";
    assert_eq!(reannotate(&case(5), &[B], 10, &[cd56, B]), ["U2B", "U11B"]);
    assert_eq!(reannotate(&case(5), &[cd56, B], 10, &[cd56, B]), ["U11B", "U12B"]);
}

fn resistor(uuid: u32, reference: &'static str, x: f64, y: f64) -> Placed<'static> {
    let uuid: &'static str = match uuid {
        1 => "00000000-0000-0000-0000-000000000001",
        2 => "00000000-0000-0000-0000-000000000002",
        3 => "00000000-0000-0000-0000-000000000003",
        _ => "00000000-0000-0000-0000-000000000004",
    };
    (uuid, "Device:R", reference, 1, "10k", x, y)
}

#[test]
fn order_and_numbering() {
    let symbols = [
        resistor(1, "R?", 50.0, 10.0),
        resistor(2, "R?", 10.0, 50.0),
        resistor(3, "R5", 30.0, 30.0),
    ];
    let project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let references = |options: &AnnotateOptions| {
        annotate(&design, options)
            .unwrap()
            .changes
            .into_iter()
            .map(|c| c.new_display)
            .collect::<Vec<_>>()
    };

    // Only unannotated symbols, left to right (R5 is kept).
    assert_eq!(references(&AnnotateOptions::default()), ["R1", "R2"]);
    // Top to bottom.
    assert_eq!(references(&AnnotateOptions::default().order(Order::ByY)), ["R1", "R2"]);
    // Everything, after 10.
    let reset =
        AnnotateOptions::default().reset(true).numbering(Numbering::FirstFree { start: 10 });
    assert_eq!(references(&reset), ["R11", "R12", "R13"]);
    // By page number: page 1 starts at 101.
    let by_sheet = AnnotateOptions::default().reset(true).numbering(Numbering::SheetTimes100);
    assert_eq!(references(&by_sheet), ["R101", "R102", "R103"]);

    let changes = annotate(&design, &reset).unwrap().changes;
    let report: Vec<String> = changes.iter().map(ToString::to_string).collect();
    assert_eq!(
        report,
        ["Annotated 10k as R11.", "Updated 10k from R5 to R12.", "Annotated 10k as R13."]
    );
    assert_eq!(changes[0].symbol, 1);
}

#[test]
fn used_designators() {
    let symbols = [resistor(1, "R?", 10.0, 10.0)];

    // KiCad reuses references by default.
    let pro = r#"{"schematic": {"used_designators": "R1-2"}}"#;
    let project = load_project(&symbols, pro);
    let design = Design::new(&project, &DesignOptions::default());
    let annotation = annotate(&design, &AnnotateOptions::default()).unwrap();
    assert_eq!(annotation.changes[0].new_display, "R1");

    // Without reuse, references handed out before are skipped.
    let pro = r#"{"schematic": {"reuse_designators": false, "used_designators": "R1-2,C1"}}"#;
    let mut project = load_project(&symbols, pro);
    let design = Design::new(&project, &DesignOptions::default());
    let annotation = annotate(&design, &AnnotateOptions::default()).unwrap();
    assert_eq!(annotation.changes[0].new_display, "R3");
    assert_eq!(annotation.used_designators.to_kicad_string(), "C1,R1-3");

    annotation.apply(&mut project);
    let used = project.file.json.pointer(&["schematic", "used_designators"]);
    assert_eq!(used.and_then(|u| u.as_str()), Some("C1,R1-3"));

    let pro = r#"{"schematic": {"annotation": {"reused_sheet_suffixes": true}}}"#;
    let design_project = load_project(&symbols, pro);
    let design = Design::new(&design_project, &DesignOptions::default());
    assert_eq!(
        annotate(&design, &AnnotateOptions::default()),
        Err(AnnotateError::ReusedSheetSuffixes)
    );
}

#[test]
fn checks() {
    let symbols = [
        resistor(1, "R1", 10.0, 10.0),
        resistor(2, "R1", 20.0, 10.0),
        resistor(3, "R?", 30.0, 10.0),
        ("00000000-0000-0000-0000-000000000005", LM, "U1", 1, "LM2903", 40.0, 10.0),
        ("00000000-0000-0000-0000-000000000006", LM, "U1", 2, "LM2901", 50.0, 10.0),
        ("00000000-0000-0000-0000-000000000007", LM, "U2", 4, "LM2903", 60.0, 10.0),
    ];
    let project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let problems: Vec<(ProblemKind, String)> =
        check_annotation(&design).into_iter().map(|p| (p.kind, p.to_string())).collect();

    // As in KiCad, only the first unannotated symbol is reported, and units are ordered by
    // value before unit.
    assert_eq!(
        problems,
        [
            (ProblemKind::Unannotated, "Item not annotated: R?".to_owned()),
            (ProblemKind::DuplicateReference, "Duplicate items R1".to_owned()),
            (
                ProblemKind::DifferentUnitValue,
                "Different values for U1B (LM2901) and U1A (LM2903)".to_owned()
            ),
        ]
    );

    // With everything annotated, a unit the symbol lacks is reported.
    let symbols = [("00000000-0000-0000-0000-000000000007", LM, "U2", 4, "LM2903", 60.0, 10.0)];
    let project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let problems = check_annotation(&design);
    assert_eq!(problems[0].kind, ProblemKind::ExtraUnits);
    assert_eq!(problems[0].message, "Error: symbol U2D (unit 4) exceeds units defined (3)");
}

#[test]
fn locked_units_stay_together() {
    // U5's two units keep sharing a number when everything is annotated again; the new unit
    // joins the first part with its unit free.
    let symbols = [
        ("00000000-0000-0000-0000-000000000011", LM, "U5", 1, "LM2903", 10.0, 10.0),
        ("00000000-0000-0000-0000-000000000012", LM, "U5", 2, "LM2903", 90.0, 10.0),
        ("00000000-0000-0000-0000-000000000013", LM, "U?", 3, "LM2903", 50.0, 10.0),
        ("00000000-0000-0000-0000-000000000014", LM, "U?", 1, "LM2903", 70.0, 10.0),
    ];
    let mut project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    annotate(&design, &AnnotateOptions::default().reset(true)).unwrap().apply(&mut project);

    let design = Design::new(&project, &DesignOptions::default());
    let references: Vec<&str> = design.symbols.iter().map(|s| s.unit_reference.as_str()).collect();
    assert_eq!(references, ["U1A", "U1B", "U1C", "U2A"]);
}

#[test]
fn orphans_keep_their_references() {
    // R1's definition is missing: it is not annotated, but R1 is not handed out again.
    let symbols = [
        ("00000000-0000-0000-0000-000000000001", "Missing:R", "R1", 1, "10k", 10.0, 10.0),
        resistor(2, "R?", 20.0, 10.0),
    ];
    let project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let changes = annotate(&design, &AnnotateOptions::default().reset(true)).unwrap().changes;
    let references: Vec<&str> = changes.iter().map(|c| c.new_display.as_str()).collect();
    assert_eq!(references, ["R2"]);
}

#[test]
fn renamed_projects_keep_their_instances() {
    // The instances were recorded under the project's old name.
    let mut project = load_project(&[resistor(1, "R?", 10.0, 10.0)], "{}");

    for schematic in project.schematics.values_mut() {
        for item in &mut schematic.items {
            if let kanga_kicad_schematic::Item::Symbol(symbol) = item {
                for instances in &mut symbol.instances {
                    instances.name = "old".to_owned();
                }
            }
        }
    }

    let design = Design::new(&project, &DesignOptions::default());
    annotate(&design, &AnnotateOptions::default()).unwrap().apply(&mut project);

    let symbol = project.schematics.values().flat_map(|s| s.symbols()).next().unwrap();
    let names: Vec<&str> = symbol.instances.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["old"]);
    assert_eq!(symbol.instances[0].paths[0].reference, "R1");
}

#[test]
fn numbers_stop_at_kicads_limit() {
    let symbols = [resistor(1, "R?", 10.0, 10.0), resistor(2, "R?", 20.0, 10.0)];
    let project = load_project(&symbols, "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let options = |start| AnnotateOptions::default().numbering(Numbering::FirstFree { start });

    let annotation = annotate(&design, &options(i64::from(i32::MAX) - 2)).unwrap();
    let references: Vec<&str> = annotation.changes.iter().map(|c| c.new_display.as_str()).collect();
    assert_eq!(references, ["R2147483646", "R2147483647"]);

    assert_eq!(
        annotate(&design, &options(i64::from(i32::MAX) - 1)),
        Err(AnnotateError::NumbersExhausted { prefix: "R".to_owned() })
    );
}

#[test]
fn long_histories_are_skipped_quickly() {
    let pro = r#"{"schematic": {"reuse_designators": false, "used_designators": "R1-1000000000"}}"#;
    let project = load_project(&[resistor(1, "R?", 10.0, 10.0)], pro);
    let design = Design::new(&project, &DesignOptions::default());
    let annotation = annotate(&design, &AnnotateOptions::default()).unwrap();
    assert_eq!(annotation.changes[0].new_display, "R1000000001");
    assert_eq!(annotation.used_designators.to_kicad_string(), "R1-1000000001");
}

#[test]
fn units_of_symbols_without_instances() {
    let mut project = load_project(
        &[("00000000-0000-0000-0000-000000000005", LM, "U?", 2, "LM2903", 40.0, 10.0)],
        "{}",
    );

    for schematic in project.schematics.values_mut() {
        for item in &mut schematic.items {
            if let kanga_kicad_schematic::Item::Symbol(symbol) = item {
                symbol.instances.clear();
                symbol.unit = 2;
            }
        }
    }

    let design = Design::new(&project, &DesignOptions::default());
    let changes = annotate(&design, &AnnotateOptions::default()).unwrap().changes;
    assert_eq!(changes[0].new_display, "U1B");
    assert_eq!(changes[0].to_string(), "Annotated LM2903 (unit B) as U1B.");

    annotate(&design, &AnnotateOptions::default()).unwrap().apply(&mut project);
    let design = Design::new(&project, &DesignOptions::default());
    assert_eq!(design.symbols[0].unit_reference, "U1B");
}

#[test]
fn huge_start_numbers() {
    let project = load_project(&[resistor(1, "R?", 10.0, 10.0)], "{}");
    let design = Design::new(&project, &DesignOptions::default());
    let options = AnnotateOptions::default().numbering(Numbering::FirstFree { start: i64::MAX });
    assert_eq!(
        annotate(&design, &options),
        Err(AnnotateError::NumbersExhausted { prefix: "R".to_owned() })
    );
}

#[test]
fn units_join_parts_inside_a_history_run() {
    // U5 is in use within the run of handed-out numbers; its unit B is free.
    let pro = r#"{"schematic": {"reuse_designators": false, "used_designators": "U1-10"}}"#;
    let symbols = [
        ("00000000-0000-0000-0000-000000000005", LM, "U5", 1, "LM2903", 40.0, 10.0),
        ("00000000-0000-0000-0000-000000000006", LM, "U?", 2, "LM2903", 50.0, 10.0),
    ];
    let project = load_project(&symbols, pro);
    let design = Design::new(&project, &DesignOptions::default());
    let changes = annotate(&design, &AnnotateOptions::default()).unwrap().changes;
    assert_eq!(changes[0].new_display, "U5B");
}

#[test]
fn suffixes_ending_in_a_question_mark_keep_units_locked() {
    // U5's units are on a sheet whose suffix is `_?`, and stay together when reset.
    let child = |uuid: &str, unit: u32, x: f64| {
        format!(
            "(symbol (lib_id \"{LM}\") (at {x} 10 0) (unit {unit}) (uuid \"{uuid}\")
                (property \"Reference\" \"U5\") (property \"Value\" \"LM2903\")
                (instances (project \"demo\" (path \"/{ROOT}/00000000-0000-0000-0000-0000000000aa\"
                    (reference \"U5\") (unit {unit})))))\n"
        )
    };
    let units = [
        child("00000000-0000-0000-0000-000000000001", 1, 10.0),
        child("00000000-0000-0000-0000-000000000002", 2, 90.0),
    ]
    .concat();
    let other = [
        child("00000000-0000-0000-0000-000000000003", 1, 50.0).replace("U5", "U6"),
        child("00000000-0000-0000-0000-000000000004", 2, 30.0).replace("U5", "U6"),
    ]
    .concat();
    let sheet = format!(
        "(sheet (at 10 10) (size 20 20) (uuid \"00000000-0000-0000-0000-0000000000aa\")
            (property \"Sheetname\" \"A\") (property \"Sheetfile\" \"child.kicad_sch\")
            (property \"Sheet reference suffix\" \"_?\")
            (instances (project \"demo\" (path \"/{ROOT}\" (page \"2\")))))"
    );
    let root = format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{ROOT}\") (paper \"A4\")
            {LIB_SYMBOLS} {sheet} (sheet_instances (path \"/\" (page \"1\"))))"
    );
    let child_sheet = format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\")
            (uuid \"00000000-0000-0000-0000-0000000000bb\") (paper \"A4\") {LIB_SYMBOLS} {units}{other})"
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", root);
    files.insert("child.kicad_sch", child_sheet);
    let mut project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);

    let design = Design::new(&project, &DesignOptions::default());
    annotate(&design, &AnnotateOptions::default().reset(true)).unwrap().apply(&mut project);

    let design = Design::new(&project, &DesignOptions::default());
    let by_uuid = |n: u32| {
        let uuid = format!("00000000-0000-0000-0000-{n:012}");
        let symbol = design.symbols.iter().find(|s| s.symbol.uuid.to_string() == uuid).unwrap();
        symbol.base_reference.clone()
    };

    // Each package's units still share a number.
    assert_eq!(by_uuid(1), by_uuid(2));
    assert_eq!(by_uuid(3), by_uuid(4));
    assert_ne!(by_uuid(1), by_uuid(3));
}
