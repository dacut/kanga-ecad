//! Compares netlists with those that KiCad's `kicad-cli` makes of the projects in a KiCad source
//! checkout.
//!
//! These tests are skipped, with a message, when either is not there.

use {
    kanga_kicad_cli::{copy_projects, kicad_cli, kicad_source_dir},
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_netlist::{Netlist, NetlistOptions},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Problem, Project},
    kanga_kicad_sexpr::{List, parse_document},
    std::{
        collections::BTreeMap,
        fs,
        path::Path,
        process::Command,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    },
};

/// The class of each net in a netlist, by name.
fn classes(netlist: &str) -> BTreeMap<String, String> {
    let document = parse_document(netlist).unwrap();
    let export = document.values().next().unwrap().as_list().unwrap();
    let text = |net: &List, name: &str| {
        let value = net.child(name).and_then(|child| child.args().first());
        value.and_then(|value| value.as_atom()).map_or("", |atom| atom.text()).to_owned()
    };
    let nets = export.child("nets").into_iter().flat_map(|nets| nets.children("net"));
    nets.map(|net| (text(net, "name"), text(net, "class"))).collect()
}

/// What is not handled yet, by how it looks in a schematic.
const UNSUPPORTED: [(&str, &str); 3] = [
    ("@{", "uses expressions"),
    ("(number \"[", "has stacked pins"),
    ("(net_chain ", "has net chains"),
];

/// What came of comparing projects.
#[derive(Debug, Default)]
struct Results {
    projects: usize,
    nets: usize,

    /// The nets that are not only in the default class.
    in_classes: usize,

    skipped: BTreeMap<&'static str, usize>,
    differences: Vec<String>,
}

impl Results {
    fn skipped(why: &'static str) -> Self {
        Self { skipped: BTreeMap::from([(why, 1)]), ..Self::default() }
    }

    fn add(&mut self, other: Self) {
        self.projects += other.projects;
        self.nets += other.nets;
        self.in_classes += other.in_classes;
        self.differences.extend(other.differences);
        for (why, count) in other.skipped {
            *self.skipped.entry(why).or_default() += count;
        }
    }
}

/// Compares the nets of the project whose root is the schematic at `path`.
fn compare(cli: &Path, path: &Path, out: &Path) -> Results {
    let dir = path.parent().unwrap();
    let name = path.with_extension("kicad_pro");
    let name = name.file_name().unwrap().to_str().unwrap();
    let Ok(project) = Project::load(&DirectoryFiles::new(dir), name, &LoadOptions::default())
    else {
        return Results::skipped("does not load");
    };
    if project.problems.iter().any(|problem| matches!(problem, Problem::Invalid { .. })) {
        return Results::skipped("has files that this cannot read");
    }
    for file in project.schematics.keys() {
        let source = fs::read_to_string(dir.join(file)).unwrap();
        if let Some((_, why)) = UNSUPPORTED.iter().find(|(text, _)| source.contains(text)) {
            return Results::skipped(why);
        }
    }
    let design = Design::new(&project, &DesignOptions::default());
    let connectivity = Connectivity::new(&design);
    let ours = Netlist::new(&design, &connectivity, &NetlistOptions::default()).to_kicad_sexpr();

    let _ = fs::remove_file(out);
    let result = Command::new(cli)
        .args(["sch", "export", "netlist", "-o"])
        .arg(out)
        .arg(path)
        .output()
        .unwrap();
    if !result.status.success() {
        return Results::skipped("KiCad cannot export it");
    }

    let (ours, theirs) = (classes(&ours), classes(&fs::read_to_string(out).unwrap()));
    // Nets named after symbols without a number have a part that depends on how KiCad was built.
    let differences = theirs
        .iter()
        .filter(|(name, class)| !name.contains("?-") && ours.get(*name) != Some(*class));
    let differences = differences
        .map(|(name, class)| {
            format!("{} {name}: {class}, but {:?} here", path.display(), ours.get(name))
        })
        .collect();
    Results {
        projects: 1,
        nets: theirs.len(),
        in_classes: theirs.values().filter(|class| *class != "Default").count(),
        skipped: BTreeMap::new(),
        differences,
    }
}

#[test]
fn net_classes_match() {
    let temp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let (Some(cli), Some(kicad)) = (kicad_cli(temp), kicad_source_dir()) else { return };
    let temp = temp.join("netlists");
    let _ = fs::remove_dir_all(&temp);
    let mut paths = Vec::new();
    for dir in ["demos", "qa/data"] {
        paths.extend(copy_projects(&kicad.join(dir), &temp.join(dir)).unwrap());
    }

    let (next, all) = (AtomicUsize::new(0), Mutex::new(Results::default()));
    thread::scope(|scope| {
        for worker in 0..thread::available_parallelism().map_or(1, usize::from) {
            let (cli, paths, next, all) = (&cli, &paths, &next, &all);
            let out = temp.join(format!("out-{worker}.net"));
            scope.spawn(move || {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let results = compare(cli, path, &out);
                    all.lock().unwrap().add(results);
                }
            });
        }
    });

    let Results { projects, nets, in_classes, skipped, mut differences } =
        all.into_inner().unwrap();
    fs::remove_dir_all(&temp).unwrap();
    eprintln!(
        "compared {nets} nets of {projects} projects, {in_classes} of them in classes; skipped {skipped:?}"
    );
    differences.sort();
    let shown: Vec<&str> = differences.iter().take(40).map(String::as_str).collect();
    assert!(differences.is_empty(), "{} nets differ:\n{}", differences.len(), shown.join("\n"));
    assert!(in_classes > 0, "no nets in classes to compare");
}
