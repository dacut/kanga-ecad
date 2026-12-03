//! Tests against the netlists in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_netlist::{Netlist, NetlistOptions},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    kanga_kicad_sexpr::{List, parse_document},
    std::{
        collections::BTreeSet,
        env, fs,
        path::{Path, PathBuf},
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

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
        } else if path.extension().is_some_and(|e| e == "kicad_pro") {
            out.push(path);
        }
    }
}

fn load(path: &Path) -> Option<Project> {
    let files = DirectoryFiles::new(path.parent()?);
    let name = path.file_name()?.to_str()?;
    Project::load(&files, name, &LoadOptions::default().lenient(true)).ok()
}

fn text<'a>(list: &'a List, name: &str) -> &'a str {
    list.child(name)
        .and_then(|child| child.args().first())
        .and_then(|value| value.as_atom())
        .map_or("", |atom| atom.text())
}

/// The netlist `project` makes, with the header's source, date, and tool from `theirs`.
fn our_netlist(project: &Project, theirs: &str) -> String {
    let document = parse_document(theirs).unwrap();
    let export = document.values().next().unwrap().as_list().unwrap();
    let header = export.child("design").unwrap();
    let options = NetlistOptions::default()
        .source(text(header, "source"))
        .date(text(header, "date"))
        .tool(text(header, "tool"));

    let design = Design::new(project, &DesignOptions::default());
    let connectivity = Connectivity::new(&design);
    Netlist::new(&design, &connectivity, &options).to_kicad_sexpr()
}

/// Where two texts first differ, with a few lines around it.
fn first_difference(ours: &str, theirs: &str) -> String {
    let (ours, theirs): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), theirs.lines().collect());
    let at =
        ours.iter().zip(&theirs).position(|(a, b)| a != b).unwrap_or(ours.len().min(theirs.len()));
    let range = at.saturating_sub(3)..at + 4;
    format!(
        "line {}:\n--- ours\n{}\n--- theirs\n{}",
        at + 1,
        ours.get(range.clone()).unwrap_or_default().join("\n"),
        theirs.get(range).unwrap_or_default().join("\n")
    )
}

/// The netlists KiCad 10 wrote are written the same, byte for byte.
#[test]
fn current_netlists() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut compared, mut failures) = (0, Vec::new());

    for path in &paths {
        let Ok(theirs) = fs::read_to_string(path.with_extension("net")) else { continue };

        if !theirs.contains("(tool \"Eeschema 10.") {
            continue;
        }

        let Some(project) = load(path) else { continue };
        let ours = our_netlist(&project, &theirs);
        compared += 1;

        if ours != theirs {
            let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
            failures.push(format!("{shown}: {}", first_difference(&ours, &theirs)));
        }
    }

    eprintln!("{compared} current netlists compared");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n\n"));
    assert!(compared > 0, "no current netlists to compare");
}

/// Three texts: a pin's number, name, and type, or a node's reference, pin, and type.
type Triple = (String, String, String);

/// What older netlists can be compared on: each component's reference, value, library part, sheet
/// path, and UUIDs; each library part's pins; and each net's nodes.
#[derive(Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Summary {
    components: BTreeSet<(String, String, String, String, String, String, String)>,
    parts: BTreeSet<(String, String, Vec<Triple>)>,
    nets: BTreeSet<(String, Vec<Triple>)>,
}

fn summary(netlist: &str) -> Summary {
    let document = parse_document(netlist).unwrap();
    let export = document.values().next().unwrap().as_list().unwrap();
    let mut summary = Summary::default();
    let attr = |list: &List, name: &str| text(list, name).to_owned();

    for comp in export.child("components").into_iter().flat_map(|c| c.children("comp")) {
        let source = comp.child("libsource");
        let sheet = comp.child("sheetpath");
        // The units' UUIDs are compared as a set: KiCad lists them in the order its in-memory
        // index holds the symbols, which depends on what was edited before the netlist was
        // written (a freshly loaded file holds them in file order, as listed here).
        let mut tstamps: Vec<String> = comp
            .child("tstamps")
            .into_iter()
            .flat_map(|t| t.args())
            .filter_map(|v| v.as_atom())
            .flat_map(|a| a.text().split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .collect();
        tstamps.sort();

        summary.components.insert((
            attr(comp, "ref"),
            attr(comp, "value"),
            source.map(|s| attr(s, "lib")).unwrap_or_default(),
            source.map(|s| attr(s, "part")).unwrap_or_default(),
            sheet.map(|s| attr(s, "names")).unwrap_or_default(),
            sheet.map(|s| attr(s, "tstamps")).unwrap_or_default(),
            tstamps.join(" "),
        ));
    }

    for part in export.child("libparts").into_iter().flat_map(|c| c.children("libpart")) {
        let pins = part
            .child("pins")
            .into_iter()
            .flat_map(|p| p.children("pin"))
            .map(|pin| (attr(pin, "num"), attr(pin, "name"), attr(pin, "type")))
            .collect();
        summary.parts.insert((attr(part, "lib"), attr(part, "part"), pins));
    }

    for net in export.child("nets").into_iter().flat_map(|c| c.children("net")) {
        let nodes = net
            .children("node")
            .map(|node| (attr(node, "ref"), attr(node, "pin"), attr(node, "pintype")))
            .collect();
        summary.nets.insert((attr(net, "name"), nodes));
    }

    summary
}

/// Older netlists list the same components, parts, and nets.
#[test]
fn older_netlists() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut compared, mut matched) = (0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let Ok(theirs) = fs::read_to_string(path.with_extension("net")) else { continue };
        let Some(project) = load(path) else { continue };

        if !project.problems.is_empty() {
            continue;
        }

        let ours = summary(&our_netlist(&project, &theirs));
        let theirs = summary(&theirs);
        compared += 1;

        if ours == theirs {
            matched += 1;
            continue;
        }

        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let differ = |what: &str, ours: Vec<String>, theirs: Vec<String>| {
            let ours: BTreeSet<_> = ours.into_iter().collect();
            let theirs: BTreeSet<_> = theirs.into_iter().collect();
            let extra: Vec<_> = ours.difference(&theirs).take(2).collect();
            let missing: Vec<_> = theirs.difference(&ours).take(2).collect();
            (!extra.is_empty() || !missing.is_empty())
                .then(|| format!("  {what}: ours {extra:?}\n  {what}: theirs {missing:?}"))
        };
        let details: Vec<String> = [
            differ(
                "component",
                ours.components.iter().map(|c| format!("{c:?}")).collect(),
                theirs.components.iter().map(|c| format!("{c:?}")).collect(),
            ),
            differ(
                "part",
                ours.parts.iter().map(|c| format!("{c:?}")).collect(),
                theirs.parts.iter().map(|c| format!("{c:?}")).collect(),
            ),
            differ(
                "net",
                ours.nets.iter().map(|c| format!("{c:?}")).collect(),
                theirs.nets.iter().map(|c| format!("{c:?}")).collect(),
            ),
        ]
        .into_iter()
        .flatten()
        .collect();

        failures.push(format!("{shown}:\n{}", details.join("\n")));
    }

    eprintln!("{compared} netlists compared, {matched} matched");
    assert!(compared > 0, "no netlists to compare");
    let shown: Vec<_> = failures.iter().take(MAX_SHOWN).cloned().collect();
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), shown.join("\n"));
}
