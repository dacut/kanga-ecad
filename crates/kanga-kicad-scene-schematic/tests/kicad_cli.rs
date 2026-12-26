//! Compares drawings with the ones KiCad 11's `kicad-cli sch export svg` makes.
//!
//! The program is found through `KICAD_CLI`, or where KiCad's installer for macOS puts it. The
//! schematics are those in a KiCad source checkout, which is found through `KICAD_SOURCE_DIR`, or
//! in a `kicad` directory next to this workspace. The tests skip themselves where these are not
//! available.

use {
    kanga_kicad_cli::{copy_projects, kicad_cli, kicad_source_dir},
    kanga_kicad_common::{SCHEMATIC_VERSION, SchCoord},
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    kanga_kicad_scene_compare::{LayerLook, scene_drawing, svg_drawing},
    kanga_kicad_scene_schematic::{SchematicLayer, SheetOptions, sheet_scene},
    kanga_scene::{Color, Paint, Scene},
    std::{
        collections::{BTreeMap, BTreeSet},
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

const SEARCH_DIRS: [&str; 2] = ["demos", "qa/data"];

/// The width of the thinnest lines KiCad plots.
const MIN_PLOT_WIDTH: SchCoord = SchCoord(847);

/// Projects made by older versions of KiCad that newer ones change when they open them, or single
/// sheets of them, and how.
const CHANGED_BY_KICAD: [(&str, &str); 6] = [
    ("issue1771", "lacks junctions"),
    ("issue21798", "lacks junctions"),
    ("parallel_caps", "lacks junctions"),
    ("jetson-agx-thor-baseboard-USB Debug, PD", "lacks junctions"),
    ("vme-wren-vme_interface-vme_buffers_p0_hwbyte", "lacks junctions"),
    ("legacy_pot", "has an old simulation model"),
];

/// The colors of KiCad's default theme for what is on each of our layers.
fn kicad_look(layer: u32) -> LayerLook {
    use SchematicLayer as L;
    let layer = L::ALL[layer as usize];
    let color = match layer {
        L::SheetFill | L::Image => "#FFFFFF",
        L::ShapeFill | L::SymbolFill => "#FFFFC2",
        L::ShapeOutlineFill | L::Graphic => "#0000C2",
        L::RuleAreaFill | L::RuleArea => "#FF0000",
        L::Sheet
        | L::SymbolOutlineFill
        | L::SymbolOutline
        | L::Pin
        | L::GlobalLabel
        | L::SheetReference => "#840000",
        L::Bus | L::NoConnect => "#000084",
        L::Wire | L::Junction => "#009600",
        L::SheetField | L::Field => "#840084",
        L::SheetPin | L::SheetName | L::PinName | L::Value | L::Reference => "#006464",
        L::SheetFile | L::HierarchicalLabel => "#725600",
        L::LocalLabel => "#0F0F0F",
        L::Directive => "#484848",
        L::PinNumber => "#A90000",
        L::NotFitted => "#DC090D",
    };
    LayerLook { color, is_hatching: matches!(layer, L::ShapeOutlineFill | L::SymbolOutlineFill) }
}

/// Changes what KiCad's SVG files show differently from its screen, which we follow.
fn draw_like_svg_files(scene: &mut Scene) {
    // The boxes of sheets that are not to be fitted are mixed with white, not the background.
    let sheet = SchematicLayer::Sheet as u32;
    for item in &mut scene.items {
        if item.faded && item.shapes.iter().any(|shape| shape.layer == sheet) {
            item.faded = false;
            for stroke in item.shapes.iter_mut().filter_map(|shape| shape.stroke.as_mut()) {
                stroke.paint = Paint::Color(Color::rgb(0xa0, 0xa0, 0xa0));
            }
        }
    }
}

/// What came of comparing projects.
#[derive(Debug, Default)]
struct Results {
    compared: usize,
    skipped: BTreeMap<&'static str, usize>,
    differences: Vec<String>,
}

/// Compares the sheets of the project whose root is the schematic at `path`.
fn compare(cli: &Path, path: &Path, out: &Path) -> Results {
    let mut results = Results::default();
    let mut skip = |why| {
        *results.skipped.entry(why).or_default() += 1;
    };
    let stem = path.file_stem().unwrap().to_str().unwrap();
    let files = DirectoryFiles::new(path.parent().unwrap());
    let options = LoadOptions::default().lenient(true);
    let Ok(project) = Project::load(&files, &format!("{stem}.kicad_pro"), &options) else {
        skip("does not load");
        return results;
    };

    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out).unwrap();
    let result = Command::new(cli)
        .args(["sch", "export", "svg", "--exclude-drawing-sheet", "--no-background-color", "-o"])
        .arg(out)
        .arg(path)
        .output()
        .unwrap();
    if !result.status.success() {
        skip("KiCad cannot export it");
        return results;
    }

    let design = Design::new(&project, &DesignOptions::default());
    let nets = Connectivity::new(&design);
    let mut options = SheetOptions::from_project_file(&project.file, design.budget());
    options.lines.min_width = MIN_PLOT_WIDTH;
    let mut seen = BTreeSet::new();

    for (index, sheet) in design.sheets.iter().enumerate() {
        let mut names = Vec::new();
        let mut top = index;
        while let Some(parent) = design.sheets[top].parent {
            names.push(design.sheets[top].path.name.as_str());
            top = parent;
        }
        names.push(Path::new(&design.sheets[top].path.file).file_stem().unwrap().to_str().unwrap());
        names.reverse();
        let name = names.join("-").replace(['/', '\\'], "_");

        // Sheets with the same name overwrite each other's files.
        if sheet.schematic.is_none() || !seen.insert(name.clone()) {
            skip("no file of its own");
            continue;
        }
        let source = fs::read_to_string(path.with_file_name(&sheet.path.file)).unwrap();
        let unsupported = [
            ("(face ", "uses outline fonts"),
            ("@{", "uses expressions"),
            ("(number \"[", "has stacked pins"),
        ];
        if let Some((_, why)) = unsupported.iter().find(|(text, _)| source.contains(text)) {
            skip(why);
            continue;
        }
        let is_changed = |changed: &str| changed == stem || changed == name;
        if let Some((_, why)) = CHANGED_BY_KICAD.iter().find(|(changed, _)| is_changed(changed)) {
            skip(why);
            continue;
        }
        let Ok(svg) = fs::read_to_string(out.join(format!("{name}.svg"))) else {
            skip("not exported");
            continue;
        };

        let mut scene = sheet_scene(&design, &nets, index, &options);
        draw_like_svg_files(&mut scene);
        let (theirs, ours) = (svg_drawing(&svg), scene_drawing(&scene, kicad_look));
        results.compared += 1;
        if let Some(difference) = theirs.difference(&ours) {
            results.differences.push(format!("{} {name}: {difference}", path.display()));
        }
    }
    results
}

#[test]
fn kicad_projects_match() {
    let (Some(cli), Some(kicad)) = (kicad_cli(env!("CARGO_TARGET_TMPDIR")), kicad_source_dir())
    else {
        return;
    };
    let temp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("schematics");
    let _ = fs::remove_dir_all(&temp);
    let mut paths = Vec::new();
    for dir in SEARCH_DIRS {
        paths.extend(copy_projects(&kicad.join(dir), &temp.join(dir)).unwrap());
    }

    let (next, all) = (AtomicUsize::new(0), Mutex::new(Results::default()));
    thread::scope(|scope| {
        for worker in 0..thread::available_parallelism().map_or(1, usize::from) {
            let (cli, paths, next, all) = (&cli, &paths, &next, &all);
            let out = temp.join(format!("out-{worker}"));
            scope.spawn(move || {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let results = compare(cli, path, &out);
                    let mut all = all.lock().unwrap();
                    all.compared += results.compared;
                    all.differences.extend(results.differences);
                    for (why, count) in results.skipped {
                        *all.skipped.entry(why).or_default() += count;
                    }
                }
            });
        }
    });

    let results = all.into_inner().unwrap();
    fs::remove_dir_all(&temp).unwrap();
    eprintln!(
        "compared {} sheets of {} projects; skipped {:?}",
        results.compared,
        paths.len(),
        results.skipped
    );
    let prefix = format!("{}/", temp.display());
    let mut differences: Vec<String> =
        results.differences.iter().map(|text| text.replace(&prefix, "")).collect();
    differences.sort();
    let shown = differences.join("\n");
    assert!(differences.is_empty(), "{} sheets differ:\n{shown}", differences.len());
}

