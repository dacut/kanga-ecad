//! Graphic shapes: `gr_line`, `fp_rect`, `gr_poly`, and the rest (KiCad's `PCB_SHAPE`).

use {
    crate::{
        NetRef,
        geometry::{OutlinePoint, decode_outline, encode_outline},
        util::{
            Pt, decode_point, decode_uuid, in_footprint, maybe_absent_bool, point_list, prefixed,
            push_flag, push_uuid,
        },
    },
    kanga_kicad_common::{Angle, CustomProperties, LineEnding, LineStyle, PcbCoord, Stroke, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
};

/// The stroke width KiCad gives an unfilled shape whose width is missing or not positive
/// (`DEFAULT_LINE_WIDTH`, 0.1 mm).
pub const DEFAULT_LINE_WIDTH: PcbCoord = PcbCoord(100_000);

/// A shape's geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeGeometry {
    /// A line segment: `(gr_line (start x y) (end x y) ...)`. Also read from `gr_vector`.
    Line {
        /// One end.
        start: Pt,
        /// The other end.
        end: Pt,
    },

    /// A rectangle given by opposite corners: `(gr_rect (start x y) (end x y) ...)`. Also read
    /// from `gr_bbox`.
    ///
    /// On boards, KiCad orders the corners when reading so that `start` has the smaller
    /// coordinates; that is done here too. Footprint rectangles are kept as written.
    Rect {
        /// One corner.
        start: Pt,
        /// The opposite corner.
        end: Pt,
        /// The radius of rounded corners; zero for square ones. `(radius r)`.
        corner_radius: PcbCoord,
    },

    /// A circle: `(gr_circle (center x y) (end x y) ...)`, where `end` is a point on the circle.
    Circle {
        /// The center.
        center: Pt,
        /// A point on the circle.
        end: Pt,
    },

    /// A circular arc through three points: `(gr_arc (start x y) (mid x y) (end x y) ...)`.
    ///
    /// The points are kept as written. KiCad recomputes the arc from them when loading, and may
    /// swap its ends or turn a straight arc into a line; files saved by KiCad are already in that
    /// form.
    Arc {
        /// Where the arc starts.
        start: Pt,
        /// A point on the arc between its ends.
        mid: Pt,
        /// Where the arc ends.
        end: Pt,
    },

    /// A polygon: `(gr_poly (pts ...) ...)`.
    Poly {
        /// The outline.
        points: Vec<OutlinePoint>,
    },

    /// A cubic Bézier curve: `(gr_curve (pts (xy ...) (xy ...) (xy ...) (xy ...)) ...)`.
    Bezier {
        /// Where the curve starts.
        start: Pt,
        /// The first control point.
        control1: Pt,
        /// The second control point.
        control2: Pt,
        /// Where the curve ends.
        end: Pt,
    },

    /// An ellipse: `(gr_ellipse (center x y) (major_radius r) (minor_radius r)
    /// (rotation_angle a) ...)`.
    Ellipse {
        /// The center.
        center: Pt,
        /// The semi-major axis.
        major_radius: PcbCoord,
        /// The semi-minor axis.
        minor_radius: PcbCoord,
        /// The angle of the major axis.
        rotation: Angle,
    },

    /// An elliptical arc: an [`Ellipse`](Self::Ellipse) from `start_angle` to `end_angle`.
    EllipseArc {
        /// The center.
        center: Pt,
        /// The semi-major axis.
        major_radius: PcbCoord,
        /// The semi-minor axis.
        minor_radius: PcbCoord,
        /// The angle of the major axis.
        rotation: Angle,
        /// Where the arc starts.
        start_angle: Angle,
        /// Where the arc ends.
        end_angle: Angle,
    },
}

impl ShapeGeometry {
    /// The name after `gr_` or `fp_`.
    fn name(&self) -> &'static str {
        match self {
            Self::Line { .. } => "line",
            Self::Rect { .. } => "rect",
            Self::Circle { .. } => "circle",
            Self::Arc { .. } => "arc",
            Self::Poly { .. } => "poly",
            Self::Bezier { .. } => "curve",
            Self::Ellipse { .. } => "ellipse",
            Self::EllipseArc { .. } => "ellipse_arc",
        }
    }

    /// Whether the shape can be filled. KiCad writes the fill of these only.
    pub fn is_fillable(&self) -> bool {
        matches!(
            self,
            Self::Rect { .. } | Self::Circle { .. } | Self::Poly { .. } | Self::Ellipse { .. }
        )
    }
}

