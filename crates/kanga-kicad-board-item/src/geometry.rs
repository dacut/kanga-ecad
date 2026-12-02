//! Outlines: the `(pts ...)` lists of polygons, zones, and custom pad shapes.

use {
    crate::util::{Pt, decode_point, point_list},
    kanga_kicad_sexpr::{Context, DecodeError, EncodeError, List, ListDecoder},
};

/// One step of an outline: a vertex, `(xy x y)`, or an arc through three points,
/// `(arc (start x y) (mid x y) (end x y))`.
///
/// Outlines are kept as written. When loading, KiCad drops a vertex equal to the one before it and
/// turns an arc too small to approximate with more than a chord into its end points; files saved
/// by KiCad are already in that form.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutlinePoint {
    /// A vertex.
    Point(Pt),

    /// An arc from `start` through `mid` to `end`.
    Arc {
        /// Where the arc starts.
        start: Pt,

        /// A point on the arc between its ends.
        mid: Pt,

        /// Where the arc ends.
        end: Pt,
    },
}

impl OutlinePoint {
    /// Reads `(xy ...)` or `(arc ...)`, as KiCad's `parseOutlinePoints` does.
    pub fn decode(d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        match d.head() {
            "xy" => Ok(Self::Point(decode_point(d, ctx)?)),
            "arc" => decode_arc(d, ctx),
            _ => Err(d.unexpected()),
        }
    }

    /// Writes `(xy ...)` or `(arc ...)`.
    pub fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        match self {
            Self::Point(point) => point_list("xy", point, ctx),
            Self::Arc { start, mid, end } => Ok(List::named("arc")?
                .with(point_list("start", start, ctx)?)
                .with(point_list("mid", mid, ctx)?)
                .with(point_list("end", end, ctx)?)),
        }
    }
}

/// Reads the children of `(arc ...)` in any order; each of `start`, `mid`, and `end` is required,
/// and the last of a repeated one counts.
fn decode_arc(mut d: ListDecoder<'_>, ctx: &Context) -> Result<OutlinePoint, DecodeError> {
    let (mut start, mut mid, mut end) = (None, None, None);
    let arc = d.clone();

    for child in d.children() {
        let child = child?;

        match child.head() {
            "start" => start = Some(decode_point(child, ctx)?),
            "mid" => mid = Some(decode_point(child, ctx)?),
            "end" => end = Some(decode_point(child, ctx)?),
            _ => return Err(child.unexpected()),
        }
    }

    Ok(OutlinePoint::Arc {
        start: start.ok_or_else(|| arc.missing("start"))?,
        mid: mid.ok_or_else(|| arc.missing("mid"))?,
        end: end.ok_or_else(|| arc.missing("end"))?,
    })
}