/// Compares a made-up schematic. `settings` are the drawing settings of the project, and `items`
/// what is in the file, in which `UUID` stands for one.
fn compare_items(name: &str, settings: &str, items: &[String]) {
    compare_sheets(name, settings, items, &["(lib_symbols)".to_owned()]);
}

/// Like [`compare_items`], with what is in the file `child.kicad_sch` too.
fn compare_sheets(name: &str, settings: &str, items: &[String], child_items: &[String]) {
    let project = format!("{{\"schematic\": {{\"drawing\": {{{settings}}}}}}}");
    compare_project(name, &project, items, child_items);
}

/// Like [`compare_sheets`], with all of the project file.
fn compare_project(name: &str, project: &str, items: &[String], child_items: &[String]) {
    let Some(cli) = kicad_cli(env!("CARGO_TARGET_TMPDIR")) else { return };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("made-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Everything gets a UUID of its own.
    let mut count = 0;
    let [items, child_items] = [items, child_items].map(|items| {
        let mut items = items.concat();
        while items.contains("UUID") {
            count += 1;
            let uuid = format!("(uuid \"00000000-0000-4000-8000-{count:012}\")");
            items = items.replacen("UUID", &uuid, 1);
        }
        items
    });
    let root = "00000000-1111-4222-8333-444444444444";
    let path = r#"(sheet_instances (path "/" (page "1")))"#;
    let header = format!("(kicad_sch (version {SCHEMATIC_VERSION}) (generator \"eeschema\")");
    let schematic = format!("{header} (uuid \"{root}\") (paper \"A3\") {items} {path})");
    fs::write(dir.join(format!("{name}.kicad_sch")), schematic).unwrap();
    fs::write(dir.join(format!("{name}.kicad_pro")), project).unwrap();
    let child = format!("{header} (uuid \"{root}\") (paper \"A3\") {child_items})");
    fs::write(dir.join("child.kicad_sch"), child.replace("1111", "5555")).unwrap();

    let results = compare(&cli, &dir.join(format!("{name}.kicad_sch")), &dir.join("out"));
    assert!(results.differences.is_empty(), "{}", results.differences.join("\n"));
    assert!(results.compared > 0 && results.skipped.is_empty(), "{results:?}");
}

const FONT: &str = "(font (size 1.27 1.27))";

#[test]
fn labels_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    let kinds = [
        ("global_label", ["input", "output", "bidirectional", "tri_state", "passive"]),
        ("hierarchical_label", ["input", "output", "bidirectional", "tri_state", "passive"]),
        ("netclass_flag", ["dot", "round", "diamond", "rectangle", "round"]),
        ("label", [""; 5]),
    ];
    let mut place = 0;
    for (kind, shapes) in kinds {
        for shape in shapes {
            for (angle, justify) in [(0, "left"), (90, "left"), (180, "right"), (270, "right")] {
                let (x, y) = (30 + place % 12 * 25, 30 + place / 12 * 30);
                let length = if kind == "netclass_flag" { "(length 2.54)" } else { "" };
                let text = if kind == "netclass_flag" { "" } else { "L~{ab}_x" };
                let shape = if shape.is_empty() { "" } else { &format!("(shape {shape})") };
                let color = if place % 3 == 1 { "(color 10 120 200 1)" } else { "" };
                let own = place % 4 != 3;
                let references = format!(
                    "(property \"Intersheetrefs\" \"${{INTERSHEET_REFS}}\" (at {} {y} 0)
                        (effects {FONT} (justify {justify})))",
                    if place % 5 == 0 { x + 3 } else { x }
                );
                let references =
                    if kind == "global_label" && place % 3 != 0 { &references } else { "" };
                let field = format!(
                    "(property \"Note\" \"n ${{CONNECTION_TYPE}}\" (at {x} {} {}) (show_name)
                        (effects {FONT} (justify {justify})))",
                    y + 3,
                    angle % 180
                );
                let field = if own { &field } else { "" };
                items.push(format!(
                    "({kind} \"{text}\" {length} {shape} (at {x} {y} {angle})
                        (effects (font (size 1.27 1.27) {color}) (justify {justify} bottom))
                        UUID {references} {field})"
                ));
                place += 1;
            }
        }
    }
    let settings = r#""intersheets_ref_show": true, "intersheets_ref_prefix": "<",
        "intersheets_ref_suffix": ">", "text_offset_ratio": 0.25, "label_size_ratio": 0.5"#;
    compare_items("labels", settings, &items);
    compare_items("labels-default", "", &items);
}

