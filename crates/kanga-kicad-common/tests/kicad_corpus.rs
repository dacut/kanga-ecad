//! Tests against the schematics, symbol libraries, boards, and footprints in a KiCad source
//! checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::{
        BOARD_VERSION, EmbeddedFiles, Fill, MIN_BOARD_VERSION, MIN_SCHEMATIC_VERSION, Paper,
        PcbCoord, Property, SCHEMATIC_VERSION, SchCoord, Stroke, TextEffects, TitleBlock, Uuid,
    },
    kanga_kicad_sexpr::{
        Context, FileFormat, FormatMode, FromSexpr, List, ListDecoder, ToSexpr, Value,
        parse_document, prettify,
    },
    std::{
        collections::BTreeMap,
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// The last format version that changed how these building blocks are written. Files saved by
/// KiCad at this version or later should be reproduced exactly.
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

fn collect(dir: &Path, extensions: &[&str], out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, extensions, out);
        } else if path.extension().is_some_and(|e| extensions.iter().any(|x| e == *x)) {
            out.push(path);
        }
    }
}

/// Decodes `value` as a `T`, re-encodes it, and checks the result.
trait Check {
    /// Returns (decode error, unstable, exact mismatch) descriptions.
    fn check(value: &Value, ctx: &Context) -> Outcome;
}

#[derive(Default)]
struct Outcome {
    error: Option<String>,
    unstable: bool,
    reencoded: Option<Value>,
}

impl<T: FromSexpr + ToSexpr + PartialEq> Check for T {
    fn check(value: &Value, ctx: &Context) -> Outcome {
        let decoded = match T::from_sexpr(value, ctx) {
            Ok(decoded) => decoded,
            Err(e) => return Outcome { error: Some(e.to_string()), ..Outcome::default() },
        };

        let reencoded = match decoded.to_sexpr(ctx) {
            Ok(v) => v,
            Err(e) => return Outcome { error: Some(format!("encode: {e}")), ..Outcome::default() },
        };

        // What we write is in the current format, so it is read back as such (without the
        // migrations applied to the original).
        let current = Context::for_format(ctx.format, current_version(ctx));
        let unstable = T::from_sexpr(&reencoded, &current).ok().as_ref() != Some(&decoded);
        Outcome { error: None, unstable, reencoded: Some(reencoded) }
    }
}

fn is_board(ctx: &Context) -> bool {
    matches!(ctx.format, FileFormat::Board | FileFormat::Footprint)
}

/// The version written for content in `ctx`'s format.
fn current_version(ctx: &Context) -> u32 {
    if is_board(ctx) { BOARD_VERSION } else { SCHEMATIC_VERSION }
}

/// `(effects ...)` of pin names and numbers, which KiCad reads without clamping text sizes.
fn check_unclamped_effects(value: &Value, ctx: &Context) -> Outcome {
    let decode = |value: &Value, ctx: &Context| {
        TextEffects::<SchCoord>::decode_unclamped(value, ctx).map(|(effects, _)| effects)
    };

    let decoded = match decode(value, ctx) {
        Ok(decoded) => decoded,
        Err(e) => return Outcome { error: Some(e.to_string()), ..Outcome::default() },
    };

    let reencoded = decoded.to_sexpr(ctx).unwrap();
    let current = Context::for_format(ctx.format, current_version(ctx));
    let unstable = decode(&reencoded, &current).ok().as_ref() != Some(&decoded);
    Outcome { error: None, unstable, reencoded: Some(reencoded) }
}

/// `(uuid ...)` lists, checked through the atom-level [`Uuid`] type.
fn check_uuid(value: &Value, ctx: &Context) -> Outcome {
    let decoded: Result<Uuid, _> = ListDecoder::new(value, "uuid").and_then(|d| d.single(ctx));

    match decoded {
        Err(e) => Outcome { error: Some(e.to_string()), ..Outcome::default() },
        Ok(uuid) => {
            let reencoded = List::named("uuid").unwrap().with(uuid.to_sexpr(ctx).unwrap());
            Outcome { error: None, unstable: false, reencoded: Some(reencoded.into()) }
        }
    }
}

#[derive(Default)]
struct Stats {
    checked: BTreeMap<&'static str, usize>,
    errors: Vec<String>,
    malformed_uuids: Vec<String>,
    unstable: Vec<String>,
    mismatches: Vec<String>,
    exact_files: usize,
    exact_blocks: usize,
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

    let board = is_board(ctx);
    let outcome = match head {
        "stroke" if board => Some(("stroke", Stroke::<PcbCoord>::check(value, ctx))),
        "stroke" => Some(("stroke", Stroke::<SchCoord>::check(value, ctx))),
        "effects" if board => Some(("effects", check_board_effects(value, ctx))),
        "effects" if matches!(parent, "name" | "number") => {
            Some(("effects", check_unclamped_effects(value, ctx)))
        }
        "effects" => Some(("effects", TextEffects::<SchCoord>::check(value, ctx))),

        // Boards write fills and properties in their own forms.
        "fill" if !board => Some(("fill", Fill::check(value, ctx))),
        "property" if !board => Some(("property", Property::check(value, ctx))),
        "paper" => Some(("paper", Paper::check(value, ctx))),
        "uuid" => Some(("uuid", check_uuid(value, ctx))),
        "embedded_files" => Some(("embedded_files", EmbeddedFiles::check(value, ctx))),

        // KiCad does not write an empty title block, so there is nothing to compare one to.
        "title_block" => Some(("title_block", TitleBlock::check(value, ctx))),
        _ => None,
    };

