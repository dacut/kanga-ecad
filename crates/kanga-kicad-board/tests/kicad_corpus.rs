//! Tests against the boards of a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_board::Board,
    kanga_kicad_common::{Angle, BOARD_VERSION, MIN_BOARD_VERSION},
    kanga_kicad_sexpr::{
        Context, FileFormat, FormatMode, FromSexpr, ToSexpr, Value, parse_document, prettify,
    },
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// Files saved by KiCad at this version or later should be reproduced exactly.
const EXACT_FROM_VERSION: u32 = 20260826;

/// Files that are not reproduced exactly: KiCad did not write them as they are, or does not write
/// them the same once it has read them.
const NOT_EXACT: &[&str] = &[
    // Footprint units were added after the other attributes rather than where KiCad writes them.
    "qa/data/pcbnew/api_kitchen_sink.kicad_pcb",
    // Its layers have KiCad 8's numbers, which KiCad no longer writes.
    "qa/data/downgrade/regressions/custom_pad_arc.kicad_pcb",
    // Its vias come before its text, where KiCad writes text first.
    "qa/data/pcbnew/drc_via_stack/CoaxialButSeparatedMicroviasAreNotOneStack.kicad_pcb",
    // KiCad wrote zone defaults for layers without any settings, as an empty
    // `(zone_defaults)`, which reads back as none.
    "qa/data/downgrade/golden/current/modern_metadata.kicad_pcb",
];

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
        } else if path.extension().is_some_and(|e| e == "kicad_pcb") {
            out.push(path);
        }
    }
}

fn version_of(root: &Value) -> Option<u32> {
    root.as_list()?.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

/// KiCad began writing footprint text and field angles from 0° to 360° in late September 2026,
/// within version 20260901. Files saved before then are compared with their angles as KiCad now
/// writes them.
fn canonical_angles(board: &mut Value) {
    let Some(board) = board.as_list_mut() else { return };

    for footprint in &mut board.items {
        let Some(footprint) = footprint.as_list_mut().filter(|l| l.is("footprint")) else {
            continue;
        };

        for item in &mut footprint.items {
            let Some(text) = item.as_list_mut().filter(|l| l.is("property") || l.is("fp_text"))
            else {
                continue;
            };

            for at in &mut text.items {
                let Some(at) = at.as_list_mut().filter(|l| l.is("at")) else { continue };
                let Some(angle) = at.items.get(3).and_then(Value::as_f64) else { continue };
                at.items[3] = Angle(angle.rem_euclid(360.0)).to_sexpr(&Context::default()).unwrap();
            }
        }
    }
}

/// The first top-level items that differ between `ours` and `theirs`.
fn first_difference(ours: &Value, theirs: &Value) -> String {
    let (Some(ours), Some(theirs)) = (ours.as_list(), theirs.as_list()) else {
        return String::new();
    };

    for (index, (a, b)) in ours.items.iter().zip(&theirs.items).enumerate() {
        if a != b {
            let show = |value: &Value| {
                let text = value.to_string();
                text.chars().take(600).collect::<String>()
            };
            return format!("item {index}\n    file: {}\n    ours: {}", show(b), show(a));
        }
    }

    format!("{} items written, {} in the file", ours.items.len(), theirs.items.len())
}

/// Every board in KiCad's checkout decodes, re-encodes stably, and, in files saved in the
/// current format, re-encodes exactly as KiCad wrote it.
#[test]
fn corpus_boards() {
    let Some(kicad) = kicad_dir() else { return };
    let mut files = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut files);
    }

    let (mut boards, mut skipped_old, mut exact_files, mut exact) = (0, 0, 0, 0);
    let (mut errors, mut unstable, mut mismatches) = (Vec::new(), Vec::new(), Vec::new());

    for path in &files {
        let name = path.strip_prefix(&kicad).unwrap().display().to_string();
        let Ok(source) = fs::read_to_string(path) else { continue };
        let Ok(doc) = parse_document(&source) else { continue };
        let Some(root) = doc.values().next() else { continue };
        let Some(version) = version_of(root) else { continue };

        if version < MIN_BOARD_VERSION {
            skipped_old += 1;
            continue;
        }

        boards += 1;
        let ctx = Context::for_format(FileFormat::Board, version);
        let is_exact = version >= EXACT_FROM_VERSION
            && prettify(&source, FormatMode::Normal) == source
            && !NOT_EXACT.contains(&name.as_str());

        let board = match Board::from_sexpr(root, &ctx) {
            Ok(board) => board,
            Err(e) => {
                errors.push(format!("{name}: {e}"));
                continue;
            }
        };

        // Boards can be large; only what is compared exactly is kept past here.
        let theirs = is_exact.then(|| {
            let mut theirs = root.clone();
            canonical_angles(&mut theirs);
            theirs
        });
        drop(doc);
        drop(source);

        let mut written = match board.to_sexpr(&ctx) {
            Ok(written) => written,
            Err(e) => {
                errors.push(format!("{name}: encode: {e}"));
                continue;
            }
        };

        let current = Context::for_format(FileFormat::Board, BOARD_VERSION);

        match Board::from_sexpr(&written, &current) {
            // A board is written in the current version.
            Ok(mut reread) => {
                reread.version = board.version;

                if reread != board {
                    unstable.push(name.clone());
                    continue;
                }
            }
            Err(e) => {
                unstable.push(format!("{name}: {e}"));
                continue;
            }
        }

        drop(board);

        let Some(theirs) = theirs else { continue };
        exact_files += 1;

        // The board is written in the current version; compare the rest.
        if let (Some(file), Some(ours)) = (theirs.as_list(), written.as_list_mut())
            && let (Some(version), Some(index)) = (
                file.child("version"),
                ours.items.iter().position(|item| item.as_list().is_some_and(|l| l.is("version"))),
            )
        {
            ours.items[index] = Value::List(version.clone());
        }

        if written == theirs {
            exact += 1;
        } else if mismatches.len() < MAX_SHOWN {
            mismatches.push(format!("{name}: {}", first_difference(&written, &theirs)));
        } else {
            mismatches.push(name);
        }
    }

    eprintln!(
        "{} files ({skipped_old} older than {MIN_BOARD_VERSION} skipped); {boards} boards, \
         {exact_files} checked exactly",
        files.len()
    );
    eprintln!(
        "{} decode errors, {} unstable, {exact} boards reproduced exactly, {} exact mismatches",
        errors.len(),
        unstable.len(),
        mismatches.len()
    );

    let show =
        |items: &[String]| items.iter().take(MAX_SHOWN).cloned().collect::<Vec<_>>().join("\n");
    assert!(errors.is_empty(), "decode errors:\n{}", show(&errors));
    assert!(unstable.is_empty(), "unstable round trips:\n{}", show(&unstable));
    assert!(mismatches.is_empty(), "exact mismatches:\n{}", show(&mismatches));
    assert!(exact_files > 0, "no files in the current format to check exactly");
}
