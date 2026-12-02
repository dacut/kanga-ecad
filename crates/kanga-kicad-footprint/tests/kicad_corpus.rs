//! Tests against the footprints in the boards and footprint libraries of a KiCad source
//! checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::{Angle, BOARD_VERSION, MIN_BOARD_VERSION},
    kanga_kicad_footprint::{Footprint, FootprintFile},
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

/// Files that KiCad did not write as they are, and so are not reproduced exactly.
const HAND_EDITED: &[&str] = &[
    // Footprint units were added after the other attributes rather than where KiCad writes them.
    "qa/data/pcbnew/api_kitchen_sink.kicad_pcb",
];

/// KiCad began writing footprint text and field angles from 0° to 360° in late September 2026,
/// within version 20260901. Files saved before then are compared with their angles as KiCad now
/// writes them.
fn canonical_angles(footprint: &mut Value) {
    let Some(footprint) = footprint.as_list_mut() else { return };

    for item in &mut footprint.items {
        let Some(text) = item.as_list_mut().filter(|l| l.is("property") || l.is("fp_text")) else {
            continue;
        };

        for at in &mut text.items {
            let Some(at) = at.as_list_mut().filter(|l| l.is("at")) else { continue };
            let Some(angle) = at.items.get(3).and_then(Value::as_f64) else { continue };
            let angle = Angle(angle.rem_euclid(360.0));
            at.items[3] = angle.to_sexpr(&Context::default()).unwrap();
        }
    }
}

/// How many mismatches are described.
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
        } else if path.extension().is_some_and(|e| e == "kicad_pcb" || e == "kicad_mod") {
            out.push(path);
        }
    }
}

fn version_of(root: &Value) -> Option<u32> {
    root.as_list()?.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

#[derive(Default)]
struct Stats {
    library_files: usize,
    board_footprints: usize,
    errors: Vec<String>,
    unstable: Vec<String>,
    mismatches: Vec<String>,
    exact: usize,
}

impl Stats {
    /// Records the outcome of reading `value` as a `T`, writing it, and reading that back. `at`
    /// says where the value is, and is only called for failures.
    fn check<T: FromSexpr + ToSexpr>(
        &mut self,
        value: &Value,
        ctx: &Context,
        exact: bool,
        same: impl Fn(&T, &T) -> bool,
        at: impl Fn() -> String,
    ) {
        // Finding a location scans the file, so only those shown are found.
        let shown = |list: &Vec<String>| list.len() < MAX_SHOWN;
        let at = |list: &Vec<String>| if shown(list) { at() } else { String::new() };

        let decoded = match T::from_sexpr(value, ctx) {
            Ok(decoded) => decoded,
            Err(e) => return self.errors.push(format!("{}: {e}", at(&self.errors))),
        };

        let mut written = match decoded.to_sexpr(ctx) {
            Ok(written) => written,
            Err(e) => return self.errors.push(format!("{}: encode: {e}", at(&self.errors))),
        };

        let current = ctx.with_version(BOARD_VERSION);

        if !T::from_sexpr(&written, &current).is_ok_and(|reread| same(&reread, &decoded)) {
            let at = at(&self.unstable);
            self.unstable.push(at);
            return;
        }

        // A footprint file is written in the current version; compare the rest.
        if let (Some(theirs), Some(ours)) = (value.as_list(), written.as_list_mut()) {
            let index =
                ours.items.iter().position(|item| item.as_list().is_some_and(|l| l.is("version")));

            if let (Some(version), Some(index)) = (theirs.child("version"), index) {
                ours.items[index] = Value::List(version.clone());
            }
        }

        if exact && &written == value {
            self.exact += 1;
        } else if exact && !shown(&self.mismatches) {
            self.mismatches.push(String::new());
        } else if exact {
            let ours = written.to_kicad_string(FormatMode::Normal);
            let theirs = value.to_kicad_string(FormatMode::Normal);
            let first = ours.lines().zip(theirs.lines()).position(|(a, b)| a != b).unwrap_or(0);
            let around = |text: &str| {
                text.lines().skip(first.saturating_sub(2)).take(5).collect::<Vec<_>>().join("\n")
            };
            self.mismatches.push(format!(
                "{}\n  file:\n{}\n  ours:\n{}",
                at(&self.mismatches),
                around(&theirs),
                around(&ours)
            ));
        }
    }
}

/// Every footprint in KiCad's boards and footprint libraries decodes, re-encodes stably, and,
/// in files saved in the current format, re-encodes exactly as KiCad wrote it.
#[test]
fn corpus_footprints() {
    let Some(kicad) = kicad_dir() else { return };
    let mut files = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut files);
    }

    let mut stats = Stats::default();
    let (mut skipped_old, mut exact_files) = (0, 0);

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

        let exact = version >= EXACT_FROM_VERSION
            && prettify(&source, FormatMode::Normal) == source
            && !HAND_EDITED.contains(&name.as_str());
        exact_files += usize::from(exact);

        if name.ends_with(".kicad_mod") {
            stats.library_files += 1;

            // KiCad does not write nets, pin functions, or pin types to footprint libraries.
            let board_only = ["(net ", "(pinfunction ", "(pintype "];
            let exact = exact && !board_only.iter().any(|token| source.contains(token));
            let ctx = Context::for_format(FileFormat::Footprint, version);
            // Files are written in the current version.
            let same = |a: &FootprintFile, b: &FootprintFile| {
                a == &FootprintFile { version: a.version, ..b.clone() }
            };
            let mut root = root.clone();
            canonical_angles(&mut root);
            stats.check(&root, &ctx, exact, same, || name.clone());
            continue;
        }

        let ctx = Context::for_format(FileFormat::Board, version);

        for footprint in root.as_list().into_iter().flat_map(|board| board.children("footprint")) {
            stats.board_footprints += 1;

            // KiCad now writes `(transform ...)`; a footprint with `(at ...)` was written by
            // hand.
            let exact = exact && footprint.child("at").is_none();
            let mut value = Value::List(footprint.clone());
            canonical_angles(&mut value);
            let at = || {
                let loc = value.span().map(|s| s.location(&source).to_string());
                format!("{name}:{}", loc.unwrap_or_default())
            };
            stats.check(&value, &ctx, exact, |a: &Footprint, b| a == b, at);
        }
    }

    eprintln!(
        "{} files ({skipped_old} older than {MIN_BOARD_VERSION} skipped, {exact_files} checked \
         exactly); {} footprint files and {} footprints on boards",
        files.len(),
        stats.library_files,
        stats.board_footprints,
    );
    eprintln!(
        "{} decode errors, {} unstable, {} footprints reproduced exactly, {} exact mismatches",
        stats.errors.len(),
        stats.unstable.len(),
        stats.exact,
        stats.mismatches.len()
    );

    let show = |items: &[String]| items.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
    assert!(stats.errors.is_empty(), "decode errors:\n{}", show(&stats.errors));
    assert!(stats.unstable.is_empty(), "unstable round trips:\n{}", show(&stats.unstable));
    assert!(stats.mismatches.is_empty(), "exact mismatches:\n{}", show(&stats.mismatches));
    assert!(exact_files > 0, "no files in the current format to check exactly");
}
