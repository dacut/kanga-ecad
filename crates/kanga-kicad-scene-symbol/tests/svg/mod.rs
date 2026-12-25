//! Reading KiCad's SVG files, and comparing them with scenes.

use {
    kanga_kicad_scene_symbol::SymbolLayer,
    kanga_scene::{Geometry, Paint, Scene},
    std::{
        collections::{BTreeMap, BTreeSet},
        f64::consts::{PI, TAU},
    },
};

type Vector = [f64; 2];

/// Schematic units in a millimeter, which is what KiCad's files are in.
const UNITS: f64 = 10_000.0;

/// How far apart two drawings may be: for straight lines, and for curves, which are compared as
/// lines on both sides. KiCad itself uses few lines for ellipses and the corners of rectangles.
/// This is per side, and mostly for lines of text, for which KiCad's rounding adds up.
const LINE_TOLERANCE: f64 = 3.0;
const CURVE_TOLERANCE: f64 = 65.0;
const ROUGH_TOLERANCE: f64 = 200.0;

/// The width of the thinnest lines in KiCad's files.
const MIN_WIDTH: i64 = 212;

/// How things are drawn: with a pen of some width and dashes, or filled, and in what color.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Look {
    Stroke { color: String, width: i64, dashes: Vec<i64> },
    Fill { color: String },
}

/// Lines from a drawing, and how far they may be from what they stand for.
#[derive(Clone, Debug)]
struct Line {
    points: Vec<Vector>,
    tolerance: f64,
}

/// A drawing as lines, by how they look.
#[derive(Debug, Default)]
pub struct Drawing(BTreeMap<Look, Vec<Line>>);

impl Drawing {
    fn add(&mut self, look: Look, points: Vec<Vector>, tolerance: f64) {
        self.0.entry(look).or_default().push(Line { points, tolerance });
    }

    /// Describes something that is in one of the drawings only.
    pub fn difference(&self, ours: &Self) -> Option<String> {
        let looks: BTreeSet<&Look> = self.0.keys().chain(ours.0.keys()).collect();
        looks.into_iter().find_map(|look| {
            let (Some(theirs), Some(ours)) = (self.0.get(look), ours.0.get(look)) else {
                let (whose, lines) = match self.0.get(look) {
                    Some(lines) => ("KiCad", lines),
                    None => ("only we", &ours.0[look]),
                };
                return Some(format!("{whose} drew {look:?} at {:?}", lines[0].points));
            };

            if let Some(point) = uncovered(theirs, ours) {
                Some(format!("KiCad drew {look:?} at {point:?}"))
            } else {
                uncovered(ours, theirs).map(|point| format!("only we drew {look:?} at {point:?}"))
            }
        })
    }
}

/// Finds a point on some lines that is not on any of the others.
fn uncovered(lines: &[Line], others: &[Line]) -> Option<Vector> {
    let others: Vec<(Vector, Vector, f64)> = others
        .iter()
        .flat_map(|line| {
            let next = line.points.iter().skip(1).chain(line.points.last());
            line.points.iter().zip(next).map(|(&a, &b)| (a, b, line.tolerance))
        })
        .collect();

    // Both drawings are mostly in the same order, so what covers one point is close to what covered
    // the one before.
    let mut last = 0;

    for line in lines {
        let next = line.points.iter().skip(1).chain(line.points.last());
        for (&a, &b) in line.points.iter().zip(next) {
            for t in [0.0, 0.37, 0.5, 1.0] {
                let point = lerp(a, b, t);
                let covering = (last..others.len()).chain(0..last).find(|&index| {
                    let (from, to, tolerance) = others[index];
                    distance(point, from, to) <= tolerance + line.tolerance
                });
                match covering {
                    Some(index) => last = index,
                    None => return Some(point),
                }
            }
        }
    }
    None
}

