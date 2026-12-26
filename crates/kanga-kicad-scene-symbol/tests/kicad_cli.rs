//! Compares drawings with the ones KiCad 11's `kicad-cli sym export svg` makes.
//!
//! The program is found through `KICAD_CLI`, or where KiCad's installer for macOS puts it. The
//! libraries that come with KiCad are found through `KICAD_SYMBOL_DIR`, or next to the program. The
//! tests skip themselves where these are not available.

use {
    kanga_kicad_common::{Fill, FillType, SCHEMATIC_VERSION, SchCoord},
    kanga_kicad_scene_compare::{LayerLook, scene_drawing, svg_drawing},
    kanga_kicad_scene_symbol::{DrawOptions, SymbolLayer, symbol_scene},
    kanga_kicad_symbol::{BodyStyles, DrawItem, Symbol, SymbolLib},
    std::{
        env, fs,
        path::{Path, PathBuf},
        process::Command,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    },
};

const DEFAULT_CLI: &str = "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli";

fn kicad_cli() -> Option<PathBuf> {
    let cli = env::var_os("KICAD_CLI").map_or_else(|| DEFAULT_CLI.into(), PathBuf::from);
    if !cli.exists() {
        eprintln!("skipped: {} does not exist", cli.display());
        return None;
    }
    Some(cli)
}

/// The colors of KiCad's default theme for what is on each of our layers.
fn kicad_look(layer: u32) -> LayerLook {
    let layer = SymbolLayer::ALL[layer as usize];
    let color = match layer {
        SymbolLayer::Fill => "#FFFFC2",
        SymbolLayer::OutlineFill | SymbolLayer::Outline | SymbolLayer::Pin => "#840000",
        SymbolLayer::PinName | SymbolLayer::Reference | SymbolLayer::Value => "#006464",
        SymbolLayer::PinNumber => "#A90000",
        SymbolLayer::Field => "#840084",
    };
    LayerLook { color, is_hatching: layer == SymbolLayer::OutlineFill }
}

/// The name of the file KiCad exports a unit to.
fn file_name(name: &str, body_styles: &BodyStyles, unit: u32, body_style: u32) -> String {
    let name = name.replace(['*', '?', '\\', '/', ':', '"', '<', '>', '|'], " ");
    let suffix = match body_styles {
        BodyStyles::DeMorgan if body_style == 2 => "_demorgan".to_owned(),
        BodyStyles::Named(names) => format!("_{}", names[body_style as usize - 1].to_lowercase()),
        _ => String::new(),
    };
    format!("{name}_unit{unit}{suffix}.svg")
}

/// Whether a symbol has text that is known to be drawn differently: text variables, and characters
/// missing from our font.
fn is_unsupported(root: &Symbol, symbol: &Symbol) -> bool {
    let differs = |text: &str| {
        text.contains("${") || text.chars().any(|c| ('\u{4e00}'..='\u{9fef}').contains(&c))
    };
    let items = root.units.iter().flat_map(|unit| &unit.items);
    symbol.properties.iter().any(|property| !property.hidden && differs(&property.value))
        || items.into_iter().any(|item| match item {
            DrawItem::Text(text) => differs(&text.text),
            DrawItem::TextBox(text_box) => differs(&text_box.text),
            DrawItem::Pin(pin) => differs(&pin.name) || differs(&pin.number),
            _ => false,
        })
}

/// Changes what KiCad's SVG files show differently from its screen, which we follow.
fn draw_like_svg_files(symbol: &mut Symbol, options: &DrawOptions) {
    for item in symbol.units.iter_mut().flat_map(|unit| &mut unit.items) {
        match item {
            // These are hatched, but not filled.
            DrawItem::Bezier(bezier)
                if !matches!(
                    bezier.style.fill.fill_type,
                    FillType::Hatch | FillType::ReverseHatch | FillType::CrossHatch
                ) =>
            {
                bezier.style.fill = Fill::default();
            }

            // Those smaller than their line's width are meant to be drawn as dots of the same size,
            // but come out as larger circles.
            DrawItem::Circle(circle) if circle.style.fill.fill_type == FillType::None => {
                let width = match circle.style.stroke.width.iu() {
                    0 => options.lines.width.iu(),
                    width => width,
                };
                if 2 * circle.radius.iu() < width {
                    circle.radius = SchCoord(circle.radius.iu() + width / 2);
                }
            }
            _ => {}
        }
    }
}

