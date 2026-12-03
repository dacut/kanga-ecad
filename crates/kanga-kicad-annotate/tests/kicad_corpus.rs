//! Tests against a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_annotate::{AnnotateOptions, Problem, ProblemKind, annotate, check_annotation},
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

/// Every project can be annotated afresh, after which its annotation checks clean (apart from
/// problems annotation does not fix: differing values and unit counts), and annotating again
/// changes nothing.
#[test]
fn designs() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut projects, mut changes) = (0, 0);
    let mut failures = Vec::new();
    let unfixable = |p: &Problem| {
        matches!(p.kind, ProblemKind::DifferentUnitValue | ProblemKind::ExtraUnits)
            || p.message.starts_with("Differing unit counts")
    };

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(mut project) = load(path) else { continue };

        if project.schematics.is_empty() {
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());
        let options = AnnotateOptions::default().reset(true);

        let annotation = match annotate(&design, &options) {
            Ok(annotation) => annotation,
            Err(e) => {
                failures.push(format!("{shown}: {e}"));
                continue;
            }
        };

        projects += 1;
        changes += annotation.changes.len();
        annotation.apply(&mut project);

        let design = Design::new(&project, &DesignOptions::default());
        let problems: Vec<String> = check_annotation(&design)
            .iter()
            .filter(|p| !unfixable(p))
            .map(ToString::to_string)
            .collect();

        if !problems.is_empty() {
            failures.push(format!("{shown}: {}", problems.join("; ")));
        }

        // Annotation is stable.
        let again = annotate(&design, &AnnotateOptions::default()).expect("annotation");

        if !again.changes.is_empty() {
            failures.push(format!("{shown}: annotating again changes {}", again.changes[0]));
        }

        let again = annotate(&design, &options).expect("annotation");

        if !again.changes.is_empty() {
            failures.push(format!("{shown}: resetting again changes {}", again.changes[0]));
        }
    }

    eprintln!("{projects} projects annotated, {changes} references changed");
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
