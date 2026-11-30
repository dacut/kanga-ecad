//! Packing the projects in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). This test is skipped, with a message, when it cannot be found.

#![cfg(feature = "fs")]

use {
    kanga_kicad_package::{PackOptions, Package, PackageProblem},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["demos", "qa/data"];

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

/// Directories holding exactly one project with a schematic. (Directories of many projects,
/// such as KiCad's test data, would pack the same files many times.)
fn collect(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    let projects: Vec<&PathBuf> =
        entries.iter().filter(|p| p.extension().is_some_and(|e| e == "kicad_pro")).collect();

    if let [project] = projects[..]
        && project.with_extension("kicad_sch").exists()
    {
        out.push((dir.to_owned(), project.file_name().unwrap().to_string_lossy().into_owned()));
    }

    for path in entries.iter().filter(|p| p.is_dir()) {
        collect(path, out);
    }
}

fn show(items: &[String]) -> String {
    items.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
}

/// Every project packs; the package opens cleanly, writes back identically, loads to the same
/// project as the directory does, and extracts to the same files.
#[test]
fn projects() {
    let Some(kicad) = kicad_dir() else { return };
    let mut projects = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut projects);
    }

    let options = LoadOptions::default().lenient(true);
    let (mut files, mut original_bytes, mut package_bytes) = (0, 0, 0);
    let mut outside = Vec::new();
    let mut failures = Vec::new();

    for (dir, name) in &projects {
        let shown = dir.strip_prefix(&kicad).unwrap_or(dir).display().to_string();
        let fail = |what: String| format!("{shown}: {what}");

        let package =
            match Package::from_directory(dir, &PackOptions::default().project(name.as_str())) {
                Ok(package) => package,
                Err(e) => {
                    failures.push(fail(format!("cannot pack: {e}")));
                    continue;
                }
            };

        for problem in package.problems() {
            match problem {
                PackageProblem::OutsideProject(path) => outside.push(format!("{shown}: {path}")),
                other => failures.push(fail(other.to_string())),
            }
        }

        let bytes = package.to_bytes().unwrap();
        let opened = Package::from_bytes(&bytes).unwrap();
        files += opened.paths().count();
        original_bytes += opened.paths().map(|p| opened.entry(p).unwrap().size()).sum::<u64>();
        package_bytes += bytes.len() as u64;

        if !opened.problems().is_empty() {
            failures.push(fail(format!("problems on opening: {:?}", opened.problems())));
        }

        if opened.to_bytes().unwrap() != bytes {
            failures.push(fail("not written back identically".into()));
        }

        // Unless the project uses files outside its directory, it loads just the same.
        if !package.problems().iter().any(|p| matches!(p, PackageProblem::OutsideProject(_))) {
            let from_dir = Project::load(&DirectoryFiles::new(dir), name, &options).unwrap();
            let from_package = opened.load_project(&options).unwrap();

            if from_package.schematics != from_dir.schematics
                || from_package.hierarchy != from_dir.hierarchy
                || from_package.problems != from_dir.problems
                || from_package.file != from_dir.file
            {
                failures.push(fail("loads differently from the package".into()));
            }
        }

        let extracted =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("corpus").join(shown.replace('/', "_"));
        let _ = fs::remove_dir_all(&extracted);
        opened.extract_to(&extracted).unwrap();

        for path in opened.paths() {
            if fs::read(extracted.join(path)).ok() != fs::read(dir.join(path)).ok() {
                failures.push(fail(format!("{path} extracts differently")));
            }
        }

        let _ = fs::remove_dir_all(&extracted);
    }

    eprintln!(
        "{} projects, {files} files: {:.1} MB packed into {:.1} MB",
        projects.len(),
        original_bytes as f64 / 1e6,
        package_bytes as f64 / 1e6
    );

    if !outside.is_empty() {
        eprintln!("{} files outside their project directories:\n{}", outside.len(), show(&outside));
    }

    assert!(!projects.is_empty(), "no projects found");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), show(&failures));
}