/// Exports a library and compares every unit of it. Returns how many were compared, and what is
/// different.
fn compare(
    cli: &Path,
    path: &Path,
    arguments: &[&str],
    options: &DrawOptions,
) -> (usize, Vec<String>) {
    let lib = SymbolLib::parse(&fs::read_to_string(path).unwrap()).unwrap();
    let stem = path.file_stem().unwrap().to_str().unwrap();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("symbols-{stem}"));
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out).unwrap();

    let result = Command::new(cli)
        .args(["sym", "export", "svg", "-o"])
        .arg(&out)
        .args(arguments)
        .arg(path)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}: {result:?}", path.display());

    let (mut compared, mut differences) = (0, Vec::new());
    for symbol in &lib.symbols {
        let mut root = lib.root(symbol).unwrap().clone();
        if is_unsupported(&root, symbol) {
            continue;
        }
        draw_like_svg_files(&mut root, options);

        for unit in 1..=root.unit_count() {
            for body_style in 1..=root.body_styles.count() {
                let name = file_name(&symbol.name, &root.body_styles, unit, body_style);
                let svg = fs::read_to_string(out.join(&name))
                    .unwrap_or_else(|error| panic!("{stem}: {name}: {error}"));
                let scene = symbol_scene(&root, &symbol.properties, unit, body_style, options);
                let (theirs, ours) = (svg_drawing(&svg), scene_drawing(&scene, kicad_look));
                compared += 1;

                if let Some(difference) = theirs.difference(&ours) {
                    differences.push(format!("{stem}: {name}: {difference}"));
                }
            }
        }
    }

    fs::remove_dir_all(&out).unwrap();
    (compared, differences)
}

#[test]
fn kicad_libraries_match() {
    let Some(cli) = kicad_cli() else { return };
    let dir = env::var_os("KICAD_SYMBOL_DIR")
        .map_or_else(|| cli.with_file_name("../SharedSupport/symbols"), PathBuf::from);
    let Ok(entries) = fs::read_dir(&dir) else {
        eprintln!("skipped: {} does not exist", dir.display());
        return;
    };

    // The largest first, so that no thread is left with one at the end.
    let mut paths: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "kicad_sym"));
    paths.sort_by_key(|path| std::cmp::Reverse(fs::metadata(path).unwrap().len()));

    let (next, results) = (AtomicUsize::new(0), Mutex::new((0, Vec::new())));
    thread::scope(|scope| {
        for _ in 0..thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let (compared, differences) = compare(&cli, path, &[], &DrawOptions::default());
                    let mut results = results.lock().unwrap();
                    results.0 += compared;
                    results.1.extend(differences);
                }
            });
        }
    });

    let (compared, differences) = results.into_inner().unwrap();
    eprintln!("compared {compared} units in {} libraries", paths.len());
    let shown = differences.iter().take(40).map(String::as_str).collect::<Vec<_>>().join("\n");
    assert!(differences.is_empty(), "{} units differ:\n{shown}", differences.len());
}