fn lerp(a: Vector, b: Vector, t: f64) -> Vector {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The distance from a point to a line between two others.
fn distance(point: Vector, from: Vector, to: Vector) -> f64 {
    let along = [to[0] - from[0], to[1] - from[1]];
    let squared = along[0] * along[0] + along[1] * along[1];
    let dot = (point[0] - from[0]) * along[0] + (point[1] - from[1]) * along[1];
    let t = if squared > 0.0 { (dot / squared).clamp(0.0, 1.0) } else { 0.0 };
    let nearest = lerp(from, to, t);
    (point[0] - nearest[0]).hypot(point[1] - nearest[1])
}

/// The colors of KiCad's default theme for what is on each of our layers.
fn kicad_color(layer: SymbolLayer) -> &'static str {
    match layer {
        SymbolLayer::Fill => "#FFFFC2",
        SymbolLayer::OutlineFill | SymbolLayer::Outline | SymbolLayer::Pin => "#840000",
        SymbolLayer::PinName | SymbolLayer::Reference | SymbolLayer::Value => "#006464",
        SymbolLayer::PinNumber => "#A90000",
        SymbolLayer::Field => "#840084",
    }
}

/// A color and its opacity in percent.
fn color_name(rgb: &str, opacity: f64) -> String {
    format!("{rgb} {:.0}%", opacity * 100.0)
}

/// Our drawing, in KiCad's colors.
pub fn scene_drawing(scene: &Scene) -> Drawing {
    let mut drawing = Drawing::default();

    for shape in scene.items.iter().flat_map(|item| &item.shapes) {
        let layer = SymbolLayer::ALL[shape.layer as usize];
        let color = |paint: Paint| match paint {
            Paint::Layer => {
                let opacity = f64::from(scene.layers[shape.layer as usize].color.a) / 255.0;
                color_name(kicad_color(layer), opacity)
            }
            Paint::Color(color) => color_name(
                &format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b),
                f64::from(color.a) / 255.0,
            ),
        };
        let lines = scene_lines(&shape.geometry);

        if let Some(stroke) = &shape.stroke {
            for (points, tolerance) in lines.clone() {
                // KiCad's hatching is made of thin polygons.
                let (look, tolerance) = if layer == SymbolLayer::OutlineFill {
                    (Look::Fill { color: color(stroke.paint) }, f64::from(stroke.width))
                } else {
                    let dashes = stroke.dashes.iter().map(|&dash| dash.into()).collect();
                    // The width of the pen affects the position of text.
                    let width = i64::from(stroke.width).max(MIN_WIDTH);
                    let tolerance = tolerance + (width - i64::from(stroke.width)) as f64;
                    (Look::Stroke { color: color(stroke.paint), width, dashes }, tolerance)
                };
                drawing.add(look, points, tolerance);
            }
        }

        if let Some(fill) = shape.fill {
            for (points, tolerance) in lines {
                drawing.add(Look::Fill { color: color(fill) }, close(points), tolerance);
            }
        }
    }
    drawing
}

/// Repeats the first point, since what is filled always has an outline all around.
fn close(mut points: Vec<Vector>) -> Vec<Vector> {
    points.extend(points.first().copied());
    points
}

/// Whether a series of lines stands for a curve: many of them, with only slight bends.
fn is_curve(points: &[Vector]) -> bool {
    let angle = |a: Vector, b: Vector| (b[1] - a[1]).atan2(b[0] - a[0]);
    points.len() > 12
        && points.windows(3).all(|corner| {
            let bend = angle(corner[1], corner[2]) - angle(corner[0], corner[1]);
            (bend + PI).rem_euclid(TAU) - PI < 1.0 && (bend + PI).rem_euclid(TAU) - PI > -1.0
        })
}

fn scene_lines(geometry: &Geometry) -> Vec<(Vec<Vector>, f64)> {
    let vector = |p: &kanga_scene::Point| [f64::from(p.x), f64::from(p.y)];
    match geometry {
        Geometry::Polyline { points, closed } => {
            let points: Vec<Vector> = points.iter().map(vector).collect();
            let tolerance = if is_curve(&points) { CURVE_TOLERANCE } else { LINE_TOLERANCE };
            vec![(if *closed { close(points) } else { points }, tolerance)]
        }
        Geometry::Lines(lines) => {
            lines.iter().map(|line| (line.iter().map(vector).collect(), LINE_TOLERANCE)).collect()
        }
        Geometry::Circle { center, radius } => {
            vec![(circle(vector(center), f64::from(*radius), 0.0, TAU), CURVE_TOLERANCE)]
        }
        Geometry::Arc { start, mid, end } => match geometry.arc_circle() {
            Some(arc) => {
                vec![(circle(arc.center, arc.radius, arc.start, arc.sweep), CURVE_TOLERANCE)]
            }
            None => vec![([start, mid, end].map(vector).into(), LINE_TOLERANCE)],
        },
    }
}