/// How a shape is filled: `(fill yes)`, `(fill no)`, `(fill hatch)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ShapeFill {
    /// Not filled. `(fill no)`; also read from `none`.
    #[default]
    None,

    /// Filled solid. `(fill yes)`; also read from `solid`.
    Solid,

    /// Hatched. `(fill hatch)`.
    Hatch,

    /// Hatched the other way. `(fill reverse_hatch)`.
    ReverseHatch,

    /// Cross-hatched. `(fill cross_hatch)`.
    CrossHatch,
}

impl ShapeFill {
    /// Reads the children of `(fill ...)` as KiCad's shape parser does: each is a keyword, bare
    /// or in a list, and the last one counts.
    fn decode(mut d: ListDecoder<'_>) -> Result<Self, DecodeError> {
        let mut fill = Self::None;

        for entry in d.entries() {
            fill = match entry?.name() {
                "yes" | "solid" => Self::Solid,
                "no" | "none" => Self::None,
                "hatch" => Self::Hatch,
                "reverse_hatch" => Self::ReverseHatch,
                "cross_hatch" => Self::CrossHatch,
                _ => {
                    return Err(DecodeError::expected(
                        "yes, no, solid, none, hatch, reverse_hatch or cross_hatch",
                        d.value(),
                    ));
                }
            };
        }

        Ok(fill)
    }

    fn encode(self, ctx: &Context) -> Result<List, EncodeError> {
        let keyword = match self {
            Self::None => return pair("fill", &false, ctx),
            Self::Solid => return pair("fill", &true, ctx),
            Self::Hatch => "hatch",
            Self::ReverseHatch => "reverse_hatch",
            Self::CrossHatch => "cross_hatch",
        };

        Ok(List::named("fill")?.with(Atom::symbol(keyword)?))
    }
}

/// A graphic shape on a board or in a footprint (KiCad's `PCB_SHAPE`).
///
/// On boards the heads are `gr_line`, `gr_rect`, `gr_circle`, `gr_arc`, `gr_poly`, `gr_curve`,
/// `gr_ellipse`, and `gr_ellipse_arc`; in footprints they start with `fp_` instead. Which is
/// written depends on the format being written ([`Context::format`]).
///
/// [`Context::format`]: kanga_kicad_sexpr::Context::format
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The geometry.
    pub geometry: ShapeGeometry,

    /// The outline.
    pub stroke: Stroke<PcbCoord>,

    /// A decoration at the start of a line, arc, or curve. `(start_shape ...)`.
    pub start_ending: LineEnding<PcbCoord>,

    /// A decoration at the end of a line, arc, or curve. `(end_shape ...)`.
    pub end_ending: LineEnding<PcbCoord>,

    /// The fill. Only rectangles, circles, polygons, and ellipses can be filled; for other shapes
    /// this is always [`ShapeFill::None`].
    pub fill: ShapeFill,

    /// Whether the shape is locked. `(locked yes)`.
    pub locked: bool,

    /// The layer.
    pub layer: Layer,

    /// Whether a shape on outer copper also opens the solder mask over it. Written as
    /// `(layers "F.Cu" "F.Mask")`.
    pub solder_mask: bool,

    /// The solder mask expansion, if set. Written only with [`solder_mask`](Self::solder_mask)
    /// on outer copper.
    pub solder_mask_margin: Option<PcbCoord>,

    /// The net a copper shape is connected to.
    pub net: Option<NetRef>,

    /// The shape's UUID. KiCad gives a shape without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Shape {
    /// A shape with `geometry` on `layer`, drawn with KiCad's default line width and no fill.
    pub fn new(geometry: ShapeGeometry, layer: Layer) -> Self {
        Self {
            geometry,
            stroke: Stroke { width: DEFAULT_LINE_WIDTH, style: LineStyle::Solid, color: None },
            start_ending: LineEnding::default(),
            end_ending: LineEnding::default(),
            fill: ShapeFill::None,
            locked: false,
            layer,
            solder_mask: false,
            solder_mask_margin: None,
            net: None,
            uuid: None,
            custom_properties: CustomProperties::default(),
        }
    }

    /// Whether `head` names a shape: `gr_*` on boards and `fp_*` in footprints.
    pub fn is_shape_head(head: &str) -> bool {
        geometry_kind(head).is_some()
    }
}

