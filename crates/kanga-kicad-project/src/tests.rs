//! Loading and normalizing small projects held in memory.

use {
    super::*,
    kanga_kicad_schematic::{LegacySymbolInstance, PlacedSymbol, ProjectInstances, SymbolInstance},
    std::cell::RefCell,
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

fn schematic(id: u64, body: &str) -> String {
    format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{}\") (paper \"A4\") (lib_symbols)\n{body})",
        u(id)
    )
}

/// A sheet at (`x`, 10) using `file`, with instances `(project path page)`.
fn sheet(id: u64, x: u32, name: &str, file: &str, instances: &[(&str, &str, &str)]) -> String {
    let instances: String = instances
        .iter()
        .map(|(project, path, page)| {
            format!("(project \"{project}\" (path \"{path}\" (page \"{page}\")))")
        })
        .collect();

    format!(
        "(sheet (at {x} 10) (size 20 20) (uuid \"{}\")
            (property \"Sheetname\" \"{name}\" (at {x} 9 0) (effects (font (size 1.27 1.27))))
            (property \"Sheetfile\" \"{file}\" (at {x} 31 0) (effects (font (size 1.27 1.27))))
            (instances {instances}))\n",
        u(id)
    )
}

/// A resistor whose `Reference` reads `reference`, with instances `(project path reference unit)`.
fn resistor(id: u64, reference: &str, instances: &[(&str, &str, &str, u32)]) -> String {
    let instances: String = instances
        .iter()
        .map(|(project, path, reference, unit)| {
            format!("(project \"{project}\" (path \"{path}\" (reference \"{reference}\") (unit {unit})))")
        })
        .collect();

    format!(
        "(symbol (lib_id \"Device:R\") (at 50 50 0) (unit 1) (uuid \"{}\")
            (property \"Reference\" \"{reference}\" (at 52 50 0) (effects (font (size 1.27 1.27))))
            (property \"Value\" \"10k\" (at 54 50 0) (effects (font (size 1.27 1.27))))
            (instances {instances}))\n",
        u(id)
    )
}

fn root_pages(page: &str) -> String {
    format!("(sheet_instances (path \"/\" (page \"{page}\")))")
}

fn load(files: &MemoryFiles) -> Project {
    Project::load(files, "demo.kicad_pro", &LoadOptions::default()).unwrap()
}

fn symbols(project: &Project, file: &str) -> Vec<PlacedSymbol> {
    project.schematics[file].symbols().cloned().collect()
}

/// A root sheet using `sub/child.kicad_sch` twice: as sheet 0xa (page 3, further right) and as
/// sheet 0xb (page 2).
fn two_uses(child_body: &str) -> MemoryFiles {
    let root = format!(
        "{}{}{}",
        sheet(0xa, 40, "A", "sub/child.kicad_sch", &[("demo", &format!("/{}", u(1)), "3")]),
        sheet(0xb, 10, "B", "sub/child.kicad_sch", &[("demo", &format!("/{}", u(1)), "2")]),
        root_pages("1"),
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#);
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("sub/child.kicad_sch", schematic(2, child_body));
    files
}

#[test]
fn hierarchy_in_page_order() {
    let project = load(&two_uses(""));
    assert_eq!(project.problems, []);
    assert_eq!(project.top_level, ["demo.kicad_sch"]);
    assert_eq!(project.top_level_uuids(), [uuid(1)]);

    let summary: Vec<(&str, &str, InstancePath, usize)> = project
        .hierarchy
        .iter()
        .map(|p| (p.name.as_str(), p.page.as_str(), p.path.clone(), p.virtual_page))
        .collect();

    // The sheets are visited by X (B, then A), which is also page order here.
    assert_eq!(
        summary,
        [
            ("demo", "1", path(&[1]), 1),
            ("B", "2", path(&[1, 0xb]), 2),
            ("A", "3", path(&[1, 0xa]), 3),
        ]
    );

    assert_eq!(project.ordinal_path("sub/child.kicad_sch").unwrap().path, path(&[1, 0xb]));
    assert!(project.is_path_in_project(&path(&[1, 0xa])));
    assert!(project.is_path_in_project(&path(&[0, 1, 0xa])));
    assert!(!project.is_path_in_project(&path(&[7, 0xa])));
    assert!(project.is_path_in_hierarchy(&path(&[1, 0xa])));
    assert!(!project.is_path_in_hierarchy(&path(&[1, 0xc])));
}

#[test]
fn repeated_sheet_uuids_are_made_unique() {
    // Both sheets were written with UUID 0xa; KiCad reads the second (B) as 0xb.
    let root = format!(
        "{}{}{}",
        sheet(0xa, 40, "A", "sub/child.kicad_sch", &[("demo", &format!("/{}", u(1)), "3")]),
        sheet(0xa, 10, "B", "sub/child.kicad_sch", &[("demo", &format!("/{}", u(1)), "2")]),
        root_pages("1"),
    );
    let child = resistor(5, "R?", &[("demo", &format!("/{}/{}", u(1), u(0xa)), "R1", 1)]);

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#);
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("sub/child.kicad_sch", schematic(2, &child));
    let project = load(&files);

    let paths: Vec<(&str, InstancePath)> =
        project.hierarchy.iter().map(|p| (p.name.as_str(), p.path.clone())).collect();
    assert_eq!(paths, [("demo", path(&[1])), ("B", path(&[1, 0xb])), ("A", path(&[1, 0xa]))]);

    // The resistor keeps its reference on A and gets one, copied from it, on B.
    let instances: Vec<(InstancePath, String)> = symbols(&project, "sub/child.kicad_sch")[0]
        .instances
        .iter()
        .flat_map(|project| &project.paths)
        .map(|instance| (instance.path.clone(), instance.reference.clone()))
        .collect();
    assert_eq!(instances, [(path(&[1, 0xa]), "R1".to_owned()), (path(&[1, 0xb]), "R1".to_owned())]);
}

#[test]
fn top_level_sheets_are_migrated() {
    // A project file without `top_level_sheets` gets KiCad's default entry.
    let project = load(&two_uses(""));
    let default =
        TopLevelSheet { uuid: Uuid::NIL, name: "demo".into(), filename: "demo.kicad_sch".into() };
    assert_eq!(project.file.top_level_sheets(), [default]);

    // One naming a file that is gone (as after copying a template) is pointed at the project's.
    let mut files = two_uses("");
    files.insert(
        "demo.kicad_pro",
        r#"{"schematic": {"top_level_sheets": [{"filename": "template.kicad_sch", "name": "template", "uuid": "00000000-0000-0000-0000-000000000000"}]}}"#,
    );
    let project = load(&files);
    assert_eq!(project.problems, []);
    assert_eq!(project.top_level, ["demo.kicad_sch"]);
    assert_eq!(project.hierarchy[0].name, "demo");
}

#[test]
fn pages_sort_numerically_then_by_visit() {
    let root = format!(
        "{}{}{}",
        sheet(0xa, 10, "A", "a.kicad_sch", &[("demo", &format!("/{}", u(1)), "10")]),
        sheet(0xb, 20, "B", "b.kicad_sch", &[("demo", &format!("/{}", u(1)), "9")]),
        root_pages("1"),
    );

    let files: MemoryFiles = [
        ("demo.kicad_sch", schematic(1, &root).as_str()),
        ("a.kicad_sch", schematic(2, "").as_str()),
        ("b.kicad_sch", schematic(3, "").as_str()),
    ]
    .into_iter()
    .collect();

    let project = load(&files);
    let pages: Vec<&str> = project.hierarchy.iter().map(|p| p.page.as_str()).collect();
    assert_eq!(pages, ["1", "9", "10"]);

    // The missing project file is reported, and the default root is used.
    assert_eq!(
        project.problems,
        [Problem::MissingFile { file: "demo.kicad_pro".into(), referenced_by: None }]
    );
}

#[test]
fn missing_files_and_recursion() {
    let root = format!(
        "{}{}{}",
        sheet(0xa, 10, "Gone", "gone.kicad_sch", &[]),
        sheet(0xb, 20, "Loop", "loop.kicad_sch", &[]),
        root_pages("1"),
    );
    let looping = sheet(0xc, 10, "Back", "demo.kicad_sch", &[]);

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("loop.kicad_sch", schematic(2, &looping));

    let project = load(&files);
    assert_eq!(
        project.problems,
        [
            Problem::MissingFile {
                file: "gone.kicad_sch".into(),
                referenced_by: Some("demo.kicad_sch".into())
            },
            Problem::Recursion {
                file: "demo.kicad_sch".into(),
                referenced_by: "loop.kicad_sch".into()
            },
        ]
    );

    // The sheet with the missing file is still a use of a sheet; the recursive one is not.
    let paths: Vec<InstancePath> = project.hierarchy.iter().map(|p| p.path.clone()).collect();
    assert_eq!(paths, [path(&[1]), path(&[1, 0xa]), path(&[1, 0xb])]);
}

fn denied(path: &str) -> FileError {
    FileError::new(path, FileErrorKind::PermissionDenied, "denied")
}

#[test]
fn unreadable_and_invalid_files() {
    struct Failing;

    impl FileSource for Failing {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            match path {
                "demo.kicad_pro" => Ok(Some("{}".into())),
                "demo.kicad_sch" => Ok(Some("(kicad_sch (version 20261123) (bogus))".into())),
                _ => Err(denied(path)),
            }
        }
    }

    let project = Project::load(&Failing, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert!(
        matches!(&project.problems[..], [Problem::Invalid { file, .. }] if file == "demo.kicad_sch")
    );
    assert!(project.hierarchy.is_empty());

    let error = Project::load(&Failing, "other.kicad_pro", &LoadOptions::default()).unwrap_err();
    assert_eq!(error, LoadError::Unreadable(denied("other.kicad_pro")));

    let files: MemoryFiles = [("demo.kicad_pro", "{")].into_iter().collect();
    let error = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap_err();
    assert!(matches!(error, LoadError::InvalidProjectFile(_)));
}

#[test]
fn subsheet_names_use_text_variables_and_relative_paths() {
    let root =
        format!("{}{}", sheet(0xa, 10, "Sub", "${DIR}/child.kicad_sch", &[]), root_pages("1"));
    let child = sheet(0xb, 10, "Leaf", "../leaf.kicad_sch", &[]);

    let mut files = MemoryFiles::new();
    files.insert("proj/demo.kicad_pro", r#"{"text_variables": {"DIR": "sub"}}"#);
    files.insert("proj/demo.kicad_sch", schematic(1, &root));
    files.insert("proj/sub/child.kicad_sch", schematic(2, &child));
    files.insert("proj/leaf.kicad_sch", schematic(3, ""));

    let project = Project::load(&files, "proj/demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);
    let loaded: Vec<&str> = project.schematics.keys().map(String::as_str).collect();
    assert_eq!(loaded, ["proj/demo.kicad_sch", "proj/leaf.kicad_sch", "proj/sub/child.kicad_sch"]);
    assert_eq!(project.hierarchy.len(), 3);
}

#[test]
fn multiple_top_level_sheets() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "b.kicad_sch", "name": "Second", "uuid": "{}"}},
            {{"filename": "a.kicad_sch", "name": "First", "uuid": "00000000-0000-0000-0000-000000000000"}}
        ]}}}}"#,
        u(0x50)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("a.kicad_sch", schematic(0x10, &root_pages("1")));
    files.insert("b.kicad_sch", schematic(0x20, &root_pages("2")));

    let project = load(&files);
    assert_eq!(project.problems, []);

    // The recorded UUID replaces the file's; a nil one does not.
    assert_eq!(project.top_level_uuids(), [uuid(0x50), uuid(0x10)]);

    let names: Vec<&str> = project.hierarchy.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["First", "Second"]);
}