/// Reads the children of `(pts ...)`.
pub fn decode_outline(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Vec<OutlinePoint>, DecodeError> {
    d.children().map(|child| OutlinePoint::decode(child?, ctx)).collect()
}

/// Builds `(pts ...)`, as KiCad's `formatPolyPts` does.
pub fn encode_outline(points: &[OutlinePoint], ctx: &Context) -> Result<List, EncodeError> {
    points.iter().try_fold(List::named("pts")?, |list, point| Ok(list.with(point.encode(ctx)?)))
}

/// Whether an arc through `start`, `mid`, and `end` is a straight line, as KiCad's
/// `IsStraightArc` decides: its points lie on a line, or so nearly that its center falls outside
/// the range of board coordinates. An arc whose ends meet is not straight.
pub(crate) fn is_straight_arc(start: Pt, mid: Pt, end: Pt) -> bool {
    if start == end {
        return false;
    }

    let (sx, sy) = (i128::from(start.x.iu()), i128::from(start.y.iu()));
    let b = (i128::from(mid.x.iu()) - sx, i128::from(mid.y.iu()) - sy);
    let c = (i128::from(end.x.iu()) - sx, i128::from(end.y.iu()) - sy);
    let cross = b.0 * c.1 - b.1 * c.0;

    if cross == 0 {
        return true;
    }

    // Points that are close together have their center among them (`degenerateArcCenter`).
    let points = [start, mid, end].map(|p| (f64::from(p.x.iu()), f64::from(p.y.iu())));
    let extent = |coord: fn(&(f64, f64)) -> f64| {
        let values = points.map(|p| coord(&p));
        values.iter().copied().fold(f64::MIN, f64::max)
            - values.iter().copied().fold(f64::MAX, f64::min)
    };

    if extent(|p| p.0) < CLUSTER_EXTENT && extent(|p| p.1) < CLUSTER_EXTENT {
        return false;
    }

    let [p0, p1, p2] = points;
    let coincident = |a: (f64, f64), b: (f64, f64)| {
        (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) < COINCIDENT_RADIUS * COINCIDENT_RADIUS
    };

    if coincident(p0, p1) || coincident(p1, p2) || coincident(p0, p2) {
        return false;
    }

    // The center, rounded once from exact integer numerators, as in `unclampedArcCenter`.
    let d = cross * 2;
    let (b2, c2) = (b.0 * b.0 + b.1 * b.1, c.0 * c.0 + c.1 * c.1);
    let dd = d as f64;
    let center =
        ((sx * d + b2 * c.1 - c2 * b.1) as f64 / dd, (sy * d + c2 * b.0 - b2 * c.0) as f64 / dd);
    let (x, y) = snap_arc_center(center, points);
    let (min, max) = (f64::from(i32::MIN) + 100.0, f64::from(i32::MAX) - 100.0);
    !((min..=max).contains(&x) && (min..=max).contains(&y))
}

/// Points of an arc spanning less than this (in board units) in both directions are clustered.
const CLUSTER_EXTENT: f64 = 5.0;

/// Points of an arc closer than this (in board units) coincide.
const COINCIDENT_RADIUS: f64 = 2.0;

/// Moves an arc's center to a multiple of 100 or 10 board units if it is still as far from the
/// points to within one unit, as KiCad's `snapArcCenter` does.
fn snap_arc_center(center: (f64, f64), points: [(f64, f64); 3]) -> (f64, f64) {
    const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

    if !(center.0.abs() < MAX_EXACT_INTEGER && center.1.abs() < MAX_EXACT_INTEGER) {
        return center;
    }

    let radii_agree = |candidate: (f64, f64)| {
        let radii = points.map(|p| (candidate.0 - p.0).hypot(candidate.1 - p.1));
        let max = radii.iter().copied().fold(f64::MIN, f64::max);
        let min = radii.iter().copied().fold(f64::MAX, f64::min);
        max - min <= 1.0
    };

    for grid in [100.0, 10.0] {
        let snap = |value: f64| (value / grid + 0.5).floor() * grid;
        let candidate = (snap(center.0), snap(center.1));

        if radii_agree(candidate) {
            return candidate;
        }
    }

    center
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::PcbCoord,
        kanga_kicad_sexpr::{Value, parse},
    };

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<Vec<OutlinePoint>, DecodeError> {
        let value = parse(src).unwrap();
        decode_outline(ListDecoder::new(&value, "pts").unwrap(), &CTX)
    }

    #[test]
    fn round_trip() {
        let src = "(pts (xy 1 2) (arc (start 0 0) (mid 1 1) (end 2 0)) (xy -0.5 0.000001))";
        let points = decode(src).unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(points[2], OutlinePoint::Point(Pt::new(PcbCoord(-500_000), PcbCoord(1))));
        assert_eq!(Value::from(encode_outline(&points, &CTX).unwrap()).to_string(), src);

        // Arc children may come in any order.
        let reordered = decode("(pts (arc (end 2 0) (start 0 0) (mid 1 1)))").unwrap();
        assert_eq!(reordered[0], points[1]);
    }

    #[test]
    fn errors() {
        assert!(decode("(pts (xy 1))").is_err());
        assert!(decode("(pts (xy 1 2 3))").is_err());
        assert!(decode("(pts (arc (start 0 0) (end 1 1)))").is_err());
        assert!(decode("(pts (arc (start 0 0) (mid 1 1) (end 2 0) (bulge 1)))").is_err());
        assert!(decode("(pts (point 1 2))").is_err());
        assert!(decode("(pts xy)").is_err());
    }
}
