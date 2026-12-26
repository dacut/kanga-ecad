//! Shapes: their outlines, fills, and hatching, and the decorations at the ends of lines.

use {
    crate::{
        LineOptions,
        canvas::{Canvas, paint, point, polyline},
        curve::{Bezier, Ellipse, Vector, flatten_arc, length, lerp, on_circle, subtract},
    },
    kanga_kicad_common::{FillType, Point as KicadPoint, SchCoord},
    kanga_kicad_symbol::{
        Arc, Bezier as KicadBezier, Circle, Ellipse as KicadEllipse, LineEnding, LineEndingStyle,
        Polyline, Rectangle, ShapeStyle,
    },
    kanga_scene::{ArcCircle, Geometry, Paint, Point, Stroke},
    std::f64::consts::{FRAC_PI_2, PI, TAU},
};

/// The size of decorations that do not give their own, as a multiple of the line's width.
const ENDING_SIZE: f64 = 5.0;

/// The space between hatching lines, as a multiple of their width.
const HATCH_SPACING: f64 = 40.0;

/// The most hatching lines across the longer side of a shape.
const MAX_HATCH_LINES: f64 = 100.0;

/// The layers the parts of shapes go on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShapeLayers {
    /// Fills in the background color.
    pub fill: u32,

    /// Hatching, and other fills that are behind all outlines.
    pub outline_fill: u32,

    /// Outlines.
    pub outline: u32,
}

/// A shape's geometry, with *y* pointing down.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// A rectangle.
    Rectangle {
        /// Two opposite corners, first the one at the top left.
        corners: [Vector; 2],

        /// The radius of rounded corners, or zero.
        radius: f64,
    },

    /// A circle.
    Circle {
        /// The center.
        center: Vector,

        /// The radius.
        radius: f64,
    },

    /// An arc from one point to another through a third, in between.
    Arc([Vector; 3]),

    /// Connected lines, closed if they end where they start.
    Polyline(Vec<Vector>),

    /// A Bézier curve.
    Bezier(Bezier),

    /// An ellipse.
    Ellipse(Ellipse),

    /// Part of an ellipse.
    EllipseArc {
        /// The whole ellipse.
        ellipse: Ellipse,

        /// The angle at which the arc starts.
        start: f64,

        /// The angle from its start to its end.
        sweep: f64,
    },
}