#[test]
fn missing_roots_keep_the_rest_aligned() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "missing.kicad_sch", "name": "Gone", "uuid": "{}"}},
            {{"filename": "b.kicad_sch", "name": "Second", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40),
        u(0x50)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("b.kicad_sch", schematic(0x20, &root_pages("1")));

    let mut project = load(&files);
    let second =
        TopLevelSheet { uuid: uuid(0x50), name: "Second".into(), filename: "b.kicad_sch".into() };
    assert_eq!(project.top_level_sheets(), std::slice::from_ref(&second));

    // Saving keeps the root that did not load as recorded (where KiCad would drop it), and the
    // other's identity.
    let gone = TopLevelSheet {
        uuid: uuid(0x40),
        name: "Gone".into(),
        filename: "missing.kicad_sch".into(),
    };
    project.normalize();
    assert_eq!(project.file.top_level_sheets(), [gone.clone(), second.clone()]);
    assert_eq!(project.top_level_sheets(), std::slice::from_ref(&second));
    project.normalize();
    assert_eq!(project.file.top_level_sheets(), [gone, second.clone()]);
    assert_eq!(project.top_level_sheets(), [second]);
}

#[test]
fn unreadable_roots_are_reported_not_replaced() {
    struct Files;

    impl FileSource for Files {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            match path {
                "demo.kicad_pro" => Ok(Some(
                    r#"{"schematic": {"top_level_sheets": [{"filename": "other.kicad_sch", "name": "Other", "uuid": "00000000-0000-0000-0000-000000000000"}]}}"#.into(),
                )),
                "demo.kicad_sch" => Ok(Some(schematic(1, &root_pages("1")).into())),
                _ => Err(denied(path)),
            }
        }
    }

    // Only a missing root is replaced by the default; an unreadable one is reported.
    let project = Project::load(&Files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.top_level, ["other.kicad_sch"]);
    assert!(
        matches!(&project.problems[..], [Problem::Unreadable { file, .. }] if file == "other.kicad_sch")
    );
}

#[test]
fn schematic_data_goes_to_the_first_root_that_loaded() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "missing.kicad_sch", "name": "Gone", "uuid": "{}"}},
            {{"filename": "b.kicad_sch", "name": "B", "uuid": "{}"}},
            {{"filename": "c.kicad_sch", "name": "C", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40),
        u(0x50),
        u(0x60)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("b.kicad_sch", schematic(0x20, &root_pages("1")));
    files.insert(
        "c.kicad_sch",
        schematic(0x30, &format!("{} (embedded_fonts yes)", root_pages("2"))),
    );

    let mut project = load(&files);
    project.normalize();
    assert_eq!(project.schematics["b.kicad_sch"].embedded_fonts, Some(true));
    assert_eq!(project.schematics["c.kicad_sch"].embedded_fonts, None);

    // Normalizing again changes nothing.
    let written = project.to_kicad_files().unwrap();
    project.normalize();
    assert_eq!(project.to_kicad_files().unwrap(), written);
}

#[test]
fn repairing_again_keeps_legacy_root_pages() {
    // From between 20221002 and 20221110, when page numbers were in `sheet_instances`.
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root_pages("7")).replace("20261123", "20221004"));

    let mut project = load(&files);
    assert_eq!(project.hierarchy[0].page, "7");
    project.repair();
    assert_eq!(project.hierarchy[0].page, "7");
}

