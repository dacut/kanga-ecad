//! Graphic shapes, rule areas, and images.

use {
    crate::{
        instance::{
            InstancePath, ProjectInstances, Variant, VariantBase, VariantOwner, decode_projects,
            encode_projects, encode_variants,
        },
        util::{decode_point, point_list},
    },
    base64::{
        Engine as _, alphabet,
        engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    },
    kanga_image_header::{Header, Resolution},
    kanga_kicad_common::{Angle, CustomProperties, FillType, Point, SchCoord, Uuid},
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
        number::format_general, pair,
    },
    kanga_kicad_symbol::{Arc, Bezier, Circle, DrawItem, Ellipse, Polyline, Rectangle, ShapeStyle},
    std::collections::BTreeMap,
};

/// The geometry of a [`Shape`]. These are the same types as in symbol units; on a sheet, the Y
/// axis points down.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeKind {
    /// `(arc ...)`.
    Arc(Arc),

    /// `(bezier ...)`.
    Bezier(Bezier),

    /// `(circle ...)`.
    Circle(Circle),

    /// `(ellipse ...)` or `(ellipse_arc ...)`.
    Ellipse(Ellipse),

    /// `(polyline ...)` with more than two points. Fewer cannot be written.
    Polyline(Polyline),

    /// `(rectangle ...)`.
    Rectangle(Rectangle),
}

impl ShapeKind {
    /// Stroke, fill, and the other common properties.
    pub fn style(&self) -> &ShapeStyle {
        match self {
            Self::Arc(s) => &s.style,
            Self::Bezier(s) => &s.style,
            Self::Circle(s) => &s.style,
            Self::Ellipse(s) => &s.style,
            Self::Polyline(s) => &s.style,
            Self::Rectangle(s) => &s.style,
        }
    }

    /// Stroke, fill, and the other common properties, mutably.
    pub fn style_mut(&mut self) -> &mut ShapeStyle {
        match self {
            Self::Arc(s) => &mut s.style,
            Self::Bezier(s) => &mut s.style,
            Self::Circle(s) => &mut s.style,
            Self::Ellipse(s) => &mut s.style,
            Self::Polyline(s) => &mut s.style,
            Self::Rectangle(s) => &mut s.style,
        }
    }

    fn encode(&self, ctx: &Context) -> Result<Value, EncodeError> {
        match self {
            Self::Arc(s) => s.to_sexpr(ctx),
            Self::Bezier(s) => s.to_sexpr(ctx),
            Self::Circle(s) => s.to_sexpr(ctx),
            Self::Ellipse(s) => s.to_sexpr(ctx),
            Self::Polyline(s) => s.to_sexpr(ctx),
            Self::Rectangle(s) => s.to_sexpr(ctx),
        }
    }
}

/// A graphic shape on a sheet: an arc, Bézier, circle, ellipse, polyline, or rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The geometry and style.
    pub kind: ShapeKind,

    /// The shape's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,
}

impl Shape {
    /// The list heads that are shapes.
    pub const HEADS: [&'static str; 7] =
        ["arc", "bezier", "circle", "ellipse", "ellipse_arc", "polyline", "rectangle"];
}

/// Reads a schematic shape. Its geometry is read like a symbol shape's; on a sheet it may also
/// have a UUID and a lock, and an `outline` fill means a fill in the stroke's color.
impl FromSexpr for Shape {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let list = value.as_list().ok_or_else(|| DecodeError::expected("a shape", value))?;
        let mut uuid = Uuid::NIL;
        let mut locked = false;
        let mut geometry = kanga_kicad_sexpr::List { items: Vec::new(), span: list.span };

        for item in &list.items {
            match item.as_list().and_then(|l| l.head()) {
                Some("uuid") => uuid = ListDecoder::new(item, "uuid")?.single(ctx)?,
                Some("locked") => locked = ListDecoder::new(item, "locked")?.single(ctx)?,
                _ => geometry.items.push(item.clone()),
            }
        }