/// The kinds of geometry, by head.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Line,
    Rect,
    Circle,
    Arc,
    Poly,
    Bezier,
    Ellipse,
    EllipseArc,
}

fn geometry_kind(head: &str) -> Option<Kind> {
    let kind = match head {
        "gr_line" | "fp_line" | "gr_vector" => Kind::Line,
        "gr_rect" | "fp_rect" | "gr_bbox" => Kind::Rect,
        "gr_circle" | "fp_circle" => Kind::Circle,
        "gr_arc" | "fp_arc" => Kind::Arc,
        "gr_poly" | "fp_poly" => Kind::Poly,
        "gr_curve" | "fp_curve" => Kind::Bezier,
        "gr_ellipse" | "fp_ellipse" => Kind::Ellipse,
        "gr_ellipse_arc" | "fp_ellipse_arc" => Kind::EllipseArc,
        _ => return None,
    };

    Some(kind)
}

/// Reads the list after `head`, which must be `name`.
fn expect<'a>(d: &mut ListDecoder<'a>, name: &str) -> Result<ListDecoder<'a>, DecodeError> {
    let value = d.next_value().ok_or_else(|| d.missing(format!("`({name} ...)`")))?;
    let child = ListDecoder::new(value, name)?;
    Ok(child)
}

/// Reads `(pts (xy ...) (xy ...) (xy ...) (xy ...))` for a Bézier curve.
fn decode_bezier(mut d: ListDecoder<'_>, ctx: &Context) -> Result<[Pt; 4], DecodeError> {
    let mut points = [Pt::ORIGIN; 4];

    for point in &mut points {
        *point = decode_point(expect(&mut d, "xy")?, ctx)?;
    }

    d.finish()?;
    Ok(points)
}

/// Reads a shape as KiCad's `parsePCB_SHAPE` does.
///
/// Older files are migrated as KiCad migrates them: a missing fill is inferred (rectangles and
/// circles with no stroke width, and polygons not on `Edge.Cuts`, are filled), and an unfilled
/// shape with no stroke width gets [`DEFAULT_LINE_WIDTH`].
impl FromSexpr for Shape {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::any(value)?;
        let kind = geometry_kind(d.head()).ok_or_else(|| {
            DecodeError::expected(
                "gr_arc, gr_circle, gr_curve, gr_ellipse, gr_ellipse_arc, gr_line, gr_poly, gr_rect, \
                 or their fp_ forms",
                value,
            )
        })?;

        let locked_before = d.next_flag("locked");

        let mut geometry = match kind {
            Kind::Line => ShapeGeometry::Line {
                start: decode_point(expect(&mut d, "start")?, ctx)?,
                end: decode_point(expect(&mut d, "end")?, ctx)?,
            },
            Kind::Rect => ShapeGeometry::Rect {
                start: decode_point(expect(&mut d, "start")?, ctx)?,
                end: decode_point(expect(&mut d, "end")?, ctx)?,
                corner_radius: PcbCoord::ZERO,
            },
            Kind::Circle => ShapeGeometry::Circle {
                center: decode_point(expect(&mut d, "center")?, ctx)?,
                end: decode_point(expect(&mut d, "end")?, ctx)?,
            },
            Kind::Arc => ShapeGeometry::Arc {
                start: decode_point(expect(&mut d, "start")?, ctx)?,
                mid: decode_point(expect(&mut d, "mid")?, ctx)?,
                end: decode_point(expect(&mut d, "end")?, ctx)?,
            },
            Kind::Poly => {
                ShapeGeometry::Poly { points: decode_outline(expect(&mut d, "pts")?, ctx)? }
            }
            Kind::Bezier => {
                let [start, control1, control2, end] = decode_bezier(expect(&mut d, "pts")?, ctx)?;
                ShapeGeometry::Bezier { start, control1, control2, end }
            }
            Kind::Ellipse => ShapeGeometry::Ellipse {
                center: Pt::ORIGIN,
                major_radius: PcbCoord::ZERO,
                minor_radius: PcbCoord::ZERO,
                rotation: Angle::ZERO,
            },
            Kind::EllipseArc => ShapeGeometry::EllipseArc {
                center: Pt::ORIGIN,
                major_radius: PcbCoord::ZERO,
                minor_radius: PcbCoord::ZERO,
                rotation: Angle::ZERO,
                start_angle: Angle::ZERO,
                end_angle: Angle::ZERO,
            },
        };