#[test]
fn roots_outside_the_project_directory() {
    let mut files = MemoryFiles::new();
    files.insert(
        "proj/demo.kicad_pro",
        r#"{"schematic": {"top_level_sheets": [{"filename": "../shared/root.kicad_sch", "name": "demo", "uuid": "00000000-0000-0000-0000-000000000000"}]}}"#,
    );
    files.insert("shared/root.kicad_sch", schematic(1, &root_pages("1")));

    let mut project =
        Project::load(&files, "proj/demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(project.problems, []);
    assert_eq!(project.top_level, ["shared/root.kicad_sch"]);

    project.normalize();
    assert_eq!(project.file.top_level_sheets()[0].filename, "../shared/root.kicad_sch");

    let written: MemoryFiles =
        project.to_kicad_files().unwrap().iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let reloaded = Project::load(&written, "proj/demo.kicad_pro", &LoadOptions::default()).unwrap();
    assert_eq!(reloaded.problems, []);
    assert_eq!(reloaded.top_level, ["shared/root.kicad_sch"]);
}

#[test]
fn virtual_root_prefixes_are_ignored() {
    // A sheet instance whose path starts with the virtual root's nil UUID.
    let prefixed = format!("/{}/{}", u(0), u(1));
    let root = format!(
        "{}{}",
        sheet(0xa, 10, "A", "a.kicad_sch", &[("demo", &prefixed, "7")]),
        root_pages("1")
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert(
        "a.kicad_sch",
        schematic(
            2,
            &resistor(0x100, "R1", &[("demo", &format!("/{}/{}/{}", u(0), u(1), u(0xa)), "R5", 2)]),
        ),
    );

    let mut project = load(&files);
    let pages: Vec<&str> = project.hierarchy.iter().map(|p| p.page.as_str()).collect();
    assert_eq!(pages, ["1", "7"]);

    // Repair and normalizing keep the instances (and their pages and references).
    project.normalize();
    let sheet = project.schematics["demo.kicad_sch"].sheets().next().unwrap().clone();
    let kept: Vec<(&InstancePath, &str)> =
        sheet.instances.iter().flat_map(|p| &p.paths).map(|i| (&i.path, i.page.as_str())).collect();
    assert_eq!(kept, [(&path(&[0, 1]), "7")]);

    let [symbol] = &symbols(&project, "a.kicad_sch")[..] else { panic!("one symbol") };
    assert_eq!((symbol.reference(), symbol.unit), (Some("R5"), 2));
}

#[test]
fn normalize_refreshes_references_and_prunes_instances() {
    let root = format!("/{}", u(1));
    let (a, b, orphan) =
        (format!("{root}/{}", u(0xa)), format!("{root}/{}", u(0xb)), format!("{root}/{}", u(0xc)));
    let foreign = format!("/{}/{}", u(0x99), u(1));

    let child = resistor(
        0x100,
        "R?",
        &[
            ("foreign", &foreign, "R7", 1),
            ("old", &orphan, "R9", 1),
            ("old", &a, "R5", 2),
            ("old", &b, "R3", 1),
        ],
    );

    let mut project = load(&two_uses(&child));
    project.normalize();

    let [symbol] = &symbols(&project, "sub/child.kicad_sch")[..] else { panic!("one symbol") };

    // B is the first use in page order.
    assert_eq!(symbol.reference(), Some("R3"));
    assert_eq!(symbol.unit, 1);

    let grouped: Vec<(&str, Vec<&str>)> = symbol
        .instances
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.paths.iter().map(|i: &SymbolInstance| i.reference.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(grouped, [("demo", vec!["R5", "R3"]), ("foreign", vec!["R7"])]);

    // Normalizing again changes nothing, and the files read back the same.
    let written = project.to_kicad_files().unwrap();
    let mut again = project.clone();
    again.normalize();
    assert_eq!(again.to_kicad_files().unwrap(), written);

    let reread: MemoryFiles = written.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    assert_eq!(load(&reread).schematics, project.schematics);
}

#[test]
fn missing_instances_are_added_on_load() {
    // An instance only for a sheet that no longer uses this file, in another project's name.
    let stale = format!("/{}/{}", u(1), u(0xc));
    let child = resistor(0x100, "R12", &[("old", &stale, "R9", 3)]);
    let mut project = load(&two_uses(&child));

    // Loading copies it to each use of the sheet, under this project.
    let [symbol] = &symbols(&project, "sub/child.kicad_sch")[..] else { panic!("one symbol") };
    let added: Vec<(&str, usize)> =
        symbol.instances.iter().map(|p| (p.name.as_str(), p.paths.len())).collect();
    assert_eq!(added, [("old", 1), ("demo", 2)]);

    // Saving keeps those and drops the stale one, which is in this project's hierarchy.
    project.normalize();
    let [symbol] = &symbols(&project, "sub/child.kicad_sch")[..] else { panic!("one symbol") };
    assert_eq!(symbol.reference(), Some("R9"));
    assert_eq!(symbol.unit, 3);
    let paths: Vec<&InstancePath> =
        symbol.instances.iter().flat_map(|p| &p.paths).map(|i| &i.path).collect();
    assert_eq!(paths, [&path(&[1, 0xa]), &path(&[1, 0xb])]);

    // A symbol without instances gets them from its fields.
    let project = load(&two_uses(&resistor(0x100, "R12", &[])));
    let [symbol] = &symbols(&project, "sub/child.kicad_sch")[..] else { panic!("one symbol") };
    assert!(
        symbol.instances.iter().flat_map(|p| &p.paths).all(|i| i.reference == "R12" && i.unit == 1)
    );
}

#[test]
fn normalize_without_ordinal_instance() {
    // Instances, but none for the first use of the sheet (say, after editing the hierarchy
    // without repairing): the reference prefix and unit 1.
    let mut project = load(&two_uses(&resistor(0x100, "R12", &[])));
    let stale = SymbolInstance {
        path: path(&[0x99, 0xc]),
        reference: "R9".into(),
        unit: 3,
        ..Default::default()
    };

    if let Some(Item::Symbol(symbol)) =
        project.schematics.get_mut("sub/child.kicad_sch").and_then(|s| s.items.first_mut())
    {
        symbol.instances = vec![ProjectInstances { name: "other".into(), paths: vec![stale] }];
    }

    project.normalize();
    let [symbol] = &symbols(&project, "sub/child.kicad_sch")[..] else { panic!("one symbol") };
    assert_eq!(symbol.reference(), Some("R"));
    assert_eq!(symbol.unit, 1);
    assert_eq!(symbol.instances.len(), 1);
}

#[test]
fn normalize_sheet_instances() {
    let root_path = format!("/{}", u(1));
    let stale = format!("/{}/{}", u(1), u(0xc));
    let foreign = format!("/{}", u(0x99));

    let root = format!(
        "{}{}",
        sheet(
            0xa,
            10,
            "A",
            "a.kicad_sch",
            &[
                ("x", &foreign, "4"),
                ("old", &stale, "5"),
                ("old", &root_path, "2"),
                ("x", &foreign, "6")
            ]
        ),
        root_pages("1"),
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("a.kicad_sch", schematic(2, ""));

    let mut project = load(&files);
    project.normalize();

    let sheet = project.schematics["demo.kicad_sch"].sheets().next().unwrap().clone();
    let grouped: Vec<(&str, Vec<&str>)> = sheet
        .instances
        .iter()
        .map(|p| (p.name.as_str(), p.paths.iter().map(|i| i.page.as_str()).collect()))
        .collect();

    // Order is kept, the stale path is dropped, and runs are grouped by their first step.
    assert_eq!(grouped, [("x", vec!["4"]), ("demo", vec!["2"]), ("x", vec!["6"])]);
}

#[test]
fn sheet_instances_group_after_the_virtual_root() {
    // Both paths start with the virtual root's nil UUID; only the first sheet after it says
    // which project each is for.
    let ours = format!("/{}/{}", u(0), u(1));
    let foreign = format!("/{}/{}", u(0), u(0x99));
    let root = format!(
        "{}{}",
        sheet(0xa, 10, "A", "a.kicad_sch", &[("demo", &ours, "2"), ("x", &foreign, "6")]),
        root_pages("1"),
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("a.kicad_sch", schematic(2, ""));

    // Saved and opened again, the foreign instance keeps its project and page.
    for _ in 0..2 {
        let mut project = load(&files);
        project.normalize();
        project.save(&mut files).unwrap();

        let sheet = project.schematics["demo.kicad_sch"].sheets().next().unwrap().clone();
        let grouped: Vec<(&str, Vec<&str>)> = sheet
            .instances
            .iter()
            .map(|p| (p.name.as_str(), p.paths.iter().map(|i| i.page.as_str()).collect()))
            .collect();
        assert_eq!(grouped, [("demo", vec!["2"]), ("x", vec!["6"])]);
        assert_eq!(sheet.instances[1].paths[0].path, path(&[0, 0x99]));
    }
}

#[test]
fn normalize_project_file() {
    let aliases = "(bus_alias \"DATA\" (members \"D0\" \"D1\"))";
    let child = "(bus_alias \"DATA\" (members \"X\")) (bus_alias \"ADDR\" (members \"A0\"))";
    let mut files = two_uses(child);
    let root = String::from_utf8(files.0["demo.kicad_sch"].clone()).unwrap();
    files.insert(
        "demo.kicad_sch",
        root.replace("(lib_symbols)", &format!("(lib_symbols) {aliases}")),
    );

    let mut project = load(&files);
    project.file.json.remove(&["meta", "filename"]);
    project.normalize();

    assert!(project.schematics.values().all(|s| s.bus_aliases.is_empty()));
    let moved = project.file.bus_aliases().unwrap();
    assert_eq!(moved["DATA"], ["D0", "D1"]);
    assert_eq!(moved["ADDR"], ["A0"]);

    assert_eq!(project.file.filename(), Some("demo.kicad_pro"));
    assert_eq!(
        project.file.top_level_sheets(),
        [TopLevelSheet { uuid: uuid(1), name: "demo".into(), filename: "demo.kicad_sch".into() }]
    );

    // Aliases already in the project file take precedence; the schematics' are dropped.
    let mut project = load(&files);
    project.file.set_bus_aliases(&BTreeMap::new());
    project.normalize();
    assert_eq!(project.file.bus_aliases(), Some(BTreeMap::new()));
    assert!(project.schematics.values().all(|s| s.bus_aliases.is_empty()));
}

#[test]
fn reference_prefixes() {
    use crate::normalize::reference_prefix;

    assert_eq!(reference_prefix("R12"), "R");
    assert_eq!(reference_prefix("U?"), "U");
    assert_eq!(reference_prefix("#PWR*"), "#PWR");
    assert_eq!(reference_prefix("~TP 3"), "TP");
    assert_eq!(reference_prefix("42"), "U");
}

#[test]
fn roots_sharing_a_file_keep_their_own_identity() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "a.kicad_sch", "name": "First", "uuid": "{}"}},
            {{"filename": "a.kicad_sch", "name": "Second", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40),
        u(0x50)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("a.kicad_sch", schematic(0x10, &root_pages("1")));

    let mut project = load(&files);
    let sheets = [
        TopLevelSheet { uuid: uuid(0x40), name: "First".into(), filename: "a.kicad_sch".into() },
        TopLevelSheet { uuid: uuid(0x50), name: "Second".into(), filename: "a.kicad_sch".into() },
    ];
    assert_eq!(project.top_level_sheets(), sheets);
    project.normalize();
    assert_eq!(project.file.top_level_sheets(), sheets);
    assert_eq!(project.top_level_sheets(), sheets);
}

#[test]
fn groups_keep_unreadable_members() {
    let body = format!(
        "(junction (at 1 1) (diameter 0) (color 0 0 0 0) (uuid \"{}\") (bogus))
         (junction (at 2 2) (diameter 0) (color 0 0 0 0) (uuid \"{}\"))
         (group \"\" (uuid \"{}\") (members \"{}\" \"{}\" \"{}\"))
         {}",
        u(0x31),
        u(0x32),
        u(0x33),
        u(0x31),
        u(0x32),
        u(0x34),
        root_pages("1"),
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#);
    files.insert("demo.kicad_sch", schematic(1, &body));

    let options = LoadOptions::default().lenient(true);
    let mut project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    let schematic = &project.schematics["demo.kicad_sch"];
    assert!(matches!(schematic.items[0], Item::Invalid(_)), "{:?}", schematic.items[0]);

    // The missing item is dropped; the unreadable one is kept, as it is written back.
    project.normalize();
    let members = project.schematics["demo.kicad_sch"].items.iter().find_map(|item| match item {
        Item::Group(group) => Some(group.members.clone()),
        _ => None,
    });
    assert_eq!(members, Some(vec![uuid(0x31), uuid(0x32)]));
}

#[test]
fn project_extension_ignores_case() {
    let mut files = MemoryFiles::new();
    files.insert("demo.KICAD_PRO", r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#);
    files.insert("demo.kicad_sch", schematic(1, &root_pages("1")));

    let project = Project::load(&files, "demo.KICAD_PRO", &LoadOptions::default()).unwrap();
    assert_eq!(project.name, "demo");
    assert_eq!(project.problems, []);
    assert_eq!(project.hierarchy.len(), 1);
}

#[test]
fn roots_sharing_a_file_share_a_stable_page() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "a.kicad_sch", "name": "First", "uuid": "{}"}},
            {{"filename": "a.kicad_sch", "name": "Second", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40),
        u(0x50)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("a.kicad_sch", schematic(0x10, &root_pages("1")));

    // Opening, saving, and opening again changes nothing.
    for _ in 0..3 {
        let mut project = load(&files);
        let pages: Vec<&str> = project.hierarchy.iter().map(|p| p.page.as_str()).collect();
        assert_eq!(pages, ["1", "1"]);
        project.repair();
        project.normalize();
        project.save(&mut files).unwrap();
    }

    // Unnumbered, they are numbered once.
    files.insert("a.kicad_sch", schematic(0x10, ""));
    let project = load(&files);
    let pages: Vec<&str> = project.hierarchy.iter().map(|p| p.page.as_str()).collect();
    assert_eq!(pages, ["1", "1"]);
}

#[test]
fn legacy_instances_migrate_in_every_root() {
    // From before 20221002: paths leave out the root, and the root lists every symbol's
    // reference and every sheet's page. The second root is given another UUID by the project
    // file, and the first does not load.
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "missing.kicad_sch", "name": "Gone", "uuid": "{}"}},
            {{"filename": "b.kicad_sch", "name": "Second", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40),
        u(0x50)
    );
    let body = format!(
        "{}(symbol_instances (path \"/{}\" (reference \"R7\") (unit 2)))
         (sheet_instances (path \"/\" (page \"4\")))",
        resistor(0x21, "R?", &[]),
        u(0x21)
    );

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    files.insert("b.kicad_sch", schematic(0x20, &body).replace("20261123", "20220914"));

    let project = load(&files);
    assert_eq!(project.hierarchy[0].page, "4");
    let symbol = &symbols(&project, "b.kicad_sch")[0];
    assert_eq!(symbol.reference(), Some("R7"));
    let instance = &symbol.instances.last().unwrap().paths[0];
    assert_eq!(
        (&instance.path, instance.reference.as_str(), instance.unit),
        (&path(&[0x50]), "R7", 2)
    );
}

/// Loads `files` through a [`ProjectLoader`], supplying the last wanted file first if `reverse`,
/// and returns the project and the order files were supplied in.
fn supply_all(files: &MemoryFiles, reverse: bool) -> (Project, Vec<String>) {
    let mut loader = ProjectLoader::new("demo.kicad_pro", &LoadOptions::default());
    let mut order = Vec::new();

    while let Some(path) =
        if reverse { loader.wanted().last() } else { loader.wanted().first() }.cloned()
    {
        loader.supply(&path, files.read(&path));
        order.push(path);
    }

    (loader.finish().unwrap(), order)
}

#[test]
fn files_can_be_supplied_in_any_order() {
    // `shared` is used twice, `bad` and `gone` are problems reported for each use, and `a`
    // contains itself.
    let root = [
        sheet(0xa, 10, "A", "a.kicad_sch", &[]),
        sheet(0xb, 20, "B", "b.kicad_sch", &[]),
        sheet(0xc, 30, "Gone", "gone.kicad_sch", &[]),
        root_pages("1"),
    ]
    .concat();
    let a = [
        sheet(0x1a, 10, "Shared", "shared.kicad_sch", &[]),
        sheet(0x1b, 20, "Self", "a.kicad_sch", &[]),
        sheet(0x1c, 30, "Bad", "bad.kicad_sch", &[]),
    ]
    .concat();
    let b = [
        sheet(0x2a, 10, "Shared", "shared.kicad_sch", &[]),
        sheet(0x2b, 20, "Bad", "bad.kicad_sch", &[]),
        sheet(0x2c, 30, "Gone", "gone.kicad_sch", &[]),
    ]
    .concat();

    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &root));
    files.insert("a.kicad_sch", schematic(2, &a));
    files.insert("b.kicad_sch", schematic(3, &b));
    files.insert("shared.kicad_sch", schematic(4, ""));
    files.insert("bad.kicad_sch", vec![0xff]);

    let (forward, forward_order) = supply_all(&files, false);
    let (reverse, reverse_order) = supply_all(&files, true);
    assert_ne!(forward_order, reverse_order);
    assert_eq!(forward, reverse);
    assert_eq!(forward, load(&files));

    // Each file is wanted once.
    let mut unique = forward_order.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), forward_order.len());

    let problems: Vec<String> = forward.problems.iter().map(Problem::to_string).collect();
    assert_eq!(
        problems,
        [
            "a.kicad_sch (used by a.kicad_sch) is already one of its ancestors",
            "bad.kicad_sch: not UTF-8 text",
            "bad.kicad_sch: not UTF-8 text",
            "gone.kicad_sch (used by b.kicad_sch) does not exist",
            "gone.kicad_sch (used by demo.kicad_sch) does not exist",
        ]
    );
}

#[test]
fn loader_wants_the_default_root_only_for_a_missing_one() {
    let project_file = format!(
        r#"{{"schematic": {{"top_level_sheets": [
            {{"filename": "old.kicad_sch", "name": "Old", "uuid": "{}"}}
        ]}}}}"#,
        u(0x40)
    );
    let start = || {
        let mut loader = ProjectLoader::new("demo.kicad_pro", &LoadOptions::default());
        loader.supply("demo.kicad_pro", Ok(Some(project_file.clone().into())));
        assert_eq!(loader.wanted(), ["old.kicad_sch"]);
        loader
    };

    let mut missing = start();
    missing.supply("old.kicad_sch", Ok(None));
    assert_eq!(missing.wanted(), ["demo.kicad_sch"]);
    missing.supply("demo.kicad_sch", Ok(Some(schematic(1, &root_pages("1")).into())));
    let project = missing.finish().unwrap();
    assert_eq!(project.top_level, ["demo.kicad_sch"]);
    assert_eq!(project.problems, []);

    let mut unreadable = start();
    unreadable.supply("old.kicad_sch", Err(denied("old.kicad_sch")));
    assert!(unreadable.wanted().is_empty());
    assert_eq!(unreadable.finish().unwrap().top_level, ["old.kicad_sch"]);
}

