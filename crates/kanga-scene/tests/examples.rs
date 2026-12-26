//! The files in `examples` are what is sent, in hexadecimal. Tests of the web viewer read the same
//! files.

use kanga_scene::{
    Color, Geometry, Image, Item, ItemId, Layer, Paint, Point, Scene, SceneChange, Shape, Stroke,
};

fn points(points: &[[i32; 2]]) -> Vec<Point> {
    points.iter().map(|&[x, y]| Point { x, y }).collect()
}

fn item(id: u8, shapes: Vec<Shape>) -> Item {
    Item { id: ItemId([id; 16]), parent: None, faded: false, shapes }
}

/// A scene with everything that the format has.
fn before() -> Scene {
    let red = Paint::Color(Color { r: 255, g: 0, b: 1, a: 128 });
    let solid = Some(Stroke { width: 1_524, paint: Paint::Layer, dashes: Vec::new() });
    let dashed = Some(Stroke { width: 300, paint: red, dashes: vec![10, u32::MAX] });
    let shape = |stroke, fill, geometry| Shape { layer: 1, stroke, fill, geometry };
    let line =
        |corners: &[[i32; 2]], closed| Geometry::Polyline { points: points(corners), closed };
    let lines = vec![points(&[[1, 2], [3, 4]]), Vec::new(), points(&[[5, 6]])];
    let [start, mid, end] = [[1, 0], [0, 1], [-1, 0]].map(|[x, y]| Point { x, y });
    let corners = [[i32::MIN; 2], [i32::MAX; 2], [3, 4]].map(|[x, y]| Point { x, y });
    let circle = Geometry::Circle { center: Point { x: 64, y: -64 }, radius: u32::MAX };

    let first = vec![
        shape(solid.clone(), None, line(&[[i32::MIN, i32::MAX], [i32::MAX, i32::MIN]], false)),
        shape(dashed.clone(), Some(red), line(&[[0, 0], [10, 0], [10, 10]], true)),
        shape(dashed, None, line(&[], true)),
    ];
    let second = vec![
        Shape { layer: 0, ..shape(None, Some(Paint::Layer), circle) },
        shape(solid.clone(), None, Geometry::Lines(lines)),
        shape(solid, None, Geometry::Arc { start, mid, end }),
        shape(None, None, Geometry::Image { image: 1, corners, opacity: 77 }),
    ];
    let image = |width, height, data: &[u8]| Image {
        media_type: "image/png".to_owned(),
        width,
        height,
        data: data.to_vec(),
    };
    Scene {
        units_per_mm: 10_000,
        layers: vec![
            Layer { name: "Größe".to_owned(), color: Color::rgb(1, 2, 3) },
            Layer { name: "Wires".to_owned(), color: Color { r: 0, g: 150, b: 0, a: 200 } },
        ],
        images: vec![image(1, 200, &[1, 2, 3]), image(u32::MAX, 0, &[0, 255])],
        items: vec![
            item(1, first),
            Item { parent: Some(ItemId([1; 16])), faded: true, ..item(2, second) },
            item(3, Vec::new()),
            item(4, Vec::new()),
        ],
    }
}

/// The scene after a change that keeps, moves, adds, and removes items and images.
fn after() -> Scene {
    let mut scene = before();
    scene.layers[0].color = Color::rgb(4, 5, 6);
    scene.images.swap(0, 1);
    let media_type = "image/jpeg".to_owned();
    scene.images.push(Image { media_type, width: 7, height: 8, data: vec![9] });
    let dot = Geometry::Circle { center: Point { x: -1, y: 1 }, radius: 7 };
    let dot = Shape { layer: 0, stroke: None, fill: Some(Paint::Layer), geometry: dot };
    scene.items[2] = item(5, vec![dot]);
    scene.items.push(item(6, Vec::new()));
    scene
}

fn check(bytes: &[u8], example: &str) {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(hex, example.split_whitespace().collect::<String>());
}

#[test]
fn examples() {
    check(&before().encode(), include_str!("examples/before.hex"));
    check(&after().encode(), include_str!("examples/after.hex"));
    let change = SceneChange::between(&before(), &after()).unwrap();
    check(&change.encode(), include_str!("examples/change.hex"));
}
