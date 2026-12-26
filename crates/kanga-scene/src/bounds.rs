//! The area shapes cover.

use {
    crate::{Geometry, Point, Scene, Shape},
    std::f64::consts::{FRAC_PI_2, PI, TAU},
};

/// A rectangle.
///
/// Arcs can reach farther than any coordinate can express. Sides and sizes that do not fit are the
/// closest number that does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bounds {
    /// The smallest *x*.
    pub left: i64,

    /// The smallest *y*.
    pub top: i64,

    /// The largest *x*.
    pub right: i64,

    /// The largest *y*.
    pub bottom: i64,
}

impl Bounds {
    /// The distance from left to right.
    pub const fn width(&self) -> i64 {
        self.right.saturating_sub(self.left)
    }

    /// The distance from top to bottom.
    pub const fn height(&self) -> i64 {
        self.bottom.saturating_sub(self.top)
    }

    /// The smallest rectangle around this one and another.
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// This rectangle with each side moved out by a distance.
    pub const fn inflate(self, distance: i64) -> Self {
        Self {
            left: self.left.saturating_sub(distance),
            top: self.top.saturating_sub(distance),
            right: self.right.saturating_add(distance),
            bottom: self.bottom.saturating_add(distance),
        }
    }

    fn of_point(point: Point) -> Self {
        let (x, y) = (i64::from(point.x), i64::from(point.y));
        Self { left: x, top: y, right: x, bottom: y }
    }

    fn of_points<'a>(points: impl IntoIterator<Item = &'a Point>) -> Option<Self> {
        points.into_iter().copied().map(Self::of_point).reduce(Self::union)
    }
}

impl Scene {
    /// The area that all shapes cover, or `None` if there are none.
    pub fn bounds(&self) -> Option<Bounds> {
        let shapes = self.items.iter().flat_map(|item| &item.shapes);
        shapes.filter_map(Shape::bounds).reduce(Bounds::union)
    }
}

impl Shape {
    /// The area the shape covers, including the width of its lines, or `None` if it has no points.
    pub fn bounds(&self) -> Option<Bounds> {
        let width = self.stroke.as_ref().map_or(0, |stroke| stroke.width);
        Some(self.geometry.bounds()?.inflate(i64::from(width.div_ceil(2))))
    }
}

impl Geometry {
    /// The area inside the shape's outline, or `None` if it has no points.
    pub fn bounds(&self) -> Option<Bounds> {
        match self {
            Self::Polyline { points, .. } => Bounds::of_points(points),
            Self::Lines(lines) => Bounds::of_points(lines.iter().flatten()),
            Self::Circle { center, radius } => {
                Some(Bounds::of_point(*center).inflate(i64::from(*radius)))
            }
            Self::Arc { start, mid, end } => Some(arc_bounds(*start, *mid, *end)),
            Self::Image { corners, .. } => {
                let corners @ [start, across, down] = corners.map(Bounds::of_point);
                let fourth = Bounds {
                    left: across.left + down.left - start.left,
                    top: across.top + down.top - start.top,
                    right: across.left + down.left - start.left,
                    bottom: across.top + down.top - start.top,
                };
                corners.into_iter().chain([fourth]).reduce(Bounds::union)
            }
        }
    }

    /// The circle an arc is part of, and which part. `None` for other shapes, and for arcs whose
    /// points are on one line.
    pub fn arc_circle(&self) -> Option<ArcCircle> {
        match self {
            Self::Arc { start, mid, end } => ArcCircle::through(*start, *mid, *end),
            _ => None,
        }
    }
}

/// An arc described by its circle. Angles are in radians, clockwise from the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcCircle {
    /// The circle's center.
    pub center: [f64; 2],

    /// The circle's radius.
    pub radius: f64,

    /// The angle at which the arc starts.
    pub start: f64,

    /// The angle from the arc's start to its end: positive if it goes clockwise, and negative if
    /// counterclockwise.
    pub sweep: f64,
}