#[test]
fn nothing_is_wanted_after_loading_fails() {
    let path = "demo.kicad_pro";
    let supply = |contents| {
        let mut loader = ProjectLoader::new(path, &LoadOptions::default());
        loader.supply(path, contents);
        assert!(loader.wanted().is_empty());
        loader.finish().unwrap_err()
    };

    assert_eq!(supply(Err(denied(path))), LoadError::Unreadable(denied(path)));
    assert!(matches!(supply(Ok(Some(b"{".to_vec()))), LoadError::InvalidProjectFile(_)));
}

#[test]
fn unfinished_loading_is_an_error() {
    let loader = ProjectLoader::new("./demo.kicad_pro", &LoadOptions::default());
    let error = loader.clone().finish().unwrap_err();
    assert_eq!(error, LoadError::Incomplete(vec!["demo.kicad_pro".into()]));

    // Files that are not wanted, and ones already supplied, are ignored.
    let mut loader = loader;
    loader.supply("other.kicad_sch", Ok(Some(b"junk".to_vec())));
    loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
    loader.supply("demo.kicad_pro", Ok(None));
    assert_eq!(loader.wanted(), ["demo.kicad_sch"]);
    let error = loader.finish().unwrap_err();
    assert_eq!(error.to_string(), "files not supplied: demo.kicad_sch");
}

