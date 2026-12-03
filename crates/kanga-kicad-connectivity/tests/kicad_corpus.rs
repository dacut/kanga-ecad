//! Tests against the projects in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

use {
    kanga_kicad_connectivity::{Connectivity, NetKind},
    kanga_kicad_design::{Design, DesignOptions},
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

fn show(items: &[String]) -> String {
    items.iter().take(MAX_SHOWN).cloned().collect::<Vec<_>>().join("\n")
}

/// A net as KiCad's netlist lists it: code, name, and nodes (reference, pin, type).
type NetlistNet = (String, String, Vec<(String, String, String)>);

fn text<'a>(list: &'a List, name: &str) -> &'a str {
    list.child(name)
        .and_then(|child| child.args().first())
        .and_then(|value| value.as_atom())
        .map_or("", |atom| atom.text())
}

/// The nets of the netlist `path`, with their nodes. Codes are kept only from netlists written
/// by KiCad 10, whose connectivity engine numbers nets as this crate does.
fn netlist_nets(path: &Path) -> Option<Vec<NetlistNet>> {
    let source = fs::read_to_string(path).ok()?;
    let document = parse_document(&source).ok()?;
    let export = document.values().next()?.as_list()?;
    let tool = export.child("design").map_or("", |design| text(design, "tool"));
    let current = tool.starts_with("Eeschema 10");

    Some(
        export
            .child("nets")?
            .children("net")
            .map(|net| {
                let nodes = net
                    .children("node")
                    .map(|node| {
                        (
                            text(node, "ref").to_owned(),
                            text(node, "pin").to_owned(),
                            text(node, "pintype").to_owned(),
                        )
                    })
                    .collect();
                let code = if current { text(net, "code").to_owned() } else { String::new() };
                (code, text(net, "name").to_owned(), nodes)
            })
            .collect(),
    )
}

/// The nets KiCad's netlist would list for `design`: those with pins of symbols on the board.
fn our_nets(design: &Design<'_>, connectivity: &Connectivity) -> Vec<NetlistNet> {
    let mut out = Vec::new();

    for net in &connectivity.nets {
        let mut nodes: Vec<(String, String, String)> = Vec::new();
        let on_board: Vec<_> = net
            .pins
            .iter()
            .filter(|pin| {
                let symbol = &design.symbols[pin.symbol];
                !symbol.attributes.exclude_from_board && !symbol.reference.starts_with('#')
            })
            .collect();

        // KiCad marks pins no-connect only when they are the net's only pin, or are all stacked:
        // the same symbol's, at the same place, with the same name.
        let mut distinct: Vec<(String, String)> = Vec::new();

        for pin in &on_board {
            let key = (design.symbols[pin.symbol].reference.clone(), pin.number.clone());

            if !distinct.contains(&key) {
                distinct.push(key);
            }
        }

        let all_stacked = on_board.windows(2).all(|pair| {
            pair[0].symbol == pair[1].symbol
                && pair[0].position == pair[1].position
                && pair[0].name == pair[1].name
        });

        for pin in &net.pins {
            let symbol = &design.symbols[pin.symbol];

            if symbol.attributes.exclude_from_board || symbol.reference.starts_with('#') {
                continue;
            }

            let mut pin_type = pin.pin_type.keyword().to_owned();

            if net.no_connect && (distinct.len() == 1 || all_stacked) {
                pin_type.push_str("+no_connect");
            }

            let node = (symbol.reference.clone(), pin.number.clone(), pin_type);

            if !nodes.iter().any(|n| n.0 == node.0 && n.1 == node.1) {
                nodes.push(node);
            }
        }

        if net.kind == NetKind::Net && !nodes.is_empty() {
            out.push((net.code.to_string(), net.name.clone(), nodes));
        }
    }

    out
}

/// The nets worked out for projects with a netlist KiCad wrote beside them match the netlist's.
#[test]
fn netlists() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut compared, mut matched, mut skipped) = (0, 0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(theirs) = netlist_nets(&path.with_extension("net")) else { continue };
        let Some(project) = load(path) else { continue };

        // Schematics older than KiCad 7 are not read.
        if !project.problems.is_empty() {
            skipped += 1;
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);
        let mut ours = our_nets(&design, &connectivity);
        compared += 1;

        if theirs.iter().all(|net| net.0.is_empty()) {
            for net in &mut ours {
                net.0.clear();
            }
        }

        if ours == theirs {
            matched += 1;
            continue;
        }

        let our_names: BTreeSet<&str> = ours.iter().map(|n| n.1.as_str()).collect();
        let their_names: BTreeSet<&str> = theirs.iter().map(|n| n.1.as_str()).collect();
        let missing: Vec<&&str> = their_names.difference(&our_names).take(4).collect();
        let extra: Vec<&&str> = our_names.difference(&their_names).take(4).collect();
        let differing: Vec<String> = theirs
            .iter()
            .filter_map(|t| {
                let o = ours.iter().find(|o| o.1 == t.1)?;
                (o != t)
                    .then(|| format!("{} ours {:?} theirs {:?}", t.1, (&o.0, &o.2), (&t.0, &t.2)))
            })
            .take(2)
            .collect();

        failures.push(format!(
            "{shown}: {} nets, {} in the netlist; missing {missing:?}; extra {extra:?}; {}",
            ours.len(),
            theirs.len(),
            differing.join("; ")
        ));
    }

    eprintln!("{compared} netlists compared, {matched} matched; {skipped} projects not loaded");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), show(&failures));
    assert!(compared > 0, "no netlists to compare");
}

/// Every project's connectivity can be worked out, and each item is on at most one net.
#[test]
fn designs() {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();

    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }

    let (mut designs, mut nets) = (0, 0);
    let mut failures = Vec::new();

    for path in &paths {
        let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
        let Some(project) = load(path) else { continue };

        if project.schematics.is_empty() {
            continue;
        }

        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);
        designs += 1;
        nets += connectivity.nets.len();

        let mut seen = BTreeSet::new();
        let mut names = BTreeSet::new();

        for net in &connectivity.nets {
            if !names.insert(net.name.as_str()) {
                failures.push(format!("{shown}: two nets named {}", net.name));
            }

            for item in &net.items {
                if !seen.insert(*item) {
                    failures.push(format!("{shown}: {item:?} is on two nets"));
                }
            }
        }
    }

    eprintln!("{designs} designs, {nets} nets and buses");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), show(&failures));
}
