//! Graphic shapes in symbol units.
//!
//! Coordinates are kept as written in the file, where the Y axis points up.

use {
    kanga_kicad_common::{
        Angle, CustomProperties, Fill, FillType, LineStyle, Point, SchCoord, Stroke,
    },
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FileFormat, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
};

/// Up to this version (before KiCad 7), KiCad corrects arcs in symbols when it reads them.
const ARC_CORRECTION_VERSION: u32 = 20230121;

/// A shape's stroke when its file has a `(stroke ...)` list: KiCad fills in missing properties
/// from a 6 mil default line. (With no `stroke` list at all, the width is zero.)
pub(crate) const STROKE_BASE: Stroke =
    Stroke { width: SchCoord::from_mils(6), style: LineStyle::Default, color: None };

pub(crate) fn decode_stroke(d: &ListDecoder<'_>, ctx: &Context) -> Result<Stroke, DecodeError> {
    let mut stroke = STROKE_BASE;
    stroke.update_from(d.value(), ctx)?;
    Ok(stroke)
}

/// Reads `(name x y)`.
pub(crate) fn decode_point(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Point, DecodeError> {
    let point = Point::decode_from(&mut d, ctx)?;
    d.finish()?;
    Ok(point)
}

/// Builds `(name x y)`.
pub(crate) fn point_list(name: &str, point: &Point, ctx: &Context) -> Result<List, EncodeError> {
    let mut list = List::named(name)?;
    point.encode_into(&mut list, ctx)?;
    Ok(list)
}

pub(crate) fn private_flag(list: &mut List, private: bool) -> Result<(), EncodeError> {
    if private {
        list.push(Atom::symbol("private")?);
    }

    Ok(())
}

/// Reads `(pts (xy x y) ...)`.
fn decode_points(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Vec<Point>, DecodeError> {
    d.children()
        .map(|xy| {
            let xy = xy?;

            if xy.head() != "xy" {
                return Err(xy.unexpected());
            }

            decode_point(xy, ctx)
        })
        .collect()
}

fn points_list(points: &[Point], ctx: &Context) -> Result<List, EncodeError> {
    let mut list = List::named("pts")?;

    for point in points {
        list.push(point_list("xy", point, ctx)?);
    }

    Ok(list)
}

/// The decorations a line can end with.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LineEndingStyle {
    /// A plain end (not written).
    #[default]
    None,

    /// A filled arrowhead. `arrow`.
    Arrow,

    /// A circle. `circle`.
    Circle,

    /// A square. `square`.
    Square,

    /// An open arrowhead. `arrow_open`.
    ArrowOpen,
}

impl LineEndingStyle {
    /// All styles.
    pub const ALL: [Self; 5] =
        [Self::None, Self::Arrow, Self::Circle, Self::Square, Self::ArrowOpen];

    /// The style's keyword.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Arrow => "arrow",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::ArrowOpen => "arrow_open",
        }
    }
}

/// A decoration at one end of an arc, bezier, or polyline:
/// `(start_shape arrow (length 1.27) (width 0.635))`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineEnding {
    /// The decoration.
    pub style: LineEndingStyle,

    /// Its length; zero for the default.
    pub length: SchCoord,

    /// Its width; zero for the default.
    pub width: SchCoord,

    /// Its outline. Only the width and style are written, and only when the width is set.
    pub stroke: Stroke,
}

impl LineEnding {
    /// Reads `(start_shape ...)` or `(end_shape ...)`.
    pub fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let style_value = d.peek().unwrap_or(d.value());
        let style = style_value
            .as_symbol()
            .and_then(|s| LineEndingStyle::ALL.into_iter().find(|style| style.keyword() == s))
            .ok_or_else(|| {
                DecodeError::expected("arrow, circle, square, arrow_open, or none", style_value)
            })?;
        d.next_value();

        let mut ending = Self { style, ..Self::default() };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "length" => ending.length = child.single(ctx)?,
                "width" => ending.width = child.single(ctx)?,
                "stroke" => ending.stroke = child.decode(ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(ending)
    }

