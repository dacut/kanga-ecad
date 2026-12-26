//! Tests of scenes that do not need KiCad.

use {
    kanga_kicad_common::{SchCoord, Uuid},
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
    kanga_kicad_scene_schematic::{
        SchematicLayer, SheetOptions, SheetPart, SheetReferences, sheet_scene,
    },
    kanga_scene::{Bounds, Color, Geometry, ItemId, Paint, Point, Scene, Shape},
    std::collections::{BTreeMap, BTreeSet},
};

/// The UUID in these files that ends in a number.
fn uuid(number: u32) -> Uuid {
    let mut bytes = [0; 16];
    bytes[12..].copy_from_slice(&number.to_be_bytes());
    Uuid(bytes)
}

fn id(number: u32) -> ItemId {
    ItemId(uuid(number).0)
}

const ROOT: &str = r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "U1") (paper "A4")
    (lib_symbols
        (symbol "Test:R" (exclude_from_sim no) (in_bom yes) (on_board yes)
            (property "Reference" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Value" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (symbol "R_0_1"
                (rectangle (start -1 -2.54) (end 1 2.54)
                    (stroke (width 0.254) (type default)) (fill (type none))))
            (symbol "R_1_1"
                (pin passive line (at 0 3.81 270) (length 1.27)
                    (name "" (effects (font (size 1.27 1.27))))
                    (number "1" (effects (font (size 1.27 1.27)))))
                (pin passive line (at 0 -3.81 90) (length 1.27)
                    (name "" (effects (font (size 1.27 1.27))))
                    (number "2" (effects (font (size 1.27 1.27))))))))
    (junction (at 10 10) (diameter 0) (color 0 0 0 0) (uuid "U2"))
    (wire (pts (xy 0 10) (xy 20 10)) (stroke (width 0) (type default)) (uuid "U3"))
    (wire (pts (xy 10 0) (xy 10 20)) (stroke (width 0) (type default)) (uuid "U4"))
    (global_label "BUS${#}" (shape passive) (at 20 10 0)
        (effects (font (size 1.27 1.27)) (justify left)) (uuid "U5"))
    (symbol (lib_id "Test:R") (at 50 50 0) (unit 1) (exclude_from_sim no) (in_bom yes)
        (on_board yes) (dnp yes) (uuid "U6")
        (property "Reference" "R1" (at 55 50 0) (effects (font (size 1.27 1.27))))
        (property "Value" "1k" (at 55 53 0) (hide yes) (effects (font (size 1.27 1.27))))
        (pin "1" (uuid "U7")) (pin "2")
        (instances (project "test" (path "/U1" (reference "R1") (unit 1)))))
    (sheet (at 100 100) (size 20 10) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
        (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "U8")
        (property "Sheetname" "One" (at 100 99 0) (effects (font (size 1.27 1.27))))
        (property "Sheetfile" "child.kicad_sch" (at 100 112 0) (effects (font (size 1.27 1.27))))
        (pin "A" input (at 100 105 180) (effects (font (size 1.27 1.27)) (justify left))
            (uuid "U9"))
        (instances (project "test" (path "/U1" (page "2")))))
    (sheet_instances (path "/" (page "1"))))"#;

const CHILD: &str = r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "U10")
    (paper "A4") (lib_symbols)
    (text "Page ${#} of ${##}" (exclude_from_sim no) (at 10 10 0)
        (effects (font (size 1.27 1.27))) (uuid "U11"))
    (global_label "BUS1" (shape passive) (at 20 10 0)
        (effects (font (size 1.27 1.27)) (justify left)) (uuid "U12")))"#;

/// Draws a use of a sheet of the project above.
fn draw(sheet: usize, options: &SheetOptions) -> Scene {
    draw_files(ROOT, CHILD, sheet, options)
}

fn draw_files(root: &str, child: &str, sheet: usize, options: &SheetOptions) -> Scene {
    draw_variant(root, child, sheet, options, None)
}

fn draw_variant(
    root: &str,
    child: &str,
    sheet: usize,
    options: &SheetOptions,
    variant: Option<&str>,
) -> Scene {
    draw_project("{}", root, child, sheet, options, variant)
}

