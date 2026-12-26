//! Finding the points on segments.

use {
    crate::{area::turn, geometry::Position},
    kanga_kicad_common::{Budget, Loan, OverBudget},
};

/// How far from a segment a point can be to lie on it, or a bit more, along each axis.
const REACH: i64 = 2;

/// The most points that are looked at one by one.
const FEW: usize = 8;

/// Points in a tree of boxes, which finds those near a segment without looking at all others.
///
/// On a sheet with `n` points, a segment that goes along an axis meets on the order of `sqrt(n)`
/// boxes at the most, besides those with points on it, and a short one only a few.
pub(crate) struct PointTree<'a> {
    /// The points with their indices. Those of each box are together.
    points: Vec<(Position, usize)>,

    /// The boxes, each before the two halves of it.
    boxes: Vec<PointBox>,

    _loan: Loan<'a>,
}

struct PointBox {
    low: Position,
    high: Position,

    /// Where the second half is among the boxes, if this has halves.
    second: Option<usize>,
}

impl<'a> PointTree<'a> {
    pub(crate) fn new(
        points: impl ExactSizeIterator<Item = Position>,
        budget: &'a Budget,
    ) -> Result<Self, OverBudget> {
        // Boxes have at least half of the points they could, and there is one for each two of them.
        // The list can have room for twice as many.
        let bytes = size_of::<(Position, usize)>() + 4 * size_of::<PointBox>().div_ceil(FEW / 2);
        let _loan = budget.lend(points.len().saturating_mul(bytes).saturating_add(1_000))?;
        let mut points: Vec<_> = points.enumerate().map(|(index, point)| (point, index)).collect();
        let mut boxes = Vec::new();
        divide(&mut points, false, &mut boxes);
        Ok(Self { points, boxes, _loan })
    }

    /// Gives the indices of all points that are at most [`REACH`] from the segment `a`–`b`, and
    /// some that are not, until `found` returns an error.
    pub(crate) fn near<E>(
        &self,
        a: Position,
        b: Position,
        found: &mut impl FnMut(Position, usize) -> Result<(), E>,
    ) -> Result<(), E> {
        if self.points.is_empty() { Ok(()) } else { self.near_in(0, &self.points, (a, b), found) }
    }

    /// The same for the box at `index`, which has `points`.
    fn near_in<E>(
        &self,
        index: usize,
        points: &[(Position, usize)],
        segment: (Position, Position),
        found: &mut impl FnMut(Position, usize) -> Result<(), E>,
    ) -> Result<(), E> {
        let area = &self.boxes[index];
        if !area.is_near(segment) {
            return Ok(());
        }
        let Some(second) = area.second else {
            return points.iter().try_for_each(|&(point, index)| found(point, index));
        };
        let (first_points, second_points) = points.split_at(points.len() / 2);
        self.near_in(index + 1, first_points, segment, found)?;
        self.near_in(second, second_points, segment, found)
    }
}

/// Adds the box around `points` and those in it, which are divided by turns along each axis.
fn divide(points: &mut [(Position, usize)], by_y: bool, boxes: &mut Vec<PointBox>) {
    let Some(&(first, _)) = points.first() else { return };
    let index = boxes.len();
    let (mut low, mut high) = (first, first);
    for ((x, y), _) in points.iter() {
        low = (low.0.min(*x), low.1.min(*y));
        high = (high.0.max(*x), high.1.max(*y));
    }
    boxes.push(PointBox { low, high, second: None });

    if points.len() > FEW {
        let middle = points.len() / 2;
        points
            .select_nth_unstable_by_key(middle, |&((x, y), _)| if by_y { (y, x) } else { (x, y) });
        let (first, second) = points.split_at_mut(middle);
        divide(first, !by_y, boxes);
        boxes[index].second = Some(boxes.len());
        divide(second, !by_y, boxes);
    }
}

impl PointBox {
    /// Whether a point in the box can be near a segment.
    fn is_near(&self, (a, b): (Position, Position)) -> bool {
        let low = (self.low.0 - REACH, self.low.1 - REACH);
        let high = (self.high.0 + REACH, self.high.1 + REACH);
        if a.0.max(b.0) < low.0
            || a.0.min(b.0) > high.0
            || a.1.max(b.1) < low.1
            || a.1.min(b.1) > high.1
        {
            return false;
        }
        // It is not if all corners are on one side of the line.
        let corners = [low, (low.0, high.1), (high.0, low.1), high];
        let sides = corners.map(|corner| turn(a, b, corner).signum());
        sides != [1; 4] && sides != [-1; 4]
    }
}

#[cfg(test)]
mod tests {
    use {super::*, crate::area::squared_distance};

    #[test]
    fn as_if_all_were_looked_at() {
        let mut state = 1_u64;
        let mut random = |max: u64| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (state >> 33) as i64 % max as i64
        };
        let budget = Budget::unlimited();
        for (count, size) in [(0, 10), (1, 10), (8, 10), (9, 10), (200, 30), (1_000, 1_000)] {
            let points: Vec<Position> =
                (0..count).map(|_| (random(size), random(size) - size as i64 / 2)).collect();
            let tree = PointTree::new(points.iter().copied(), &budget).unwrap();
            for turn in 0..300 {
                let a = (random(size), random(size) - size as i64 / 2);
                let b = match turn % 4 {
                    0 => (a.0, random(size)),
                    1 => (random(size), a.1),
                    2 => a,
                    _ => (random(size), random(size)),
                };
                let is_on = |point| squared_distance(a, b, point) <= 3;
                let mut found = Vec::new();
                let result: Result<(), ()> = tree.near(a, b, &mut |point, index| {
                    assert_eq!(points[index], point);
                    if is_on(point) {
                        found.push(index);
                    }
                    Ok(())
                });
                assert!(result.is_ok());
                found.sort_unstable();
                let all: Vec<_> = (0..count).filter(|&index| is_on(points[index])).collect();
                assert_eq!(found, all, "{a:?} {b:?}");
            }
        }
    }

    /// Few points are looked at that are not on the segment, whichever way all of them go.
    #[test]
    fn many_segments() {
        const COUNT: i64 = 10_000;
        let budget = Budget::unlimited();
        for step in [(0, 10), (10, 0), (10, 10)] {
            let at = |index: i64| (index * step.0, index * step.1);
            let tree = PointTree::new((0..COUNT as usize).map(|i| at(i as i64)), &budget).unwrap();
            let mut looked_at = 0;
            for index in 0..COUNT {
                let mut look = |_, _| {
                    looked_at += 1;
                    Ok::<(), ()>(())
                };
                tree.near(at(index), at(index + 1), &mut look).unwrap();
            }
            assert!(looked_at < 30 * COUNT, "{looked_at}");
        }
    }
}
