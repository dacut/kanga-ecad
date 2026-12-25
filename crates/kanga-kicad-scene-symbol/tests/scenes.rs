//! What symbols are drawn as, for systems without KiCad to compare with.

use {
    kanga_kicad_common::{SCHEMATIC_VERSION, SchCoord},
    kanga_kicad_scene_symbol::{DrawOptions, SymbolItem, SymbolLayer, symbol_scene},
    kanga_kicad_symbol::SymbolLib,
    kanga_scene::{Color, Geometry, ItemId, Paint, Point, Scene, Shape, Stroke},
};

fn scene_with(body: &str, unit: u32, options: &DrawOptions) -> Scene {
    let source = format!(
        "(kicad_symbol_lib (version {SCHEMATIC_VERSION}) (generator \"test\")
            (symbol \"S\" {body}))"
    );
    let lib = SymbolLib::parse(&source).unwrap();
    let symbol = lib.symbol("S").unwrap();
    symbol_scene(symbol, &symbol.properties, unit, 1, options)
}

/// The shapes that the symbol's drawings and pins become, without the fields it always has.
fn drawing_shapes(scene: Scene) -> Vec<Shape> {
    let is_drawing = |id| matches!(SymbolItem::from_id(id), Some(SymbolItem::Drawing(..)));
    let items = scene.items.into_iter().filter(|item| is_drawing(item.id));
    items.flat_map(|item| item.shapes).collect()
}

fn shapes(drawing: &str) -> Vec<Shape> {
    let body = format!("(symbol \"S_0_1\" {drawing})");
    drawing_shapes(scene_with(&body, 1, &DrawOptions::default()))
}

fn points(points: &[[i32; 2]]) -> Vec<Point> {
    points.iter().map(|&[x, y]| Point { x, y }).collect()
}

#[test]
fn outline_and_background() {
    let shapes = shapes(
        "(rectangle (start -1 2) (end 1 -2)
            (stroke (width 0.2) (type dash)) (fill (type background)))",
    );
    let corners =
        points(&[[-10_000, -20_000], [10_000, -20_000], [10_000, 20_000], [-10_000, 20_000]]);
    let geometry = Geometry::Polyline { points: corners, closed: true };
    let stroke = Stroke { width: 2_000, paint: Paint::Layer, dashes: vec![22_000, 8_000] };

    let fill = Shape {
        layer: SymbolLayer::Fill as u32,
        stroke: None,
        fill: Some(Paint::Layer),
        geometry: geometry.clone(),
    };
    let outline =
        Shape { layer: SymbolLayer::Outline as u32, stroke: Some(stroke), fill: None, geometry };
    assert_eq!(shapes, [fill, outline]);
}

#[test]
fn default_width_and_own_colors() {
    let shapes = shapes(
        "(circle (center 1 2) (radius 3)
            (stroke (width 0) (type default) (color 1 2 3 1)) (fill (type outline)))",
    );
    let color = Paint::Color(Color { r: 1, g: 2, b: 3, a: 255 });
    let [circle] = &shapes[..] else { panic!("{shapes:?}") };
    assert_eq!(circle.stroke.as_ref().unwrap().width, 1_524);
    assert_eq!(circle.stroke.as_ref().unwrap().paint, color);
    assert_eq!(circle.fill, Some(color));
    let center = Point { x: 10_000, y: -20_000 };
    assert_eq!(circle.geometry, Geometry::Circle { center, radius: 30_000 });
}

#[test]
fn rounded_rectangle() {
    let shapes = shapes(
        "(rectangle (start 0 0) (end 4 -4) (radius 1)
            (stroke (width 0.2) (type default)) (fill (type none)))",
    );
    let Geometry::Polyline { points, closed: true } = &shapes[0].geometry else {
        panic!("{shapes:?}")
    };
    // All of it is in the rectangle, and nothing reaches its corners.
    assert!(points.iter().all(|p| (0..=40_000).contains(&p.x) && (0..=40_000).contains(&p.y)));
    assert!(points.iter().all(|p| p.x.min(40_000 - p.x) + p.y.min(40_000 - p.y) >= 5_800));
    assert!(points.contains(&Point { x: 0, y: 10_000 }));
    assert!(points.contains(&Point { x: 10_000, y: 0 }));
}

#[test]
fn hatching_stays_inside() {
    for (fill, slopes) in [("hatch", 1), ("reverse_hatch", 1), ("cross_hatch", 2)] {
        let shapes = shapes(&format!(
            "(rectangle (start 0 0) (end 8 -5)
                (stroke (width 0.1) (type default)) (fill (type {fill})))"
        ));
        let Geometry::Lines(lines) = &shapes[0].geometry else { panic!("{shapes:?}") };
        assert_eq!(shapes[0].layer, SymbolLayer::OutlineFill as u32);
        assert_eq!(shapes[0].stroke.as_ref().unwrap().width, 500);
        // The lines are 2 mm apart where they cross an edge, for 13 mm of edges.
        assert!((5..=7).contains(&(lines.len() / slopes)), "{fill}: {}", lines.len());

        for line in lines {
            let [a, b] = line[..] else { panic!("{line:?}") };
            assert_ne!(a, b);
            assert_eq!((a.x - b.x).abs(), (a.y - b.y).abs());
            for p in [a, b] {
                assert!((0..=80_000).contains(&p.x) && (0..=50_000).contains(&p.y));
            }
        }
    }
}

