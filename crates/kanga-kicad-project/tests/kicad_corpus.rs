//! Tests against the projects in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::SCHEMATIC_VERSION,
    kanga_kicad_project::{DirectoryFiles, LoadOptions, MemoryFiles, Project},
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// The last format version that changed how schematics are written. Schematics saved by KiCad
/// at this version or later, in the project they belong to, should be reproduced exactly.
const EXACT_FROM_VERSION: u32 = 20260826;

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

fn show(items: &[String]) -> String {
    let limit = env::var("SHOW").ok().and_then(|n| n.parse().ok()).unwrap_or(10);
    items.iter().take(limit).cloned().collect::<Vec<_>>().join("\n")
}

/// Loads written files back, normalizes them, and writes them again.
fn resave(
    files: &[(String, String)],
    name: &str,
    options: &LoadOptions,
) -> Result<Vec<(String, String)>, String> {
    let files: MemoryFiles = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let mut project = Project::load(&files, name, options).map_err(|e| e.to_string())?;
    project.normalize();
    project.to_kicad_files().map_err(|e| e.to_string())
}

fn version_of(text: &str) -> Option<u32> {
    let rest = &text[text.find("(version ")? + 9..];
    rest[..rest.find(')')?].trim().parse().ok()
}

/// Every project with schematics loads; normalizing and writing it reaches a fixed point (what
/// is written loads, normalizes, and writes again identically); and schematics KiCad saved in
/// the current format are unchanged by normalizing.
#[test]
fn projects() {
    let Some(kicad) = kicad_dir() else { return };
    let exact_from =
        env::var("EXACT_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(EXACT_FROM_VERSION);

    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let options = LoadOptions::default().lenient(true);
    let (mut loaded, mut sheets, mut exact_checked) = (0, 0, 0);
    let mut problems = Vec::new();
    let mut failures = Vec::new();
    let mut unstable = Vec::new();
    let mut settled_later = Vec::new();
    let mut inexact = Vec::new();
    let mut unwritable = Vec::new();

    for path in &paths {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        else {
            continue;
        };
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let files = DirectoryFiles::new(dir);

        let mut project = match Project::load(&files, name, &options) {
            Ok(project) => project,
            Err(e) => {
                failures.push(format!("{shown}: {e}"));
                continue;
            }
        };

        // Board-only projects have no schematics.
        if project.schematics.is_empty() {
            continue;
        }

        loaded += 1;
        sheets += project.hierarchy.len();
        problems.extend(project.problems.iter().map(|p| format!("{shown}: {p}")));

        let originals = project
            .schematics
            .keys()
            .map(|file| (file.clone(), fs::read_to_string(dir.join(file)).ok()));
        let originals: Vec<(String, Option<String>)> = originals.collect();

        project.normalize();

        let written = match project.to_kicad_files() {
            Ok(written) => written,
            // An older schematic whose unreadable parts are kept as written cannot be saved.
            Err(_) if project.schematics.values().any(|s| s.check_writable().is_err()) => {
                unwritable.push(shown);
                continue;
            }
            Err(e) => {
                failures.push(format!("{shown}: cannot write: {e}"));
                continue;
            }
        };

        for (file, original) in &originals {
            let Some(original) = original else { continue };
            let Some(version) = version_of(original).filter(|&v| v >= exact_from) else { continue };

            if !original.contains("(generator \"eeschema\")") {
                continue;
            }

            // Everything is written in the current format.
            let expected = original.replacen(
                &format!("(version {version})"),
                &format!("(version {SCHEMATIC_VERSION})"),
                1,
            );
            exact_checked += 1;
            let ours = written.iter().find(|(path, _)| path == file).map(|(_, text)| text.as_str());

            if ours != Some(expected.as_str()) {
                inexact.push(format!("{shown}: {file}"));
            }
        }

        // Saving can leave data that only the next open repairs, as in KiCad: an instance kept
        // on save because it was recorded without a project name is pruned once it has this
        // project's name. So a second save may differ from the first, but no later one may.
        match resave(&written, name, &options) {
            Ok(second) if second == written => {}
            Ok(second) => match resave(&second, name, &options) {
                Ok(third) if third == second => settled_later.push(shown),
                Ok(_) => unstable.push(shown),
                Err(e) => failures.push(format!("{shown}: cannot reload: {e}")),
            },
            Err(e) => failures.push(format!("{shown}: cannot reload: {e}")),
        }
    }

    eprintln!(
        "{loaded} projects with {sheets} sheet uses; {} problems; {exact_checked} current schematics, {} changed",
        problems.len(),
        inexact.len()
    );

    if !problems.is_empty() {
        eprintln!("problems:\n{}", show(&problems));
    }

    if !settled_later.is_empty() {
        eprintln!("settled on the second save:\n{}", show(&settled_later));
    }

    if !inexact.is_empty() {
        eprintln!("changed by normalizing:\n{}", show(&inexact));
    }

    if !unwritable.is_empty() {
        eprintln!(
            "not writable, with unreadable parts of older schematics:\n{}",
            show(&unwritable)
        );
    }

    assert!(loaded > 0, "no projects found");
    assert!(failures.is_empty(), "{} projects failed:\n{}", failures.len(), show(&failures));
    assert!(unstable.is_empty(), "{} projects are unstable:\n{}", unstable.len(), show(&unstable));
    assert!(
        inexact.is_empty(),
        "{} current schematics changed:\n{}",
        inexact.len(),
        show(&inexact)
    );
}
