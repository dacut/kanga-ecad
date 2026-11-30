//! Tests against the library tables in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_lib_table::LibTable,
    kanga_kicad_sexpr::{FormatMode, prettify},
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["demos", "qa/data", "tools"];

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
        } else if path.file_name().unwrap().to_string_lossy().ends_with("-lib-table") {
            out.push(path);
        }
    }
}

/// Every library table parses; re-reading what we write gives the same table; and tables already
/// in the form KiCad writes are reproduced byte for byte.
#[test]
fn corpus_round_trip() {
    let Some(kicad) = kicad_dir() else { return };

    let mut files = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut files);
    }

    let mut failures = Vec::new();
    let mut exact = 0;
    let mut reformatted = 0;

    for path in &files {
        let name = path.strip_prefix(&kicad).unwrap().display().to_string();
        let source = fs::read_to_string(path).unwrap();

        let table = match LibTable::parse(&source) {
            Ok(table) => table,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };

        let written = match table.to_kicad_string() {
            Ok(written) => written,
            Err(e) => {
                failures.push(format!("{name}: writing failed: {e}"));
                continue;
            }
        };
        let reread = LibTable::parse(&written).unwrap();

        let mut expected = table.clone();
        expected.version = Some(kanga_kicad_lib_table::CURRENT_VERSION);

        for row in &mut expected.rows {
            row.uri = row.uri.replace('\\', "/");
        }

        if reread != expected {
            failures.push(format!("{name}: re-reading the written table changed it"));
        }

        if written == source {
            exact += 1;
        } else if prettify(&source, FormatMode::LibraryTable) == source && table == expected {
            // Already formatted as KiCad formats tables, and needing no migration (of the version
            // or of URI separators), yet we changed it.
            failures.push(format!("{name}: canonically formatted table was not reproduced"));
        } else {
            // Written by an older KiCad (or by hand); rewriting it in the current format is
            // expected.
            reformatted += 1;
        }
    }

    eprintln!(
        "{} tables: {} failures, {exact} reproduced exactly, {reformatted} in older formats",
        files.len(),
        failures.len(),
    );

    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
    assert!(exact > 0, "no table was reproduced exactly");
}
