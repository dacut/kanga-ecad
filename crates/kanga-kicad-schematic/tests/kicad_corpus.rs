//! Tests against the schematics in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::{MIN_SCHEMATIC_VERSION, SCHEMATIC_VERSION},
    kanga_kicad_schematic::{Item, Schematic},
    kanga_kicad_sexpr::{FormatMode, Value, parse_document, prettify},
    kanga_kicad_symbol::SYMBOLS_UNCHANGED_SINCE,
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// Files in KiCad's test data that are deliberately damaged; KiCad also fails to read them.
/// They must still read leniently, keeping the damaged parts.
const DAMAGED: &[&str] = &["qa/data/downgrade/regressions/incomplete_hierarchy/broken.kicad_sch"];

/// The last format version that changed how schematics are written. Files saved by KiCad at
/// this version or later should be reproduced exactly.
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
        } else if path.extension().is_some_and(|e| e == "kicad_sch") {
            out.push(path);
        }
    }
}

fn version_of(root: &Value) -> Option<u32> {
    root.as_list()?.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

fn show(items: &[String]) -> String {
    let limit = env::var("SHOW").ok().and_then(|n| n.parse().ok()).unwrap_or(10);
    items.iter().take(limit).cloned().collect::<Vec<_>>().join("\n")
}

/// Every schematic parses; what we write reads back and writes again identically (KiCad's own
/// writer drops or rounds a few things, such as variants that match their symbol, so the first
/// write is compared with the second rather than with the original); and schematics saved by
/// KiCad in the current format are reproduced byte for byte.
#[test]
fn schematics() {
    let Some(kicad) = kicad_dir() else { return };
    let exact_from =
        env::var("EXACT_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(EXACT_FROM_VERSION);

    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let mut failures = Vec::new();
    let mut unstable = Vec::new();
    let mut mismatches = Vec::new();
    let (mut parsed, mut too_old, mut exact, mut items) = (0, 0, 0, 0);

    for path in &paths {
        let relative = path.strip_prefix(&kicad).unwrap();
        let name = relative.display().to_string();
        let Ok(source) = fs::read_to_string(path) else { continue };
        let version =
            parse_document(&source).ok().and_then(|d| d.values().next().and_then(version_of));

        if version.is_some_and(|v| v < MIN_SCHEMATIC_VERSION) {
            too_old += 1;
            continue;
        }

        // Compared as paths, so that `/` matches Windows' `\`.
        if DAMAGED.iter().any(|damaged| relative == Path::new(damaged)) {
            assert!(Schematic::parse(&source).is_err(), "{name}: damaged file was read strictly");
            let mut lenient = Schematic::parse_lenient(&source).unwrap();
            assert!(lenient.invalid_items().count() > 0, "{name}: nothing was set aside");

            // An older schematic cannot be written with its unreadable parts kept as written.
            if lenient.version < SYMBOLS_UNCHANGED_SINCE {
                assert!(
                    lenient.to_kicad_string().is_err(),
                    "{name}: written with unreadable parts"
                );
                lenient.items.retain(|item| !matches!(item, Item::Invalid(_)));
                lenient.invalid_lib_symbols.clear();
            }

            let written = lenient.to_kicad_string().unwrap();
            let rewritten = Schematic::parse_lenient(&written).unwrap().to_kicad_string().unwrap();
            assert_eq!(written, rewritten, "{name}: lenient round trip is not stable");
            continue;
        }

        let schematic = match Schematic::parse(&source) {
            Ok(schematic) => schematic,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };

        parsed += 1;
        items += schematic.items.len();

        let written = match schematic.to_kicad_string() {
            Ok(written) => written,
            Err(e) => {
                failures.push(format!("{name}: writing failed: {e}"));
                continue;
            }
        };

        match Schematic::parse(&written).map(|reread| reread.to_kicad_string()) {
            Ok(Ok(rewritten)) if rewritten == written => {}
            Ok(Ok(rewritten)) => {
                let line = written
                    .lines()
                    .zip(rewritten.lines())
                    .position(|(a, b)| a != b)
                    .map_or(0, |i| i + 1);
                unstable.push(format!("{name}:{line}"));
            }
            Ok(Err(e)) => failures.push(format!("{name}: rewriting failed: {e}")),
            Err(e) => failures.push(format!("{name}: re-reading failed: {e}")),
        }

        if schematic.version >= exact_from && prettify(&source, FormatMode::Normal) == source {
            exact += 1;

            // Schematics are always written in the current version, as KiCad does.
            let expected = source.replacen(
                &format!("(version {})", schematic.version),
                &format!("(version {SCHEMATIC_VERSION})"),
                1,
            );

            if written != expected {
                let line = expected
                    .lines()
                    .zip(written.lines())
                    .position(|(a, b)| a != b)
                    .map_or(0, |i| i + 1);
                let context = |text: &str| {
                    text.lines().nth(line.saturating_sub(1)).unwrap_or("").trim().to_owned()
                };
                mismatches.push(format!(
                    "{name}:{line}\n    file: {}\n    ours: {}",
                    context(&expected),
                    context(&written)
                ));
            }
        }
    }

    eprintln!(
        "schematics: {parsed} parsed ({items} items), {too_old} older than KiCad 7, {exact} checked \
         exactly; {} failures, {} unstable, {} mismatches",
        failures.len(),
        unstable.len(),
        mismatches.len()
    );

    assert!(failures.is_empty(), "failures:\n{}", show(&failures));
    assert!(unstable.is_empty(), "unstable round trips:\n{}", show(&unstable));
    assert!(mismatches.is_empty(), "exact mismatches:\n{}", show(&mismatches));
    assert!(parsed > 0);
}