/// Writes a library in which each of `bodies` is a symbol's content, and compares it.
fn compare_symbols(name: &str, bodies: &[String], arguments: &[&str], options: &DrawOptions) {
    let Some(cli) = kicad_cli() else { return };
    let symbols: String = bodies
        .iter()
        .enumerate()
        .map(|(index, body)| {
            format!("(symbol \"{index}\" {})", body.replace("NAME", &index.to_string()))
        })
        .collect();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.kicad_sym"));
    let source = format!(
        "(kicad_symbol_lib (version {SCHEMATIC_VERSION}) (generator \"kanga-ecad\") {symbols})"
    );
    fs::write(&path, source).unwrap();

    let (compared, differences) = compare(&cli, &path, arguments, options);
    assert!(compared >= bodies.len());
    let shown: Vec<String> = differences
        .iter()
        .map(|difference| {
            let index = difference.split([' ', '_']).nth(1).unwrap();
            format!("{difference}\n    {}", bodies[index.parse::<usize>().unwrap()])
        })
        .collect();
    assert!(shown.is_empty(), "{} symbols differ:\n{}", shown.len(), shown.join("\n"));
    fs::remove_file(&path).unwrap();
}

#[test]
fn shapes_match() {
    let shapes = [
        "(arc (start 0 5) (mid 3 1) (end 1 -4) STYLE)",
        "(arc (start 0 5) (mid -8 -2) (end 3 4) STYLE)",
        "(circle (center 1 2) (radius 3) STYLE)",
        "(rectangle (start 5 -2) (end -5 3) STYLE)",
        "(rectangle (start 5 -2) (end -5 3) (radius 0.2) STYLE)",
        "(polyline (pts (xy 0 0) (xy 5 1) (xy 3 6) (xy 0 0)) STYLE)",
        "(polyline (pts (xy 0 0) (xy 5 1) (xy 3 6)) STYLE)",
        "(polyline (pts (xy 0 0) (xy 6 0) (xy 6 6) (xy 3 2) (xy 0 6) (xy 0 0)) STYLE)",
        "(bezier (pts (xy 0 0) (xy 9 1) (xy -4 6) (xy 4 4.3)) STYLE)",
        "(ellipse (center 1 2) (major_radius 5) (minor_radius 2) (rotation_angle 30) STYLE)",
        "(ellipse_arc (center 1 2) (major_radius 5) (minor_radius 2) (rotation_angle 30)
            (start_angle 20) (end_angle 250) STYLE)",
    ];
    let red = "(color 200 10 20 1)";
    let strokes = [
        "(width 0) (type default)".to_owned(),
        "(width -0.0001) (type default)".to_owned(),
        format!("(width 0.3) (type solid) {red}"),
        format!("(width 0.1) (type dash) {red}"),
        "(width 0.2) (type dot)".to_owned(),
        "(width 0.2) (type dash_dot)".to_owned(),
        "(width 0.2) (type dash_dot_dot)".to_owned(),
    ];
    let fills = [
        "(type none)",
        "(type outline)",
        "(type background)",
        "(type color) (color 10 20 200 0.5)",
        "(type hatch)",
        "(type reverse_hatch) (color 10 20 200 0.5)",
    ];

    let mut bodies = Vec::new();
    for shape in shapes {
        for stroke in &strokes {
            for fill in fills {
                let style = format!("(stroke {stroke}) (fill {fill})");
                bodies.push(format!("(symbol \"NAME_0_1\" {})", shape.replace("STYLE", &style)));
            }
        }
    }
    // Around the most hatching lines a shape has.
    for width in [199, 200, 201, 202, 203] {
        bodies.push(format!(
            "(symbol \"NAME_0_1\" (rectangle (start 0 0) (end {width} 5)
                (stroke (width 0.1) (type default)) (fill (type hatch))))"
        ));
    }
    compare_symbols("shapes", &bodies, &[], &DrawOptions::default());
}