fn draw_project(
    project: &str,
    root: &str,
    child: &str,
    sheet: usize,
    options: &SheetOptions,
    variant: Option<&str>,
) -> Scene {
    let fill = |source: &str| {
        (1..=12).rev().fold(source.to_owned(), |text, number| {
            text.replace(&format!("U{number}"), &uuid(number).to_string())
        })
    };
    let (root, child) = (fill(root), fill(child));
    let files: MemoryFiles = [
        ("test.kicad_pro", project),
        ("test.kicad_sch", root.as_str()),
        ("child.kicad_sch", child.as_str()),
    ]
    .into_iter()
    .collect();
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    let mut design_options = DesignOptions::default();
    design_options.variant = variant.map(str::to_owned);
    let design = Design::new(&project, &design_options);
    sheet_scene(&design, &Connectivity::new(&design), sheet, options)
}

fn has(scene: &Scene, layer: SchematicLayer) -> bool {
    scene.items.iter().flat_map(|item| &item.shapes).any(|shape| shape.layer == layer as u32)
}

#[test]
fn items_and_parents() {
    let scene = draw(0, &SheetOptions::default());
    let items: Vec<_> = scene.items.iter().map(|item| (item.id, item.parent)).collect();

    let part = |part: SheetPart, parent: u32| (part.id(uuid(parent)), Some(id(parent)));
    let expected = [
        (id(2), None),
        (id(3), None),
        (id(4), None),
        (id(5), None),
        // The symbol, its pins, the cross over it, and its visible field.
        (id(6), None),
        (id(7), Some(id(6))),
        // This has no UUID in the file.
        (items[6].0, Some(id(6))),
        part(SheetPart::Cross, 6),
        part(SheetPart::Field(0), 6),
        (id(8), None),
        (id(9), Some(id(8))),
        part(SheetPart::Field(0), 8),
        part(SheetPart::Field(1), 8),
    ];
    assert_eq!(items, expected);
    let unique: BTreeSet<[u8; 16]> = items.iter().map(|(id, _)| id.0).collect();
    assert_eq!(unique.len(), items.len());
}

#[test]
fn part_ids() {
    let parent = uuid(6);
    let ids = [SheetPart::Field(0), SheetPart::Field(1), SheetPart::Cross].map(|p| p.id(parent));
    assert!(ids[0] != ids[1] && ids[0] != ids[2] && ids[1] != ids[2]);
    assert_ne!(ids[0], SheetPart::Field(0).id(uuid(8)));
    // These may be kept by others, so they must stay as they are.
    for ItemId(bytes) in ids {
        assert_eq!((bytes[6] >> 4, bytes[8] >> 6), (8, 2));
    }
}

#[test]
fn wires_and_junctions() {
    let scene = draw(0, &SheetOptions::default());
    let wire = &scene.items[1].shapes[0];
    assert_eq!(wire.layer, SchematicLayer::Wire as u32);
    assert_eq!(wire.stroke.as_ref().unwrap().width, 1524);
    let points = vec![Point { x: 0, y: 100_000 }, Point { x: 200_000, y: 100_000 }];
    assert_eq!(wire.geometry, Geometry::Polyline { points, closed: false });

    let center = Point { x: 100_000, y: 100_000 };
    let junction = &scene.items[0].shapes[0].geometry;
    assert_eq!(*junction, Geometry::Circle { center, radius: 4572 });

    let options = SheetOptions { junction_ratio: 0.0, ..SheetOptions::default() };
    assert!(!has(&draw(0, &options), SchematicLayer::Junction));
}

#[test]
fn net_classes() {
    let project = r#"{ "net_settings": {
        "classes": [
            { "name": "Default", "wire_width": 10, "schematic_color": "rgb(1, 2, 3)" },
            { "name": "Wide", "wire_width": 100, "line_style": 1,
              "schematic_color": "rgb(255, 0, 0)" }
        ],
        "netclass_patterns": [{ "pattern": "BUS?", "netclass": "Wide" }]
    } }"#;
    let options = SheetOptions::default();
    let root = ROOT.replace(
        "(sheet_instances",
        "(wire (pts (xy 0 90) (xy 9 90)) (uuid \"U11\")) (sheet_instances",
    );
    let scene = draw_project(project, &root, CHILD, 0, &options, None);
    let shapes = |number| {
        let item = scene.items.iter().find(|item| item.id == id(number)).unwrap();
        item.shapes.as_slice()
    };
    let red = Paint::Color(Color { r: 255, g: 0, b: 0, a: 255 });

    let wire = shapes(3)[0].stroke.as_ref().unwrap();
    assert_eq!((wire.width, wire.paint, wire.dashes.is_empty()), (25_400, red, false));
    // Without a net, a wire is in the default class, which has no color.
    let other = shapes(11)[0].stroke.as_ref().unwrap();
    assert_eq!((other.width, other.paint, other.dashes.is_empty()), (2540, Paint::Layer, true));

    // The junction is wider than the wire.
    assert_eq!(shapes(2)[0].fill, Some(red));
    assert!(matches!(shapes(2)[0].geometry, Geometry::Circle { radius: 21_590, .. }));

    // Only the text of a label has the color.
    let paints: Vec<Paint> =
        shapes(5).iter().filter_map(|shape| Some(shape.stroke.as_ref()?.paint)).collect();
    assert_eq!(paints, [red, Paint::Layer]);
}