/// A shape in a file.
#[derive(Clone, Copy, Debug)]
pub enum FileShape<'a> {
    /// An arc.
    Arc(&'a Arc),

    /// A Bézier curve.
    Bezier(&'a KicadBezier),

    /// A circle.
    Circle(&'a Circle),

    /// An ellipse, or part of one.
    Ellipse(&'a KicadEllipse),

    /// Connected lines.
    Polyline(&'a Polyline),

    /// A rectangle.
    Rectangle(&'a Rectangle),
}

impl FileShape<'_> {
    /// Draws the shape. `at` turns a point in the file into one in the drawing, which may mirror
    /// it. Shapes that are private to a library are left out.
    pub fn draw(
        self,
        canvas: &mut Canvas,
        layers: ShapeLayers,
        at: impl Fn(KicadPoint) -> Vector,
        options: &LineOptions,
    ) {
        let size = |length: SchCoord| f64::from(length.iu());

        let (style, endings, body) = match self {
            Self::Arc(arc) => {
                // KiCad swaps the ends of an arc that turns counterclockwise from its start, but
                // not their decorations.
                let mut points = [at(arc.start), at(arc.mid), at(arc.end)];
                let [[x1, y1], [x2, y2]] =
                    [subtract(points[1], points[0]), subtract(points[2], points[1])];
                if x1 * y2 < y1 * x2 {
                    points.swap(0, 2);
                }
                (&arc.style, Some([&arc.start_ending, &arc.end_ending]), Body::Arc(points))
            }
            Self::Bezier(bezier) => (
                &bezier.style,
                Some([&bezier.start_ending, &bezier.end_ending]),
                Body::Bezier(Bezier(bezier.points.map(at))),
            ),
            Self::Circle(circle) => (
                &circle.style,
                None,
                Body::Circle { center: at(circle.center), radius: size(circle.radius).abs() },
            ),
            Self::Ellipse(ellipse) => {
                // KiCad does not mirror the angles, though *y* points up in symbols.
                let shape = Ellipse {
                    center: at(ellipse.center),
                    radii: [size(ellipse.major_radius), size(ellipse.minor_radius)],
                    rotation: ellipse.rotation.degrees().to_radians(),
                };
                let body = match ellipse.arc_angles {
                    None => Body::Ellipse(shape),
                    Some((start, end)) => {
                        let sweep = (end.degrees() - start.degrees()).rem_euclid(360.0);
                        let sweep = if sweep == 0.0 { TAU } else { sweep.to_radians() };
                        let start = start.degrees().to_radians();
                        Body::EllipseArc { ellipse: shape, start, sweep }
                    }
                };
                (&ellipse.style, None, body)
            }
            Self::Polyline(line) => {
                // Until it is drawn, there are up to two copies as numbers and two as points. Other
                // shapes have a limited number of points.
                let bytes = 2 * (size_of::<Vector>() + size_of::<Point>());
                if line.style.private || !canvas.has_room_for(line.points.len(), bytes) {
                    return;
                }
                (
                    &line.style,
                    Some([&line.start_ending, &line.end_ending]),
                    Body::Polyline(line.points.iter().copied().map(at).collect()),
                )
            }
            Self::Rectangle(rectangle) => {
                let corners = corners(at(rectangle.start), at(rectangle.end));
                let radius = size(rectangle.corner_radius);
                (&rectangle.style, None, Body::Rectangle { corners, radius })
            }
        };

        if !style.private {
            draw_shape(canvas, layers, style, body, endings, options);
        }
    }
}

/// The top left and bottom right corners of the rectangle between two points.
pub fn corners([x1, y1]: Vector, [x2, y2]: Vector) -> [Vector; 2] {
    [[x1.min(x2), y1.min(y2)], [x1.max(x2), y1.max(y2)]]
}

/// How a shape is drawn, worked out from its body.
struct Figure {
    /// The line around or along it, unless its decorations leave no room for one.
    outline: Option<Geometry>,

    /// What its fill covers, if not the inside of the outline.
    inside: Option<Geometry>,

    /// The polygon to hatch.
    hatched: Vec<Vector>,

    /// Its ends, and the angles at which it reaches them.
    ends: Option<[(Vector, f64); 2]>,
}

/// Draws a shape, with decorations at its ends if there are any.
pub fn draw_shape(
    canvas: &mut Canvas,
    layers: ShapeLayers,
    style: &ShapeStyle,
    body: Body,
    endings: Option<[&LineEnding; 2]>,
    options: &LineOptions,
) {
    // Negative widths are for shapes without an outline.
    let width = match style.stroke.width.iu() {
        0 => options.width.iu(),
        width => width,
    };
    let width = u32::try_from(width).ok().map(|width| options.pen_width(width));
    let endings = endings.map(|endings| endings.map(|ending| Ending::new(ending, width)));
    let figure = figure(body, endings);
    let line_paint = paint(style.stroke.color);

    let stroke = width.map(|width| Stroke {
        width,
        paint: line_paint,
        dashes: options.dashes(style.stroke.style, width),
    });
    let fill = |canvas: &mut Canvas, layer: u32, paint: Paint| {
        if let Some(inside) = figure.inside.as_ref().or(figure.outline.as_ref()) {
            canvas.fill(layer, paint, inside.clone());
        }
    };

    // Whether the fill can share a shape with the outline.
    let mut filled = false;

    match style.fill.fill_type {
        FillType::None => {}
        FillType::Outline if figure.inside.is_none() => filled = true,
        FillType::Outline => fill(canvas, layers.outline, line_paint),
        FillType::Background => fill(canvas, layers.fill, Paint::Layer),
        FillType::Color => fill(canvas, layers.outline_fill, paint(style.fill.color)),
        FillType::Hatch | FillType::ReverseHatch | FillType::CrossHatch => {
            hatch(canvas, layers.outline_fill, style, &figure.hatched, options);
        }
    }

    if let Some(outline) = figure.outline
        && (stroke.is_some() || filled)
    {
        canvas.shape(layers.outline, stroke, filled.then_some(line_paint), outline);
    }

    if let (Some(endings), Some(ends)) = (endings, figure.ends) {
        for (ending, (end, angle)) in endings.iter().zip(ends) {
            ending.draw(canvas, layers.outline, line_paint, end, angle);
        }
    }
}

fn figure(body: Body, endings: Option<[Ending; 2]>) -> Figure {
    let depths = endings.map_or([0.0; 2], |endings| endings.map(|ending| ending.depth()));
    let shortened = depths != [0.0; 2];
    let decorated = endings
        .is_some_and(|endings| endings.iter().any(|ending| ending.style != LineEndingStyle::None));
    let closed = |points: Vec<Vector>| Figure {
        outline: Some(polyline(&points, true)),
        inside: None,
        hatched: points,
        ends: None,
    };

    match body {
        Body::Rectangle { corners, radius } => closed(rectangle(corners, radius)),
        Body::Ellipse(ellipse) => closed(ellipse.outline()),
        Body::Circle { center, radius } => Figure {
            outline: Some(Geometry::Circle { center: point(center), radius: radius as u32 }),
            inside: None,
            hatched: Ellipse::circle(center, radius).outline(),
            ends: None,
        },
        Body::EllipseArc { ellipse, start, sweep } => {
            let points = ellipse.flatten(start, sweep);
            let outline = Some(polyline(&points, false));
            Figure { outline, inside: None, hatched: points, ends: None }
        }
        Body::Polyline(mut points) => {
            // With decorations, even lines that end where they start have ends.
            if !decorated && points.len() > 3 && points.first() == points.last() {
                points.pop();
                return closed(points);
            }
            let [Some(&first), Some(&last)] = [points.first(), points.last()] else {
                return Figure { outline: None, inside: None, hatched: points, ends: None };
            };

            let count = points.len();
            if count == 2 && shortened && length(subtract(last, first)) <= depths[0] + depths[1] {
                let ends = Some([(first, angle(last, first)), (last, angle(first, last))]);
                return Figure { outline: None, inside: None, hatched: points, ends };
            }

            // Where the line starts after its decoration, and the direction to there from the next
            // corner. A decoration that covers the first corner follows the line after it.
            let end = |from: Vector, next: Vector, after: Vector, depth: f64| {
                let length = length(subtract(next, from));
                if depth < length {
                    let end = lerp(from, next, depth / length);
                    (end, angle(next, from))
                } else {
                    (next, angle(after, next))
                }
            };
            let corner = |index: usize| points[index.min(count - 1)];
            let corner_back = |index: usize| points[(count - 1).saturating_sub(index)];
            let (start, start_angle) = end(first, corner(1), corner(2), depths[0]);
            let (stop, stop_angle) = end(last, corner_back(1), corner_back(2), depths[1]);
            let ends = Some([(first, start_angle), (last, stop_angle)]);

            let mut outline = points.clone();
            (outline[0], outline[count - 1]) = (start, stop);
            let inside = shortened.then(|| polyline(&points, false));
            Figure { outline: Some(polyline(&outline, false)), inside, hatched: points, ends }
        }
        Body::Arc([start, mid, end]) => {
            let whole = Geometry::Arc { start: point(start), mid: point(mid), end: point(end) };
            match whole.arc_circle() {
                Some(circle) => arc(whole, circle, [start, end], depths),
                // KiCad draws a line between the ends, wherever the middle is.
                None => figure(Body::Polyline(vec![start, end]), endings),
            }
        }
        Body::Bezier(curve) => bezier(curve, endings, depths),
    }
}

fn arc(whole: Geometry, arc: ArcCircle, [start, end]: [Vector; 2], depths: [f64; 2]) -> Figure {
    // Filled like a slice of a pie, rather than along the line between the ends.
    let mut slice = flatten_arc(&arc);
    slice.push(arc.center);
    let inside = Some(polyline(&slice, true));

    let turn = arc.sweep.signum() * FRAC_PI_2;
    let ends = Some([(start, arc.start - turn), (end, arc.start + arc.sweep + turn)]);

    let [from, to] = depths.map(|depth| depth / arc.radius);
    let outline = if from + to == 0.0 {
        Some(whole)
    } else {
        (from + to < arc.sweep.abs()).then(|| {
            let at = |angle: f64| {
                point(on_circle(arc.center, arc.radius, arc.start + angle * arc.sweep.signum()))
            };
            let to = arc.sweep.abs() - to;
            Geometry::Arc { start: at(from), mid: at((from + to) / 2.0), end: at(to) }
        })
    };

    Figure { outline, inside, hatched: slice, ends }
}

fn bezier(curve: Bezier, endings: Option<[Ending; 2]>, depths: [f64; 2]) -> Figure {
    let points = curve.flatten();
    let [first, control1, control2, last] = curve.0;
    if first == last {
        // KiCad does not decorate these, unlike lines that end where they start.
        let outline = Some(polyline(&points[..points.len() - 1], true));
        return Figure { outline, inside: None, hatched: points, ends: None };
    }

    // Decorations line up with the end of what is left of the curve, or, if it reaches all the way
    // to the end, with its direction there.
    let part = curve.inset(depths[0], depths[1]);
    let reach = endings.map_or([0.0; 2], |endings| endings.map(|ending| ending.reach()));
    let direction = |end: Vector, controls: [Vector; 3], reached: Option<Vector>| {
        let from = reached.into_iter().chain(controls).find(|&from| from != end);
        angle(from.unwrap_or(end), end)
    };
    let position = |index: usize| {
        if reach[index] == 0.0 {
            return None;
        }
        let from = [reach[0], 0.0];
        let to = [0.0, reach[1]];
        let inset = curve.inset([from, to][index][0], [from, to][index][1]);
        Some(inset.map_or([last, first][index], |inset| curve.at(inset[index])))
    };
    let ends = Some([
        (first, direction(first, [control1, control2, last], position(0))),
        (last, direction(last, [control2, control1, first], position(1))),
    ]);

    let whole = polyline(&points, false);
    let (outline, inside) = if depths == [0.0; 2] {
        (Some(whole), None)
    } else {
        let part = part.map(|[start, end]| polyline(&curve.part(start, end).flatten(), false));
        (part, Some(whole))
    };
    Figure { outline, inside, hatched: points, ends }
}

/// The corners of a rectangle, clockwise.
fn rectangle([[left, top], [right, bottom]]: [Vector; 2], radius: f64) -> Vec<Vector> {
    let radius = radius.min((right - left) / 2.0).min((bottom - top) / 2.0);
    if radius <= 0.0 {
        return vec![[left, top], [right, top], [right, bottom], [left, bottom]];
    }

    let (left, right) = (left + radius, right - radius);
    let (top, bottom) = (top + radius, bottom - radius);
    let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
    let starts = [PI, -FRAC_PI_2, 0.0, FRAC_PI_2];
    let corner =
        |(center, start)| Ellipse::circle(center, radius).flatten(start, FRAC_PI_2).into_iter();
    corners.into_iter().zip(starts).flat_map(corner).collect()
}

/// The angle of the direction from one point to another, clockwise from the right.
fn angle(from: Vector, to: Vector) -> f64 {
    let [x, y] = subtract(to, from);
    y.atan2(x)
}

fn hatch(
    canvas: &mut Canvas,
    layer: u32,
    style: &ShapeStyle,
    polygon: &[Vector],
    options: &LineOptions,
) {
    let width = match style.stroke.width.iu() {
        0 => options.width.iu(),
        width => width,
    } / 2;
    if width <= 0 || polygon.len() < 3 {
        return;
    }

    let range = |axis: usize| {
        let values = polygon.iter().map(|point| point[axis]);
        values.fold([f64::MAX, f64::MIN], |[min, max], value| [min.min(value), max.max(value)])
    };
    let longer = [range(0), range(1)].map(|[min, max]| max - min).into_iter().fold(0.0, f64::max);
    // In whole units, but shapes can be too large for integers: that of an arc that is almost
    // straight reaches to the center of its circle.
    let mut spacing = f64::from(width) * HATCH_SPACING;
    if (longer / spacing).trunc() > MAX_HATCH_LINES {
        spacing = (longer / MAX_HATCH_LINES).trunc();
    }

    // Down is positive, so the first of these rises to the right.
    let slopes: &[f64] = match style.fill.fill_type {
        FillType::ReverseHatch => &[1.0],
        FillType::CrossHatch => &[-1.0, 1.0],
        _ => &[-1.0],
    };

    // Lines that only touch a corner have no length.
    let lines = slopes.iter().flat_map(|&slope| hatch_lines(polygon, slope, spacing));
    let lines = lines.map(|line| line.map(point)).filter(|[start, end]| start != end);
    let mut drawn = Vec::new();
    for line in lines {
        if !canvas.add_line(&mut drawn, line.into_iter()) {
            break;
        }
    }
    canvas.lines(layer, width as u32, paint(style.fill.color), drawn);
}

/// The parts inside a polygon of evenly spaced lines, which also line up between shapes.
fn hatch_lines(polygon: &[Vector], slope: f64, spacing: f64) -> impl Iterator<Item = [Vector; 2]> {
    // Where the line with this slope through a point crosses the vertical axis.
    let height = move |[x, y]: Vector| y - slope * x;
    let heights = || polygon.iter().copied().map(height);
    let first = (heights().fold(f64::MAX, f64::min) / spacing).ceil() as i64;
    let last = (heights().fold(f64::MIN, f64::max) / spacing).floor() as i64;

    (first..=last).flat_map(move |index| {
        let level = index as f64 * spacing;
        let edges = polygon.iter().zip(polygon.iter().cycle().skip(1));
        let mut crossings: Vec<Vector> = edges
            .filter_map(|(&from, &to)| {
                let (start, end) = (height(from) - level, height(to) - level);
                ((start < 0.0) != (end < 0.0)).then(|| lerp(from, to, start / (start - end)))
            })
            .collect();
        crossings.sort_by(|a, b| a[0].total_cmp(&b[0]));
        crossings.as_chunks().0.to_vec()
    })
}

/// The decoration at one end of a line.
#[derive(Clone, Copy)]
struct Ending {
    style: LineEndingStyle,

    /// Its size along the line and across it.
    size: [i32; 2],

    /// The width of its own outline, or zero.
    stroke_width: i32,

    /// The width of the line.
    line_width: i32,
}

impl Ending {
    fn new(ending: &LineEnding, line_width: Option<u32>) -> Self {
        let line_width = line_width.map_or(0, |width| width as i32);
        let default = SchCoord((f64::from(line_width) * ENDING_SIZE).round() as i32);
        let first = |sizes: [SchCoord; 3]| sizes.into_iter().find(|size| size.iu() > 0);
        let size = [
            first([ending.length, ending.width, default]),
            first([ending.width, ending.length, default]),
        ];

        Self {
            style: ending.style,
            size: size.map(|size| size.map_or(0, SchCoord::iu)),
            stroke_width: ending.stroke.width.iu().max(0),
            line_width,
        }
    }

    /// How much shorter the line is, so that it does not show beyond the decoration.
    fn depth(&self) -> f64 {
        let depth = match self.style {
            LineEndingStyle::None | LineEndingStyle::ArrowOpen => 0,
            LineEndingStyle::Arrow => self.size[0],
            LineEndingStyle::Circle | LineEndingStyle::Square => self.size[0] / 2,
        };
        f64::from((depth - self.stroke_width / 2).max(0))
    }

    /// How far back along a curve the decoration takes its direction from.
    fn reach(&self) -> f64 {
        match self.style {
            LineEndingStyle::ArrowOpen => f64::from(self.size[0]),
            _ => self.depth(),
        }
    }

    fn draw(&self, canvas: &mut Canvas, layer: u32, paint: Paint, end: Vector, angle: f64) {
        let [length, width] = self.size.map(f64::from);
        let [half_length, half_width] = self.size.map(|size| f64::from(size / 2));
        let (sin, cos) = angle.sin_cos();
        let place = |[x, y]: Vector| [end[0] + x * cos - y * sin, end[1] + x * sin + y * cos];
        let corners = |points: &[Vector]| points.iter().copied().map(place).collect::<Vec<_>>();

        if length <= 0.0 || width <= 0.0 {
            return;
        }

        let points = match self.style {
            LineEndingStyle::None => return,
            LineEndingStyle::ArrowOpen => {
                let points = corners(&[[-length, -half_width], [0.0; 2], [-length, half_width]]);
                let width = if self.stroke_width > 0 { self.stroke_width } else { self.line_width };
                let arrow = polyline(&points, false);
                return canvas.stroke(layer, width as u32, paint, arrow);
            }
            LineEndingStyle::Arrow => {
                corners(&[[0.0; 2], [-length, half_width], [-length, -half_width]])
            }
            LineEndingStyle::Square => corners(&[
                [half_length, half_width],
                [half_length, -half_width],
                [-half_length, -half_width],
                [-half_length, half_width],
            ]),
            LineEndingStyle::Circle => {
                Ellipse { center: end, radii: [half_length, half_width], rotation: angle }.outline()
            }
        };

        let width = u32::try_from(self.stroke_width).ok().filter(|&width| width > 0);
        let stroke = width.map(|width| Stroke { width, paint, dashes: Vec::new() });
        canvas.shape(layer, stroke, Some(paint), polyline(&points, true));
    }
}
