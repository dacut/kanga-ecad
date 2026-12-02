//! Tests against the boards and footprints in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_board_item::{
        Barcode, BoardPoint, Constraint, Dimension, Group, ReferenceImage, Shape, Table, Text,
        TextBox, Track, Via, Zone,
    },
    kanga_kicad_common::{BOARD_VERSION, MIN_BOARD_VERSION},
    kanga_kicad_sexpr::{
        Context, FileFormat, FormatMode, FromSexpr, ToSexpr, Value, parse_document, prettify,
    },
    std::{
        collections::BTreeMap,
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// Files saved by KiCad at this version or later should have their items reproduced exactly.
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
        } else if path.extension().is_some_and(|e| e == "kicad_pcb" || e == "kicad_mod") {
            out.push(path);
        }
    }
}

/// The outcome of checking one item.
struct Outcome {
    error: Option<String>,
    unstable: bool,
    reencoded: Option<Value>,
}

/// Decodes `value` as a `T`, re-encodes it, and reads that back in the current format.
fn check<T: FromSexpr + ToSexpr + PartialEq>(value: &Value, ctx: &Context) -> Outcome {
    let decoded = match T::from_sexpr(value, ctx) {
        Ok(decoded) => decoded,
        Err(e) => return Outcome { error: Some(e.to_string()), unstable: false, reencoded: None },
    };

    let reencoded = match decoded.to_sexpr(ctx) {
        Ok(v) => v,
        Err(e) => {
            return Outcome {
                error: Some(format!("encode: {e}")),
                unstable: false,
                reencoded: None,
            };
        }
    };

    let current = Context::for_format(ctx.format, BOARD_VERSION);
    let unstable = T::from_sexpr(&reencoded, &current).ok().as_ref() != Some(&decoded);
    Outcome { error: None, unstable, reencoded: Some(reencoded) }
}

/// Checks one item.
type Checker = fn(&Value, &Context) -> Outcome;

/// The checker for an item with head `head` in a list with head `parent`, and the kind it is
/// counted as.
fn checker(head: &str, parent: &str) -> Option<(&'static str, Checker)> {
    // Outlines have arcs of their own; tracks are on the board.
    if parent == "kicad_pcb" {
        match head {
            "segment" | "arc" => return Some(("track", check::<Track>)),
            "via" => return Some(("via", check::<Via>)),
            _ => {}
        }
    }

    if Shape::is_shape_head(head) {
        return Some(("shape", check::<Shape>));
    }

    match head {
        "gr_text" | "fp_text" => return Some(("text", check::<Text>)),
        "gr_text_box" | "fp_text_box" => return Some(("text_box", check::<TextBox>)),
        "table" => return Some(("table", check::<Table>)),
        "dimension" => return Some(("dimension", check::<Dimension>)),
        "zone" => return Some(("zone", check::<Zone>)),
        "image" => return Some(("image", check::<ReferenceImage>)),
        "point" => return Some(("point", check::<BoardPoint>)),
        "group" => return Some(("group", check::<Group>)),
        "constraint" => return Some(("constraint", check::<Constraint>)),
        "barcode" => return Some(("barcode", check::<Barcode>)),
        _ => {}
    }

    None
}

#[derive(Default)]
struct Stats {
    checked: BTreeMap<&'static str, usize>,
    errors: Vec<String>,
    unstable: Vec<String>,
    mismatches: Vec<String>,
    exact_items: usize,
}

fn visit(
    value: &Value,
    parent: &str,
    ctx: &Context,
    exact: bool,
    file: &str,
    source: &str,
    stats: &mut Stats,
) {
    let Some(list) = value.as_list() else { return };
    let Some(head) = list.head() else { return };

    if let Some((kind, check)) = checker(head, parent) {
        // Read without a board, as from a footprint library, KiCad gives items no nets; the
        // library reader drops them.
        let exact = exact && !(file.ends_with(".kicad_mod") && list.child("net").is_some());

        let outcome = check(value, ctx);
        *stats.checked.entry(kind).or_default() += 1;
        let at = || {
            let loc = value.span().map(|s| s.location(source).to_string()).unwrap_or_default();
            format!("{file}:{loc} ({head})")
        };

        if let Some(error) = outcome.error {
            stats.errors.push(format!("{}: {error}", at()));
        } else if outcome.unstable {
            stats.unstable.push(at());
        } else if exact && outcome.reencoded.as_ref() == Some(value) {
            stats.exact_items += 1;
        } else if exact {
            stats.mismatches.push(format!(
                "{}\n    file:  {value}\n    ours:  {}",
                at(),
                outcome.reencoded.unwrap()
            ));
        }

        return;
    }

    // Pads write their custom shapes in a form of their own.
    if head == "primitives" {
        return;
    }

    let child_ctx = if head == "footprint" || head == "module" {
        ctx.with_format(FileFormat::Footprint)
    } else {
        *ctx
    };

    for item in &list.items {
        visit(item, head, &child_ctx, exact, file, source, stats);
    }
}

fn version_of(root: &Value) -> Option<u32> {
    root.as_list()?.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

/// Every item in KiCad's boards and footprints decodes, re-encodes stably, and, in files saved
/// in the current format, re-encodes exactly as KiCad wrote it.
#[test]
fn corpus_items() {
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

        let format =
            if name.ends_with(".kicad_mod") { FileFormat::Footprint } else { FileFormat::Board };
        let exact =
            version >= EXACT_FROM_VERSION && prettify(&source, FormatMode::Normal) == source;
        exact_files += usize::from(exact);
        let ctx = Context::for_format(format, version);
        visit(root, "", &ctx, exact, &name, &source, &mut stats);
    }

    eprintln!(
        "{} files ({skipped_old} older than {MIN_BOARD_VERSION} skipped, {exact_files} checked \
         exactly); checked {:?}",
        files.len(),
        stats.checked
    );
    eprintln!(
        "{} decode errors, {} unstable, {} items reproduced exactly, {} exact mismatches",
        stats.errors.len(),
        stats.unstable.len(),
        stats.exact_items,
        stats.mismatches.len()
    );

    let show = |items: &[String]| items.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
    assert!(stats.errors.is_empty(), "decode errors:\n{}", show(&stats.errors));
    assert!(stats.unstable.is_empty(), "unstable round trips:\n{}", show(&stats.unstable));
    assert!(stats.mismatches.is_empty(), "exact mismatches:\n{}", show(&stats.mismatches));
    assert!(exact_files > 0, "no files in the current format to check exactly");
}