        let mut shape = Shape::new(geometry.clone(), Layer::F_CU);
        shape.locked = locked_before;
        shape.stroke = Stroke { width: PcbCoord::ZERO, style: LineStyle::Solid, color: None };
        let mut fill = None;
        let mut layers = None;
        let (mut center, mut major, mut minor) = (Pt::ORIGIN, PcbCoord::ZERO, PcbCoord::ZERO);
        let (mut rotation, mut start_angle, mut end_angle) =
            (Angle::ZERO, Angle::ZERO, Angle::ZERO);
        let mut corner_radius = PcbCoord::ZERO;

        for child in d.children() {
            let child = child?;

            match child.head() {
                // Legacy, ignored.
                "angle" => {
                    child.single::<f64>(ctx)?;
                }
                "status" => {
                    child.single::<Value>(ctx)?;
                }

                "layer" => {
                    shape.layer = child.single(ctx)?;
                    layers = None;
                }
                "layers" => layers = Some(LayerSet::decode_names(child.list().args(), ctx)?),
                "solder_mask_margin" => shape.solder_mask_margin = Some(child.single(ctx)?),
                "width" => shape.stroke.width = child.single(ctx)?,
                "radius" => corner_radius = child.single(ctx)?,
                "stroke" => shape.stroke.update_from(child.value(), ctx)?,
                "uuid" | "tstamp" => shape.uuid = decode_uuid(child, ctx)?,
                "fill" => fill = Some(ShapeFill::decode(child)?),
                "locked" => shape.locked = maybe_absent_bool(Entry::List(child), true, ctx)?,
                "net" => shape.net = NetRef::decode(child, ctx)?,
                "center" => center = decode_point(child, ctx)?,
                "major_radius" => major = child.single(ctx)?,
                "minor_radius" => minor = child.single(ctx)?,
                "rotation_angle" => rotation = child.single(ctx)?,
                "start_angle" => start_angle = child.single(ctx)?,
                "end_angle" => end_angle = child.single(ctx)?,
                "start_shape" => shape.start_ending = LineEnding::decode(child, ctx)?,
                "end_shape" => shape.end_ending = LineEnding::decode(child, ctx)?,
                "custom_property" => shape.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // KiCad's `PCB_SHAPE::SetLayerSet`: the copper layer becomes the shape's layer, and a
        // solder mask layer turns on its mask. Other layers are ignored.
        if let Some(layers) = layers {
            for layer in layers.iter() {
                if layer.is_copper() {
                    shape.layer = layer;
                } else if layer == Layer::F_MASK || layer == Layer::B_MASK {
                    shape.solder_mask = true;
                }
            }
        }

        match &mut geometry {
            ShapeGeometry::Rect { start, end, corner_radius: radius } => {
                // KiCad's `EDA_SHAPE::SetCornerRadius`: from zero to half the shorter side.
                let width = (end.x.to_i64() - start.x.to_i64()).abs();
                let height = (end.y.to_i64() - start.y.to_i64()).abs();
                let max_radius = width.min(height) / 2;
                *radius = PcbCoord(
                    i32::try_from(corner_radius.to_i64().clamp(0, max_radius)).unwrap_or(i32::MAX),
                );

                // KiCad normalizes rectangles on boards, but not in footprints.
                if !in_footprint(ctx) {
                    (start.x, end.x) = (start.x.min(end.x), start.x.max(end.x));
                    (start.y, end.y) = (start.y.min(end.y), start.y.max(end.y));
                }
            }
            ShapeGeometry::Ellipse { center: c, major_radius, minor_radius, rotation: r } => {
                (*c, *major_radius, *minor_radius, *r) = (center, major, minor, rotation);
            }
            ShapeGeometry::EllipseArc {
                center: c,
                major_radius,
                minor_radius,
                rotation: r,
                start_angle: s,
                end_angle: e,
            } => {
                (*c, *major_radius, *minor_radius, *r) = (center, major, minor, rotation);
                (*s, *e) = (start_angle, end_angle);
            }
            _ => {}
        }

        // Legacy files had no fill flag: rectangles and circles with no stroke width, and
        // polygons not on the board outline, were filled.
        shape.fill = fill.unwrap_or_else(|| {
            let zero_width = shape.stroke.width == PcbCoord::ZERO;
            let filled = match geometry {
                ShapeGeometry::Rect { .. } | ShapeGeometry::Circle { .. } => zero_width,
                ShapeGeometry::Poly { .. } => shape.layer != Layer::EDGE_CUTS,
                _ => false,
            };
            if filled { ShapeFill::Solid } else { ShapeFill::None }
        });

        // KiCad keeps the fill of other shapes but never writes it, so it is dropped first: KiCad
        // reads back what it wrote with the default width below.
        if !geometry.is_fillable() {
            shape.fill = ShapeFill::None;
        }

        // Only filled shapes may have no stroke width.
        if shape.stroke.width <= PcbCoord::ZERO && shape.fill == ShapeFill::None {
            shape.stroke.width = DEFAULT_LINE_WIDTH;
        }

        shape.geometry = geometry;
        Ok(shape)
    }
}

/// Writes a shape as KiCad's `PCB_IO_KICAD_SEXPR::format( PCB_SHAPE* )` does.
impl ToSexpr for Shape {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named(&prefixed(self.geometry.name(), ctx))?;