#[test]
fn line_endings_match() {
    let lines = [
        "(polyline (pts (xy 0 0) (xy 5 1)) STYLE)",
        "(polyline (pts (xy 0 0) (xy 5 1) (xy 3 6)) STYLE)",
        "(polyline (pts (xy 0 0) (xy 5 1) (xy 3 6) (xy 0 0)) STYLE)",
        "(polyline (pts (xy 0 0) (xy 0.3 0.06) (xy 3 6)) STYLE)",
        "(arc (start 0 5) (mid 3 1) (end 1 -4) STYLE)",
        "(arc (start 0 5) (mid -3 1) (end 1 -4) STYLE)",
        "(arc (start 0 0) (mid 2 0) (end 5 0) STYLE)",
        "(arc (start 0 0) (mid 5 0) (end 2 0) STYLE)",
        "(bezier (pts (xy 0 0) (xy 6 1) (xy -1 6) (xy 0 0)) STYLE)",
        "(bezier (pts (xy 0 0) (xy 9 1) (xy -4 6) (xy 4 4)) STYLE)",
        "(bezier (pts (xy 0 0) (xy 0 0) (xy -4 6) (xy 4 4)) STYLE)",
    ];
    let sizes = [
        "",
        "(length 1.5)",
        "(width 1.2)",
        "(length 1.5) (width 0.8)",
        "(length 1.5) (width 0.8) (stroke (width 0.2) (type solid))",
    ];

    let mut bodies = Vec::new();
    for line in lines {
        for start in ["none", "arrow", "circle", "square", "arrow_open"] {
            for end in ["none", "arrow", "arrow_open"] {
                for size in sizes {
                    let ending = |name: &str, style: &str| match style {
                        "none" => String::new(),
                        style => format!("({name} {style} {size})"),
                    };
                    let style = format!(
                        "(stroke (width 0.2) (type default)) {} {} (fill (type none))",
                        ending("start_shape", start),
                        ending("end_shape", end)
                    );
                    let line = line.replace("STYLE", &style);
                    bodies.push(format!("(symbol \"NAME_0_1\" {line})"));
                }
            }
        }
    }
    compare_symbols("line-endings", &bodies, &[], &DrawOptions::default());
}

const PIN_ANGLES: [i32; 4] = [0, 90, 180, 270];

/// How symbols say where the names of their pins are, and which texts of pins they show.
const PIN_TEXTS: [&str; 6] = [
    "",
    "(pin_names (offset 0))",
    "(pin_names (offset 1) (hide yes))",
    "(pin_names (offset 0) (hide yes))",
    "(pin_numbers (hide yes)) (pin_names (offset 0))",
    "(pin_numbers (hide yes)) (pin_names (hide yes))",
];

fn pin(
    kind: &str,
    angle: i32,
    length: f64,
    name: (&str, f64),
    number: (&str, f64),
    rest: &str,
) -> String {
    let size = |size: f64| format!("(effects (font (size {size} {size})))");
    let (name, name_size) = name;
    let (number, number_size) = number;
    format!(
        "(pin {kind} (at 1 2 {angle}) (length {length}) (name \"{name}\" {}) (number \"{number}\" {}) {rest})",
        size(name_size),
        size(number_size),
    )
}

#[test]
fn pins_match() {
    let shapes = [
        "line",
        "inverted",
        "clock",
        "inverted_clock",
        "input_low",
        "clock_low",
        "output_low",
        "edge_clock_high",
        "non_logic",
    ];
    let mut bodies = Vec::new();

    for angle in PIN_ANGLES {
        for shape in shapes {
            let pin =
                pin(&format!("input {shape}"), angle, 2.54, ("~{RST}", 1.27), ("12", 1.0), "");
            bodies.push(format!("(symbol \"NAME_1_1\" {pin})"));
        }
        for texts in PIN_TEXTS {
            for (name, number) in [
                (("EN", 1.27), ("12", 1.27)),
                (("", 1.27), ("12", 1.27)),
                (("EN", 0.0), ("12", 0.6)),
                (("EN{slash}A", 1.27), ("", 1.27)),
                (("EN", 2.0), ("12", 0.0)),
            ] {
                let pin = pin("no_connect line", angle, 3.0, name, number, "");
                bodies.push(format!("{texts} (symbol \"NAME_1_1\" {pin})"));
            }
        }
    }
    compare_symbols("pins", &bodies, &[], &DrawOptions::default());
}