#[test]
fn net_classes_match() {
    let project = r#"{
        "net_settings": {
            "meta": { "version": 5 },
            "classes": [
                { "name": "Default", "priority": 2147483647, "wire_width": 8, "bus_width": 14,
                  "line_style": 3, "schematic_color": "rgb(90, 90, 0)" },
                { "name": "Power", "priority": 1, "wire_width": 40, "line_style": 1,
                  "schematic_color": "rgb(200, 0, 0)" },
                { "name": "Fast", "priority": 0, "wire_width": 10, "bus_width": 25,
                  "schematic_color": "rgba(0, 0, 200, 0.500)" },
                { "name": "Plain", "priority": 2 }
            ],
            "netclass_patterns": [
                { "pattern": "/PWR*", "netclass": "Power" },
                { "pattern": "/P[A-C]\\d", "netclass": "Plain" },
                { "pattern": "/E[0..1]", "netclass": "Fast" }
            ]
        }
    }"#;

    let class = |name: &str, x: i32, y: i32| {
        format!("(property \"Netclass\" \"{name}\" (at {x} {y} 0) (effects {FONT}))")
    };
    let flag = |fields: &str, x: i32, y: i32| {
        format!(
            "(netclass_flag \"\" (length 2.54) (shape round) (at {x} {y} 0)
                (effects {FONT} (justify left bottom)) UUID {fields})"
        )
    };
    let wire = |kind: &str, stroke: &str, [x1, y1, x2, y2]: [i32; 4]| {
        format!("({kind} (pts (xy {x1} {y1}) (xy {x2} {y2})) (stroke {stroke}) UUID)")
    };
    let (plain, own) = ("(width 0) (type default)", "(width 0.5) (type dot) (color 0 200 0 1)");
    let mut items = vec!["(lib_symbols)".to_owned()];

    // Each is on a wire of its own, with a branch, so that there is a junction.
    let colored = "(font (size 1.27 1.27) (color 10 120 200 1))";
    let shown = [
        // By name.
        ("label \"PWR1\"", "", String::new()),
        ("global_label \"PWR1\" (shape input)", "", String::new()),
        ("hierarchical_label \"PWR2\" (shape input)", "", String::new()),
        ("label \"PA7\"", "", String::new()),
        ("label \"PA77\"", "", String::new()),
        // By a field, with another that has its color, and with what the class is called.
        ("label \"S1 ${NET_CLASS}\"", "Power", String::new()),
        ("global_label \"S2 ${NET_CLASS}\" (shape input)", "Fast", String::new()),
        ("label \"S3 ${NET_CLASS}\"", "Unlisted", String::new()),
        ("label \"S4 ${NET_CLASS}\"", "", String::new()),
        ("label \"S5\"", "${Which}", "(property \"Which\" \"Fast\" (at 30 Y 0) (hide yes))".into()),
        ("label \"PWR3 ${NET_CLASS}\"", "Fast", String::new()),
        ("label \"S6\"", "", "(property \"Net Class\" \"Power\" (at 30 Y 0) (hide yes))".into()),
        ("label \"S7\"", "", "FLAG Fast".into()),
        ("label \"S8\"", "", "FLAG Unlisted".into()),
        ("label \"S9\"", "Power", "FLAG Fast".into()),
        // There is no net to be in a class.
        ("", "", "FLAG Power".into()),
    ];
    for (index, (label, own_class, more)) in (0..).zip(shown) {
        let y = 20 + 14 * index;
        items.push(wire("wire", plain, [20, y, 40, y]));
        items.push(wire("wire", plain, [40, y, 60, y]));
        items.push(wire("wire", if index % 3 == 0 { own } else { plain }, [40, y, 40, y + 5]));
        items.push(format!("(junction (at 40 {y}) (diameter 0) (color 0 0 0 0) UUID)"));

        let own_class = match own_class {
            "" => String::new(),
            name => class(name, 50, y + 4),
        };
        let mut fields = format!("{own_class} {more}").replace('Y', &(y + 6).to_string());
        if let Some(name) = more.strip_prefix("FLAG ") {
            let note = format!("(property \"Note\" \"n\" (at 28 {} 0) (effects {colored}))", y + 4);
            items.push(flag(&format!("{} {note}", class(name, 28, y + 2)), 25, y));
            fields = own_class;
        }
        if !label.is_empty() {
            items.push(format!(
                "({label} (at 50 {y} 0) (effects {FONT} (justify left)) UUID {fields})"
            ));
        }
    }

    // Buses and what comes out of them.
    let buses = [("A[0..1]", ["A0", "A1"], true), ("E[0..1]", ["E0", "E1"], false)];
    let groups = [("{E0 PWR9}", ["E0", "PWR9"], false), ("G{SDA SCL}", ["G.SDA", "G.SCL"], true)];
    for (index, (name, members, has_flag)) in (0..).zip(buses.into_iter().chain(groups)) {
        let y = 20 + 40 * index;
        items.push(wire("bus", plain, [120, y, 120, y + 30]));
        items.push(format!(
            "(label \"{name}\" (at 120 {y} 0) (effects {FONT} (justify left)) UUID)"
        ));
        for (y, member) in [y + 10, y + 20].into_iter().zip(members) {
            items.push(
                format!(
                    "(bus_entry (at 120 {y}) (size 2.54 2.54) (stroke {plain}) UUID)
                    (wire (pts (xy 122.54 {y}.54) (xy 140 {y}.54)) (stroke {plain}) UUID)
                    (label \"{member}\" (at 130 {y}.54 0) (effects {FONT} (justify left)) UUID)"
                )
                .replace(&format!("{y}.54"), &format!("{}.54", y + 2)),
            );
        }
        if has_flag {
            items.push(flag(&class("Power", 100, y + 8), 120, y + 5));
        }
    }

    // A rule area, with wires that go into it, past it, and through it, and one with a point there.
    items.push(
        "(rule_area (polyline
            (pts (xy 200 20) (xy 260 20) (xy 260 50) (xy 230 50) (xy 230 80) (xy 200 80) (xy 200 20))
            (stroke (width 0) (type dash)) (fill (type none)) UUID))"
        .to_owned(),
    );
    items.push(flag(&class("Fast", 212, 12), 210, 20));
    for (index, line) in
        (0..).zip([[190, 30, 210, 30], [235, 60, 270, 60], [190, 70, 270, 70], [260, 45, 270, 45]])
    {
        items.push(wire("wire", plain, line));
        items.push(format!(
            "(label \"R{index} ${{NET_CLASS}}\" (at {} {} 0) (effects {FONT} (justify left)) UUID)",
            line[2], line[3]
        ));
    }

    compare_project("net-classes", project, &items, &["(lib_symbols)".to_owned()]);
}