/// Points around part of a circle.
fn circle(center: Vector, radius: f64, start: f64, sweep: f64) -> Vec<Vector> {
    let point = |index: u32| {
        let (sin, cos) = (start + sweep * f64::from(index) / 256.0).sin_cos();
        [center[0] + radius * cos, center[1] + radius * sin]
    };
    (0..=256).map(point).collect()
}

/// Reads one of KiCad's files. This only knows what KiCad writes.
pub fn svg_drawing(svg: &str) -> Drawing {
    let mut drawing = Drawing::default();
    let mut styles: Vec<Style> = vec![Style::default()];
    let mut rest = svg;

    while let Some((_, tag)) = rest.split_once('<') {
        let (tag, after) = tag.split_once('>').expect("every tag is closed");
        rest = after;
        let (name, attributes) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let mut style = styles.last().unwrap().clone();
        style.update(attribute(attributes, "style").unwrap_or(""));
        let number = |name: &str| {
            let value = attribute(attributes, name).unwrap_or_else(|| panic!("{name} in {tag}"));
            value.parse::<f64>().unwrap() * UNITS
        };

        let lines = match name {
            "g" => {
                styles.push(style);
                continue;
            }
            "/g" => {
                styles.pop();
                continue;
            }
            // The text, which is invisible and only there to be searched.
            "text" | "desc" | "title" => {
                rest = rest.split_once("</").unwrap().1;
                continue;
            }
            "path" => path_lines(attribute(attributes, "d").unwrap()),
            "circle" => {
                let center = [number("cx"), number("cy")];
                vec![(circle(center, number("r"), 0.0, TAU), CURVE_TOLERANCE)]
            }
            "rect" => {
                let (x, y) = (number("x"), number("y"));
                let (width, height) = (number("width"), number("height"));
                let corners = [[x, y], [x + width, y], [x + width, y + height], [x, y + height]];
                vec![(close(corners.into()), LINE_TOLERANCE)]
            }
            "line" => {
                let ends = [[number("x1"), number("y1")], [number("x2"), number("y2")]];
                vec![(ends.into(), LINE_TOLERANCE)]
            }
            name if name.starts_with(['?', '!', '/']) || name == "svg" => continue,
            _ => panic!("unknown element {tag}"),
        };
        style.draw(&mut drawing, lines);
    }
    drawing
}

fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let start = attributes.match_indices(name).find(|&(at, _)| {
        attributes[at + name.len()..].starts_with("=\"")
            && !attributes[..at].ends_with(|c: char| c.is_alphanumeric() || c == '-')
    })?;
    attributes[start.0 + name.len() + 2..].split('"').next()
}

#[derive(Clone, Debug)]
struct Style {
    fill: Option<String>,
    fill_opacity: f64,
    stroke: Option<String>,
    stroke_opacity: f64,
    width: f64,
    dashes: Vec<i64>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: None,
            fill_opacity: 1.0,
            stroke: None,
            stroke_opacity: 1.0,
            width: 0.0,
            dashes: Vec::new(),
        }
    }
}

impl Style {
    fn update(&mut self, style: &str) {
        let color = |value: &str| (value != "none").then(|| value.to_owned());

        for (name, value) in style.split(';').filter_map(|part| part.split_once(':')) {
            let value = value.trim();
            match name.trim() {
                "fill" => self.fill = color(value),
                "fill-opacity" => self.fill_opacity = value.parse().unwrap(),
                "stroke" => self.stroke = color(value),
                "stroke-opacity" => self.stroke_opacity = value.parse().unwrap(),
                "stroke-width" => self.width = value.parse::<f64>().unwrap() * UNITS,
                "stroke-dasharray" => {
                    let lengths = value.split(',').filter_map(|length| length.parse::<f64>().ok());
                    self.dashes = lengths.map(|length| (length * UNITS).round() as i64).collect();
                }
                _ => {}
            }
        }
    }

    fn draw(&self, drawing: &mut Drawing, lines: Vec<(Vec<Vector>, f64)>) {
        for (points, tolerance) in lines {
            if let Some(color) = &self.stroke
                && self.width > 0.0
            {
                let look = Look::Stroke {
                    color: color_name(color, self.stroke_opacity),
                    width: self.width.round() as i64,
                    dashes: self.dashes.clone(),
                };
                drawing.add(look, points.clone(), tolerance);
            }
            if let Some(color) = &self.fill {
                let color = color_name(color, self.fill_opacity);
                drawing.add(Look::Fill { color }, close(points), tolerance);
            }
        }
    }
}