    /// Appends `(name ...)` (`start_shape` or `end_shape`) to `list` unless the style is
    /// [`LineEndingStyle::None`].
    pub fn encode_into(
        &self,
        name: &str,
        list: &mut List,
        ctx: &Context,
    ) -> Result<(), EncodeError> {
        if self.style == LineEndingStyle::None {
            return Ok(());
        }

        let mut ending = List::named(name)?.with(Atom::symbol(self.style.keyword())?);

        if self.length > SchCoord::ZERO {
            ending.push(pair("length", &self.length, ctx)?);
        }

        if self.width > SchCoord::ZERO {
            ending.push(pair("width", &self.width, ctx)?);
        }

        if self.stroke.width > SchCoord::ZERO {
            ending.push(
                List::named("stroke")?.with(pair("width", &self.stroke.width, ctx)?).with(pair(
                    "type",
                    &self.stroke.style,
                    ctx,
                )?),
            );
        }

        list.push(ending);
        Ok(())
    }
}

/// Properties every shape has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeStyle {
    /// Whether the shape is private to the symbol definition.
    pub private: bool,

    /// The outline.
    pub stroke: Stroke,

    /// The fill.
    pub fill: Fill,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl ShapeStyle {
    /// Handles a child shared by all shapes, returning `false` if `d` is something else.
    fn decode_child(&mut self, d: &ListDecoder<'_>, ctx: &Context) -> Result<bool, DecodeError> {
        match d.head() {
            "stroke" => self.stroke = decode_stroke(d, ctx)?,
            "fill" => self.fill = d.decode(ctx)?,
            "custom_property" => self.custom_properties.decode_entry(d.clone(), ctx)?,
            _ => return Ok(false),
        }

        Ok(true)
    }
}

/// Starts decoding a shape list, reading its `private` flag.
fn begin<'a>(
    value: &'a Value,
    head: &str,
    style: &mut ShapeStyle,
) -> Result<ListDecoder<'a>, DecodeError> {
    let mut d = ListDecoder::new(value, head)?;
    style.private = d.next_flag("private");
    Ok(d)
}

fn begin_list(head: &str, style: &ShapeStyle) -> Result<List, EncodeError> {
    let mut list = List::named(head)?;
    private_flag(&mut list, style.private)?;
    Ok(list)
}

/// Appends the stroke, optional line endings, fill, and custom properties, in KiCad's order.
fn finish_list(
    mut list: List,
    style: &ShapeStyle,
    endings: Option<(&LineEnding, &LineEnding)>,
    ctx: &Context,
) -> Result<Value, EncodeError> {
    list.push(style.stroke.to_sexpr(ctx)?);

    if let Some((start, end)) = endings {
        start.encode_into("start_shape", &mut list, ctx)?;
        end.encode_into("end_shape", &mut list, ctx)?;
    }

    list.push(style.fill.to_sexpr(ctx)?);
    style.custom_properties.encode_into(&mut list, ctx)?;
    Ok(list.into())
}

/// A circular arc through three points: `(arc (start ...) (mid ...) (end ...) ...)`.
///
/// For files at version `20230121` or earlier, KiCad's correction of arcs in symbols is applied
/// when reading (an arc spanning more than 180° becomes its complement, and one spanning exactly
/// 180° is narrowed to 179.5°), since files are written in the current format, which KiCad reads
/// without it. Arcs drawn on a schematic sheet are not corrected, as in KiCad.
///
/// Otherwise the points are kept as written. When loading, KiCad also recomputes the arc from
/// them, and may swap the ends to match its winding or turn a straight "arc" into a line; that is
/// not applied here, as files saved by KiCad are already normalized.
#[derive(Clone, Debug, PartialEq)]
pub struct Arc {
    /// The start point.
    pub start: Point,

    /// A point on the arc between the ends.
    pub mid: Point,

    /// The end point.
    pub end: Point,

    /// The decoration at the start.
    pub start_ending: LineEnding,

