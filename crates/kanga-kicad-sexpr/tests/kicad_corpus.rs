//! Tests against files from a KiCad source checkout.
//!
//! KiCad's test data is GPL-licensed, so it is not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_sexpr::{
        FormatMode, ParseOptions, StringSyntax, parse_document, parse_document_with, prettify,
    },
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

/// S-expression file types. (`.kicad_dbl`, `.kicad_pro`, and `.kicad_prl` are JSON.)
const EXTENSIONS: &[&str] =
    &["kicad_pcb", "kicad_sch", "kicad_sym", "kicad_mod", "kicad_wks", "kicad_dru"];

const MODES: [FormatMode; 3] =
    [FormatMode::Normal, FormatMode::CompactTextProperties, FormatMode::LibraryTable];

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

/// Whether `path` is a library table (`sym-lib-table`, `fp-lib-table`, ...), which KiCad reads
/// with its own string syntax.
fn is_library_table(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().ends_with("-lib-table"))
}

/// The options KiCad's lexer uses for the file at `path`.
fn parse_options(path: &Path) -> ParseOptions {
    let mut options = ParseOptions::new();

    if is_library_table(path) {
        options.strings = StringSyntax::LibraryTable;
    }

    options
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, out);
        } else {
            let ext = path.extension().map(|e| e.to_string_lossy());

            if is_library_table(&path) || ext.is_some_and(|e| EXTENSIONS.contains(&&*e)) {
                out.push(path);
            }
        }
    }
}

/// `Prettify` applied to KiCad's own prettifier inputs must reproduce KiCad's golden outputs, and
/// parsing and re-writing a golden output must reproduce it exactly.
#[test]
fn prettifier_goldens() {
    let Some(kicad) = kicad_dir() else { return };
    let dir = kicad.join("qa/data/pcbnew/prettifier");

    for (base, ext) in [
        ("Reverb_BTDR-1V", "kicad_mod"),
        ("Samtec_HLE-133-02-xx-DV-PE-LC_2x33_P2.54mm_Horizontal", "kicad_mod"),
        ("group_and_image", "kicad_pcb"),
    ] {
        let input = fs::read_to_string(dir.join(format!("{base}.{ext}"))).unwrap();
        let golden = fs::read_to_string(dir.join(format!("{base}_formatted.{ext}"))).unwrap();

        assert!(prettify(&input, FormatMode::Normal) == golden, "{base}: prettify mismatch");

        let doc = parse_document(&golden).unwrap();
        assert!(
            doc.to_kicad_string(FormatMode::Normal).unwrap() == golden,
            "{base}: round-trip mismatch"
        );
    }
}

/// Every KiCad-format file in KiCad's test data must parse, and every file that is already in
/// KiCad's canonical formatting must round-trip byte for byte.
#[test]
fn corpus_round_trip() {
    let Some(kicad) = kicad_dir() else { return };

    let mut files = Vec::new();
    collect(&kicad.join("qa/data"), &mut files);

    let mut parse_failures = Vec::new();
    let mut mismatches = Vec::new();
    let mut reformat_mismatches = Vec::new();
    let mut non_utf8 = 0;
    let mut canonical = 0;
    let mut library_tables = 0;

    for path in &files {
        let Ok(source) = fs::read_to_string(path) else {
            non_utf8 += 1;
            continue;
        };

        let doc = match parse_document_with(&source, &parse_options(path)) {
            Ok(doc) => {
                library_tables += usize::from(is_library_table(path));
                doc
            }
            Err(e) => {
                parse_failures.push(format!("{}: {e}", path.display()));
                continue;
            }
        };

        let Some(mode) = MODES.into_iter().find(|&m| prettify(&source, m) == source) else {
            // Not canonical: rewriting should still match what KiCad's Prettify makes of it.
            //
            // This only holds for single-item documents. KiCad runs Prettify over the whole
            // buffer, which glues extra top-level items onto the previous line (`)(rule` or
            // `)#comment`, the latter turning a comment into a symbol). We format each top-level
            // item separately instead.
            if doc.items.len() == 1
                && doc.to_kicad_string(FormatMode::Normal).ok()
                    != Some(prettify(&source, FormatMode::Normal))
            {
                reformat_mismatches.push(path.display().to_string());
            }

            continue;
        };

        canonical += 1;

        if doc.to_kicad_string(mode).ok().as_ref() != Some(&source) {
            mismatches.push(path.display().to_string());
        }
    }

    eprintln!(
        "{} files ({library_tables} library tables): {} parse failures, {} not UTF-8, {} canonical, \
         {} round-trip mismatches, {} reformat mismatches",
        files.len(),
        parse_failures.len(),
        non_utf8,
        canonical,
        mismatches.len(),
        reformat_mismatches.len()
    );

    assert!(parse_failures.is_empty(), "parse failures:\n{}", parse_failures.join("\n"));
    assert!(mismatches.is_empty(), "round-trip mismatches:\n{}", mismatches.join("\n"));
    assert!(
        reformat_mismatches.is_empty(),
        "reformat mismatches:\n{}",
        reformat_mismatches.join("\n")
    );
    assert!(canonical > 0, "no canonically formatted files found");
    assert!(library_tables > 0, "no library tables found");
}