#[test]
fn not_fitted() {
    let scene = draw(0, &SheetOptions::default());
    let faded: Vec<bool> = scene.items[4..=9].iter().map(|item| item.faded).collect();
    assert_eq!(faded, [true, true, true, false, true, false]);
    assert_eq!(scene.items[7].shapes[0].layer, SchematicLayer::NotFitted as u32);

    let options = SheetOptions { not_fitted_markers: false, ..SheetOptions::default() };
    assert!(!has(&draw(0, &options), SchematicLayer::NotFitted));
}

#[test]
fn optional_parts() {
    assert!(!has(&draw(0, &SheetOptions::default()), SchematicLayer::Value));
    let options = SheetOptions { hidden_fields: true, ..SheetOptions::default() };
    assert!(has(&draw(0, &options), SchematicLayer::Value));

    assert!(!has(&draw(0, &SheetOptions::default()), SchematicLayer::SheetReference));
    let references = Some(SheetReferences::default());
    let options = SheetOptions { sheet_references: references, ..SheetOptions::default() };
    assert!(has(&draw(0, &options), SchematicLayer::SheetReference));
}

/// References list the pages that labels with the same text are on, whatever the text is made of.
#[test]
fn sheet_references() {
    let width = |references: SheetReferences| {
        let sheet_references = Some(references);
        let scene = draw(0, &SheetOptions { sheet_references, ..SheetOptions::default() });
        let item = scene.items.iter().find(|item| item.parent == Some(id(5))).unwrap();
        item.shapes[0].bounds().unwrap().width()
    };
    let both = width(SheetReferences::default());
    let other = width(SheetReferences { own_page: false, ..SheetReferences::default() });
    assert!(both > other, "[1,2] is {both} wide, and [2] {other}");
}

#[test]
fn child_sheets() {
    let scene = draw(1, &SheetOptions::default());
    let ids: Vec<ItemId> = scene.items.iter().map(|item| item.id).collect();
    assert_eq!(ids, [id(11), id(12)]);
    assert!(draw(2, &SheetOptions::default()).items.is_empty());
}

#[test]
fn thinnest_lines() {
    let mut options = SheetOptions::default();
    options.lines.min_width = SchCoord(3000);
    let mark = "(no_connect (at 1 1) (uuid \"00000000-0000-0000-0000-0000000000aa\"))";
    let text = "(text \"T\" (at 0 0 0) (effects (font (size 1.27 1.27))))";
    let root = ROOT
        .replace("(junction ", &format!("{mark} (junction "))
        .replace("(symbol \"R_1_1\"", &format!("(symbol \"R_1_1\" {text}"));
    let scene = draw_files(&root, CHILD, 0, &options);

    let mut counts = BTreeMap::new();
    for shape in scene.items.iter().flat_map(|item| &item.shapes) {
        let layer = SchematicLayer::ALL[shape.layer as usize];
        // KiCad has no least width for the numbers of pins.
        if let Some(stroke) = &shape.stroke
            && layer != SchematicLayer::PinNumber
        {
            assert!(stroke.width >= 3000, "{layer:?}: {}", stroke.width);
            *counts.entry(shape.layer).or_insert(0) += 1;
        }
    }
    for layer in [
        SchematicLayer::NoConnect,
        SchematicLayer::Wire,
        SchematicLayer::Pin,
        SchematicLayer::SymbolOutline,
        SchematicLayer::Reference,
    ] {
        assert!(counts.contains_key(&(layer as u32)), "{layer:?}");
    }
}