    /// The decoration at the end.
    pub end_ending: LineEnding,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl FromSexpr for Arc {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut style = ShapeStyle::default();
        let mut d = begin(value, "arc", &mut style)?;

        // KiCad's defaults, mirrored into file coordinates.
        let mut start = Point::new(SchCoord(1), SchCoord::ZERO);
        let mut mid = None;
        let mut end = Point::new(SchCoord::ZERO, SchCoord(-1));
        let mut start_ending = LineEnding::default();
        let mut end_ending = LineEnding::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "start" => start = decode_point(child, ctx)?,
                "mid" => mid = Some(decode_point(child, ctx)?),
                "end" => end = decode_point(child, ctx)?,
                "start_shape" => start_ending = LineEnding::decode(child, ctx)?,
                "end_shape" => end_ending = LineEnding::decode(child, ctx)?,

                "radius" => {
                    return Err(DecodeError::invalid(
                        "arcs defined by radius and angles (KiCad 5 format) are not supported",
                        child.value(),
                    ));
                }

                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        let mid = mid.ok_or_else(|| d.missing("a `(mid ...)` point"))?;

        // Applied when reading, since the current format, which is what is written, is read
        // without it. KiCad corrects arcs in symbols only, not those drawn on a schematic sheet
        // (whose shapes are read in the schematic format).
        let in_symbol = ctx.format == FileFormat::SymbolLibrary;
        let (start, mid, end) = if in_symbol && ctx.is_before(ARC_CORRECTION_VERSION + 1) {
            correct_legacy_arc(start, mid, end)
        } else {
            (start, mid, end)
        };

        Ok(Self { start, mid, end, start_ending, end_ending, style })
    }
}

/// KiCad's correction of arcs in symbols from before KiCad 7 (in `parseSymbolArc`), which some
/// converters wrote wrongly: an arc spanning more than 180° becomes its complement (the rest of
/// its circle, from its end back to its start), and one spanning exactly 180° is narrowed to
/// 179.5°, keeping its ends.
///
/// Whether an arc spans more than 180° is decided exactly here, by whether the angle at its mid
/// point is acute; KiCad decides in floating point after rounding the arc's center, so an arc
/// within rounding of 180° may be treated differently.
fn correct_legacy_arc(start: Point, mid: Point, end: Point) -> (Point, Point, Point) {
    let int = |p: Point| (i128::from(p.x.0), i128::from(p.y.0));
    let ((sx, sy), (mx, my), (ex, ey)) = (int(start), int(mid), int(end));
    let cross = (sx - mx) * (ey - my) - (sy - my) * (ex - mx);
    let dot = (sx - mx) * (ex - mx) + (sy - my) * (ey - my);

    // Less than 180°, or not an arc at all.
    if cross == 0 || dot < 0 {
        return (start, mid, end);
    }

    let float = |p: Point| (f64::from(p.x.0), f64::from(p.y.0));
    let ((sx, sy), (mx, my), (ex, ey)) = (float(start), float(mid), float(end));
    let chord_mid = ((sx + ex) / 2.0, (sy + ey) / 2.0);
    let point = |x: f64, y: f64| Point::new(SchCoord(x.round() as i32), SchCoord(y.round() as i32));

    if dot == 0 {
        // Exactly 180°: the mid point moves toward the chord, keeping to its side, as far as an
        // arc of 179.5° bulges.
        let half_chord = (ex - sx).hypot(ey - sy) / 2.0;
        let (mut nx, mut ny) = ((sy - ey) / (2.0 * half_chord), (ex - sx) / (2.0 * half_chord));

        if nx * (mx - chord_mid.0) + ny * (my - chord_mid.1) < 0.0 {
            (nx, ny) = (-nx, -ny);
        }

        let bulge = half_chord * (179.5f64 / 4.0).to_radians().tan();
        return (start, point(chord_mid.0 + nx * bulge, chord_mid.1 + ny * bulge), end);
    }

    // More than 180°: the complement's mid point is on the circle toward the chord.
    let (bx, by, cx, cy) = (mx - sx, my - sy, ex - sx, ey - sy);
    let d = 2.0 * (bx * cy - by * cx);
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let center = (sx + (cy * b2 - by * c2) / d, sy + (bx * c2 - cx * b2) / d);
    let radius = (sx - center.0).hypot(sy - center.1);
    let (dx, dy) = (chord_mid.0 - center.0, chord_mid.1 - center.1);
    let distance = dx.hypot(dy);

    if !(distance > 0.0 && radius.is_finite()) {
        return (start, mid, end);
    }

    (end, point(center.0 + dx / distance * radius, center.1 + dy / distance * radius), start)
}

