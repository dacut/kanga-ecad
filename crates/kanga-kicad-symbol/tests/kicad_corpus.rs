//! Tests against the symbol libraries and schematics in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::{MIN_SCHEMATIC_VERSION, SCHEMATIC_VERSION},
    kanga_kicad_sexpr::{
        Context, FileFormat, FormatMode, FromSexpr, ToSexpr, Value, parse_document, prettify,
    },
    kanga_kicad_symbol::{Symbol, SymbolLib},
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// The last format version that changed how symbols are written. Files saved by KiCad at this
/// version or later should be reproduced exactly.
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

fn collect(dir: &Path, extension: &str, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, extension, out);
        } else if path.extension().is_some_and(|e| e == extension) {
            out.push(path);
        }
    }
}

fn files(kicad: &Path, extension: &str) -> Vec<(String, String)> {
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), extension, &mut paths);
    }

    paths
        .into_iter()
        .filter_map(|path| {
            let name = path.strip_prefix(kicad).unwrap().display().to_string();
            Some((name, fs::read_to_string(&path).ok()?))
        })
        .collect()
}

fn version_of(root: &Value) -> Option<u32> {
    root.as_list()?.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

fn is_canonical(source: &str) -> bool {
    prettify(source, FormatMode::Normal) == source
}

fn show(items: &[String]) -> String {
    items.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
}

/// Every symbol library parses; writing and re-reading gives the same symbols; and libraries
/// saved by KiCad in the current format are reproduced byte for byte.
#[test]
fn symbol_libraries() {
    let Some(kicad) = kicad_dir() else { return };

    let mut failures = Vec::new();
    let mut unstable = Vec::new();
    let mut mismatches = Vec::new();
    let (mut parsed, mut too_old, mut exact, mut symbols) = (0, 0, 0, 0);

    for (name, source) in files(&kicad, "kicad_sym") {
        let version =
            parse_document(&source).ok().and_then(|d| d.values().next().and_then(version_of));

        if version.is_some_and(|v| v < MIN_SCHEMATIC_VERSION) {
            too_old += 1;
            assert!(SymbolLib::parse(&source).is_err(), "{name}: old library was accepted");
            continue;
        }

        let lib = match SymbolLib::parse(&source) {
            Ok(lib) => lib,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };

        parsed += 1;
        symbols += lib.symbols.len();

        let written = match lib.to_kicad_string() {
            Ok(written) => written,
            Err(e) => {
                failures.push(format!("{name}: writing failed: {e}"));
                continue;
            }
        };

        match SymbolLib::parse(&written) {
            Ok(reread) if reread.symbols == lib.symbols => {}
            Ok(_) => unstable.push(name.clone()),
            Err(e) => failures.push(format!("{name}: re-reading failed: {e}")),
        }

        if lib.version >= EXACT_FROM_VERSION && is_canonical(&source) {
            exact += 1;

            // Libraries are always written in the current version, as KiCad does.
            let expected = source.replacen(
                &format!("(version {})", lib.version),
                &format!("(version {SCHEMATIC_VERSION})"),
                1,
            );

            if written != expected {
                mismatches.push(name);
            }
        }
    }

    eprintln!(
        "symbol libraries: {parsed} parsed ({symbols} symbols), {too_old} older than KiCad 7, \
         {exact} checked exactly; {} failures, {} unstable, {} mismatches",
        failures.len(),
        unstable.len(),
        mismatches.len()
    );

    assert!(failures.is_empty(), "failures:\n{}", show(&failures));
    assert!(unstable.is_empty(), "unstable round trips:\n{}", show(&unstable));
    assert!(mismatches.is_empty(), "exact mismatches:\n{}", show(&mismatches));
    assert!(parsed > 0);
}

/// The symbol definitions embedded in schematics (`lib_symbols`) decode, round-trip stably, and
/// are reproduced exactly in schematics saved in the current format.
#[test]
fn embedded_library_symbols() {
    let Some(kicad) = kicad_dir() else { return };

    let mut failures = Vec::new();
    let mut unstable = Vec::new();
    let mut mismatches = Vec::new();
    let (mut checked, mut exact) = (0, 0);

    for (name, source) in files(&kicad, "kicad_sch") {
        let Ok(doc) = parse_document(&source) else { continue };
        let Some(root) = doc.values().next() else { continue };
        let Some(version) = version_of(root).filter(|&v| v >= MIN_SCHEMATIC_VERSION) else {
            continue;
        };

        let exact_file = version >= EXACT_FROM_VERSION && is_canonical(&source);
        let ctx = Context::for_format(FileFormat::SymbolLibrary, version);
        let current = ctx.with_version(SCHEMATIC_VERSION);

        let Some(lib_symbols) = root.as_list().and_then(|l| l.child("lib_symbols")) else {
            continue;
        };

        for value in lib_symbols.args() {
            checked += 1;
            let at = || {
                let loc = value.span().map(|s| s.location(&source).to_string()).unwrap_or_default();
                format!("{name}:{loc}")
            };

            let symbol = match Symbol::from_sexpr(value, &ctx) {
                Ok(symbol) => symbol,
                Err(e) => {
                    failures.push(format!("{}: {e}", at()));
                    continue;
                }
            };

            let reencoded = symbol.to_sexpr(&current).unwrap();

            if Symbol::from_sexpr(&reencoded, &current).ok().as_ref() != Some(&symbol) {
                unstable.push(at());
            } else if exact_file {
                exact += 1;

                if &reencoded != value {
                    mismatches.push(format!("{}\n    file: {value}\n    ours: {reencoded}", at()));
                }
            }
        }
    }

    eprintln!(
        "embedded symbols: {checked} checked, {exact} exactly; {} failures, {} unstable, {} \
         mismatches",
        failures.len(),
        unstable.len(),
        mismatches.len()
    );

    assert!(failures.is_empty(), "failures:\n{}", show(&failures));
    assert!(unstable.is_empty(), "unstable round trips:\n{}", show(&unstable));
    assert!(mismatches.is_empty(), "exact mismatches:\n{}", show(&mismatches));
    assert!(checked > 0);
}