impl ArcCircle {
    fn through(start: Point, mid: Point, end: Point) -> Option<Self> {
        let area = turn(start, mid, end);
        if area == 0 {
            return None;
        }

        // Relative to the first point, which keeps the numbers small.
        let relative = |p: Point| {
            [(p.x, start.x), (p.y, start.y)].map(|(to, from)| i128::from(to) - i128::from(from))
        };
        let ([bx, by], [cx, cy]) = (relative(mid), relative(end));
        let (b_squared, c_squared) = (bx * bx + by * by, cx * cx + cy * cy);
        let scale = 2.0 * area as f64;
        let x = (cy * b_squared - by * c_squared) as f64 / scale;
        let y = (bx * c_squared - cx * b_squared) as f64 / scale;

        // The angle between the lines from the middle point to the ends gives the sweep. Subtracting
        // the angles of the ends would too, but for a large, nearly straight arc they are so close
        // that rounding could put them in the wrong order, giving almost a full circle.
        let dot = bx * (bx - cx) + by * (by - cy);
        let sweep = 2.0 * (area.abs() as f64).atan2(-dot as f64);

        Some(Self {
            center: [x + f64::from(start.x), y + f64::from(start.y)],
            radius: x.hypot(y),
            start: (-y).atan2(-x),
            sweep: if area > 0 { sweep } else { -sweep },
        })
    }

    /// Whether the arc passes through the point at an angle.
    fn contains(&self, angle: f64) -> bool {
        if self.sweep > 0.0 {
            (angle - self.start).rem_euclid(TAU) < self.sweep
        } else {
            (self.start - angle).rem_euclid(TAU) < -self.sweep
        }
    }
}

/// Twice the area of the triangle between three points: positive if they go clockwise, as seen with
/// *y* pointing down.
fn turn(a: Point, b: Point, c: Point) -> i128 {
    let difference = |a: i32, b: i32| i128::from(a) - i128::from(b);
    difference(b.x, a.x) * difference(c.y, a.y) - difference(b.y, a.y) * difference(c.x, a.x)
}