impl ToSexpr for Arc {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let list = begin_list("arc", &self.style)?
            .with(point_list("start", &self.start, ctx)?)
            .with(point_list("mid", &self.mid, ctx)?)
            .with(point_list("end", &self.end, ctx)?);
        finish_list(list, &self.style, Some((&self.start_ending, &self.end_ending)), ctx)
    }
}

/// A circle: `(circle (center ...) (radius ...) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Circle {
    /// The center.
    pub center: Point,

    /// The radius.
    pub radius: SchCoord,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl FromSexpr for Circle {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut style = ShapeStyle::default();
        let mut d = begin(value, "circle", &mut style)?;
        let mut circle =
            Self { center: Point::ORIGIN, radius: SchCoord(1), style: ShapeStyle::default() };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "center" => circle.center = decode_point(child, ctx)?,
                "radius" => circle.radius = child.single(ctx)?,
                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        circle.style = style;
        Ok(circle)
    }
}

impl ToSexpr for Circle {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let list = begin_list("circle", &self.style)?
            .with(point_list("center", &self.center, ctx)?)
            .with(pair("radius", &self.radius, ctx)?);
        finish_list(list, &self.style, None, ctx)
    }
}

/// A rectangle, optionally with rounded corners: `(rectangle (start ...) (end ...) ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rectangle {
    /// One corner.
    pub start: Point,

    /// The opposite corner.
    pub end: Point,

    /// The corner radius; zero for square corners.
    pub corner_radius: SchCoord,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl FromSexpr for Rectangle {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut style = ShapeStyle::default();
        let mut d = begin(value, "rectangle", &mut style)?;
        let mut rectangle = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "start" => rectangle.start = decode_point(child, ctx)?,
                "end" => rectangle.end = decode_point(child, ctx)?,

                // KiCad converts this one to internal units by truncation, not rounding.
                "radius" => {
                    let mm: f64 = child.single(ctx)?;
                    rectangle.corner_radius = SchCoord((mm * SchCoord::IU_PER_MM) as i32);
                }

                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        rectangle.style = style;
        Ok(rectangle)
    }
}

/// A corner radius written so that it reads back the same. It is read by truncation (as KiCad
/// reads it), so its usual form may read back one unit less (3 units are `0.0003` mm, which
/// truncates to 2); then the value half a unit above is written instead (`0.00035`).
fn corner_radius(radius: SchCoord) -> Result<Atom, EncodeError> {
    let reads_back = |text: &str| {
        text.parse::<f64>().is_ok_and(|mm| (mm * SchCoord::IU_PER_MM) as i32 == radius.0)
    };
    let usual = kanga_kicad_sexpr::number::format_internal_units(radius.0, SchCoord::IU_PER_MM)?;

    if reads_back(&usual) {
        return Ok(Atom::number(usual)?);
    }

    let halfway = kanga_kicad_sexpr::number::format_double(
        (f64::from(radius.0) + 0.5) / SchCoord::IU_PER_MM,
    )?;

    if reads_back(&halfway) {
        Ok(Atom::number(halfway)?)
    } else {
        Err(EncodeError::Invalid(format!("corner radius {} cannot be written", radius.0)))
    }
}

impl ToSexpr for Rectangle {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = begin_list("rectangle", &self.style)?
            .with(point_list("start", &self.start, ctx)?)
            .with(point_list("end", &self.end, ctx)?);

        if self.corner_radius > SchCoord::ZERO {
            list.push(List::named("radius")?.with(corner_radius(self.corner_radius)?));
        }

        finish_list(list, &self.style, None, ctx)
    }
}

/// A sequence of connected line segments: `(polyline (pts (xy ...) ...) ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Polyline {
    /// The vertices, in order.
    pub points: Vec<Point>,

    /// The decoration at the first point.
    pub start_ending: LineEnding,

    /// The decoration at the last point.
    pub end_ending: LineEnding,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl FromSexpr for Polyline {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut style = ShapeStyle::default();
        let mut d = begin(value, "polyline", &mut style)?;
        let mut polyline = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "pts" => polyline.points.extend(decode_points(child, ctx)?),
                "start_shape" => polyline.start_ending = LineEnding::decode(child, ctx)?,
                "end_shape" => polyline.end_ending = LineEnding::decode(child, ctx)?,
                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        // As in KiCad: a filled outline whose last point repeats the one before it is closed
        // back to the first point instead.
        let points = &mut polyline.points;

        if style.fill.fill_type != FillType::None
            && points.len() >= 3
            && points[points.len() - 1] == points[points.len() - 2]
        {
            let last = points.len() - 1;
            points[last] = points[0];
        }

        polyline.style = style;
        Ok(polyline)
    }
}