#[test]
fn stacked_pins_match() {
    let mut bodies = Vec::new();

    for angle in PIN_ANGLES {
        for texts in PIN_TEXTS {
            for number in ["[1,2]", "[7,A5-A8,3]", "[1-3,5,8,10,12]", "[3-1]", "[12345678]"] {
                for display in ["all", "first", "first_and_icon", "first_and_count", "icon_only"] {
                    for (length, size, on_name) in [(2.54, 1.27, "no"), (7.0, 2.0, "yes")] {
                        let rest =
                            format!("(number_display {display}) (stack_icon_on_name {on_name})");
                        let name = ("EN", 1.27);
                        let pin = pin("input line", angle, length, name, (number, size), &rest);
                        bodies.push(format!("{texts} (symbol \"NAME_1_1\" {pin})"));
                    }
                }
            }
        }
    }
    compare_symbols("stacked-pins", &bodies, &[], &DrawOptions::default());
}

#[test]
fn text_matches() {
    let mut bodies = Vec::new();

    for justify in ["", "left", "right", "top", "bottom", "left top", "right bottom", "mirror"] {
        for font in ["(size 1.27 1.27)", "(size 2 1) (thickness 0.3) bold italic (color 1 2 3 1)"] {
            let effects = match justify {
                "" => format!("(effects (font {font}))"),
                justify => format!("(effects (font {font}) (justify {justify}))"),
            };

            for angle in [0, 90] {
                for text in ["One", "One\\nTwo\\n\\nFour x_{2}", "A{slash}B"] {
                    let (tenths, font) = (angle * 10, &effects);
                    bodies.push(format!(
                        "(symbol \"NAME_0_1\" (text \"{text}\" (at 1 2 {tenths}) {font}))"
                    ));
                    bodies.push(format!(
                        "(symbol \"NAME_0_1\" (text_box \"{text} and more to wrap\"
                            (at 1 2 {angle}) (size 12 -9) (margins 1 0.5 0.7 0.2)
                            (stroke (width 0) (type default)) (fill (type background)) {font}))"
                    ));
                }

                for show_name in ["no", "yes"] {
                    let fields: String = ["Reference", "Value", "Other"]
                        .iter()
                        .enumerate()
                        .map(|(index, name)| {
                            format!(
                                "(property \"{name}\" \"X{{slash}}{index}\" (at 1 {} {angle})
                                    (show_name {show_name}) {effects})",
                                5 * index
                            )
                        })
                        .collect();
                    bodies.push(format!("{fields} (symbol \"NAME_1_1\")"));
                }
            }
        }
    }
    compare_symbols("text", &bodies, &[], &DrawOptions::default());
}

/// A symbol with units, some of them named, body styles, and things that are not always shown.
const PARTS: &str = r#"(body_styles demorgan)
    (property "Reference" "U" (at 0 9 0) (effects (font (size 1.27 1.27))))
    (property "Value" "V" (at 0 -9 0) (hide yes) (effects (font (size 1.27 1.27))))
    (property private "Secret" "S" (at 0 -12 0) (effects (font (size 1.27 1.27))))
    (symbol "NAME_0_0" (circle (center 0 0) (radius 1) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "NAME_1_0" (circle (center 0 0) (radius 2) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "NAME_0_1" (circle (center 0 0) (radius 3) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "NAME_1_2" (circle (center 0 0) (radius 4) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "NAME_2_1" (unit_name "Two")
        (circle private (center 0 0) (radius 5) (stroke (width 0) (type default)) (fill (type none)))
        (text private "P" (at 0 0 0) (effects (font (size 1.27 1.27))))
        (pin input line (at 9 0 180) (length 2) (hide yes) (name "A" (effects (font (size 1 1)))) (number "1" (effects (font (size 1 1))))))
    (symbol "NAME_3_1")"#;

#[test]
fn parts_match() {
    let bodies = [PARTS.to_owned()];
    compare_symbols("parts", &bodies, &[], &DrawOptions::default());

    // KiCad has an option for hidden fields too, but it does nothing.
    let options = DrawOptions { hidden_pins: true, ..DrawOptions::default() };
    compare_symbols("parts-with-hidden", &bodies, &["--include-hidden-pins"], &options);
}