fn arc_bounds(start: Point, mid: Point, end: Point) -> Bounds {
    let ends = Bounds::of_point(start).union(Bounds::of_point(end));
    let mut bounds = ends.union(Bounds::of_point(mid));

    // The arc may also reach the sides of its circle.
    if let Some(arc) = ArcCircle::through(start, mid, end) {
        let (start_x, start_y) = (f64::from(start.x), f64::from(start.y));
        let (x, y) = (start_x - arc.center[0], start_y - arc.center[1]);

        // How much farther the circle reaches than the start does in some direction, given how far
        // the start is from the center in that direction and across it. This is the radius less the
        // first distance, but subtracting numbers so close would lose what matters.
        let beyond = |along: f64, across: f64| {
            if along > 0.0 { across * across / (arc.radius + along) } else { arc.radius - along }
        };

        if arc.contains(0.0) {
            bounds.right = bounds.right.max((start_x + beyond(x, y)).ceil() as i64);
        }
        if arc.contains(FRAC_PI_2) {
            bounds.bottom = bounds.bottom.max((start_y + beyond(y, x)).ceil() as i64);
        }
        if arc.contains(PI) {
            bounds.left = bounds.left.min((start_x - beyond(-x, y)).floor() as i64);
        }
        if arc.contains(-FRAC_PI_2) {
            bounds.top = bounds.top.min((start_y - beyond(-y, x)).floor() as i64);
        }
    }

    bounds
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{Paint, Stroke},
    };

    fn point(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    fn arc(points: [[i32; 2]; 3]) -> Geometry {
        let [start, mid, end] = points.map(|[x, y]| point(x, y));
        Geometry::Arc { start, mid, end }
    }

    fn sides(geometry: &Geometry) -> [i64; 4] {
        let bounds = geometry.bounds().unwrap();
        [bounds.left, bounds.top, bounds.right, bounds.bottom]
    }

    #[test]
    fn arcs() {
        // Points on a circle of radius 50 around the origin.
        assert_eq!(sides(&arc([[50, 0], [30, 40], [0, 50]])), [0, 0, 50, 50]);
        assert_eq!(sides(&arc([[30, 40], [0, 50], [-30, 40]])), [-30, 40, 30, 50]);
        assert_eq!(sides(&arc([[-30, 40], [0, -50], [30, 40]])), [-50, -50, 50, 40]);
        assert_eq!(sides(&arc([[30, 40], [0, -50], [-30, 40]])), [-50, -50, 50, 40]);

        // A straight one.
        assert_eq!(sides(&arc([[0, 0], [5, 5], [10, 10]])), [0, 0, 10, 10]);
        assert_eq!(arc([[0, 0], [5, 5], [10, 10]]).arc_circle(), None);
    }

    #[test]
    fn arc_circles() {
        let quarter = arc([[150, 0], [130, 40], [100, 50]]).arc_circle().unwrap();
        assert_eq!((quarter.center, quarter.radius, quarter.start), ([100.0, 0.0], 50.0, 0.0));
        assert!((quarter.sweep - FRAC_PI_2).abs() < 1e-12);

        let rest = arc([[150, 0], [100, -50], [100, 50]]).arc_circle().unwrap();
        assert_eq!((rest.center, rest.radius, rest.start), ([100.0, 0.0], 50.0, 0.0));
        assert!((rest.sweep - (FRAC_PI_2 - TAU)).abs() < 1e-12);
    }

    #[test]
    fn extreme_arcs() {
        let (min, max) = (i32::MIN, i32::MAX);
        sides(&arc([[min, min], [max, min], [max, max]]));
        sides(&arc([[min, 0], [0, 1], [max, 0]]));

        // As close to straight as it gets.
        let flat = arc([[min, min], [-1, 0], [max, max]]).arc_circle().unwrap();
        assert!(flat.sweep.abs() > 0.0 && flat.sweep.abs() < 1e-9);
    }

    /// The circles are so large that rounding their radius changes these.
    #[test]
    fn nearly_flat_arcs() {
        let far = 2_000_000_000;
        assert_eq!(
            sides(&arc([[-far, 0], [1_000_000_000, 10], [far, 0]])),
            [-far, 0, far, 14].map(i64::from)
        );
        assert_eq!(
            sides(&arc([[-far, 0], [1_000_000_000, -10], [far, 0]])),
            [-far, -14, far, 0].map(i64::from)
        );
        assert_eq!(
            sides(&arc([[0, -far], [10, 1_000_000_000], [0, far]])),
            [0, -far, 14, far].map(i64::from)
        );
        assert_eq!(
            sides(&arc([[0, -far], [-10, 1_000_000_000], [0, far]])),
            [-14, -far, 0, far].map(i64::from)
        );
    }

    /// Nearly a full circle, through points almost on a line.
    #[test]
    fn arcs_beyond_all_coordinates() {
        let (min, max) = (i32::MIN, i32::MAX);
        let shape = Shape {
            layer: 0,
            stroke: Some(Stroke { width: u32::MAX, paint: Paint::Layer, dashes: Vec::new() }),
            fill: None,
            geometry: arc([[min, min], [max, max - 1], [max - 1, max - 2]]),
        };
        let bounds = shape.bounds().unwrap();
        assert_eq!((bounds.left, bounds.width()), (i64::MIN, i64::MAX));
    }

    #[test]
    fn line_width_counts() {
        let shape = Shape {
            layer: 0,
            stroke: Some(Stroke { width: 5, paint: Paint::Layer, dashes: Vec::new() }),
            fill: None,
            geometry: Geometry::Circle { center: point(10, 0), radius: 4 },
        };
        assert_eq!(shape.bounds(), Some(Bounds { left: 3, top: -7, right: 17, bottom: 7 }));
    }

    #[test]
    fn images() {
        let corners = [point(10, 0), point(40, 30), point(0, 10)];
        assert_eq!(sides(&Geometry::Image { image: 0, corners, opacity: 255 }), [0, 0, 40, 40]);
    }

    #[test]
    fn nothing_has_no_bounds() {
        assert_eq!(Scene::default().bounds(), None);
        assert_eq!(Geometry::Lines(vec![Vec::new()]).bounds(), None);
    }
}
