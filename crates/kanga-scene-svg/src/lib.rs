//! SVG images from [`kanga_scene`] drawings.
//!
//! ```
//! use {
//!     kanga_scene::{Bounds, Scene},
//!     kanga_scene_svg::to_svg,
//! };
//!
//! let scene = Scene { units_per_mm: 10_000, ..Scene::default() };
//! let page = Bounds { left: 0, top: 0, right: 2_970_000, bottom: 2_100_000 };
//! let svg = to_svg(&scene, page);
//! assert!(svg.contains(r#"width="297mm" height="210mm" viewBox="0 0 2970000 2100000""#));
//! ```

use {
    base64::{display::Base64Display, engine::general_purpose::STANDARD},
    kanga_scene::{Bounds, Color, Geometry, Image, Layer, Paint, Point, Scene, Shape, Stroke},
    std::{
        f64::consts::PI,
        fmt::{self, Write},
    },
};

/// Draws the part of a scene inside `area`, at its real size and without a background.
///
/// Like any image, one without width or height shows nothing. [`Scene::bounds`] has none for a
/// single straight line of width zero, so leave a margin around it.
///
/// Each layer is a group with the layer's name in its `data-layer` attribute. Shapes on layers that
/// do not exist are left out, as are images that do not.
///
/// What is faded hides what is below it, as it would if it were not. Its colors are mixed with
/// white, since most images without a background are shown on that. Images are only made
/// transparent.
pub fn to_svg(scene: &Scene, area: Bounds) -> String {
    let mut out = String::new();
    write_svg(&mut out, scene, area).expect("writing to a string does not fail");
    out
}

