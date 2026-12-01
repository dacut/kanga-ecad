//! The shapes a custom pad is made of: `(primitives (gr_poly ...) ...)`.

use {
    kanga_kicad_board_item::{
        DEFAULT_LINE_WIDTH, Shape, ShapeFill, ShapeGeometry, encode_outline, point_list,
    },
    kanga_kicad_common::PcbCoord,
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FileFormat, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
};

/// One shape of a custom pad, relative to the pad: `(gr_line ...)`, `(gr_rect ...)`,
/// `(gr_circle ...)`, `(gr_arc ...)`, `(gr_poly ...)`, or `(gr_curve ...)`.
///
/// A primitive has no layer or UUID of its own; it is written with `(width w)` rather than a
/// stroke, and with `(fill yes)` or `(fill no)` for rectangles, circles, and polygons.
#[derive(Clone, Debug, PartialEq)]
pub struct PadPrimitive {
    /// The geometry: a line, rectangle, circle, arc, polygon, or Bézier curve. As with shapes on
    /// a board, a rectangle's corners are ordered when read.
    pub geometry: ShapeGeometry,

    /// The width of the outline. A shape that is not filled always has one; one without is read
    /// with [`DEFAULT_LINE_WIDTH`], as KiCad does.
    pub width: PcbCoord,

    /// Whether a rectangle, circle, or polygon is filled. Always false for other shapes.
    pub filled: bool,

    /// Whether this is a guide rather than part of the copper, written without a width: a
    /// rectangle where the pad number is drawn (`gr_bbox`), or a line giving the direction of
    /// thermal spokes (`gr_vector`). Only lines and rectangles can be guides.
    pub proxy: bool,
}

impl PadPrimitive {
    /// The heads of primitives, as KiCad's `parsePAD_primitives` accepts them.
    const HEADS: [&'static str; 8] = [
        "gr_arc",
        "gr_line",
        "gr_circle",
        "gr_rect",
        "gr_poly",
        "gr_curve",
        "gr_bbox",
        "gr_vector",
    ];

    /// Reads the primitives in `(primitives ...)`.
    pub(crate) fn decode_list(
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<Vec<Self>, DecodeError> {
        let mut primitives = Vec::new();

        while let Some(value) = d.next_value() {
            primitives.push(Self::from_sexpr(value, ctx)?);
        }

        Ok(primitives)
    }

    /// Builds `(primitives ...)`.
    pub(crate) fn encode_list(primitives: &[Self], ctx: &Context) -> Result<List, EncodeError> {
        primitives.iter().try_fold(List::named("primitives")?, |list, primitive| {
            Ok(list.with(primitive.to_sexpr(ctx)?))
        })
    }

    /// The head written for the primitive.
    fn head(&self) -> Result<&'static str, EncodeError> {
        let head = match (&self.geometry, self.proxy) {
            (ShapeGeometry::Line { .. }, false) => "gr_line",
            (ShapeGeometry::Line { .. }, true) => "gr_vector",
            (ShapeGeometry::Rect { .. }, false) => "gr_rect",
            (ShapeGeometry::Rect { .. }, true) => "gr_bbox",
            (_, true) => {
                return Err(EncodeError::Invalid(
                    "only lines and rectangles can be pad primitive guides".to_owned(),
                ));
            }
            (ShapeGeometry::Circle { .. }, false) => "gr_circle",
            (ShapeGeometry::Arc { .. }, false) => "gr_arc",
            (ShapeGeometry::Poly { .. }, false) => "gr_poly",
            (ShapeGeometry::Bezier { .. }, false) => "gr_curve",
            (ShapeGeometry::Ellipse { .. } | ShapeGeometry::EllipseArc { .. }, false) => {
                return Err(EncodeError::Invalid("pad primitives cannot be ellipses".to_owned()));
            }
        };

        Ok(head)
    }
}

/// Reads a primitive as KiCad does, with its shape parser and no parent: a rectangle's corners
/// are ordered as on a board.
///
/// What KiCad does not write for a primitive is normalized so that it reads back the same: a
/// guide's width is zero if it is filled and [`DEFAULT_LINE_WIDTH`] otherwise, a guide has no
/// corner radius, and an unfilled primitive without a width gets [`DEFAULT_LINE_WIDTH`].
impl FromSexpr for PadPrimitive {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let head = ListDecoder::any(value)?.head();

        if !Self::HEADS.contains(&head) {
            return Err(DecodeError::expected(
                "gr_line, gr_arc, gr_circle, gr_curve, gr_rect, gr_bbox, gr_poly, or gr_vector",
                value,
            ));
        }

        let shape = Shape::from_sexpr(value, &ctx.with_format(FileFormat::Board))?;
        let proxy = matches!(head, "gr_bbox" | "gr_vector");
        let filled = shape.fill == ShapeFill::Solid;
        let mut geometry = shape.geometry;
        let mut width = shape.stroke.width;

        if proxy {
            width = if filled { PcbCoord::ZERO } else { DEFAULT_LINE_WIDTH };

            if let ShapeGeometry::Rect { corner_radius, .. } = &mut geometry {
                *corner_radius = PcbCoord::ZERO;
            }
        } else if !filled && width <= PcbCoord::ZERO {
            // A hatched fill is kept by the shape parser but written as no fill.
            width = DEFAULT_LINE_WIDTH;
        }

        Ok(Self { geometry, width, filled, proxy })
    }
}

/// Writes a primitive as KiCad's pad writer does.
impl ToSexpr for PadPrimitive {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named(self.head()?)?;