/// Files that each use the next one twice, so that there are 2^30 uses of the last.
#[test]
fn designs_that_are_too_large() {
    const LEVELS: u32 = 30;
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    for level in 0..=LEVELS {
        let name = if level == 0 { "demo".to_owned() } else { level.to_string() };
        let next = format!("{}.kicad_sch", level + 1);
        let sheets = [sheet(0xa, 10, "A", &next, &[]), sheet(0xb, 40, "B", &next, &[])].concat();
        let sheets = if level == LEVELS { "" } else { &sheets };
        files.insert(format!("{name}.kicad_sch"), schematic(u64::from(level) + 1, sheets));
    }
    let limits = DesignLimits { bytes: 1_000_000, sheets: 1_000, depth: 100, memory: u64::MAX };
    let load =
        |limits| Project::load(&files, "demo.kicad_pro", &LoadOptions::default().limits(limits));
    assert_eq!(load(limits), Err(LoadError::TooLarge(limits)));
    // The depth alone stops it as well.
    let limits =
        DesignLimits { bytes: u64::MAX, sheets: 1_000, depth: LEVELS as usize, memory: u64::MAX };
    assert_eq!(load(limits), Err(LoadError::TooLarge(limits)));
}

/// The memory for all files counts, and what was only needed to read one is there for the next.
#[test]
fn designs_that_take_too_much_memory() {
    let files = two_uses("");
    let load = |files: &MemoryFiles, memory| {
        let limits = DesignLimits { bytes: u64::MAX, sheets: 100, depth: 10, memory };
        Project::load(files, "demo.kicad_pro", &LoadOptions::default().limits(limits))
    };
    let mut least = 0;
    let project = loop {
        match load(&files, least) {
            Ok(project) => break project,
            Err(error) => assert!(matches!(error, LoadError::TooLarge(_))),
        }
        least += 1_000;
    };
    assert_eq!(project, self::load(&files));

    // Both the schematics and the project file have to fit in.
    let mut larger = files.clone();
    larger.insert("demo.kicad_pro", format!("{{}}{}", " ".repeat(1_000)));
    assert!(matches!(load(&larger, least), Err(LoadError::TooLarge(_))));
    assert!(load(&larger, least + 128 * 1_000).is_ok());

    let mut larger = files.clone();
    larger.insert("sub/child.kicad_sch", schematic(2, &"(junction (at 1 2))".repeat(10)));
    assert!(matches!(load(&larger, least), Err(LoadError::TooLarge(_))));
    // Nothing is wanted, and nothing read, if there is no memory for the project file.
    let limits = DesignLimits { bytes: u64::MAX, sheets: 100, depth: 10, memory: 1 };
    let mut loader = ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
    loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
    assert!(loader.wanted().is_empty());
    assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
}