impl ToSexpr for Polyline {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let list = begin_list("polyline", &self.style)?.with(points_list(&self.points, ctx)?);
        finish_list(list, &self.style, Some((&self.start_ending, &self.end_ending)), ctx)
    }
}

/// A cubic Bézier curve: `(bezier (pts start control1 control2 end) ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bezier {
    /// The start point, the two control points, and the end point.
    pub points: [Point; 4],

    /// The decoration at the start.
    pub start_ending: LineEnding,

    /// The decoration at the end.
    pub end_ending: LineEnding,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl FromSexpr for Bezier {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut style = ShapeStyle::default();
        let mut d = begin(value, "bezier", &mut style)?;
        let mut bezier = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "pts" => {
                    let points_value = child.value();
                    let points = decode_points(child, ctx)?;

                    if points.len() > 4 {
                        return Err(DecodeError::invalid(
                            "a bezier has at most 4 control points",
                            points_value,
                        ));
                    }

                    bezier.points[..points.len()].copy_from_slice(&points);
                }

                "start_shape" => bezier.start_ending = LineEnding::decode(child, ctx)?,
                "end_shape" => bezier.end_ending = LineEnding::decode(child, ctx)?,
                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        bezier.style = style;
        Ok(bezier)
    }
}

impl ToSexpr for Bezier {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let list = begin_list("bezier", &self.style)?.with(points_list(&self.points, ctx)?);
        finish_list(list, &self.style, Some((&self.start_ending, &self.end_ending)), ctx)
    }
}

/// An ellipse, or an arc of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Ellipse {
    /// The center.
    pub center: Point,

    /// The semi-major axis.
    pub major_radius: SchCoord,

    /// The semi-minor axis.
    pub minor_radius: SchCoord,

    /// The rotation of the major axis.
    pub rotation: Angle,

    /// For an elliptical arc (`ellipse_arc`), its start and end angles; `None` for a whole
    /// ellipse (`ellipse`).
    pub arc_angles: Option<(Angle, Angle)>,

    /// Stroke, fill, and other common properties.
    pub style: ShapeStyle,
}

impl Ellipse {
    fn decode(value: &Value, ctx: &Context, is_arc: bool) -> Result<Self, DecodeError> {
        let head = if is_arc { "ellipse_arc" } else { "ellipse" };
        let mut style = ShapeStyle::default();
        let mut d = begin(value, head, &mut style)?;

        let mut ellipse = Self {
            center: Point::ORIGIN,
            major_radius: SchCoord(1),
            minor_radius: SchCoord(1),
            rotation: Angle::ZERO,
            arc_angles: None,
            style: ShapeStyle::default(),
        };
        let (mut start_angle, mut end_angle) = (Angle::ZERO, Angle(90.0));

        for child in d.children() {
            let child = child?;

            match child.head() {
                "center" => ellipse.center = decode_point(child, ctx)?,
                "major_radius" => ellipse.major_radius = child.single(ctx)?,
                "minor_radius" => ellipse.minor_radius = child.single(ctx)?,
                "rotation_angle" => ellipse.rotation = child.single(ctx)?,
                "start_angle" if is_arc => start_angle = child.single(ctx)?,
                "end_angle" if is_arc => end_angle = child.single(ctx)?,
                _ if style.decode_child(&child, ctx)? => {}
                _ => return Err(child.unexpected()),
            }
        }

        ellipse.arc_angles = is_arc.then_some((start_angle, end_angle));
        ellipse.style = style;
        Ok(ellipse)
    }

    pub(crate) fn decode_ellipse(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, ctx, false)
    }

    pub(crate) fn decode_arc(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, ctx, true)
    }
}