/// A border whose width is negative is not shown, but lines inside of the table are.
#[test]
fn table_lines_without_width() {
    let cells: String = [(0, 0), (10, 0), (0, 5), (10, 5)]
        .map(|(x, y)| {
            format!(
                "(table_cell \"\" (at {x} {y} 0) (size 10 5) (margins 1 1 1 1) (span 1 1)
                    (fill (type none)) (effects (font (size 1.27 1.27))))"
            )
        })
        .concat();
    let lines = |width: &str| {
        let stroke = format!("(stroke (width {width}) (type solid))");
        let table = format!(
            "(table (column_count 2) (border (external yes) (header no) {stroke})
                (separators (rows yes) (cols yes) {stroke}) (column_widths 10 10)
                (row_heights 5 5) (uuid \"U12\") (cells {cells}))"
        );
        let root = ROOT.replace("(junction ", &format!("{table} (junction "));
        let scene = draw_files(&root, CHILD, 0, &SheetOptions::default());
        let table = scene.items.into_iter().find(|item| item.id == id(12)).unwrap();
        table.shapes.len()
    };
    assert_eq!([lines("0.1"), lines("-0.0001")], [8, 4]);
}

/// Everything can be told apart, and found in the nets, even if the file has no UUIDs for it.
#[test]
fn missing_uuids() {
    let table = r#"(table (column_count 2) (border (external yes) (header yes))
        (separators (rows yes) (cols yes)) (column_widths 10 10) (row_heights 5)
        (cells
            (table_cell "A" (at 0 0 0) (size 10 5) (margins 1 1 1 1) (span 1 1)
                (fill (type none)) (effects (font (size 1.27 1.27))))
            (table_cell "B" (at 10 0 0) (size 10 5) (margins 1 1 1 1) (span 1 1)
                (fill (type none)) (effects (font (size 1.27 1.27))))))"#;
    let pin = r#"(pin "B" input (at 100 107 180) (effects (font (size 1.27 1.27))))"#;
    let mut root = ROOT
        .replace("(junction ", &format!("{table} (junction "))
        .replace("(pin \"A\" input", &format!("{pin} (pin \"A\" input"));
    for number in [2, 3, 4, 5, 7, 9] {
        root = root.replace(&format!("(uuid \"U{number}\")"), "");
    }

    let scene = draw_files(&root, CHILD, 0, &SheetOptions::default());
    let ids: BTreeSet<[u8; 16]> = scene.items.iter().map(|item| item.id.0).collect();
    assert_eq!(ids.len(), scene.items.len());
    assert!(!ids.contains(&ItemId::NONE.0));
    // The table, its cells, and another pin of the sheet, besides what there was.
    assert_eq!(scene.items.len(), draw(0, &SheetOptions::default()).items.len() + 4);
    let again = draw_files(&root, CHILD, 0, &SheetOptions::default());
    assert_eq!(scene, again);
}

/// Labels that refer to themselves come to an end.
#[test]
fn labels_that_refer_to_themselves() {
    let sheet_references = Some(SheetReferences::default());
    let options = SheetOptions { sheet_references, ..SheetOptions::default() };
    for text in ["A${INTERSHEET_REFS}", "${Own}"] {
        let own = format!("(property \"Own\" \"{text}\" (at 0 0 0) (hide yes)) (uuid \"U5\")");
        let root = ROOT.replace("BUS${#}", text).replace("(uuid \"U5\")", &own);
        let scene = draw_files(&root, CHILD, 0, &options);
        assert!(scene.items.iter().any(|item| item.parent == Some(id(5))), "{text}");
    }
}