#[test]
fn design_limits() {
    // Each use counts, and also those of files that are missing.
    let child = sheet(0xc, 10, "C", "none.kicad_sch", &[]);
    let mut files = two_uses(&child);
    let bytes = |files: &MemoryFiles, file: &str| files.0[file].len() as u64;
    // More than what a use counts as at least.
    let long = format!("{}\n{}", schematic(2, &child), " ".repeat(2_000));
    files.insert("sub/child.kicad_sch", long);
    let root = bytes(&files, "demo.kicad_sch").max(DesignLimits::MIN_USE_BYTES);
    let size = root
        + 2 * bytes(&files, "sub/child.kicad_sch")
        + 2 * DesignLimits::MIN_USE_BYTES
        + 3 * "demo.kicad_sch".len() as u64
        + 4 * "sub/child.kicad_sch".len() as u64
        + 2 * "sub/none.kicad_sch".len() as u64
        // The missing sheet gets a page number for each use of the one it is in.
        + 2 * (size_of::<[Uuid; 2]>() + "demo".len()) as u64;

    let load = |bytes, depth| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes,
            sheets: 1_000,
            depth,
            memory: u64::MAX,
        });
        Project::load(&files, "demo.kicad_pro", &options)
    };
    assert_eq!(load(size, 3).unwrap(), self::load(&files));
    assert!(matches!(load(size - 1, 3), Err(LoadError::TooLarge(_))));
    assert!(matches!(load(size, 2), Err(LoadError::TooLarge(_))));

    // A sheet that contains itself is not endless.
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &sheet(0xa, 10, "A", "demo.kicad_sch", &[])));
    let options = LoadOptions::default().limits(DesignLimits {
        bytes: 1_100,
        sheets: 1_000,
        depth: 1,
        memory: u64::MAX,
    });
    let project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    assert!(matches!(project.problems[..], [Problem::Recursion { .. }]));
}

/// What files say, or do not say, does not get them past the limits.
#[test]
fn design_limits_of_bad_files() {
    let load = |files: &MemoryFiles, bytes, depth| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes,
            sheets: 1_000,
            depth,
            memory: u64::MAX,
        });
        Project::load(files, "demo.kicad_pro", &options)
    };

    // A file that cannot be read is as large as it is.
    let mut files = two_uses("");
    files.insert("sub/child.kicad_sch", schematic(2, &format!("({})", "x".repeat(10_000))));
    assert!(matches!(load(&files, 20_000, 2), Err(LoadError::TooLarge(_))));
    let project = load(&files, 30_000, 2).unwrap();
    assert!(matches!(project.problems[..], [Problem::Invalid { .. }, Problem::Invalid { .. }]));

    // A sheet without a file is a sheet too.
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &sheet(0xa, 10, "A", "", &[])));
    assert!(matches!(load(&files, 10_000, 1), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, 10_000, 2).unwrap().hierarchy.len(), 2);

    // Neither is one that is not text.
    let mut files = two_uses("");
    files.insert("sub/child.kicad_sch", vec![0xff; 10_000]);
    assert!(matches!(load(&files, 20_000, 2), Err(LoadError::TooLarge(_))));
    assert!(load(&files, 30_000, 2).is_ok());

    // Long paths count.
    let variables = format!(r#"{{"text_variables": {{"LONG": "{}"}}}}"#, "x".repeat(20_000));
    let sheets: String = (0xa..0x14).map(|id| sheet(id, 10, "A", "${LONG}", &[])).collect();
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", variables);
    files.insert("demo.kicad_sch", schematic(1, &sheets));
    assert!(matches!(load(&files, 200_000, 2), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, 220_000, 2).unwrap().hierarchy.len(), 11);

    // Longer ones are too much by themselves, but only if there are limits.
    let variables = format!(r#"{{"text_variables": {{"HERE": "{}"}}}}"#, "./".repeat(20_000));
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", variables);
    files.insert("demo.kicad_sch", schematic(1, &sheet(0xa, 10, "A", "${HERE}a.kicad_sch", &[])));
    files.insert("a.kicad_sch", schematic(2, ""));
    assert!(matches!(load(&files, u64::MAX, 2), Err(LoadError::TooLarge(_))));
    let project = self::load(&files);
    assert_eq!((project.hierarchy.len(), project.problems.len()), (2, 0));
}

/// The depth that is documented as safe is. Tests run on threads with the usual stack.
#[test]
fn safe_depth() {
    const DEPTH: usize = 300;
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    for level in 1..=DEPTH {
        let name = if level == 1 { "demo".to_owned() } else { level.to_string() };
        let next = sheet(0xa, 10, "A", &format!("{}.kicad_sch", level + 1), &[]);
        let next = if level == DEPTH { "" } else { &next };
        files.insert(format!("{name}.kicad_sch"), schematic(level as u64, next));
    }
    let load = |depth| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes: u64::MAX,
            sheets: DEPTH,
            depth,
            memory: u64::MAX,
        });
        Project::load(&files, "demo.kicad_pro", &options)
    };
    assert_eq!(load(DEPTH).unwrap().hierarchy.len(), DEPTH);
    assert!(matches!(load(DEPTH - 1), Err(LoadError::TooLarge(_))));
}

/// Each use counts, however small it is and wherever it is.
#[test]
fn many_uses() {
    let load = |files: &MemoryFiles, bytes, sheets| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes,
            sheets,
            depth: 2,
            memory: u64::MAX,
        });
        Project::load(files, "demo.kicad_pro", &options)
    };
    let sheets: String =
        (0..500).map(|id| sheet(0x1000 + id, 10, "A", "a.kicad_sch", &[])).collect();
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &sheets));
    files.insert("a.kicad_sch", schematic(2, &resistor(0xc, "R?", &[])));
    assert!(matches!(load(&files, u64::MAX, 500), Err(LoadError::TooLarge(_))));
    let project = load(&files, u64::MAX, 501).unwrap();
    assert_eq!(project.hierarchy.len(), 501);
    let symbol = project.schematics["a.kicad_sch"].symbols().next().unwrap();
    let paths: Vec<_> = symbol.instances.iter().flat_map(|project| &project.paths).collect();
    assert_eq!(paths.len(), 500);
    assert!(paths.iter().all(|instance| project.is_path_in_hierarchy(&instance.path)));

    // Top-level sheets count too, before another file takes the place of a missing one.
    let root = format!(r#"{{"uuid": "{}", "name": "x", "filename": "x.kicad_sch"}}"#, u(1));
    let roots = vec![root; 500].join(",");
    let mut files = MemoryFiles::new();
    files
        .insert("demo.kicad_pro", format!(r#"{{"schematic": {{"top_level_sheets": [{roots}]}}}}"#));
    let limits = DesignLimits { bytes: 499_999, sheets: 500, depth: 2, memory: u64::MAX };
    for limits in [limits, DesignLimits { bytes: u64::MAX, sheets: 499, ..limits }] {
        let mut loader =
            ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
        loader.supply("demo.kicad_pro", files.read("demo.kicad_pro"));
        assert!(loader.wanted().is_empty());
        assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
    }

    // Problems name the schematic with the sheet, so its path counts.
    let parent = format!("{}.kicad_sch", "p".repeat(10_000));
    let sheets: String =
        (0..10).map(|id| sheet(0x1000 + id, 10, "A", "a.kicad_sch", &[])).collect();
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &sheet(0xa, 10, "A", &parent, &[])));
    files.insert(parent, schematic(2, &sheets));
    let load = |bytes| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes,
            sheets: 100,
            depth: 3,
            memory: u64::MAX,
        });
        Project::load(&files, "demo.kicad_pro", &options)
    };
    assert!(matches!(load(100_000), Err(LoadError::TooLarge(_))));
    assert!(load(150_000).is_ok());
}