impl ToSexpr for Ellipse {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let head = if self.arc_angles.is_some() { "ellipse_arc" } else { "ellipse" };
        let mut list = begin_list(head, &self.style)?
            .with(point_list("center", &self.center, ctx)?)
            .with(pair("major_radius", &self.major_radius, ctx)?)
            .with(pair("minor_radius", &self.minor_radius, ctx)?)
            .with(pair("rotation_angle", &self.rotation, ctx)?);

        if let Some((start, end)) = &self.arc_angles {
            list.push(pair("start_angle", start, ctx)?);
            list.push(pair("end_angle", end, ctx)?);
        }

        finish_list(list, &self.style, None, ctx)
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_common::Color, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn round_trip<T: FromSexpr + ToSexpr + std::fmt::Debug>(src: &str) -> T {
        let value = parse(src).unwrap();
        let decoded = T::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(decoded.to_sexpr(&CTX).unwrap(), value, "{src}");
        decoded
    }

    #[test]
    fn legacy_arcs_are_corrected() {
        let arc = |start: (i32, i32), mid: (i32, i32), end: (i32, i32), version: u32| {
            let mm = |(x, y): (i32, i32)| format!("{} {}", f64::from(x) / 1e4, f64::from(y) / 1e4);
            let src = format!(
                "(arc (start {}) (mid {}) (end {}) (stroke (width 0) (type default)) (fill (type none)))",
                mm(start),
                mm(mid),
                mm(end)
            );
            let ctx = Context::for_format(FileFormat::SymbolLibrary, version);
            let arc = Arc::from_sexpr(&parse(&src).unwrap(), &ctx).unwrap();
            let p = |p: Point| (p.x.0, p.y.0);
            (p(arc.start), p(arc.mid), p(arc.end))
        };
        let (s, e) = ((100_000, 0), (0, 100_000));

        // 270°, through the far side of a circle of radius 10 mm about the origin: the complement
        // runs back from the end, through the near side.
        assert_eq!(arc(s, (-70_711, -70_711), e, 20230121), (e, (70_711, 70_711), s));
        assert_eq!(arc(s, (-70_711, -70_711), e, 20230122), (s, (-70_711, -70_711), e));

        // Not in a schematic's own drawings.
        let src = "(arc (start 10 0) (mid -7.0711 -7.0711) (end 0 10))";
        let ctx = Context::for_format(FileFormat::Schematic, 20230121);
        let sheet_arc = Arc::from_sexpr(&parse(src).unwrap(), &ctx).unwrap();
        assert_eq!(sheet_arc.start, Point::new(SchCoord(100_000), SchCoord(0)));

        // Less than 180°: unchanged.
        assert_eq!(arc(s, (70_711, 70_711), e, 20230121), (s, (70_711, 70_711), e));

        // Exactly 180°: narrowed to 179.5°.
        let (s, e) = ((100_000, 0), (-100_000, 0));
        assert_eq!(arc(s, (0, 100_000), e, 20230121), (s, (0, 99_565), e));
        assert_eq!(arc(s, (0, -100_000), e, 20230121), (s, (0, -99_565), e));
    }

    #[test]
    fn shapes_round_trip() {
        round_trip::<Arc>(
            "(arc (start 0 1.27) (mid 1.27 0) (end 0 -1.27) (stroke (width 0.254) (type default)) \
             (start_shape arrow (length 1.27) (width 0.635)) (fill (type none)))",
        );
        round_trip::<Circle>(
            "(circle private (center 0 0) (radius 2.54) (stroke (width 0) (type default)) (fill \
             (type background)) (custom_property \"k\" \"v\"))",
        );
        round_trip::<Rectangle>(
            "(rectangle (start -5.08 5.08) (end 5.08 -5.08) (radius 0.5) (stroke (width 0.254) \
             (type default)) (fill (type background)))",
        );
        round_trip::<Polyline>(
            "(polyline (pts (xy 0 0) (xy 1.27 1.27)) (stroke (width 0) (type default)) (end_shape \
             circle (stroke (width 0.1) (type dash))) (fill (type none)))",
        );
        round_trip::<Bezier>(
            "(bezier (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)) (stroke (width 0) (type default)) \
             (fill (type none)))",
        );
    }