/// Which nets KiCad takes a pattern to be for, where that is not obvious.
#[test]
fn net_class_patterns_match() {
    // Each pattern has a class with a color of its own.
    let patterns: [(&str, &[&str]); 27] = [
        // The end is not an anchor, but KiCad does not add another.
        (r"/NET\\$", &["NET$", "NET$extra", "NET"]),
        // This is a group bus with the member `2`.
        (r"^/CLK\\d{2}$", &["CLK12", "CLK1"]),
        (r"/C[L]K\\d{2}", &["CLK34", "CLK3"]),
        (r"/[P]\\p{L}", &["Pb", "PB", "P1"]),
        (r"/[R]\\x{3}", &["Rxxx", "Rx"]),
        (r"/[S]\\x41\\u0042", &["SAB", "Sx"]),
        (r"/T[\\x{4}]", &["Tx", "T{", "T4", "T-"]),
        (r"/U\\w[1]\\d", &["Ua11", "Ué11", "Ua1٣"]),
        (r"/V[a-\\d]", &["Va", "V5"]),
        ("/W[[:digit:]-z]", &["W5", "Wz"]),
        (r"/X[\\d-]", &["X5", "X-"]),
        ("/D[--A]", &["D-", "D0", "DA", "DB", "D+"]),
        ("/E[+--]", &["E+", "E,", "E-", "E."]),
        ("/F[a-c-e]", &["Fb", "F-", "Fd", "Fe"]),
        (r"/H[\\d-z]", &["H5", "H-", "Hz", "Hy"]),
        ("/J[a-]", &["Ja", "J-", "Jb"]),
        ("/K[]-_]", &["K]", "K^", "K-"]),
        (r"/L[1]\\QA+B\\E.*", &["L1A+B7", "L1AAB"]),
        (r"/M[1]\\QA+B", &["M1A+B$", "M1A+B"]),
        (r"/N[1\\Q]-_\\E]", &["N]", "N-", "N^", "N1"]),
        (r"/O[1]\\b.*", &["O1é", "O1a"]),
        (r"/Y[1]\\B.*", &["Y1é", "Y1a"]),
        (r"/Z[1]\\h[A]", &["Z1 A", "Z1\u{A0}A", "Z1hA"]),
        (r"/a[1]\\H\\V[A]", &["a1 bA", "a1hvA"]),
        (r"/b[1\\h]\\N", &["b a", "b1a", "b1"]),
        (r"^\\G/c[1]\\R*\\Z", &["c1", "c1a"]),
        // Only the bus, not its members.
        ("/Q*]", &["Q0", "Q1"]),
    ];
    let mut classes = String::new();
    let mut assigned = String::new();
    for (index, (pattern, _)) in patterns.iter().enumerate() {
        classes += &format!(
            r#", {{ "name": "C{index}", "priority": {index}, "wire_width": {},
                "schematic_color": "rgb({}, 0, 200)" }}"#,
            10 + index,
            10 * index
        );
        let comma = if index == 0 { "" } else { "," };
        assigned += &format!(r#"{comma} {{ "pattern": "{pattern}", "netclass": "C{index}" }}"#);
    }
    // Without a priority, the default class comes first when a net is explicitly in it.
    let project = format!(
        r#"{{ "net_settings": {{
            "meta": {{ "version": 5 }},
            "classes": [
                {{ "name": "Default", "wire_width": 8, "bus_width": 14 }},
                {{ "name": "Power", "priority": 0, "wire_width": 40 }} {classes}
            ],
            "netclass_patterns": [{assigned}]
        }} }}"#
    );

    let mut items = vec!["(lib_symbols)".to_owned()];
    let mut place = 0;
    let mut add = |kind: &str, name: &str, fields: &str| {
        let (x, y) = (20 + 70 * (place / 25), 20 + 10 * (place % 25));
        place += 1;
        items.push(format!(
            "({kind} (pts (xy {x} {y}) (xy {} {y})) (stroke (width 0) (type default)) UUID)
            (label \"{name}\" (at {x} {y} 0) (effects {FONT} (justify left)) UUID {fields})",
            x + 30
        ));
    };
    for name in patterns.iter().flat_map(|(_, names)| *names) {
        add("wire", name, "");
    }
    add("bus", "Q[0..1]", "");
    let class = |name: &str| {
        format!("(property \"Netclass\" \"{name}\" (at 0 0 0) (effects {FONT} (hide yes)))")
    };
    add("wire", "BOTH", &class("Default"));
    add("wire", "BOTH", &class("Power"));
    add("wire", "ONE", &class("Power"));

    compare_project("net-class-patterns", &project, &items, &["(lib_symbols)".to_owned()]);
}