/// Reads the `d` attribute of a path.
fn path_lines(path: &str) -> Vec<(Vec<Vector>, f64)> {
    let mut lines: Vec<(Vec<Vector>, f64)> = Vec::new();
    let spaced: String = path
        .chars()
        .flat_map(|c| {
            let space = c == ',' || c.is_ascii_alphabetic();
            [space.then_some(' '), (c != ',').then_some(c), space.then_some(' ')]
        })
        .flatten()
        .collect();
    let mut tokens = spaced.split_whitespace().peekable();
    let mut command = 'M';

    while let Some(token) = tokens.peek() {
        if let Some(letter) = token.chars().next().filter(char::is_ascii_alphabetic) {
            command = letter;
            tokens.next();
        }
        let mut number = || tokens.next().unwrap().parse::<f64>().unwrap();
        let mut point = || [number() * UNITS, number() * UNITS];

        match command {
            'M' => {
                lines.push((vec![point()], LINE_TOLERANCE));
                command = 'L';
            }
            'L' => lines.last_mut().unwrap().0.push(point()),
            'C' => {
                let controls = [point(), point(), point()];
                let (points, tolerance) = lines.last_mut().unwrap();
                *tolerance = CURVE_TOLERANCE;
                let start = *points.last().unwrap();
                points.extend((1..=256).map(|index| {
                    let t = f64::from(index) / 256.0;
                    let [a, b, c] = [
                        lerp(start, controls[0], t),
                        lerp(controls[0], controls[1], t),
                        lerp(controls[1], controls[2], t),
                    ];
                    lerp(lerp(a, b, t), lerp(b, c, t), t)
                }));
            }
            'A' => {
                let [radius, _] = point();
                let [_, large, clockwise] = [number(), number(), number()];
                let end = [number() * UNITS, number() * UNITS];
                let (points, tolerance) = lines.last_mut().unwrap();
                let start = *points.last().unwrap();
                *tolerance = CURVE_TOLERANCE + arc_error(start, end, radius);
                points.extend(arc_points(start, end, radius, large == 1.0, clockwise == 1.0));
            }
            'Z' => {
                let (points, _) = lines.last_mut().unwrap();
                points.push(points[0]);
            }
            _ => panic!("unknown command {command} in {path}"),
        }
    }

    for (points, line_tolerance) in &mut lines {
        if is_curve(points) {
            *line_tolerance = line_tolerance.max(ROUGH_TOLERANCE);
        }
    }
    lines
}

/// How far off an arc's center may be because its radius is rounded, which is a lot for arcs close
/// to half a circle.
fn arc_error(start: Vector, end: Vector, radius: f64) -> f64 {
    let half = (end[0] - start[0]).hypot(end[1] - start[1]) / 2.0;
    let height = |radius: f64| (radius * radius - half * half).max(0.0).sqrt();
    height(radius + 1.0) - height(radius - 1.0)
}

/// Points along an arc as SVG describes it.
fn arc_points(
    start: Vector,
    end: Vector,
    radius: f64,
    large: bool,
    clockwise: bool,
) -> Vec<Vector> {
    let half = [(end[0] - start[0]) / 2.0, (end[1] - start[1]) / 2.0];
    let half_length = half[0].hypot(half[1]);
    if half_length == 0.0 {
        return vec![end];
    }

    let height = (radius * radius - half_length * half_length).max(0.0).sqrt() / half_length;
    let side = if large == clockwise { -height } else { height };
    let center = [start[0] + half[0] + half[1] * -side, start[1] + half[1] + half[0] * side];
    let angle = |p: Vector| (p[1] - center[1]).atan2(p[0] - center[0]);
    let radius = (start[0] - center[0]).hypot(start[1] - center[1]);
    let sweep = angle(end) - angle(start);
    let mut sweep = if clockwise { sweep.rem_euclid(TAU) } else { -(-sweep).rem_euclid(TAU) };
    if (sweep.abs() - PI).abs() < 1e-9 {
        sweep = if clockwise { PI } else { -PI };
    }
    circle(center, radius, angle(start), sweep)
}