#[test]
fn lines_end_before_arrows() {
    let shapes = shapes(
        "(polyline (pts (xy 0 0) (xy 5 0)) (stroke (width 0.2) (type default))
            (end_shape arrow (length 1) (width 0.6)) (fill (type none)))",
    );
    let [line, arrow] = &shapes[..] else { panic!("{shapes:?}") };
    let line_points = points(&[[0, 0], [40_000, 0]]);
    assert_eq!(line.geometry, Geometry::Polyline { points: line_points, closed: false });
    let arrow_points = points(&[[50_000, 0], [40_000, 3_000], [40_000, -3_000]]);
    assert_eq!(arrow.geometry, Geometry::Polyline { points: arrow_points, closed: true });
    assert_eq!((arrow.stroke.as_ref(), arrow.fill), (None, Some(Paint::Layer)));
}

#[test]
fn straight_arcs_are_lines() {
    let shapes = shapes(
        "(arc (start 0 0) (mid 5 0) (end 2 0) (stroke (width 0.2) (type default))
            (end_shape arrow (length 1)) (fill (type none)))",
    );
    let line = Geometry::Polyline { points: points(&[[0, 0], [10_000, 0]]), closed: false };
    assert_eq!(shapes[0].geometry, line);
}

/// KiCad does this to arcs that turn counterclockwise from their start.
#[test]
fn arcs_swap_their_ends() {
    let tip = |mid: &str| {
        let shapes = shapes(&format!(
            "(arc (start 0 5) (mid {mid}) (end 0 -5) (stroke (width 0.2) (type default))
                (start_shape arrow) (fill (type none)))"
        ));
        let Geometry::Polyline { points, .. } = &shapes[1].geometry else { panic!("{shapes:?}") };
        points[0]
    };
    assert_eq!(tip("5 0"), Point { x: 0, y: -50_000 });
    assert_eq!(tip("-5 0"), Point { x: 0, y: 50_000 });
}

#[test]
fn units_and_ids() {
    let line = "(polyline (pts (xy 0 0) (xy 1 0)) (stroke (width 0) (type default))
        (fill (type none)))";
    let body = format!(
        "(property \"Reference\" \"U\" (at 0 0 0) (effects (font (size 1.27 1.27))))
        (property \"Value\" \"S\" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27))))
        (symbol \"S_0_1\" {line} {line}) (symbol \"S_1_1\" {line}) (symbol \"S_2_0\" {line})
        (symbol \"S_2_2\" {line})"
    );
    let items = |options: &DrawOptions| -> Vec<SymbolItem> {
        let scene = scene_with(&body, 2, options);
        scene.items.iter().map(|item| SymbolItem::from_id(item.id).unwrap()).collect()
    };

    use SymbolItem::{Drawing, Field};
    let shown = [Drawing(0, 0), Drawing(0, 1), Drawing(2, 0), Field(0)];
    assert_eq!(items(&DrawOptions::default()), shown);
    let all = DrawOptions { hidden_fields: true, ..DrawOptions::default() };
    assert_eq!(items(&all), [&shown[..], &[Field(1)]].concat());

    // IDs from elsewhere.
    let id = ItemId::from(Field(7));
    assert_eq!(SymbolItem::from_id(id), Some(Field(7)));
    for index in [0, 11, 15] {
        let mut other = id;
        other.0[index] = 9;
        assert_eq!(SymbolItem::from_id(other), None);
    }
}

#[test]
fn hidden_pins_and_decorations() {
    let body = |hide: &str| {
        format!(
            "(symbol \"S_1_1\" (pin input inverted (at 0 0 0) (length 2.54) {hide}
                (name \"\" (effects (font (size 1 1)))) (number \"\" (effects (font (size 2 2))))))"
        )
    };
    let shapes =
        |hide: &str, options: &DrawOptions| drawing_shapes(scene_with(&body(hide), 1, options));
    let default = DrawOptions::default();
    assert_eq!(shapes("(hide yes)", &default), []);
    let hidden = DrawOptions { hidden_pins: true, ..default };
    assert_ne!(shapes("(hide yes)", &hidden), []);

    // The radius of the circle of an inverted pin.
    let radius = |options: &DrawOptions| {
        let circle = shapes("", options).into_iter().find_map(|shape| match shape.geometry {
            Geometry::Circle { radius, .. } => Some(radius),
            _ => None,
        });
        circle.unwrap()
    };
    assert_eq!(radius(&default), 6_350);
    // Half the size of the number.
    assert_eq!(radius(&DrawOptions { pin_symbol_size: SchCoord::ZERO, ..default }), 10_000);
}

#[test]
fn private_drawings_are_left_out() {
    let shapes = shapes(
        "(polyline private (pts (xy 0 0) (xy 1 0)) (stroke (width 0) (type default))
            (fill (type none)))
        (text private \"note\" (at 0 0 0) (effects (font (size 1.27 1.27))))",
    );
    assert_eq!(shapes, []);
}