#[test]
fn label_variables_match() {
    // The last field is escaped, so that it shows the variable itself.
    let fields = [("Page", "p${#}"), ("Again", "${Page}${Page}"), ("Escaped", r"\\${#}")];
    let texts =
        ["${Page}", "${Again}", "${Escaped}", "x${OP}", "${OP:out}", "${OP:1}", "${OP.2mV}"];
    let mut items = vec!["(lib_symbols)".to_owned()];
    for (index, text) in texts.into_iter().enumerate() {
        let y = 30 + 20 * index;
        let fields: String = fields
            .into_iter()
            .enumerate()
            .map(|(index, (name, value))| {
                let y = y + 3 * index + 3;
                format!("(property \"{name}\" \"{value}\" (at 30 {y} 0) (effects {FONT}))")
            })
            .collect();
        for (kind, x) in [("label", 30), ("global_label (shape input)", 90)] {
            let (kind, shape) = kind.split_once(' ').unwrap_or((kind, ""));
            let fields = fields.replace("(at 30", &format!("(at {x}"));
            items.push(format!(
                "({kind} \"{text}\" {shape} (at {x} {y} 0) (effects {FONT} (justify left)) UUID {fields})"
            ));
        }
    }
    compare_items("label-variables", "", &items);
}

#[test]
fn net_variables_match() {
    let pin = |number: u32, name: &str, y: f64| {
        format!(
            "(pin passive line (at 0 {y} 0) (length 2.54) (name \"{name}\" (effects {FONT}))
                (number \"{number}\" (effects {FONT})))"
        )
    };
    let properties = format!(
        "(property \"Reference\" \"U\" (at 0 0 0) (effects {FONT}))
            (property \"Value\" \"U\" (at 0 0 0) (effects {FONT}))"
    );
    let library = format!(
        "(lib_symbols
            (symbol \"L:U\" {properties}
                (symbol \"U_1_1\" {} {}
                    (text \"T ${{NET_NAME(1)}} ${{SHORT_NET_NAME(2)}} ${{OP}}\" (at 0 10 0)
                        (effects {FONT})))
                (symbol \"U_2_1\" {} {}))
            (symbol \"L:R\" {properties} (symbol \"R_1_1\" {} {})))",
        pin(1, "A", 0.0),
        pin(2, "B/C", 2.54),
        pin(3, "X", 0.0),
        pin(4, "Y", 2.54),
        pin(1, "A", 0.0),
        pin(2, "B", 2.54),
    );
    let variables = [
        "NET_NAME(1)",
        "SHORT_NET_NAME(1)",
        "NET_CLASS(1)",
        "NET_NAME(2)",
        "SHORT_NET_NAME(2)",
        "NET_NAME(3)",
        "SHORT_NET_NAME(3)",
        "NET_CLASS(3)",
        "NET_NAME(9)",
        "OP",
        "OP:1",
        "OP:2",
        "OP:9",
        "OP:a",
        "OP:power",
        "OP.2mV",
        "U1:NET_NAME(1)",
        "U1:SHORT_NET_NAME(3)",
        "U1:OP",
        "U7:NET_NAME(2)",
        "R1:OP:1",
    ];
    let root = "/00000000-1111-4222-8333-444444444444";
    let sheet = "00000000-0000-4000-9000-000000000001";
    let symbol = |name: &str, reference: &str, unit: u32, x: i32, y: i32, path: &str| {
        let fields: String = variables
            .iter()
            .enumerate()
            .map(|(index, variable)| {
                let y = y + 3 * index as i32;
                format!(
                    "(property \"F{index}\" \"f ${{{variable}}}\" (at {} {y} 0) (effects {FONT}))",
                    x + 20
                )
            })
            .collect();
        format!(
            "(symbol (lib_id \"L:{name}\") (at {x} {y} 0) (unit {unit}) (in_bom yes)
                (on_board yes) (dnp no) UUID
                (property \"Reference\" \"{reference}\" (at {x} {} 0) (effects {FONT}))
                (property \"Value\" \"10k\" (at {x} {} 0) (effects {FONT})) {fields}
                (instances (project \"net-variables\"
                    (path \"{path}\" (reference \"{reference}\") (unit {unit})))))",
            y - 10,
            y - 13
        )
    };
    let label = |kind: &str, text: &str, x: i32, y: i32| {
        let shape = if kind == "label" { "" } else { "(shape input)" };
        format!(
            "({kind} \"{text}\" {shape} (at {x} {y} 0) (effects {FONT} (justify left)) UUID
                (property \"Net\" \"${{NET_NAME}} ${{SHORT_NET_NAME}} ${{NET_CLASS}} ${{OP}}\"
                    (at {x} {} 0) (effects {FONT})))",
            y + 3
        )
    };

    let items = [
        library.clone(),
        symbol("U", "U1", 1, 30, 30, root),
        label("label", "A/B", 30, 30),
        symbol("U", "U1", 2, 120, 30, root),
        label("label", "/x/y", 120, 30),
        symbol("R", "R1", 1, 210, 30, root),
        label("global_label", "G/H~{Q}", 210, 30),
        symbol("U", "U2", 1, 30, 120, root),
        symbol("U", "U7", 2, 210, 120, root),
        label("global_label", "GND", 210, 120),
        // These show the net that they name without what they show.
        label("label", "n${NET_NAME}", 30, 220),
        label("global_label", "a/b${SHORT_NET_NAME}", 90, 220),
        label("label", "${U1:NET_NAME(1)}x", 150, 220),
        format!(
            "(sheet (at 120 120) (size 20 20) (stroke (width 0) (type solid))
                (fill (color 0 0 0 0)) (uuid \"{sheet}\")
                (property \"Sheetname\" \"sub/one\" (at 120 119 0) (effects {FONT}))
                (property \"Sheetfile\" \"child.kicad_sch\" (at 120 142 0) (effects {FONT}))
                (property \"Net\" \"${{U1:NET_NAME(1)}}\" (at 120 146 0) (effects {FONT}))
                (pin \"P\" input (at 120 125 180) UUID (effects {FONT}))
                (instances (project \"net-variables\" (path \"{root}\" (page \"2\")))))"
        ),
        label("label", "TOP", 120, 125),
    ];
    let path = format!("{root}/{sheet}");
    let child_items = [
        library,
        label("hierarchical_label", "P", 30, 30),
        symbol("U", "U3", 1, 30, 30, &path),
        label("label", "LOC", 120, 30),
        symbol("U", "U4", 1, 120, 30, &path),
        // Islands with the same name on a sheet are one net there.
        label("label", "LOC", 210, 30),
        label("global_label", "WIDE", 210, 30),
        symbol("R", "R4", 1, 210, 30, &path),
    ];
    compare_sheets("net-variables", "", &items, &child_items);
}

#[test]
fn wires_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    let styles = ["default", "solid", "dash", "dot", "dash_dot", "dash_dot_dot"];
    for (index, style) in styles.into_iter().enumerate() {
        let y = 30 + 10 * index;
        for (kind, x, width, color) in [
            ("wire", 20, "0", ""),
            ("bus", 60, "0", ""),
            ("polyline", 100, "0", ""),
            ("wire", 140, "0.5", "(color 200 10 10 1)"),
            ("bus", 180, "0.3", "(color 200 10 10 0.5)"),
            ("polyline", 220, "0.4", "(color 10 200 10 1)"),
        ] {
            items.push(format!(
                "({kind} (pts (xy {x} {y}) (xy {} {}))
                    (stroke (width {width}) (type {style}) {color}) UUID)",
                x + 30,
                y + index % 2 * 5
            ));
        }
        items.push(format!(
            "(bus_entry (at 270 {y}) (size 2.54 -2.54)
                (stroke (width {}) (type {style})) UUID)",
            index % 2
        ));
    }
    for (x, diameter, color) in [(20, "0", "0 0 0 0"), (30, "2", "1 2 3 1"), (40, "0.1", "0 0 0 0")]
    {
        items.push(format!("(junction (at {x} 200) (diameter {diameter}) (color {color}) UUID)"));
        items.push(format!("(no_connect (at {x} 215) UUID)"));

        // KiCad removes junctions that connect nothing.
        for (end_x, end_y) in [(x - 4, 200), (x + 4, 200), (x, 195), (x, 205)] {
            items.push(format!(
                "(wire (pts (xy {x} 200) (xy {end_x} {end_y}))
                    (stroke (width 0) (type default)) UUID)"
            ));
        }
    }
    for (name, settings) in [
        ("wires", r#""junction_size_choice": 5, "default_line_thickness": 10"#),
        ("wires-small", r#""junction_size_choice": 1, "dashed_lines_dash_length_ratio": 6"#),
    ] {
        compare_items(name, settings, &items);
    }
}

#[test]
fn text_matches() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    let justify = ["", "(justify left top)", "(justify right bottom)", "(justify left)"];
    for (index, justify) in justify.into_iter().enumerate() {
        for (column, angle) in [0, 90, 180, 270].into_iter().enumerate() {
            let (x, y) = (30 + 80 * column, 30 + 60 * index);
            let effects = format!("(effects (font (size 1.5 1.27) (color 1 2 200 1)) {justify})");
            items
                .push(format!("(text \"Two\\nlines ${{#}}\" (at {x} {y} {angle}) {effects} UUID)"));
            items.push(format!(
                "(text_box \"Words that are wrapped ${{FILENAME}}\" (at {} {y} {angle})
                    (size 20 16) (margins 1 0.5 0.7 2)
                    (stroke (width {}) (type dash)) (fill (type color) (color 200 220 1 0.5))
                    {effects} UUID)",
                x + 20,
                ["0", "0.3", "-0.0001", "0.01"][index],
            ));
        }
    }
    compare_items("text", "", &items);
}

#[test]
fn tables_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    // KiCad does not set the width of borders in files, so they have the same as other lines here.
    for (index, (angle, options)) in [
        (0, ("yes", "yes", "yes", "yes")),
        (0, ("yes", "no", "yes", "no")),
        (0, ("no", "yes", "no", "yes")),
        (90, ("yes", "yes", "yes", "yes")),
        (90, ("no", "no", "no", "yes")),
    ]
    .into_iter()
    .enumerate()
    {
        let (left, top) = (30 + index as i32 % 3 * 90, 30 + index as i32 / 3 * 110);
        // The first cell covers two columns, and the last of the second row two rows.
        let spans = ["2 1", "0 0", "1 1", "1 1", "1 1", "1 2", "1 1", "1 1", "0 0"];
        let cells: String = (0..9)
            .map(|cell| {
                let (column, row) = (cell % 3, cell / 3);
                let (x, y) = if angle == 0 {
                    (left + column * 20, top + row * 10)
                } else {
                    (left + row * 10, top + 60 - column * 20)
                };
                let (width, height) = match spans[cell as usize] {
                    "2 1" => (40, 10),
                    "1 2" => (20, 20),
                    _ => (20, 10),
                };
                let size = if angle == 0 { (width, height) } else { (height, -width) };
                format!(
                    "(table_cell \"cell {cell}\" (at {x} {y} {angle}) (size {} {})
                        (margins 1 1 1 1) (span {}) (fill (type none))
                        (effects {FONT} (justify left top)) UUID)",
                    size.0, size.1, spans[cell as usize]
                )
            })
            .collect();
        let (external, header, rows, columns) = options;
        items.push(format!(
            "(table (column_count 3)
                (border (external {external}) (header {header})
                    (stroke (width 0) (type dash) (color 10 20 30 1)))
                (separators (rows {rows}) (cols {columns}) (stroke (width 0) (type solid)))
                (column_widths 20 20 20) (row_heights 10 10 10) UUID (cells {cells}))"
        ));
    }
    compare_items("tables", "", &items);
}

#[test]
fn line_endings_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    let styles = ["arrow", "circle", "square", "arrow_open"];
    for (row, style) in styles.into_iter().enumerate() {
        for (column, (width, own)) in
            [("0", ""), ("0.05", ""), ("0.5", ""), ("0", "0.05"), ("0.5", "0.05"), ("0", "0.4")]
                .into_iter()
                .enumerate()
        {
            let (x, y) = (20 + 60 * column, 30 + 40 * row);
            let own = match own {
                "" => String::new(),
                own => format!("(length 3) (width 2) (stroke (width {own}) (type solid))"),
            };
            let ends = format!("(start_shape {style} {own}) (end_shape {style} {own})");
            let stroke = format!("(stroke (width {width}) (type solid))");
            items.push(format!(
                "(polyline (pts (xy {x} {y}) (xy {} {})) {stroke} {ends} UUID)",
                x + 30,
                y + 7
            ));
            items.push(format!(
                "(arc (start {x} {}) (mid {} {}) (end {} {}) {stroke} {ends} (fill (type none))
                    UUID)",
                y + 15,
                x + 15,
                y + 22,
                x + 30,
                y + 15
            ));
        }
    }
    compare_items("line-endings", "", &items);
}

/// Text boxes in symbols that are turned and mirrored.
#[test]
fn text_boxes_in_symbols_match() {
    let boxes: String = [(0, "left top"), (90, "right"), (0, "right bottom"), (90, "left top")]
        .into_iter()
        .enumerate()
        .map(|(index, (angle, justify))| {
            format!(
                "(text_box \"Some words to wrap\" (at {} -4 {angle}) (size 9 7)
                    (margins 1 0.5 0.7 1.5) (stroke (width 0.2) (type solid)) (fill (type none))
                    (effects {FONT} (justify {justify})))",
                index as i32 * 10 - 20
            )
        })
        .collect();
    let mut items = vec![format!(
        "(lib_symbols (symbol \"Test:B\"
            (property \"Reference\" \"B\" (at 0 0 0) (effects {FONT}))
            (property \"Value\" \"B\" (at 0 0 0) (effects {FONT}))
            (symbol \"B_1_1\" {boxes})))"
    )];
    for (row, mirror) in ["", "(mirror x)", "(mirror y)"].into_iter().enumerate() {
        for (column, angle) in [0, 90, 180, 270].into_iter().enumerate() {
            let (x, y) = (40 + 70 * column, 40 + 60 * row);
            items.push(format!(
                "(symbol (lib_id \"Test:B\") (at {x} {y} {angle}) {mirror} (unit 1) (in_bom yes)
                    (on_board yes) (dnp no) UUID
                    (property \"Reference\" \"B1\" (at {x} {y} 0) (hide yes) (effects {FONT}))
                    (property \"Value\" \"B\" (at {x} {y} 0) (hide yes) (effects {FONT})))"
            ));
        }
    }
    compare_items("symbol-text-boxes", "", &items);
}

#[test]
fn sheets_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    for (index, (dnp, stroke, fill)) in [
        ("no", "(width 0) (type solid)", "0 0 0 0"),
        ("yes", "(width 0) (type solid)", "0 0 0 0"),
        ("no", "(width 0.5) (type solid) (color 1 200 3 1)", "250 240 200 0.5"),
    ]
    .into_iter()
    .enumerate()
    {
        let (x, y) = (50 + 110 * index, 50);
        let pins: String = [
            ("input", x, y + 5, 180, "left"),
            ("output", x, y + 10, 180, "left"),
            ("bidirectional", x + 40, y + 5, 0, "right"),
            ("tri_state", x + 40, y + 10, 0, "right"),
            ("passive", x + 5, y, 90, "right"),
            ("input", x + 15, y + 30, 270, "left"),
        ]
        .into_iter()
        .enumerate()
        .map(|(pin, (shape, x, y, angle, justify))| {
            format!(
                "(pin \"P{pin}\" {shape} (at {x} {y} {angle})
                    (effects {FONT} (justify {justify})) UUID)"
            )
        })
        .collect();
        let field = |name: &str, value: &str, y: usize| {
            format!(
                "(property \"{name}\" \"{value}\" (at {x} {y} 0)
                    (effects {FONT} (justify left bottom)))"
            )
        };
        items.push(format!(
            "(sheet (at {x} {y}) (size 40 30) (exclude_from_sim no) (in_bom yes) (on_board yes)
                (dnp {dnp}) (stroke {stroke}) (fill (color {fill})) UUID {} {} {} {pins}
                (instances (project \"sheets\"
                    (path \"/00000000-1111-4222-8333-444444444444\" (page \"{}\")))))",
            field("Sheetname", &format!("Child {index}"), y - 1),
            field("Sheetfile", "child.kicad_sch", y + 34),
            field("Note", "${SHEETNAME} on ${#}", y + 38),
            index + 2,
        ));
    }
    compare_items("sheets", "", &items);
}

/// Definitions of a resistor, and of a power symbol that is only for its own sheet.
/// Text with variables is unescaped twice, as KiCad does. Without them, only its plots do that, so
/// that is not here.
const DEFINITIONS: &str = r##"(lib_symbols
    (symbol "Test:R" (pin_numbers (hide yes)) (pin_names (offset 0)) (exclude_from_sim no)
        (in_bom yes) (on_board yes)
        (property "Reference" "R" (at 2 0 0) (effects (font (size 1.27 1.27))))
        (property "Value" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
        (symbol "R_0_1"
            (rectangle (start -1 -2.5) (end 1.5 2.5) (stroke (width 0.254) (type default))
                (fill (type background)))
            (text "{brace}slash} ${REFERENCE}" (at 0 0 0) (effects (font (size 1 1)))))
        (symbol "R_1_1"
            (pin passive line (at 0 3.81 270) (length 1.27)
                (name "A" (effects (font (size 1.27 1.27))))
                (number "1" (effects (font (size 1.27 1.27))))
                (alternate "ALT" input inverted))
            (pin passive line (at 0 -3.81 90) (length 1.27)
                (name "B" (effects (font (size 1.27 1.27))))
                (number "2" (effects (font (size 1.27 1.27)))))))
    (symbol "Test:V" (power local) (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes)
        (on_board yes)
        (property "Reference" "#PWR" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
        (property "Value" "V" (at 0 3 0) (effects (font (size 1.27 1.27))))
        (symbol "V_0_1"
            (polyline (pts (xy 0 0) (xy 0 2)) (stroke (width 0) (type default))
                (fill (type none))))
        (symbol "V_1_1"
            (pin power_in line (at 0 0 90) (length 0)
                (name "" (effects (font (size 1.27 1.27))))
                (number "1" (effects (font (size 1.27 1.27))))))))"##;

#[test]
fn symbols_match() {
    let mut items = vec![DEFINITIONS.to_owned()];
    let mut index = 0;
    for name in ["R", "V"] {
        for mirror in ["", "(mirror x)", "(mirror y)"] {
            for angle in [0, 90, 180, 270] {
                let (x, y) = (30 + index % 8 * 40, 30 + index / 8 * 40);
                let reference =
                    if name == "R" { format!("R{index}") } else { format!("#V{index}") };
                let hide = if name == "R" { "" } else { "(hide yes)" };
                let (dnp, field_angle) = (index % 2 == 1, index / 2 % 2 * 90);
                let alternate =
                    if index % 3 == 0 && name == "R" { "(alternate \"ALT\")" } else { "" };
                let second = if name == "R" { "(pin \"2\" UUID)" } else { "" };
                items.push(format!(
                    "(symbol (lib_id \"Test:{name}\") (at {x} {y} {angle}) {mirror} (unit 1)
                        (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp {}) UUID
                        (property \"Reference\" \"{reference}\" (at {} {y} {field_angle})
                            {hide} (effects {FONT} (justify left)))
                        (property \"Value\" \"4k7\" (at {} {} {field_angle})
                            (effects {FONT} (justify right top)))
                        (property \"Note\" \"of ${{VALUE}}\" (at {x} {} 0) (show_name)
                            (effects (font (size 0.4 0.6) (bold yes)) ))
                        (pin \"1\" UUID {alternate}) {second}
                        (instances (project \"symbols\"
                            (path \"/00000000-1111-4222-8333-444444444444\"
                                (reference \"{reference}\") (unit 1)))))",
                    if dnp { "yes" } else { "no" },
                    x + 4,
                    x - 4,
                    y + 2,
                    y + 10,
                ));
                index += 1;
            }
        }
    }
    compare_items("symbols", "", &items);
    compare_items("symbols-unmarked", r#""show_dnp_markers": false"#, &items);
}

/// A red image, 6 by 3 pixels.
const IMAGE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAYAAAADCAIAAAA/Y+msAAAAEUlEQVR4nGM4oaGBhhiIEgIAPK8TscqeO6sAAAAASUVORK5CYII=";

#[test]
fn shapes_match() {
    let mut items = vec!["(lib_symbols)".to_owned()];
    let fills =
        ["(type none)", "(type outline)", "(type background)", "(type color) (color 9 99 200 1)"];
    for (index, fill) in fills.into_iter().enumerate() {
        let y = 30 + 40 * index;
        let look = format!(
            "(stroke (width {}) (type {})) (fill {fill}) UUID",
            ["0", "0.3"][index % 2],
            ["default", "dash_dot"][index % 2]
        );
        items.push(format!("(rectangle (start 20 {y}) (end 40 {}) {look})", y + 15));
        items.push(format!("(circle (center 60 {y}) (radius 8) {look})"));
        items.push(format!("(arc (start 80 {y}) (mid 90 {}) (end 100 {y}) {look})", y + 8));
        items.push(format!("(polyline (pts (xy 120 {y}) (xy 140 {y}) (xy 130 {})) {look})", y + 9));

        // KiCad's files do not show rule areas filled in the color of their outline.
        if index == 1 {
            continue;
        }
        items.push(format!(
            "(rule_area (polyline (pts (xy 160 {y}) (xy 180 {y}) (xy 170 {})) {look}))",
            y + 9
        ));
    }
    for (index, look) in
        ["(scale 1)", "(scale 3.5) (opacity 0.5)", "(scale 2) (rotate 90)"].into_iter().enumerate()
    {
        items.push(format!("(image (at {} 220) {look} UUID (data \"{IMAGE}\"))", 50 + index * 60));
    }
    compare_items("shapes", "", &items);
}