        let geometry = Value::List(geometry);
        let mut kind = match DrawItem::from_sexpr(&geometry, ctx)? {
            DrawItem::Arc(s) => ShapeKind::Arc(s),
            DrawItem::Bezier(s) => ShapeKind::Bezier(s),
            DrawItem::Circle(s) => ShapeKind::Circle(s),
            DrawItem::Ellipse(s) => ShapeKind::Ellipse(s),
            DrawItem::Polyline(s) => ShapeKind::Polyline(s),
            DrawItem::Rectangle(s) => ShapeKind::Rectangle(s),
            _ => return Err(DecodeError::expected("a shape", value)),
        };

        fix_outline_fill(kind.style_mut());
        Ok(Self { kind, uuid, locked })
    }
}

/// KiCad's `fixupSchFillMode`: on a sheet, an `outline` fill becomes a fill in the stroke color.
pub(crate) fn fix_outline_fill(style: &mut ShapeStyle) {
    if style.fill.fill_type == FillType::Outline {
        style.fill.fill_type = FillType::Color;
        style.fill.color = style.stroke.color;
    }
}

/// Writes the shape as KiCad's `saveShape` does: the UUID (unless nil) and lock go after the
/// fill, before custom properties. A polyline with fewer than three points is an error, since it
/// would not read back as a shape; a two-point one is a [`Line`](crate::Line) of kind
/// [`LineKind::Graphic`](crate::LineKind::Graphic).
impl ToSexpr for Shape {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        if let ShapeKind::Polyline(polyline) = &self.kind
            && polyline.points.len() < 3
        {
            return Err(EncodeError::Invalid(format!(
                "a polyline shape needs at least three points, not {}; write a two-point one as a \
                 graphic line",
                polyline.points.len()
            )));
        }

        encode_shape(&self.kind, &self.uuid, self.locked, ctx)
    }
}

fn encode_shape(
    kind: &ShapeKind,
    uuid: &Uuid,
    locked: bool,
    ctx: &Context,
) -> Result<Value, EncodeError> {
    let mut value = kind.encode(ctx)?;

    if let Some(list) = value.as_list_mut() {
        let at = list
            .items
            .iter()
            .position(|item| item.as_list().is_some_and(|l| l.is("custom_property")))
            .unwrap_or(list.items.len());
        let mut tail = Vec::new();

        if !uuid.is_nil() {
            tail.push(pair("uuid", uuid, ctx)?.into());
        }

        if locked {
            tail.push(pair("locked", &true, ctx)?.into());
        }

        list.items.splice(at..at, tail);
    }

    Ok(value)
}

/// One use of a rule area's sheet: its variants there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleAreaInstance {
    /// The path of sheets leading to this use.
    pub path: InstancePath,

    /// Variants, by name.
    pub variants: BTreeMap<String, Variant>,
}

/// An area applying attributes to the items inside it:
/// `(rule_area (exclude_from_sim no) ... (polyline (pts ...) ... (uuid ...)))`.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleArea {
    /// Locked against editing.
    pub locked: bool,

    /// Excluded from simulation.
    pub exclude_from_sim: bool,

    /// Included in the bill of materials.
    pub in_bom: bool,

    /// Placed on the board.
    pub on_board: bool,

    /// Do not populate.
    pub dnp: bool,

    /// Per-use variants, by project.
    pub instances: Vec<ProjectInstances<RuleAreaInstance>>,

    /// The outline, whose UUID is the rule area's.
    pub outline: Polyline,

    /// The rule area's UUID.
    pub uuid: Uuid,

    /// User-defined key/value data. (KiCad writes these both inside the outline and after it.)
    pub custom_properties: CustomProperties,
}

impl RuleArea {
    fn variant_base(&self) -> VariantBase {
        VariantBase {
            dnp: self.dnp,
            exclude_from_sim: self.exclude_from_sim,
            in_bom: self.in_bom,
            on_board: self.on_board,
            in_pos_files: true,
        }
    }
}