        match &self.geometry {
            ShapeGeometry::Line { start, end } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("end", end, ctx)?);
            }
            ShapeGeometry::Rect { start, end, corner_radius } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("end", end, ctx)?);

                if *corner_radius > PcbCoord::ZERO {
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
            ShapeGeometry::Poly { points } => list.push(encode_outline(points, ctx)?),
            ShapeGeometry::Bezier { start, control1, control2, end } => {
                let points = [start, control1, control2, end].map(|p| OutlinePoint::Point(*p));
                list.push(encode_outline(&points, ctx)?);
            }
            ShapeGeometry::Ellipse { center, major_radius, minor_radius, rotation }
            | ShapeGeometry::EllipseArc { center, major_radius, minor_radius, rotation, .. } => {
                list.push(point_list("center", center, ctx)?);
                list.push(pair("major_radius", major_radius, ctx)?);
                list.push(pair("minor_radius", minor_radius, ctx)?);
                list.push(pair("rotation_angle", rotation, ctx)?);

                if let ShapeGeometry::EllipseArc { start_angle, end_angle, .. } = &self.geometry {
                    list.push(pair("start_angle", start_angle, ctx)?);
                    list.push(pair("end_angle", end_angle, ctx)?);
                }
            }
        }

        list.push(self.stroke.to_sexpr(ctx)?);
        self.start_ending.encode_into("start_shape", &mut list, ctx)?;
        self.end_ending.encode_into("end_shape", &mut list, ctx)?;

        if self.geometry.is_fillable() {
            list.push(self.fill.encode(ctx)?);
        }

        push_flag(&mut list, "locked", self.locked, ctx)?;

        let outer_copper = self.layer == Layer::F_CU || self.layer == Layer::B_CU;

        if self.solder_mask && outer_copper {
            let mask = if self.layer == Layer::F_CU { Layer::F_MASK } else { Layer::B_MASK };
            let mut layers = List::named("layers")?;

            for layer in LayerSet::of(&[self.layer, mask]).iter() {
                layers.push(layer.to_sexpr(ctx)?);
            }

            list.push(layers);

            if let Some(margin) = &self.solder_mask_margin {
                list.push(pair("solder_mask_margin", margin, ctx)?);
            }
        } else {
            list.push(pair("layer", &self.layer, ctx)?);
        }

        if let Some(net) = &self.net {
            list.push(net.encode(ctx)?);
        }

        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context =
        Context::for_format(FileFormat::Board, kanga_kicad_common::BOARD_VERSION);
    const FOOTPRINT: Context =
        Context::for_format(FileFormat::Footprint, kanga_kicad_common::BOARD_VERSION);

    fn decode(src: &str, ctx: &Context) -> Shape {
        Shape::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    fn encode(shape: &Shape, ctx: &Context) -> String {
        shape.to_sexpr(ctx).unwrap().to_string()
    }

    #[test]
    fn round_trips() {
        for (src, ctx) in [
            (
                "(fp_line (start 0 0) (end 2 0) (stroke (width 0.12) (type solid)) (layer \"F.SilkS\") \
                 (uuid \"11111111-1111-1111-1111-111111111111\"))",
                &FOOTPRINT,
            ),
            (
                "(gr_rect (start -1 -2) (end 3 4) (radius 0.5) (stroke (width 0.05) (type solid)) \
                 (fill yes) (layer \"Edge.Cuts\"))",
                &BOARD,
            ),
            (
                "(gr_circle (center 0 0) (end 1 0) (stroke (width 0.1) (type dash)) (fill hatch) \
                 (locked yes) (layers \"F.Cu\" \"F.Mask\") (solder_mask_margin 0.05) (net \"GND\"))",
                &BOARD,
            ),
            (
                "(fp_arc (start 0 0) (mid 1 1) (end 2 0) (stroke (width 0.1) (type solid)) (start_shape \
                 arrow (length 1)) (layer \"F.Fab\") (custom_property \"k\" \"v\"))",
                &FOOTPRINT,
            ),
            (
                "(fp_poly (pts (xy 0 0) (xy 1 0) (arc (start 1 0) (mid 1.5 0.5) (end 1 1))) (stroke \
                 (width 0) (type solid)) (fill yes) (layer \"F.Cu\"))",
                &FOOTPRINT,
            ),
            (
                "(gr_curve (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)) (stroke (width 0.1) (type solid)) \
                 (layer \"User.1\"))",
                &BOARD,
            ),
            (
                "(gr_ellipse_arc (center 1 2) (major_radius 3) (minor_radius 1) (rotation_angle 30) \
                 (start_angle 0) (end_angle 90) (stroke (width 0.1) (type solid)) (layer \"F.SilkS\"))",
                &BOARD,
            ),
            (
                "(fp_ellipse (center 0 0) (major_radius 2) (minor_radius 1) (rotation_angle 0) (stroke \
                 (width 0.1) (type solid)) (fill no) (layer \"F.Fab\"))",
                &FOOTPRINT,
            ),
        ] {
            assert_eq!(encode(&decode(src, ctx), ctx), src);
        }
    }

    #[test]
    fn prefix_follows_the_format() {
        let shape = decode("(gr_line (start 0 0) (end 1 0) (layer \"F.Cu\"))", &BOARD);
        assert!(encode(&shape, &FOOTPRINT).starts_with("(fp_line "));
        assert!(encode(&shape, &BOARD).starts_with("(gr_line "));
    }

    #[test]
    fn legacy_forms() {
        // Bare `locked`, `width`, `tstamp`, and ignored legacy children.
        let shape = decode(
            "(gr_line locked (start 0 0) (end 1 0) (angle 90) (layer \"F.Cu\") (width 0.2) (status \
             8) (tstamp 5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e))",
            &BOARD,
        );
        assert!(shape.locked);
        assert_eq!(shape.stroke.width, PcbCoord(200_000));
        assert_eq!(shape.stroke.style, LineStyle::Solid);
        assert!(shape.uuid.is_some());

        // A malformed UUID is none; KiCad would replace it with a random one.
        let odd = decode("(gr_line (start 0 0) (end 1 0) (uuid \"0-0-0-0-000000000001\"))", &BOARD);
        assert_eq!(odd.uuid, None);
        assert!(!encode(&odd, &BOARD).contains("uuid"));

        // `gr_vector` and `gr_bbox` are lines and rectangles.
        assert!(matches!(
            decode("(gr_vector (start 0 0) (end 1 0))", &BOARD).geometry,
            ShapeGeometry::Line { .. }
        ));
        assert!(matches!(
            decode("(gr_bbox (start 0 0) (end 1 1))", &BOARD).geometry,
            ShapeGeometry::Rect { .. }
        ));
    }

    #[test]
    fn fill_and_width_migration() {
        // No fill flag: zero-width rectangles and circles, and polygons off the outline, are filled.
        let filled = |src: &str| decode(src, &BOARD).fill == ShapeFill::Solid;
        assert!(filled("(gr_rect (start 0 0) (end 1 1) (width 0) (layer \"F.Cu\"))"));
        assert!(!filled("(gr_rect (start 0 0) (end 1 1) (width 0.1) (layer \"F.Cu\"))"));
        assert!(filled("(gr_poly (pts (xy 0 0) (xy 1 0) (xy 1 1)) (layer \"F.Cu\"))"));
        assert!(!filled("(gr_poly (pts (xy 0 0) (xy 1 0) (xy 1 1)) (layer \"Edge.Cuts\"))"));

        // Unfilled shapes get the default width; lines never keep a fill.
        let line = decode("(gr_line (start 0 0) (end 1 0) (stroke (width 0)) (fill yes))", &BOARD);
        assert_eq!(line.stroke.width, DEFAULT_LINE_WIDTH);
        assert_eq!(line.fill, ShapeFill::None);
        let written = line.to_sexpr(&BOARD).unwrap();
        assert_eq!(Shape::from_sexpr(&written, &BOARD).unwrap(), line);
        let outline = decode("(gr_poly (pts (xy 0 0)) (layer \"Edge.Cuts\"))", &BOARD);
        assert_eq!(outline.stroke.width, DEFAULT_LINE_WIDTH);
    }

    #[test]
    fn board_rectangles_are_normalized() {
        let src = "(gr_rect (start 3 4) (end -1 -2) (stroke (width 0.1) (type solid)) (fill no) (layer \"F.Cu\"))";
        let on_board = decode(src, &BOARD);
        assert_eq!(
            on_board.geometry,
            ShapeGeometry::Rect {
                start: Pt::from_mm(-1.0, -2.0),
                end: Pt::from_mm(3.0, 4.0),
                corner_radius: PcbCoord::ZERO
            }
        );
        let in_footprint = decode(&src.replace("gr_", "fp_"), &FOOTPRINT);
        assert!(
            matches!(in_footprint.geometry, ShapeGeometry::Rect { start, .. } if start == Pt::from_mm(3.0, 4.0))
        );
    }

    #[test]
    fn layer_sets() {
        // Only copper and mask layers count, as in KiCad.
        let shape = decode(
            "(gr_line (start 0 0) (end 1 0) (layers \"B.Cu\" \"B.Mask\" \"F.SilkS\"))",
            &BOARD,
        );
        assert_eq!((shape.layer, shape.solder_mask), (Layer::B_CU, true));

        // A mask on inner copper is not written.
        let mut inner = shape.clone();
        inner.layer = Layer::inner_copper(1).unwrap();
        inner.solder_mask_margin = Some(PcbCoord(1));
        assert!(encode(&inner, &BOARD).contains("(layer \"In1.Cu\")"));
        assert!(!encode(&inner, &BOARD).contains("solder_mask_margin"));
    }

    #[test]
    fn errors() {
        let bad = |src: &str| Shape::from_sexpr(&parse(src).unwrap(), &BOARD).is_err();
        assert!(bad("(gr_text \"x\")"));
        assert!(bad("(gr_line (end 0 0) (start 1 1))"));
        assert!(bad("(gr_line (start 0 0))"));
        assert!(bad("(gr_curve (pts (xy 0 0) (xy 1 1) (xy 2 2)))"));
        assert!(bad("(gr_line (start 0 0) (end 1 1) (layer \"Top\"))"));
        assert!(bad("(gr_rect (start 0 0) (end 1 1) (fill maybe))"));
        assert!(bad("(gr_line (start 0 0) (end 1 1) (bogus 1))"));
    }
}