/// Files are no longer wanted once a design is too large.
#[test]
fn too_large_designs_are_not_read() {
    /// How many files are read of a chain of these, each using the next.
    fn files_read(bytes: u64, depth: usize, padding: usize) -> usize {
        let limits = DesignLimits { bytes, sheets: 1_000, depth, memory: u64::MAX };
        let mut loader =
            ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
        loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
        let mut read = 0;
        while let [path] = loader.wanted() {
            read += 1;
            let path = path.clone();
            let next = sheet(0xa, 10, "A", &format!("{read}.kicad_sch"), &[]);
            let text = schematic(read as u64, &next) + &" ".repeat(padding);
            loader.supply(&path, Ok(Some(text.into_bytes())));
        }
        assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
        read
    }

    assert_eq!(files_read(u64::MAX, 5, 0), 5);
    assert_eq!(files_read(100_000, 1_000, 10_000), 10);
    // Files that are only named count.
    assert!(files_read(100_000, 1_000, 0) < 100);
}

/// That holds for files that are wanted at the same time, too.
#[test]
fn siblings_of_too_large_files_are_not_read() {
    struct Counted(MemoryFiles, RefCell<Vec<String>>);
    impl FileSource for Counted {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            self.1.borrow_mut().push(path.to_owned());
            self.0.read(path)
        }
    }

    let sheets: String =
        (0xa..0x14).map(|id| sheet(id, 10, "A", &format!("{id}.kicad_sch"), &[])).collect();
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &sheets));
    for id in 0xa..0x14 {
        files.insert(format!("{id}.kicad_sch"), schematic(id, "") + &" ".repeat(20_000));
    }
    let files = Counted(files, RefCell::default());

    // With too many sheets, not even the first is.
    let options = LoadOptions::default().limits(DesignLimits {
        bytes: u64::MAX,
        sheets: 10,
        depth: 2,
        memory: u64::MAX,
    });
    let result = Project::load(&files, "demo.kicad_pro", &options);
    assert!(matches!(result, Err(LoadError::TooLarge(_))));
    assert_eq!(files.1.take(), ["demo.kicad_pro", "demo.kicad_sch"]);

    let options = LoadOptions::default().limits(DesignLimits {
        bytes: 50_000,
        sheets: 1_000,
        depth: 2,
        memory: u64::MAX,
    });
    let result = Project::load(&files, "demo.kicad_pro", &options);
    assert!(matches!(result, Err(LoadError::TooLarge(_))));
    let read = files.1.into_inner();
    assert_eq!(read, ["demo.kicad_pro", "demo.kicad_sch", "10.kicad_sch", "11.kicad_sch"]);
}

/// The sheets after the one that is too much are not even looked at.
#[test]
fn sheets_after_the_limit_are_not_followed() {
    let sheets: String =
        (0..100).map(|id| sheet(0x1000 + id, 10, "A", &format!("{id}.kicad_sch"), &[])).collect();
    let limits = DesignLimits { bytes: u64::MAX, sheets: 10, depth: 2, memory: u64::MAX };
    for limits in [limits, DesignLimits { sheets: 1_000, depth: 1, ..limits }] {
        let mut loader =
            ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
        loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
        loader.supply("demo.kicad_sch", Ok(Some(schematic(1, &sheets).into_bytes())));
        assert!(loader.wanted().is_empty());
        // Those it has seen are in its debugging output.
        let seen = format!("{loader:?}");
        assert!(!seen.contains("\"10.kicad_sch\": "), "{limits:?}");
        assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
    }
}

/// A root that is missing counts once, also if another stands in for it.
#[test]
fn limits_with_a_missing_root() {
    let mut files = MemoryFiles::new();
    files.insert(
        "demo.kicad_pro",
        format!(
            r#"{{"schematic": {{"top_level_sheets": [
                {{"uuid": "{}", "name": "x", "filename": "x.kicad_sch"}}]}}}}"#,
            u(1)
        ),
    );
    files.insert("demo.kicad_sch", schematic(1, ""));
    let limits = DesignLimits { bytes: 1_014, sheets: 1, depth: 1, memory: u64::MAX };
    let options = LoadOptions::default().limits(limits);
    let project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    assert_eq!(project.top_level, ["demo.kicad_sch"]);

    // One that cannot be read does not stand in, and so does not count.
    files.insert("demo.kicad_sch", vec![0xff; 10_000]);
    let project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    assert_eq!(project.top_level, ["x.kicad_sch"]);
}