impl FromSexpr for RuleArea {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "rule_area")?;
        let mut area = Self {
            locked: false,
            exclude_from_sim: false,
            in_bom: true,
            on_board: true,
            dnp: false,
            instances: Vec::new(),
            outline: Polyline::default(),
            uuid: Uuid::NIL,
            custom_properties: CustomProperties::default(),
        };

        let mut instances = Vec::new();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "polyline" => {
                    let shape: Shape = child.decode(ctx)?;
                    let ShapeKind::Polyline(mut outline) = shape.kind else {
                        return Err(DecodeError::expected("a polyline", child.value()));
                    };

                    // Only the outline's geometry, stroke, fill, and UUID apply.
                    outline.style.custom_properties = CustomProperties::default();
                    outline.style.private = false;
                    area.outline = outline;
                    area.uuid = shape.uuid;
                }
                "exclude_from_sim" => area.exclude_from_sim = child.single(ctx)?,
                "in_bom" => area.in_bom = child.single(ctx)?,
                "on_board" => area.on_board = child.single(ctx)?,
                "dnp" => area.dnp = child.single(ctx)?,
                "locked" => area.locked = child.single(ctx)?,
                "custom_property" => area.custom_properties.decode_entry(child, ctx)?,

                // Read after the rest, below.
                "instances" => instances.push(child),

                _ => return Err(child.unexpected()),
            }
        }

        // Instances are read last, so that their variants are compared with the item's final
        // attributes wherever the list is.
        for child in instances {
            let base = area.variant_base();
            let projects = decode_projects(child, ctx, |mut path| {
                let mut instance =
                    RuleAreaInstance { path: path.next(ctx)?, variants: BTreeMap::new() };

                for part in path.children() {
                    let part = part?;

                    if part.head() != "variant" {
                        return Err(part.unexpected());
                    }

                    let (name, variant) = Variant::decode(part, base, VariantOwner::RuleArea, ctx)?;

                    // KiCad drops unnamed variants of rule areas.
                    if !name.is_empty() {
                        instance.variants.insert(name, variant);
                    }
                }

                Ok(Some(instance))
            })?;
            area.instances.extend(projects);
        }

        Ok(area)
    }
}

/// Writes the rule area as KiCad's `saveRuleArea` does. Only uses with variants that differ
/// from the area are written.
impl ToSexpr for RuleArea {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("rule_area")?;

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        list.push(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?);
        list.push(pair("in_bom", &self.in_bom, ctx)?);
        list.push(pair("on_board", &self.on_board, ctx)?);
        list.push(pair("dnp", &self.dnp, ctx)?);

        let base = self.variant_base();
        encode_projects(&mut list, &self.instances, ctx, |instance| {
            if !crate::instance::any_variant_differs(
                &instance.variants,
                base,
                VariantOwner::RuleArea,
            ) {
                return Ok(None);
            }

            let mut path = List::named("path")?.with(instance.path.to_sexpr(ctx)?);
            encode_variants(&mut path, &instance.variants, base, VariantOwner::RuleArea, ctx)?;
            Ok(Some(path))
        })?;

        let mut outline = self.outline.clone();
        outline.style.custom_properties = self.custom_properties.clone();
        list.push(encode_shape(&ShapeKind::Polyline(outline), &self.uuid, false, ctx)?);

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// A bitmap image placed on a sheet: `(image (at ...) (scale 0.5) (uuid ...) (data "...")`.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// The image's center.
    pub position: Point,

    /// The rotation.
    pub rotation: Angle,

    /// The scale factor, on top of the size the image file asks for (see [`size`](Self::size)).
    ///
    /// Older versions of KiCad ignored the resolution in image files, or rounded it. The scale of
    /// images from such files is corrected when they are read, so that they keep their size.
    pub scale: f64,

    /// The opacity, from 0 to 1.
    pub opacity: f64,