    #[test]
    fn ellipses_round_trip() {
        let whole = "(ellipse (center 0 0) (major_radius 2) (minor_radius 1) (rotation_angle 30) \
                     (stroke (width 0) (type default)) (fill (type none)))";
        let ellipse = Ellipse::decode_ellipse(&parse(whole).unwrap(), &CTX).unwrap();
        assert_eq!(ellipse.to_sexpr(&CTX).unwrap(), parse(whole).unwrap());

        let arc = "(ellipse_arc (center 0 0) (major_radius 2) (minor_radius 1) (rotation_angle 0) \
                   (start_angle 10) (end_angle 200) (stroke (width 0) (type default)) (fill (type \
                   none)))";
        let ellipse = Ellipse::decode_arc(&parse(arc).unwrap(), &CTX).unwrap();
        assert_eq!(ellipse.arc_angles, Some((Angle(10.0), Angle(200.0))));
        assert_eq!(ellipse.to_sexpr(&CTX).unwrap(), parse(arc).unwrap());

        let misplaced = "(ellipse (center 0 0) (start_angle 10))";
        assert!(Ellipse::decode_ellipse(&parse(misplaced).unwrap(), &CTX).is_err());
    }

    #[test]
    fn stroke_defaults() {
        // No stroke list: zero width. A stroke list without a width: 6 mil.
        let bare = Circle::from_sexpr(&parse("(circle (center 0 0) (radius 1))").unwrap(), &CTX);
        assert_eq!(bare.unwrap().style.stroke.width, SchCoord::ZERO);

        let partial =
            Circle::from_sexpr(&parse("(circle (radius 1) (stroke (type dash)))").unwrap(), &CTX);
        let stroke = partial.unwrap().style.stroke;
        assert_eq!((stroke.width, stroke.style), (SchCoord(1524), LineStyle::Dash));
    }

    #[test]
    fn filled_polyline_closes() {
        let src = "(polyline (pts (xy 0 0) (xy 1 0) (xy 1 1) (xy 1 1)) (fill (type outline)))";
        let polyline = Polyline::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(polyline.points[3], Point::ORIGIN);
    }

    #[test]
    fn rectangle_radius_truncates() {
        let src = "(rectangle (start 0 0) (end 1 1) (radius 0.00019))";
        let rectangle = Rectangle::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(rectangle.corner_radius, SchCoord(1));

        // What is written reads back the same, although `0.0003` would truncate to 2 units.
        for radius in [1, 2, 3, 7, 12_700, 254_000, 999_999] {
            let mut rectangle = rectangle.clone();
            rectangle.corner_radius = SchCoord(radius);
            let reread = Rectangle::from_sexpr(&rectangle.to_sexpr(&CTX).unwrap(), &CTX).unwrap();
            assert_eq!(reread.corner_radius, SchCoord(radius));
        }

        let mut three = rectangle.clone();
        three.corner_radius = SchCoord(3);
        assert!(three.to_sexpr(&CTX).unwrap().to_string().contains("(radius 0.00035)"));
    }

    #[test]
    fn line_ending_defaults_are_not_written() {
        let src = "(arc (start 0 1) (mid 1 0) (end 0 -1) (start_shape none) (fill (type color) \
                   (color 1 2 3 1)))";
        let arc = Arc::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(arc.style.fill.color, Some(Color::rgba(1, 2, 3, 1.0)));
        assert_eq!(
            arc.to_sexpr(&CTX).unwrap().to_string(),
            "(arc (start 0 1) (mid 1 0) (end 0 -1) (stroke (width 0) (type default)) (fill (type \
             color) (color 1 2 3 1)))"
        );
    }

    #[test]
    fn errors() {
        let bad = |src: &str| Arc::from_sexpr(&parse(src).unwrap(), &CTX).is_err();
        assert!(bad("(arc (start 0 0) (end 1 1))"));
        assert!(bad("(arc (start 0 0) (end 1 1) (radius (at 0 0) (length 1) (angles 0 90)))"));
        assert!(bad("(arc (start 0 0) (mid 1 1) (end 2 0) (start_shape wedge))"));

        let src = "(bezier (pts (xy 0 0) (xy 1 1) (xy 2 2) (xy 3 3) (xy 4 4)))";
        assert!(Bezier::from_sexpr(&parse(src).unwrap(), &CTX).is_err());
    }
}
