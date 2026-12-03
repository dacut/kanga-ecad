//! Tests against a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_bom::{Bom, BomFormat, BomPreset, FieldList},
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// How many failures are described.
const MAX_SHOWN: usize = 15;

fn kicad_dir() -> Option<PathBuf> {
    let dir = match env::var_os("KICAD_SOURCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kicad"),
    };

    if dir.join("qa/data").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipping: no KiCad checkout at {} (set KICAD_SOURCE_DIR)", dir.display());
        None
    }
}

fn load(path: &Path) -> Option<Project> {
    let files = DirectoryFiles::new(path.parent()?);
    let name = path.file_name()?.to_str()?;
    Project::load(&files, name, &LoadOptions::default().lenient(true)).ok()
}

/// The bills of materials KiCad's command-line tests expect (`qa/tests/cli/test_sch.py`,
/// `test_sch_export_bom_variants`).
#[test]
fn cli_variants() {
    let Some(kicad) = kicad_dir() else { return };
    let dir = kicad.join("qa/data/cli/variants");
    let project = load(&dir.join("variants.kicad_pro")).expect("the project loads");
    assert_eq!(project.problems, []);

    let fields =
        FieldList::default().with_fields("Reference,Value", "Refs,Value").exclude_dnp(true);
    let expected = |name: &str| fs::read_to_string(dir.join(name)).expect("the expected BOM");

    let cases: [(Option<&str>, &str); 3] = [
        (None, "variants_default.bom.csv"),
        (Some("Variant 1"), "variants_v1.bom.csv"),
        (Some("Variant2"), "variants_v2.bom.csv"),
    ];

    for (variant, file) in cases {
        let options = match variant {
            Some(variant) => DesignOptions::default().variant(variant),
            None => DesignOptions::default(),
        };
        let design = Design::new(&project, &options);
        let bom = Bom::new(&design, &fields.to_preset(&design));
        assert_eq!(bom.write(&BomFormat::default()), expected(file), "{file}");
    }

    // With a byte order mark, given directly or by the project's format.
    let design = Design::new(&project, &DesignOptions::default());
    let bom = Bom::new(&design, &fields.to_preset(&design));
    let with_mark = format!("\u{feff}{}", expected("variants_default.bom.csv"));
    let format = BomFormat { include_byte_order_mark: true, ..BomFormat::default() };
    assert_eq!(bom.write(&format), with_mark);

    let format = BomFormat::find(&project.file, "UTF-8 BOM").expect("the project's format");
    assert_eq!(bom.write(&format), with_mark);
}

/// Every project's bill of materials can be made with each built-in preset, and lists each part
/// that is not left out exactly once.
#[test]
fn designs() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut boms, mut rows) = (0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(project) = load(path) else { continue };

        if project.schematics.is_empty() {
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());

        for preset in BomPreset::built_in().iter().chain([&FieldList::default().to_preset(&design)])
        {
            let bom = Bom::new(&design, preset);
            let text = bom.write(&BomFormat::default());
            boms += 1;
            rows += bom.rows.len();

            let listed: usize = bom.rows.iter().map(|row| row.symbols.len()).sum();
            let expected = design
                .symbols
                .iter()
                .filter(|s| {
                    s.lib_symbol.is_some() && !s.is_power() && !s.reference.starts_with('#')
                })
                .filter(|s| preset.include_excluded_from_bom || !s.attributes.exclude_from_bom)
                .count();

            if listed != expected {
                failures.push(format!("{shown} ({}): {listed} of {expected} symbols", preset.name));
            }

            if text.lines().count() != bom.rows.len() + 1 {
                failures.push(format!("{shown} ({}): line count", preset.name));
            }
        }
    }

    eprintln!("{boms} bills of materials, {rows} rows");
    let shown: Vec<String> = failures.iter().take(MAX_SHOWN).cloned().collect();
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), shown.join("\n"));
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "kicad_pro") {
            out.push(path);
        }
    }
}
