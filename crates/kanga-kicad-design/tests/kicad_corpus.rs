//! Tests against the projects in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    kanga_kicad_sexpr::{List, parse_document},
    std::{
        collections::BTreeSet,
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

fn load(path: &Path) -> Option<Project> {
    let files = DirectoryFiles::new(path.parent()?);
    let name = path.file_name()?.to_str()?;
    Project::load(&files, name, &LoadOptions::default().lenient(true)).ok()
}

fn show(items: &[String]) -> String {
    items.iter().take(MAX_SHOWN).cloned().collect::<Vec<_>>().join("\n")
}

/// Every project's design resolves consistently: each use of each symbol is there once, its
/// reference is its instance's (with any suffix), and each part is in exactly one component.
#[test]
fn designs() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut designs, mut symbols, mut components) = (0, 0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(project) = load(path) else { continue };

        if project.schematics.is_empty() {
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());
        designs += 1;
        symbols += design.symbols.len();
        components += design.components.len();

        let placed: usize =
            design.sheets.iter().filter_map(|s| s.schematic).map(|s| s.symbols().count()).sum();

        if placed != design.symbols.len() {
            failures.push(format!("{shown}: {} symbol uses of {placed}", design.symbols.len()));
        }

        for symbol in &design.symbols {
            let instance = symbol.instance.map(|i| i.reference.as_str()).filter(|r| !r.is_empty());

            if instance.is_some_and(|reference| reference != symbol.base_reference)
                || !symbol.reference.starts_with(&symbol.base_reference)
                || !symbol.unit_reference.starts_with(&symbol.base_reference)
            {
                failures.push(format!(
                    "{shown}: {} has references {} and {}",
                    symbol.path, symbol.reference, symbol.unit_reference
                ));
            }
        }

        let mut seen = BTreeSet::new();

        for component in &design.components {
            for unit in design.units(component) {
                if unit.reference != component.reference || unit.is_virtual() {
                    failures.push(format!("{shown}: {} in {}", unit.path, component.reference));
                }
            }

            seen.extend(component.units.iter().copied());
        }

        let parts = design.symbols.iter().filter(|s| s.lib_symbol.is_some() && !s.is_virtual());

        if parts.count() != seen.len() {
            failures.push(format!("{shown}: parts missing from components"));
        }
    }

    eprintln!("{designs} designs, {symbols} symbol uses, {components} components");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), show(&failures));
    assert!(designs > 0, "no projects with schematics");
}

/// A component as KiCad's netlist lists it.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct NetlistComponent {
    reference: String,
    value: String,
    footprint: String,
}

fn text<'a>(list: &'a List, name: &str) -> &'a str {
    list.child(name)
        .and_then(|child| child.args().first())
        .and_then(|value| value.as_atom())
        .map_or("", |atom| atom.text())
}

/// The components KiCad wrote in the netlist `path`.
fn netlist_components(path: &Path) -> Option<Vec<NetlistComponent>> {
    let source = fs::read_to_string(path).ok()?;
    let document = parse_document(&source).ok()?;
    let export = document.values().next()?.as_list()?;
    let components = export.child("components")?;

    Some(
        components
            .children("comp")
            .map(|comp| NetlistComponent {
                reference: text(comp, "ref").to_owned(),
                // Before KiCad 9, `~` stood for an empty value.
                value: Some(text(comp, "value"))
                    .filter(|v| *v != "~")
                    .unwrap_or_default()
                    .to_owned(),
                footprint: text(comp, "footprint").to_owned(),
            })
            .collect(),
    )
}

/// The components resolved for projects with a netlist KiCad wrote beside them match the
/// netlists': the same references, values, and footprints, in the same order.
#[test]
fn netlists() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut compared, mut matched, mut skipped) = (0, 0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(theirs) = netlist_components(&path.with_extension("net")) else { continue };
        let Some(project) = load(path) else {
            failures.push(format!("{shown}: does not load"));
            continue;
        };

        // Schematics older than KiCad 7 are not read.
        if !project.problems.is_empty() {
            skipped += 1;
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());
        compared += 1;

        // KiCad leaves out units excluded from the board, and components with none left.
        let ours: Vec<NetlistComponent> = design
            .components
            .iter()
            .filter(|c| design.units(c).any(|unit| !unit.attributes.exclude_from_board))
            .map(|c| NetlistComponent {
                reference: c.reference.clone(),
                value: c.value.clone(),
                footprint: c.footprint.clone(),
            })
            .collect();

        if ours == theirs {
            matched += 1;
        } else {
            let differences: Vec<String> = ours
                .iter()
                .zip(&theirs)
                .filter(|(a, b)| a != b)
                .take(3)
                .map(|(a, b)| format!("ours {a:?}, theirs {b:?}"))
                .collect();
            failures.push(format!(
                "{shown}: {} components, {} in the netlist; {}",
                ours.len(),
                theirs.len(),
                differences.join("; ")
            ));
        }
    }

    eprintln!("{compared} netlists compared, {matched} matched; {skipped} projects not loaded");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), show(&failures));
    assert!(compared > 0, "no netlists to compare");
}