/// Repairing copies what symbols have to every use of their sheet, which has to fit as well.
#[test]
fn limits_of_repairs() {
    let load = |files: &MemoryFiles, bytes| {
        let options = LoadOptions::default().limits(DesignLimits {
            bytes,
            sheets: 1_000,
            depth: 100,
            memory: u64::MAX,
        });
        Project::load(files, "demo.kicad_pro", &options)
    };

    // The root has a long reference for a symbol in a small file, for only one of its uses.
    const LONG: usize = 100_000;
    let sheets: String =
        (0..100).map(|id| sheet(0x1000 + id, 10, "A", "a.kicad_sch", &[])).collect();
    for field in ["reference", "value", "footprint"] {
        let fields = ["reference", "value", "footprint"]
            .map(|name| {
                let value = if name == field { "R".repeat(LONG) } else { "R1".to_owned() };
                format!("({name} \"{value}\")")
            })
            .concat();
        let path = format!("/{}/{}", u(0x1000), u(0xc));
        let body = format!("{sheets}(symbol_instances (path \"{path}\" {fields} (unit 1)))");
        let mut files = MemoryFiles::new();
        files.insert("demo.kicad_pro", "{}");
        files.insert("demo.kicad_sch", schematic(1, &body).replace("20261123", "20220914"));
        files.insert("a.kicad_sch", schematic(2, &resistor(0xc, "R?", &[])));
        let size = (100 * LONG) as u64;
        let result = load(&files, size);
        assert!(matches!(result, Err(LoadError::TooLarge(_))), "{field}");
        assert_eq!(load(&files, size + 1_000_000).unwrap(), self::load(&files), "{field}");
    }

    // The first root has a long page, and the UUID of one of many that share another file. They all
    // have that page until those that repeat it get others.
    let roots: Vec<String> = [("demo", 1)]
        .into_iter()
        .chain((1..=100).map(|id| ("a", id)))
        .map(|(file, id)| {
            format!(r#"{{"uuid": "{}", "name": "x", "filename": "{file}.kicad_sch"}}"#, u(id))
        })
        .collect();
    let project_file = format!(r#"{{"schematic": {{"top_level_sheets": [{}]}}}}"#, roots.join(","));
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file);
    let body = root_pages(&"1".repeat(LONG));
    files.insert("demo.kicad_sch", schematic(1, &body).replace("20261123", "20220914"));
    files.insert("a.kicad_sch", schematic(2, ""));
    let size = (100 * LONG) as u64;
    assert!(matches!(load(&files, size), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, size + 1_000_000).unwrap(), self::load(&files));

    // The same for a sheet in others, if the top-level ones have the same UUID.
    let roots = roots[1].clone() + &format!(",{}", roots[1]).repeat(99);
    let project_file = format!(r#"{{"schematic": {{"top_level_sheets": [{roots}]}}}}"#);
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", project_file.replacen("a.kicad_sch", "demo.kicad_sch", 1));
    let page = "1".repeat(LONG);
    let body = format!("(sheet_instances (path \"/{}\" (page \"{page}\")))", u(0xb));
    files.insert("demo.kicad_sch", schematic(1, &body).replace("20261123", "20220914"));
    files.insert("a.kicad_sch", schematic(2, &sheet(0xb, 10, "B", "b.kicad_sch", &[])));
    files.insert("b.kicad_sch", schematic(3, ""));
    let size = (99 * LONG) as u64;
    assert!(matches!(load(&files, size), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, size + 1_000_000).unwrap(), self::load(&files));

    // Paths are long if sheets are deep.
    const DEPTH: u64 = 100;
    const SYMBOLS: u64 = 1_000;
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    for level in 1..=DEPTH {
        let name = if level == 1 { "demo".to_owned() } else { level.to_string() };
        let body: String = if level == DEPTH {
            (0..SYMBOLS).map(|id| resistor(0x1000 + id, "R?", &[])).collect()
        } else {
            sheet(0xa, 10, "A", &format!("{}.kicad_sch", level + 1), &[])
        };
        files.insert(format!("{name}.kicad_sch"), schematic(level, &body));
    }
    let size: u64 = files.0.values().map(|contents| contents.len() as u64).sum();
    let paths = SYMBOLS * DEPTH * size_of::<Uuid>() as u64;
    assert!(matches!(load(&files, size + paths / 2), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, size + paths + 200_000).unwrap(), self::load(&files));

    // That goes for sheets without symbols, too, as they get page numbers.
    const SHEETS: u64 = 500;
    let body: String =
        (0..SHEETS).map(|id| sheet(0x1000 + id, 10, "A", "leaf.kicad_sch", &[])).collect();
    files.insert(format!("{}.kicad_sch", DEPTH - 1), schematic(DEPTH - 1, &body));
    files.insert("leaf.kicad_sch", schematic(DEPTH, ""));
    let size = body.len() as u64 + (SHEETS + DEPTH) * 1_050;
    let paths = SHEETS * DEPTH * size_of::<Uuid>() as u64;
    assert!(matches!(load(&files, size + paths / 2), Err(LoadError::TooLarge(_))));
    assert_eq!(load(&files, size + paths + 200_000).unwrap(), self::load(&files));
}

/// Repairing spends exactly what it adds, and before it copies what is long.
#[test]
fn costs_of_repairs() {
    let memory = &Budget::unlimited();
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert("demo.kicad_sch", schematic(1, &resistor(0xc, "R?", &[])));
    let mut project = load(&files);
    let symbol = |project: &mut Project| -> PlacedSymbol {
        project.schematics["demo.kicad_sch"].symbols().next().unwrap().clone()
    };
    let check = |project: &Project, bytes: usize| {
        let bytes = bytes as u64;
        assert!(project.clone().repair_within(bytes - 1, memory).is_err());
        assert!(project.clone().repair_within(bytes, memory).is_ok());
    };
    // It is already repaired.
    assert!(project.clone().repair_within(0, memory).is_ok());

    // A symbol without an instance gets one, with its path and the name of the project.
    let root = project.schematics.get_mut("demo.kicad_sch").unwrap();
    for item in &mut root.items {
        if let Item::Symbol(symbol) = item {
            symbol.instances.clear();
        }
    }
    let instance = size_of::<Uuid>() + "demo".len();
    check(&project, instance);

    // So does one from the list of an old root, with its texts.
    let root = project.schematics.get_mut("demo.kicad_sch").unwrap();
    root.version = 20220914;
    root.symbol_instances = Some(vec![LegacySymbolInstance {
        path: path(&[0xc]),
        reference: "R".repeat(1_000),
        unit: 1,
        value: Some("V".repeat(100)),
        footprint: Some("F".repeat(10)),
    }]);
    // The root's page, "1", is from an old list too.
    check(&project, instance + 1_110 + 1);

    // If the texts are too much, nothing is copied.
    let before = symbol(&mut project);
    assert!(project.repair_within(1_109, memory).is_err());
    assert_eq!(symbol(&mut project), before);
}

/// Nothing is wanted if not even the first sheet is within the limits.
#[test]
fn limits_without_room() {
    let limits = DesignLimits { bytes: 1_000, sheets: 1, depth: 1, memory: u64::MAX };
    let start = |limits, project_file: &str| {
        let mut loader =
            ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
        loader.supply("demo.kicad_pro", Ok(Some(project_file.as_bytes().to_vec())));
        loader
    };
    let root = format!(r#"{{"uuid": "{}", "name": "x", "filename": "x.kicad_sch"}}"#, u(1));
    let recorded = format!(r#"{{"schematic": {{"top_level_sheets": [{root}]}}}}"#);

    for project_file in ["{}", &recorded] {
        assert_eq!(start(limits, project_file).wanted().len(), 1);

        for limits in [
            DesignLimits { bytes: 999, ..limits },
            DesignLimits { sheets: 0, ..limits },
            DesignLimits { depth: 0, ..limits },
        ] {
            let loader = start(limits, project_file);
            assert!(loader.wanted().is_empty(), "{limits:?}");
            assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
        }
    }
}

/// Uses count when they are found, even if the file was wanted before.
#[test]
fn uses_of_the_same_file_count_early() {
    let limits = DesignLimits { bytes: u64::MAX, sheets: 10, depth: 3, memory: u64::MAX };
    let supply = |limits, files: &[(&str, String)]| {
        let mut loader =
            ProjectLoader::new("demo.kicad_pro", &LoadOptions::default().limits(limits));
        loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
        for (path, text) in files {
            loader.supply(path, Ok(Some(text.clone().into_bytes())));
        }
        loader
    };
    let sheets = |file: &str, count| -> String {
        (0..count).map(|id| sheet(0x1000 + id, 10, "A", file, &[])).collect()
    };

    let root = |count| [("demo.kicad_sch", schematic(1, &sheets("a.kicad_sch", count)))];
    assert_eq!(supply(limits, &root(9)).wanted(), ["a.kicad_sch"]);
    let loader = supply(limits, &root(10));
    assert!(loader.wanted().is_empty());
    assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));

    // A file can be deeper than where it was first found.
    let both = sheets("a.kicad_sch", 1) + &sheet(0xb, 40, "B", "b.kicad_sch", &[]);
    let files = [
        ("demo.kicad_sch", schematic(1, &both)),
        ("a.kicad_sch", schematic(2, &sheet(0xc, 10, "C", "c.kicad_sch", &[]))),
        ("c.kicad_sch", schematic(3, &sheet(0xd, 10, "D", "b.kicad_sch", &[]))),
    ];
    let loader = supply(limits, &files);
    assert!(loader.wanted().is_empty());
    assert_eq!(loader.finish(), Err(LoadError::TooLarge(limits)));
    assert_eq!(supply(DesignLimits { depth: 4, ..limits }, &files).wanted(), ["b.kicad_sch"]);

    // Sheets that contain themselves are left out, so they do not count, however many there are.
    let files = [
        (
            "demo.kicad_sch",
            schematic(1, &(sheets("demo.kicad_sch", 20) + &sheets("a.kicad_sch", 1))),
        ),
        ("a.kicad_sch", schematic(2, &(sheets("demo.kicad_sch", 20) + &sheets("a.kicad_sch", 20)))),
    ];
    let project = supply(limits, &files).finish().unwrap();
    assert_eq!(project.hierarchy.len(), 2);
}
