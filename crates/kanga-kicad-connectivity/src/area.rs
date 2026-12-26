//! The areas that rules apply to.

use crate::geometry::Position;

/// An area with straight edges.
#[derive(Clone, Debug)]
pub(crate) struct Area {
    corners: Vec<Position>,
}

impl Area {
    /// The area with these corners, of which the last is joined to the first.
    pub fn new(corners: Vec<Position>) -> Self {
        Self { corners }
    }

    fn edges(&self) -> impl Iterator<Item = (Position, Position)> {
        let next = self.corners.iter().cycle().skip(1);
        self.corners.iter().copied().zip(next.copied())
    }

    /// Whether `point` is at most `distance` from the edge.
    pub fn has_on_edge(&self, point: Position, distance: i64) -> bool {
        self.edges().any(|(a, b)| squared_distance(a, b, point) <= squared(distance))
    }

    /// Whether `point` is inside or on the edge.
    pub fn contains(&self, point: Position) -> bool {
        self.has_on_edge(point, 0) || self.has_inside(point)
    }

    fn has_inside(&self, (x, y): Position) -> bool {
        // Counts the edges to one side of the point.
        let crossed = self.edges().filter(|&(a, b)| {
            let (low, high) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            low.1 <= y && y < high.1 && turn(low, high, (x, y)) > 0
        });
        crossed.count() % 2 == 1
    }

    /// Whether any of a line from `start` to `end` that reaches `reach` to each side is inside.
    pub fn touches_segment(&self, start: Position, end: Position, reach: i64) -> bool {
        self.contains(start)
            || self.edges().any(|(a, b)| {
                let between = [
                    squared_distance(a, b, start),
                    squared_distance(a, b, end),
                    squared_distance(start, end, a),
                    squared_distance(start, end, b),
                ];
                between.iter().any(|&distance| distance == 0 || distance < squared(reach))
                    || (turn(a, b, start).signum() * turn(a, b, end).signum() < 0
                        && turn(start, end, a).signum() * turn(start, end, b).signum() < 0)
            })
    }
}

fn squared(distance: i64) -> i128 {
    i128::from(distance).pow(2)
}

/// Which way the path from `a` over `b` to `c` turns, by the sign: zero if it is straight.
pub(crate) fn turn(a: Position, b: Position, c: Position) -> i128 {
    let (ab_x, ab_y) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ac_x, ac_y) = (i128::from(c.0 - a.0), i128::from(c.1 - a.1));
    ab_x * ac_y - ab_y * ac_x
}

/// The square of the distance from `point` to the segment `a`–`b`, rounded as KiCad's
/// `SEG::SquaredDistance` does.
pub(crate) fn squared_distance(a: Position, b: Position, point: Position) -> i128 {
    let (ab_x, ab_y) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ap_x, ap_y) = (i128::from(point.0 - a.0), i128::from(point.1 - a.1));
    let e = ap_x * ab_x + ap_y * ab_y;
    if e <= 0 {
        return ap_x * ap_x + ap_y * ap_y;
    }

    let f = ab_x * ab_x + ab_y * ab_y;
    if e >= f {
        let (bp_x, bp_y) = (i128::from(point.0 - b.0), i128::from(point.1 - b.1));
        return bp_x * bp_x + bp_y * bp_y;
    }
    let cross = turn(a, b, point) as f64;
    (cross * cross / f as f64).round() as i128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_and_outside() {
        // An L.
        let corners = [(0, 0), (100, 0), (100, 50), (50, 50), (50, 100), (0, 100)];
        let mut reversed = corners;
        reversed.reverse();
        for area in [Area::new(corners.into()), Area::new(reversed.into())] {
            for point in [(10, 10), (99, 49), (0, 0), (50, 75), (100, 25), (25, 50), (49, 50)] {
                assert!(area.contains(point), "{point:?}");
            }
            for point in [(75, 75), (-1, 50), (101, 0), (150, 50), (-10, 0), (-10, 100)] {
                assert!(!area.contains(point), "{point:?}");
            }

            assert!(area.has_on_edge((105, 25), 5) && !area.has_on_edge((106, 25), 5));
            assert!(area.has_on_edge((97, 25), 5) && !area.has_on_edge((25, 25), 5));

            // Through it, from it, to it, along it, and past it.
            for (start, end) in [
                ((-10, 25), (110, 25)),
                ((10, 10), (500, 500)),
                ((500, 25), (10, 25)),
                ((100, -50), (100, 500)),
            ] {
                assert!(area.touches_segment(start, end, 0), "{start:?} {end:?}");
            }
            assert!(!area.touches_segment((103, 0), (103, 50), 3));
            assert!(area.touches_segment((103, 0), (103, 50), 4));
            assert!(!area.touches_segment((60, 60), (90, 90), 5));
        }
        assert!(!Area::new(Vec::new()).contains((0, 0)));
    }
}