/// Bold text has another pen in outline fonts, also where the text is not drawn as the file has it.
#[test]
fn pens_of_outline_fonts() {
    let effects = |face: &str| {
        format!(
            "(effects (font {face} (size 1.27 1.27) (thickness 0.2) (bold yes)) (justify left))"
        )
    };
    let pens = |item: u32, layer: SchematicLayer, root: &str| {
        let sheet_references = Some(SheetReferences::default());
        let options = SheetOptions { sheet_references, ..SheetOptions::default() };
        let scene = draw_files(root, CHILD, 0, &options);
        let own = |found: &&kanga_scene::Item| {
            found.id == id(item) || found.parent.is_some_and(|parent| parent == id(item))
        };
        let shapes = scene.items.iter().filter(own).flat_map(|item| &item.shapes);
        let shapes = shapes.filter(|shape| shape.layer == layer as u32);
        let pens = shapes.filter_map(|shape| Some(shape.stroke.as_ref()?.width));
        pens.collect::<BTreeSet<u32>>()
    };

    // In a symbol, with and without variables.
    let in_symbol = |text: &str, face: &str| {
        let text = format!("(symbol \"R_1_1\" (text \"{text}\" (at 0 0 0) {})", effects(face));
        let root = ROOT.replace("(symbol \"R_1_1\"", &text);
        // The rectangle is on the same layer.
        let mut pens = pens(6, SchematicLayer::SymbolOutline, &root);
        pens.remove(&2540);
        pens
    };
    // Where a label also is, which is placed when it is drawn.
    let of_label = |face: &str| {
        let field = format!(
            "(property \"Intersheetrefs\" \"${{INTERSHEET_REFS}}\" (at 0 0 0) {}) (uuid \"U5\")",
            effects(face),
        );
        let root = ROOT.replace("(uuid \"U5\")", &field);
        pens(5, SchematicLayer::SheetReference, &root)
    };

    for (face, pen) in [("", 3175), ("(face \"KiCad Font\")", 3175), ("(face \"Arial\")", 2000)] {
        assert_eq!(in_symbol("1k", face), [pen].into(), "{face}");
        assert_eq!(in_symbol("${VALUE}", face), [pen].into(), "{face}");
        assert_eq!(of_label(face), [pen].into(), "{face}");
    }
}

/// Unit 0 stands for all.
#[test]
fn unit_zero() {
    let normal = draw(0, &SheetOptions::default());
    let zero =
        draw_files(&ROOT.replace("(unit 1)", "(unit 0)"), CHILD, 0, &SheetOptions::default());
    let shapes = |scene: &Scene| scene.items.iter().map(|item| item.shapes.len()).sum::<usize>();
    assert_eq!(shapes(&normal), shapes(&zero));
}

/// The pins of a variant's definition may be in another order.
#[test]
fn replaced_definitions() {
    let start = ROOT.find("(symbol \"Test:R\"").unwrap();
    let end = ROOT.find("    (junction").unwrap();
    let definition = ROOT[start..end].trim_end().strip_suffix(')').unwrap();
    let pins = definition.find("(pin passive line (at 0 3.81").unwrap();
    let second = definition.find("(pin passive line (at 0 -3.81").unwrap();
    let (first_pin, second_pin) = (&definition[pins..second], &definition[second..]);
    let second_pin = second_pin.strip_suffix("))").unwrap();
    let swapped = format!("{}{second_pin} {first_pin}))", &definition[..pins]);
    let swapped = swapped.replace("Test:R", "Test:S").replace("\"R_", "\"S_");
    // Both pins have the same number, so that only their places tell them apart.
    let same = |text: &str| text.replace("(number \"2\"", "(number \"1\"");

    let root =
        format!("{}{} {}){}", &ROOT[..start], same(definition), same(&swapped), &ROOT[end - 1..]);
    let root = root
        .replace("(pin \"2\")", "(pin \"1\" (uuid \"U3\"))")
        .replace("(uuid \"U3\"))\n    (wire", ")\n    (wire");
    let variant = r#"(unit 1) (variant (name "Lite") (symbol_override "Test:S"))))))"#;
    let replaced = root.replacen("(unit 1)))))", variant, 1);
    assert_ne!(root, replaced);

    let places = |root: &str, variant: Option<&str>| {
        let scene = draw_variant(root, CHILD, 0, &SheetOptions::default(), variant);
        [id(7), id(3)].map(|pin| {
            let item = scene.items.iter().find(|item| item.id == pin).unwrap();
            item.shapes.iter().filter_map(Shape::bounds).reduce(Bounds::union).unwrap()
        })
    };
    let usual = places(&replaced, None);
    assert!(usual[0].bottom < usual[1].top);
    assert_eq!(places(&replaced, Some("Lite")), usual);
}

/// Those who draw images know how large they are before they decode them.
#[test]
fn images() {
    // This starts like a file, which is as much as is needed.
    let image =
        r#"(image (at 50 50) (uuid "U9") (data "iVBORw0KGgoAAAANSUhEUgAAAAYAAAADCAIAAAA/Y+ms"))"#;
    let child = CHILD.replacen("(lib_symbols)", &format!("(lib_symbols) {image} {image}"), 1);
    let scene = draw_files(ROOT, &child, 1, &SheetOptions::default());
    let [image] = &scene.images[..] else { panic!("{:?}", scene.images) };
    assert_eq!((image.media_type.as_str(), image.width, image.height), ("image/png", 6, 3));
    assert!(has(&scene, SchematicLayer::Image));
}
