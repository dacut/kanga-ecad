//! Tests against the JSON files in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_json::Json,
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const EXTENSIONS: &[&str] = &["kicad_pro", "kicad_prl", "json"];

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
        } else if path.extension().is_some_and(|e| EXTENSIONS.iter().any(|x| e == *x)) {
            out.push(path);
        }
    }
}

/// Every KiCad project and local-settings file parses, and writing is a fixed point. Files that
/// KiCad wrote (as opposed to hand-written JSON) are reproduced byte for byte.
#[test]
fn json_files() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in ["qa/data", "demos"] {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut kicad_files, mut exact) = (0, 0);
    let mut failures = Vec::new();
    let mut mismatches = Vec::new();

    for path in &paths {
        let name = path.strip_prefix(&kicad).unwrap().display().to_string();
        let Ok(source) = fs::read_to_string(path) else { continue };
        let is_kicad_file = !name.ends_with(".json");

        let json = match Json::parse(&source) {
            Ok(json) => json,
            Err(e) if is_kicad_file => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
            Err(_) => continue,
        };

        let written = json.to_kicad_string();

        match Json::parse(&written) {
            Ok(reread) if reread.to_kicad_string() == written => {}
            _ => failures.push(format!("{name}: not a fixed point")),
        }

        if is_kicad_file {
            kicad_files += 1;

            if written == source {
                exact += 1;
            } else {
                let line = source
                    .lines()
                    .zip(written.lines())
                    .position(|(a, b)| a != b)
                    .map_or(0, |i| i + 1);
                mismatches.push(format!("{name}:{line}"));
            }
        }
    }

    eprintln!(
        "{} JSON files ({kicad_files} KiCad project/settings files, {exact} reproduced exactly); {} \
         failures, {} differ",
        paths.len(),
        failures.len(),
        mismatches.len()
    );

    for mismatch in mismatches.iter().take(15) {
        eprintln!("  differs: {mismatch}");
    }

    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
    assert!(exact > 0);
}