    // A sheet writes its background as `(fill (color ...))`, without a fill type; that form
    // belongs to the sheet, so only decoding is checked here.
    let owner_specific = head == "fill" && parent == "sheet";

    if let Some((kind, outcome)) = outcome {
        *stats.checked.entry(kind).or_default() += 1;
        let at = || {
            let loc = value.span().map(|s| s.location(source).to_string()).unwrap_or_default();
            format!("{file}:{loc} ({kind} in {parent})")
        };

        if let Some(error) = outcome.error {
            // KiCad gives an item with a malformed UUID a random one. Some of its hand-written
            // test boards rely on that; whether to do the same is up to the board reader.
            if kind == "uuid" && is_board(ctx) {
                stats.malformed_uuids.push(format!("{}: {error}", at()));
            } else {
                stats.errors.push(format!("{}: {error}", at()));
            }
        } else if owner_specific {
            // Decoded successfully; nothing more to compare.
        } else if outcome.unstable {
            stats.unstable.push(at());
        } else if exact && outcome.reencoded.as_ref() == Some(value) {
            stats.exact_blocks += 1;
        } else if exact {
            stats.mismatches.push(format!(
                "{}\n    file:  {value}\n    ours:  {}",
                at(),
                outcome.reencoded.unwrap()
            ));
        }

        // Properties contain effects, which are checked as part of the property.
        if head == "property" {
            return;
        }
    }

    let child_ctx =
        if head == "lib_symbols" { ctx.with_format(FileFormat::SymbolLibrary) } else { *ctx };

    for item in &list.items {
        visit(item, head, &child_ctx, exact, file, source, stats);
    }
}

fn version_of(root: &Value) -> Option<u32> {
    let list = root.as_list()?;
    list.child("version")?.args().first()?.as_atom()?.text().parse().ok()
}

/// Board `(effects ...)`. Older boards put the text's `hide` flag inside it, where KiCad no
/// longer writes it; that flag belongs to the text, so only the rest is compared.
fn check_board_effects(value: &Value, ctx: &Context) -> Outcome {
    let decode =
        |value: &Value, ctx: &Context| TextEffects::<PcbCoord>::decode_with_visibility(value, ctx);

    let (decoded, hidden) = match decode(value, ctx) {
        Ok(decoded) => decoded,
        Err(e) => return Outcome { error: Some(e.to_string()), ..Outcome::default() },
    };

    let reencoded = decoded.to_sexpr(ctx).unwrap();
    let current = Context::for_format(ctx.format, BOARD_VERSION);
    let unstable =
        decode(&reencoded, &current).ok().map(|(effects, _)| effects).as_ref() != Some(&decoded);
    let reencoded = hidden.is_none().then_some(reencoded);
    Outcome { error: None, unstable, reencoded }
}

/// Every building block in KiCad's schematics and symbol libraries decodes, re-encodes stably,
/// and, in files saved in the current format, re-encodes exactly as KiCad wrote it.
#[test]
fn corpus_building_blocks() {
    let Some(kicad) = kicad_dir() else { return };
    check_corpus(&kicad, &["kicad_sch", "kicad_sym"], MIN_SCHEMATIC_VERSION, EXACT_FROM_VERSION);
}

/// The same, for the building blocks shared by KiCad's boards and footprints, in board units.
#[test]
fn corpus_board_building_blocks() {
    let Some(kicad) = kicad_dir() else { return };
    check_corpus(&kicad, &["kicad_pcb", "kicad_mod"], MIN_BOARD_VERSION, EXACT_FROM_VERSION);
}

fn check_corpus(kicad: &Path, extensions: &[&str], min_version: u32, exact_from: u32) {
    let mut files = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), extensions, &mut files);
    }

    let mut stats = Stats::default();
    let mut skipped_old = 0;

    for path in &files {
        let name = path.strip_prefix(kicad).unwrap().display().to_string();
        let Ok(source) = fs::read_to_string(path) else { continue };
        let Ok(doc) = parse_document(&source) else { continue };
        let Some(root) = doc.values().next() else { continue };
        let Some(version) = version_of(root) else { continue };

        if version < min_version {
            skipped_old += 1;
            continue;
        }

        let format = match path.extension().and_then(|e| e.to_str()) {
            Some("kicad_sym") => FileFormat::SymbolLibrary,
            Some("kicad_pcb") => FileFormat::Board,
            Some("kicad_mod") => FileFormat::Footprint,
            _ => FileFormat::Schematic,
        };

        let exact = version >= exact_from && prettify(&source, FormatMode::Normal) == source;
        stats.exact_files += usize::from(exact);

        let ctx = Context::for_format(format, version);
        visit(root, "file", &ctx, exact, &name, &source, &mut stats);
    }

    eprintln!(
        "{} files ({} older than {min_version} skipped, {} checked exactly); checked {:?}",
        files.len(),
        skipped_old,
        stats.exact_files,
        stats.checked
    );
    eprintln!(
        "{} decode errors ({} more malformed UUIDs), {} unstable, {} blocks reproduced exactly, {} \
         exact mismatches",
        stats.errors.len(),
        stats.malformed_uuids.len(),
        stats.unstable.len(),
        stats.exact_blocks,
        stats.mismatches.len()
    );

    let show = |items: &[String]| items.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
    assert!(stats.errors.is_empty(), "decode errors:\n{}", show(&stats.errors));
    assert!(stats.unstable.is_empty(), "unstable round trips:\n{}", show(&stats.unstable));
    assert!(stats.mismatches.is_empty(), "exact mismatches:\n{}", show(&stats.mismatches));
    assert!(stats.exact_files > 0, "no files in the current format to check exactly");
}
