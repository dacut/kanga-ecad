//! Curves that scenes have no shape for, as lines.

use {
    kanga_scene::ArcCircle,
    std::f64::consts::{FRAC_PI_2, TAU},
};

/// A position or direction, with *y* pointing down.
pub type Vector = [f64; 2];

/// How far lines may be from the curve they stand for, in schematic units: 2.5 µm.
const TOLERANCE: f64 = 25.0;

/// The most lines that a curve is made of, whatever its size.
const MAX_LINES: f64 = 4096.0;

pub(crate) fn subtract(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1]]
}

/// The point some way along the line from `a` to `b`.
pub(crate) fn lerp(a: Vector, b: Vector, t: f64) -> Vector {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

pub(crate) fn length([x, y]: Vector) -> f64 {
    x.hypot(y)
}

/// The point at an angle on a circle, clockwise from the right.
pub(crate) fn on_circle(center: Vector, radius: f64, angle: f64) -> Vector {
    let (sin, cos) = angle.sin_cos();
    [center[0] + radius * cos, center[1] + radius * sin]
}

/// An ellipse. Angles are in radians and clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ellipse {
    /// The center.
    pub center: Vector,

    /// The two radii.
    pub radii: Vector,

    /// The angle from the right to the first radius.
    pub rotation: f64,
}

impl Ellipse {
    /// A circle.
    pub fn circle(center: Vector, radius: f64) -> Self {
        Self { center, radii: [radius; 2], rotation: 0.0 }
    }

    /// The points on part of the ellipse, both ends included.
    pub fn flatten(&self, start: f64, sweep: f64) -> Vec<Vector> {
        let radius = self.radii[0].abs().max(self.radii[1].abs());
        let step =
            if radius > TOLERANCE { 2.0 * (1.0 - TOLERANCE / radius).acos() } else { FRAC_PI_2 };
        let count = (sweep.abs() / step.min(FRAC_PI_2)).ceil().clamp(1.0, MAX_LINES);
        let (sin, cos) = self.rotation.sin_cos();

        (0..=count as u32)
            .map(|index| {
                let [x, y] = on_circle([0.0; 2], 1.0, start + sweep * f64::from(index) / count);
                let (x, y) = (x * self.radii[0], y * self.radii[1]);
                [self.center[0] + x * cos - y * sin, self.center[1] + x * sin + y * cos]
            })
            .collect()
    }

    /// The points all around, without repeating the first.
    pub fn outline(&self) -> Vec<Vector> {
        let mut points = self.flatten(0.0, TAU);
        points.pop();
        points
    }
}

/// The points on an arc, both ends included.
pub(crate) fn flatten_arc(arc: &ArcCircle) -> Vec<Vector> {
    Ellipse::circle(arc.center, arc.radius).flatten(arc.start, arc.sweep)
}

/// A cubic Bézier curve: its start, two control points, and end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bezier(
    /// The points.
    pub [Vector; 4],
);

/// How many pieces a curve is measured in.
const MEASURES: u32 = 256;

impl Bezier {
    /// The curve's polar form, which gives both the points on it and the control points of its
    /// parts.
    fn polar(&self, t: [f64; 3]) -> Vector {
        let [a, b, c, d] = self.0;
        let (ab, bc, cd) = (lerp(a, b, t[0]), lerp(b, c, t[0]), lerp(c, d, t[0]));
        lerp(lerp(ab, bc, t[1]), lerp(bc, cd, t[1]), t[2])
    }

    /// The point at a position from 0 to 1.
    pub fn at(&self, t: f64) -> Vector {
        self.polar([t; 3])
    }

    /// The part between two positions.
    pub fn part(&self, start: f64, end: f64) -> Self {
        Self([
            self.at(start),
            self.polar([start, start, end]),
            self.polar([start, end, end]),
            self.at(end),
        ])
    }

    /// The points on the curve, both ends included.
    pub fn flatten(&self) -> Vec<Vector> {
        // How far the curve is from a line depends on its second derivative.
        let [a, b, c, d] = self.0;
        let bend = |a: Vector, b: Vector, c: Vector| {
            length([a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]])
        };
        let bend = 6.0 * bend(a, b, c).max(bend(b, c, d));
        let count = (bend / (8.0 * TOLERANCE)).sqrt().ceil().clamp(1.0, MAX_LINES);
        (0..=count as u32).map(|index| self.at(f64::from(index) / count)).collect()
    }

    /// The curve's length up to each of [`MEASURES`] evenly spaced positions.
    fn measure(&self) -> Vec<f64> {
        let mut total = 0.0;
        let mut last = self.0[0];
        let mut lengths = vec![0.0];

        for index in 1..=MEASURES {
            let next = self.at(f64::from(index) / f64::from(MEASURES));
            total += length(subtract(next, last));
            last = next;
            lengths.push(total);
        }
        lengths
    }

    /// The positions that are some way from the start and from the end, or `None` if the curve is
    /// not longer than both together.
    pub fn inset(&self, from_start: f64, from_end: f64) -> Option<[f64; 2]> {
        let lengths = self.measure();
        let total = *lengths.last()?;
        if from_start + from_end >= total {
            return None;
        }

        let position = |target: f64| {
            let next = lengths.partition_point(|&length| length < target).max(1);
            let (low, high) = (lengths[next - 1], lengths[next.min(lengths.len() - 1)]);
            let part = if high > low { (target - low) / (high - low) } else { 0.0 };
            ((next - 1) as f64 + part) / f64::from(MEASURES)
        };
        Some([position(from_start), position(total - from_end)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_are_close_to_their_lines() {
        for radius in [1.0, 30.0, 1000.0, 1e6] {
            let points = Ellipse::circle([5.0, 6.0], radius).outline();
            for pair in points.windows(2) {
                let middle = subtract(lerp(pair[0], pair[1], 0.5), [5.0, 6.0]);
                assert!(radius - length(middle) <= TOLERANCE + 1e-6, "{radius}");
            }
        }
    }

    #[test]
    fn bezier_parts() {
        let curve = Bezier([[0.0, 0.0], [0.0, 900.0], [600.0, 1200.0], [1500.0, 0.0]]);
        let part = curve.part(0.25, 0.75);
        for t in [0.0, 0.3, 0.5, 1.0] {
            let gap = subtract(part.at(t), curve.at(0.25 + t / 2.0));
            assert!(length(gap) < 1e-9);
        }

        // A straight line, along which position and length do not agree.
        let line = Bezier([[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [1000.0, 0.0]]);
        let [start, end] = line.inset(100.0, 200.0).unwrap();
        assert!((line.at(start)[0] - 100.0).abs() < 0.1);
        assert!((line.at(end)[0] - 800.0).abs() < 0.1);
        assert!(line.inset(500.0, 500.0).is_none());
    }
}