        match &self.geometry {
            ShapeGeometry::Line { start, end } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("end", end, ctx)?);
            }
            ShapeGeometry::Rect { start, end, corner_radius } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("end", end, ctx)?);

                if !self.proxy && *corner_radius > PcbCoord::ZERO {
                    list.push(pair("radius", corner_radius, ctx)?);
                }
            }
            ShapeGeometry::Circle { center, end } => {
                list.push(point_list("center", center, ctx)?);
                list.push(point_list("end", end, ctx)?);
            }
            ShapeGeometry::Arc { start, mid, end } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("mid", mid, ctx)?);
                list.push(point_list("end", end, ctx)?);
            }
            ShapeGeometry::Poly { points } => {
                // KiCad writes nothing for a polygon without points, leaving the file unreadable.
                if points.is_empty() {
                    return Err(EncodeError::Invalid(
                        "a pad primitive polygon has no points".to_owned(),
                    ));
                }

                list.push(encode_outline(points, ctx)?);
            }
            ShapeGeometry::Bezier { start, control1, control2, end } => {
                let pts = [start, control1, control2, end]
                    .into_iter()
                    .try_fold(List::named("pts")?, |pts, point| {
                        Ok::<_, EncodeError>(pts.with(point_list("xy", point, ctx)?))
                    })?;
                list.push(pts);
            }
            ShapeGeometry::Ellipse { .. } | ShapeGeometry::EllipseArc { .. } => {
                return Err(EncodeError::Invalid("pad primitives cannot be ellipses".to_owned()));
            }
        }

        if !self.proxy {
            list.push(pair("width", &self.width, ctx)?);
        }

        if matches!(
            self.geometry,
            ShapeGeometry::Poly { .. } | ShapeGeometry::Rect { .. } | ShapeGeometry::Circle { .. }
        ) {
            list.push(pair("fill", &self.filled, ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::{BOARD_VERSION, PcbPoint},
        kanga_kicad_sexpr::parse,
    };

    const FOOTPRINT: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    fn decode(src: &str) -> Result<PadPrimitive, DecodeError> {
        PadPrimitive::from_sexpr(&parse(src).unwrap(), &FOOTPRINT)
    }

    #[test]
    fn round_trips() {
        for src in [
            "(gr_line (start 0 0) (end 1 0) (width 0.2))",
            "(gr_vector (start 0 0) (end 1 0))",
            "(gr_rect (start -1 -1) (end 1 1) (radius 0.2) (width 0) (fill yes))",
            "(gr_bbox (start -1 -1) (end 1 1) (fill no))",
            "(gr_circle (center 0 0) (end 1 0) (width 0.1) (fill no))",
            "(gr_arc (start 1 0) (mid 0 1) (end -1 0) (width 0.1))",
            "(gr_poly (pts (xy 0 0) (xy 1 0) (xy 0 1)) (width 0) (fill yes))",
            "(gr_curve (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)) (width 0.1))",
        ] {
            let primitive = decode(src).unwrap();
            assert_eq!(primitive.to_sexpr(&FOOTPRINT).unwrap().to_string(), src);
        }
    }

    #[test]
    fn normalization() {
        // Rectangles are ordered even in footprints; guides lose their width and radius.
        let bbox = decode("(gr_bbox (start 1 1) (end -1 -1) (radius 0.5) (width 0.3))").unwrap();
        assert_eq!(
            bbox.geometry,
            ShapeGeometry::Rect {
                start: PcbPoint::from_mm(-1.0, -1.0),
                end: PcbPoint::from_mm(1.0, 1.0),
                corner_radius: PcbCoord::ZERO,
            }
        );
        assert_eq!(bbox.width, DEFAULT_LINE_WIDTH);

        // A hatched fill is written as no fill, so it needs a width.
        let hatched = decode("(gr_rect (start 0 0) (end 1 1) (width 0) (fill hatch))").unwrap();
        assert!(!hatched.filled);
        assert_eq!(hatched.width, DEFAULT_LINE_WIDTH);

        // Corner radii are clamped from zero to half the shorter side, as KiCad does.
        let negative = decode("(gr_rect (start 0 0) (end 2 1) (radius -0.1) (width 0.1))").unwrap();
        let large = decode("(gr_rect (start 0 0) (end 2 1) (radius 3) (width 0.1))").unwrap();
        let radius = |primitive: &PadPrimitive| match primitive.geometry {
            ShapeGeometry::Rect { corner_radius, .. } => corner_radius,
            _ => panic!("not a rectangle"),
        };
        assert_eq!(radius(&negative), PcbCoord::ZERO);
        assert_eq!(radius(&large), PcbCoord::from_mm(0.5));

        for primitive in [bbox, hatched, negative, large] {
            let written = primitive.to_sexpr(&FOOTPRINT).unwrap();
            assert_eq!(PadPrimitive::from_sexpr(&written, &FOOTPRINT).unwrap(), primitive);
        }
    }

    #[test]
    fn errors() {
        assert!(decode("(fp_line (start 0 0) (end 1 0))").is_err());
        assert!(decode("(gr_ellipse (center 0 0) (major_radius 1) (minor_radius 1))").is_err());
        assert!(decode("(gr_text \"x\")").is_err());

        let mut circle = decode("(gr_circle (center 0 0) (end 1 0) (width 0.1))").unwrap();
        circle.proxy = true;
        assert!(circle.to_sexpr(&FOOTPRINT).is_err());

        let empty = PadPrimitive {
            geometry: ShapeGeometry::Poly { points: Vec::new() },
            width: DEFAULT_LINE_WIDTH,
            filled: false,
            proxy: false,
        };
        assert!(empty.to_sexpr(&FOOTPRINT).is_err());
    }
}