    /// The image's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// The image file (typically PNG), base64-encoded.
    pub data: String,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// The resolution of images whose files do not give one, in pixels per inch.
const DEFAULT_RESOLUTION: f64 = 300.0;

/// Up to this version, all images had the default resolution.
const LAST_FIXED_RESOLUTION_VERSION: u32 = 20230121;

/// Before this version, resolutions were rounded down to whole pixels per centimeter.
const EXACT_RESOLUTION_VERSION: u32 = 20260623;

/// The resolution KiCad gives an image, in pixels per inch, and the one it gave it when it rounded
/// pixels per centimeter down.
fn resolutions(header: &Header) -> [f64; 2] {
    // Exact to a hundredth.
    let per_centimeter = |value: f64| {
        [value, value.trunc()]
            .map(|v| if v > 1.0 { (v * 2.54).round() } else { DEFAULT_RESOLUTION })
    };
    match header.resolution {
        Some(Resolution::PerMeter(count)) => per_centimeter(f64::from(count) / 100.0),
        Some(Resolution::PerCentimeter(count)) => per_centimeter(count.into()),
        Some(Resolution::PerInch(count) | Resolution::Unknown(count)) if count > 1 => {
            [count.into(); 2]
        }
        _ => [DEFAULT_RESOLUTION; 2],
    }
}

impl Image {
    /// The image file, or `None` if [`data`](Self::data) is not valid base64.
    pub fn file(&self) -> Option<Vec<u8>> {
        const CONFIG: GeneralPurposeConfig =
            GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
        GeneralPurpose::new(&alphabet::STANDARD, CONFIG).decode(&self.data).ok()
    }

    /// The width and height on the sheet before the image is rotated, in schematic units, given
    /// the header of its [file](Self::file).
    pub fn size(&self, header: &Header) -> [f64; 2] {
        let units_per_inch = 25.4 * SchCoord::IU_PER_MM;
        let pixel = units_per_inch / resolutions(header)[0] * self.scale;
        [header.width, header.height].map(|pixels| f64::from(pixels) * pixel)
    }

    /// Corrects the scale read from an older version of the format.
    fn correct_scale(&mut self, version: u32) {
        // Zero is for an unknown version.
        if version == 0 || version >= EXACT_RESOLUTION_VERSION {
            return;
        }
        let Some(header) = self.file().and_then(|file| Header::read(&file)) else { return };
        let [resolution, rounded] = resolutions(&header);
        let assumed =
            if version <= LAST_FIXED_RESOLUTION_VERSION { DEFAULT_RESOLUTION } else { rounded };
        if assumed != resolution {
            self.scale *= resolution / assumed;
        }
    }
}

/// KiCad writes image data in lines of this many base64 characters.
const BASE64_LINE_LENGTH: usize = 76;

impl FromSexpr for Image {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "image")?;
        let mut image = Self {
            position: Point::ORIGIN,
            rotation: Angle::ZERO,
            scale: 1.0,
            opacity: 1.0,
            uuid: Uuid::NIL,
            locked: false,
            data: String::new(),
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "at" => image.position = decode_point(child, ctx)?,
                "rotate" => image.rotation = child.single(ctx)?,
                "opacity" => image.opacity = child.single(ctx)?,
                "scale" => {
                    let scale: f64 = child.single(ctx)?;
                    image.scale = if scale.is_normal() { scale } else { 1.0 };
                }
                "uuid" => image.uuid = child.single(ctx)?,
                "locked" => image.locked = child.single(ctx)?,
                "data" => {
                    while let Some(chunk) = child.next_value() {
                        let atom = chunk
                            .as_atom()
                            .ok_or_else(|| DecodeError::expected("base64 image data", chunk))?;
                        image.data.push_str(atom.text());
                    }
                }
                "custom_property" => image.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        image.correct_scale(ctx.version);
        Ok(image)
    }
}

impl ToSexpr for Image {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("image")?.with(point_list("at", &self.position, ctx)?);

        if self.rotation.degrees() != 0.0 {
            list.push(pair("rotate", &self.rotation, ctx)?);
        }

        // KiCad writes these two with `{:g}`.
        if self.scale != 1.0 {
            list.push(List::named("scale")?.with(Atom::number(format_general(self.scale, 6)?)?));
        }

        // Not written when 1, so anything that would not read back is refused.
        if self.opacity.is_nan() || self.opacity > 1.0 {
            return Err(EncodeError::Invalid(format!(
                "image opacity {} is not a number from 0 to 1",
                self.opacity
            )));
        }