fn write_svg(out: &mut String, scene: &Scene, area: Bounds) -> fmt::Result {
    // Wide enough for the distance between any two sides.
    let width = i128::from(area.right) - i128::from(area.left);
    let height = i128::from(area.bottom) - i128::from(area.top);
    let mm = |length: i128| length as f64 / f64::from(scene.units_per_mm.max(1));
    writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}mm" height="{}mm" viewBox="{} {} {} {}">"#,
        mm(width),
        mm(height),
        area.left,
        area.top,
        width,
        height,
    )?;
    writeln!(out, r#"<g fill="none" stroke-linecap="round" stroke-linejoin="round">"#)?;

    let mut shapes: Vec<Vec<(&Shape, bool)>> = vec![Vec::new(); scene.layers.len()];
    for item in &scene.items {
        for shape in &item.shapes {
            if let Some(shapes) = shapes.get_mut(shape.layer as usize) {
                shapes.push((shape, item.faded));
            }
        }
    }

    for (layer, shapes) in scene.layers.iter().zip(shapes) {
        writeln!(out, r#"<g data-layer="{}">"#, escape(&layer.name))?;
        for (shape, faded) in shapes {
            write_shape(out, shape, layer, &scene.images, faded)?;
        }
        writeln!(out, "</g>")?;
    }

    writeln!(out, "</g>\n</svg>")
}

fn write_shape(
    out: &mut String,
    shape: &Shape,
    layer: &Layer,
    images: &[Image],
    faded: bool,
) -> fmt::Result {
    if let Geometry::Image { image, corners, opacity } = &shape.geometry {
        let image = images.get(*image as usize);
        let opacity = if faded { opacity / 2 } else { *opacity };
        return image.map_or(Ok(()), |image| write_image(out, image, *corners, opacity));
    }

    match &shape.geometry {
        // SVG does not draw circles without a radius, but it does draw points.
        Geometry::Circle { center, radius: radius @ 1.. } => {
            write!(out, r#"<circle cx="{}" cy="{}" r="{radius}""#, center.x, center.y)?;
        }
        geometry => {
            out.push_str(r#"<path d=""#);
            write_path(out, geometry)?;
            out.push('"');
        }
    }

    if let Some(fill) = shape.fill
        && !matches!(shape.geometry, Geometry::Lines(_))
    {
        write_paint(out, "fill", fill, layer, faded)?;
    }

    if let Some(Stroke { width, paint, dashes }) = &shape.stroke {
        write_paint(out, "stroke", *paint, layer, faded)?;

        if *width == 0 {
            // One pixel, at any zoom.
            out.push_str(r#" stroke-width="1" vector-effect="non-scaling-stroke""#);
        } else {
            write!(out, r#" stroke-width="{width}""#)?;

            if let Some((first, rest)) = dashes.split_first() {
                write!(out, r#" stroke-dasharray="{first}"#)?;
                for dash in rest {
                    write!(out, " {dash}")?;
                }
                out.push('"');
            }
        }
    }

    writeln!(out, "/>")
}

/// Writes an image as one of size 1, moved to where it goes.
fn write_image(
    out: &mut String,
    image: &Image,
    [start, across, down]: [Point; 3],
    opacity: u8,
) -> fmt::Result {
    let side = |end: Point| {
        [(end.x, start.x), (end.y, start.y)].map(|(to, from)| i64::from(to) - i64::from(from))
    };
    let ([a, b], [c, d]) = (side(across), side(down));
    out.push_str(r#"<image width="1" height="1" preserveAspectRatio="none""#);
    write!(out, r#" transform="matrix({a} {b} {c} {d} {} {})""#, start.x, start.y)?;
    if opacity < 255 {
        write!(out, r#" opacity="{:.3}""#, f64::from(opacity) / 255.0)?;
    }
    let data = Base64Display::new(&image.data, &STANDARD);
    writeln!(out, r#" href="data:{};base64,{data}"/>"#, escape(&image.media_type))
}

fn write_paint(
    out: &mut String,
    attribute: &str,
    paint: Paint,
    layer: &Layer,
    faded: bool,
) -> fmt::Result {
    let Color { r, g, b, a } = match paint {
        Paint::Layer => layer.color,
        Paint::Color(color) => color,
    };
    let [r, g, b] = [r, g, b].map(|v| if faded { v.midpoint(255) } else { v });

    write!(out, r##" {attribute}="#{r:02x}{g:02x}{b:02x}""##)?;
    if a < 255 {
        write!(out, r#" {attribute}-opacity="{:.3}""#, f64::from(a) / 255.0)?;
    }
    Ok(())
}

fn write_path(out: &mut String, geometry: &Geometry) -> fmt::Result {
    match geometry {
        Geometry::Polyline { points, closed } => {
            write_line(out, points)?;
            if *closed && !points.is_empty() {
                out.push('Z');
            }
            Ok(())
        }
        Geometry::Lines(lines) => lines.iter().try_for_each(|line| write_line(out, line)),
        Geometry::Arc { start, mid, end } => match geometry.arc_circle() {
            Some(arc) => {
                let large = u8::from(arc.sweep.abs() > PI);
                let clockwise = u8::from(arc.sweep > 0.0);
                write!(out, "M{} {}", start.x, start.y)?;
                write!(out, "A{0} {0} 0 {large} {clockwise} ", arc.radius)?;
                write!(out, "{} {}", end.x, end.y)
            }
            None => write_line(out, &[*start, *mid, *end]),
        },
        // Any with a radius is drawn as an element of its own.
        Geometry::Circle { center, .. } => write_line(out, &[*center]),
        // As are these.
        Geometry::Image { .. } => Ok(()),
    }
}

fn write_line(out: &mut String, points: &[Point]) -> fmt::Result {
    for (index, point) in points.iter().enumerate() {
        let command = if index == 0 { 'M' } else { 'L' };
        write!(out, "{command}{} {}", point.x, point.y)?;
    }

    // Without a line, however short, a point is not drawn.
    if points.len() == 1 {
        out.push_str("h0");
    }
    Ok(())
}

/// Replaces what has a meaning in an attribute, and the control characters XML does not allow.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push_str(&format!("&#{};", u32::from(c))),
            '\0'..'\x20' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_scene::{Item, ItemId},
    };

    /// Draws one shape and returns its element.
    fn draw(stroke: Option<Stroke>, fill: Option<Paint>, geometry: Geometry) -> String {
        draw_item(false, Shape { layer: 0, stroke, fill, geometry })
    }

    fn draw_item(faded: bool, shape: Shape) -> String {
        let scene = Scene {
            units_per_mm: 10,
            layers: vec![Layer { name: "a<\"&\n\0".to_owned(), color: Color::rgb(1, 2, 255) }],
            images: vec![Image {
                media_type: "image/png".to_owned(),
                width: 1,
                height: 1,
                data: b"file".to_vec(),
            }],
            items: vec![Item { id: ItemId::NONE, parent: None, faded, shapes: vec![shape] }],
        };
        let svg = to_svg(&scene, Bounds { left: -5, top: 0, right: 10, bottom: 20 });
        let lines: Vec<&str> = svg.lines().collect();
        assert!(lines[0].ends_with(r#"width="1.5mm" height="2mm" viewBox="-5 0 15 20">"#));
        assert_eq!(lines[2], "<g data-layer=\"a&lt;&quot;&amp;&#10;\u{fffd}\">");
        assert_eq!(lines[4..], ["</g>", "</g>", "</svg>"]);
        lines[3].to_owned()
    }

    fn stroke(width: u32) -> Option<Stroke> {
        Some(Stroke { width, paint: Paint::Layer, dashes: Vec::new() })
    }

    fn points(points: &[[i32; 2]]) -> Vec<Point> {
        points.iter().map(|&[x, y]| Point { x, y }).collect()
    }

    #[test]
    fn polylines() {
        let line = Geometry::Polyline { points: points(&[[1, 2], [-3, 4]]), closed: false };
        assert_eq!(
            draw(stroke(7), None, line),
            r##"<path d="M1 2L-3 4" stroke="#0102ff" stroke-width="7"/>"##
        );

        let polygon =
            Geometry::Polyline { points: points(&[[0, 0], [1, 0], [1, 1]]), closed: true };
        let red = Paint::Color(Color { r: 255, g: 0, b: 0, a: 51 });
        assert_eq!(
            draw(None, Some(red), polygon),
            r##"<path d="M0 0L1 0L1 1Z" fill="#ff0000" fill-opacity="0.200"/>"##
        );
    }

    #[test]
    fn lines_and_points() {
        let lines = Geometry::Lines(vec![points(&[[1, 2], [3, 4]]), Vec::new(), points(&[[5, 6]])]);
        assert_eq!(
            draw(stroke(0), Some(Paint::Layer), lines),
            concat!(
                r##"<path d="M1 2L3 4M5 6h0" stroke="#0102ff" stroke-width="1" "##,
                r##"vector-effect="non-scaling-stroke"/>"##
            )
        );
    }

    #[test]
    fn circles_and_dashes() {
        let dashed = Stroke { width: 1, paint: Paint::Layer, dashes: vec![4, 2] };
        let circle = Geometry::Circle { center: Point { x: 3, y: 4 }, radius: 5 };
        assert_eq!(
            draw(Some(dashed), None, circle),
            r##"<circle cx="3" cy="4" r="5" stroke="#0102ff" stroke-width="1" stroke-dasharray="4 2"/>"##
        );

        let dot = Geometry::Circle { center: Point { x: 3, y: 4 }, radius: 0 };
        assert_eq!(
            draw(stroke(2), None, dot),
            r##"<path d="M3 4h0" stroke="#0102ff" stroke-width="2"/>"##
        );

        // SVG would measure these dashes in pixels.
        let thinnest = Stroke { width: 0, paint: Paint::Layer, dashes: vec![4, 2] };
        let line = Geometry::Polyline { points: points(&[[0, 0], [9, 0]]), closed: false };
        assert!(!draw(Some(thinnest), None, line).contains("dash"));
    }

    #[test]
    fn faded() {
        let circle = Geometry::Circle { center: Point { x: 3, y: 4 }, radius: 5 };
        let red = Paint::Color(Color { r: 255, g: 0, b: 0, a: 51 });
        let shape = Shape { layer: 0, stroke: stroke(1), fill: Some(red), geometry: circle };
        assert_eq!(
            draw_item(true, shape),
            concat!(
                r##"<circle cx="3" cy="4" r="5" fill="#ff7f7f" fill-opacity="0.200" "##,
                r##"stroke="#8080ff" stroke-width="1"/>"##
            )
        );
    }

    #[test]
    fn images() {
        let corners = [[5, 6], [5, -4], [25, 6]].map(|[x, y]| Point { x, y });
        assert_eq!(
            draw(None, None, Geometry::Image { image: 0, corners, opacity: 51 }),
            concat!(
                r#"<image width="1" height="1" preserveAspectRatio="none" "#,
                r#"transform="matrix(0 -10 20 0 5 6)" opacity="0.200" "#,
                r#"href="data:image/png;base64,ZmlsZQ=="/>"#
            )
        );
    }

    #[test]
    fn largest_area() {
        let (min, max) = (i64::MIN, i64::MAX);
        let area = Bounds { left: min, top: min, right: max, bottom: max };
        let svg = to_svg(&Scene::default(), area);
        assert!(svg.contains(&format!(r#"viewBox="{min} {min} {0} {0}""#, u64::MAX)));
    }

    #[test]
    fn arcs() {
        let path = |[a, b, c]: [[i32; 2]; 3]| {
            let [start, mid, end] = [a, b, c].map(|[x, y]| Point { x, y });
            let element = draw(stroke(1), None, Geometry::Arc { start, mid, end });
            element.split('"').nth(1).unwrap().to_owned()
        };

        assert_eq!(path([[50, 0], [30, 40], [0, 50]]), "M50 0A50 50 0 0 1 0 50");
        assert_eq!(path([[50, 0], [0, -50], [0, 50]]), "M50 0A50 50 0 1 0 0 50");
        assert_eq!(path([[0, 0], [1, 1], [2, 2]]), "M0 0L1 1L2 2");

        // Rounding this radius would move the arc's middle by a thousand units.
        let far = 2_000_000_000;
        let wide = path([[-far, 0], [0, far - 1_000], [far, 0]]);
        assert!(wide.contains("A2000000000.00025"), "{wide}");
    }
}
