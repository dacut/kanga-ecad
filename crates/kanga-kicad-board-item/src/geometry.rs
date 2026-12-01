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