        if self.opacity < 1.0 {
            list.push(
                List::named("opacity")?.with(Atom::number(format_general(self.opacity, 6)?)?),
            );
        }

        list.push(pair("uuid", &self.uuid, ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        let mut data = List::named("data")?;
        let bytes = self.data.as_bytes();

        // Base64 is ASCII, so splitting at byte offsets keeps each chunk valid; anything else is
        // copied through as one chunk.
        if self.data.is_ascii() {
            for chunk in bytes.chunks(BASE64_LINE_LENGTH) {
                data.push(Atom::string(String::from_utf8_lossy(chunk).into_owned()));
            }
        } else {
            data.push(Atom::string(self.data.as_str()));
        }

        list.push(data);
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::{Color, Fill},
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context =
        Context::for_format(FileFormat::Schematic, kanga_kicad_common::SCHEMATIC_VERSION);
    const UUID: &str = "(uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\")";

    #[test]
    fn shapes_round_trip() {
        for src in [
            format!(
                "(rectangle (start 0 0) (end 10 10) (stroke (width 0) (type default)) (fill (type none)) {UUID} (locked yes))"
            ),
            format!(
                "(circle (center 5 5) (radius 2) (stroke (width 0.254) (type dash)) (fill (type background)) {UUID} (custom_property \"k\" \"v\"))"
            ),
            format!(
                "(polyline (pts (xy 0 0) (xy 1 1) (xy 2 0)) (stroke (width 0) (type default)) (fill (type none)) {UUID})"
            ),
        ] {
            let value = parse(&src).unwrap();
            let shape = Shape::from_sexpr(&value, &CTX).unwrap();
            assert_eq!(shape.to_sexpr(&CTX).unwrap(), value, "{src}");
        }
    }

    #[test]
    fn outline_fill_uses_stroke_color() {
        let src = "(circle (center 0 0) (radius 1) (stroke (width 0) (type default) (color 1 2 3 1)) (fill (type outline)))";
        let shape = Shape::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(
            shape.kind.style().fill,
            Fill { fill_type: FillType::Color, color: Some(Color::rgba(1, 2, 3, 1.0)) }
        );
    }

    #[test]
    fn rule_area_round_trip() {
        let src = format!(
            "(rule_area (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
                (instances (project \"p\" (path \"/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\" (variant (name \"V\") (dnp yes)))))
                (polyline (pts (xy 0 0) (xy 10 0) (xy 10 10)) (stroke (width 0) (type dash)) (fill (type none)) {UUID} (custom_property \"a\" \"b\"))
                (custom_property \"a\" \"b\"))"
        );
        let value = parse(&src).unwrap();
        let area = RuleArea::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(area.outline.points.len(), 3);
        assert_eq!(area.to_sexpr(&CTX).unwrap(), value);
    }

    #[test]
    fn image_round_trip() {
        let data = "A".repeat(100);
        let src = format!(
            "(image (at 10 20) (scale 0.5) {UUID} (data \"{}\" \"{}\"))",
            &data[..76],
            &data[76..]
        );
        let value = parse(&src).unwrap();
        let image = Image::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(image.data, data);
        assert_eq!(image.to_sexpr(&CTX).unwrap(), value);

        for opacity in [f64::NAN, f64::INFINITY, 1.5] {
            let bad = Image { opacity, ..image.clone() };
            assert!(matches!(bad.to_sexpr(&CTX), Err(EncodeError::Invalid(_))), "{opacity}");
        }
    }

    #[test]
    fn short_polylines_are_refused() {
        let src = format!(
            "(polyline (pts (xy 0 0) (xy 1 1) (xy 2 0)) (stroke (width 0) (type default)) (fill (type none)) {UUID})"
        );
        let shape = Shape::from_sexpr(&parse(&src).unwrap(), &CTX).unwrap();

        for len in 0..3 {
            let mut short = shape.clone();
            let ShapeKind::Polyline(polyline) = &mut short.kind else { unreachable!() };
            polyline.points.truncate(len);
            assert!(matches!(short.to_sexpr(&CTX), Err(EncodeError::Invalid(_))), "{len}");
        }
    }
}
