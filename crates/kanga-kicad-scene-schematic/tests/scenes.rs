//! Tests of scenes that do not need KiCad.

use {
    kanga_kicad_common::{SchCoord, Uuid},
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions},
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
    kanga_kicad_scene_schematic::{
        SchematicLayer, SheetOptions, SheetPart, SheetReferences, sheet_scene,
    },
    kanga_scene::{Geometry, ItemId, Point, Scene},
    std::collections::BTreeSet,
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
    let fill = |source: &str| {
        (1..=12).rev().fold(source.to_owned(), |text, number| {
            text.replace(&format!("U{number}"), &uuid(number).to_string())
        })
    };
    let (root, child) = (fill(ROOT), fill(CHILD));
    let files: MemoryFiles = [
        ("test.kicad_pro", "{}"),
        ("test.kicad_sch", root.as_str()),
        ("child.kicad_sch", child.as_str()),
    ]
    .into_iter()
    .collect();
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    let design = Design::new(&project, &DesignOptions::default());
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
        part(SheetPart::Pin(1), 6),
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
    let ids = [SheetPart::Field(0), SheetPart::Field(1), SheetPart::Pin(0)].map(|p| p.id(parent));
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
    options.lines.min_width = SchCoord(2000);
    let scene = draw(0, &options);
    assert_eq!(scene.items[1].shapes[0].stroke.as_ref().unwrap().width, 2000);
}
