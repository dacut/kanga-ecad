//! A footprint's 3D shapes: `(model "file.step" ...)` and `(model (type extruded) ...)`.

use {
    kanga_kicad_board_item::{decode_uuid, maybe_absent_bool, push_flag, push_uuid},
    kanga_kicad_common::{PcbCoord, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, number::format_double, pair,
    },
};

/// The value as a number is written (ten significant digits), so that what is written reads
/// back the same.
fn as_written(value: f64) -> f64 {
    format_double(value).ok().and_then(|text| text.parse().ok()).unwrap_or(value)
}

/// Reads `(name (xyz x y z))`, as the values are written.
fn decode_xyz(mut d: ListDecoder<'_>, ctx: &Context) -> Result<[f64; 3], DecodeError> {
    let value = d.next_value().ok_or_else(|| d.missing("`(xyz x y z)`"))?;
    let mut xyz = ListDecoder::new(value, "xyz")?;
    let point: [f64; 3] = [xyz.next(ctx)?, xyz.next(ctx)?, xyz.next(ctx)?];
    xyz.finish()?;
    d.finish()?;
    Ok(point.map(as_written))
}

/// Builds `(name (xyz x y z))`.
fn encode_xyz(name: &str, point: &[f64; 3], ctx: &Context) -> Result<List, EncodeError> {
    let xyz = point.iter().try_fold(List::named("xyz")?, |xyz, value| {
        Ok::<_, EncodeError>(xyz.with(value.to_sexpr(ctx)?))
    })?;
    Ok(List::named(name)?.with(xyz))
}

/// A 3D model file shown with the footprint: `(model "${KICAD9_3DMODEL_DIR}/R.step" ...)`
/// (KiCad's `FP_3DMODEL`).
#[derive(Clone, Debug, PartialEq)]
pub struct Model3D {
    /// The model's file. KiCad does not write models without one.
    pub filename: String,

    /// Whether the model is hidden. `(hide yes)`.
    pub hidden: bool,

    /// How opaque the model is, from 0 to 1.
    pub opacity: f64,

    /// Where the model is, relative to the footprint, in millimeters. Files before KiCad 5 gave
    /// it in inches, as `(at (xyz ...))`.
    pub offset: [f64; 3],

    /// The model's scale along each axis.
    pub scale: [f64; 3],

    /// The model's rotation about each axis, in degrees.
    pub rotation: [f64; 3],
}

impl Model3D {
    /// A model of `filename`, shown, opaque, unscaled, and in place.
    pub fn new(filename: impl Into<String>) -> Self {
        Self {
            filename: filename.into(),
            hidden: false,
            opacity: 1.0,
            offset: [0.0; 3],
            scale: [1.0; 3],
            rotation: [0.0; 3],
        }
    }

    /// Reads the rest of `(model "file" ...)` as KiCad's `parse3DModel` does, from just after
    /// the file name.
    pub(crate) fn decode_rest(
        filename: String,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<Self, DecodeError> {
        let mut model = Self::new(filename);

        for entry in d.entries() {
            let entry = entry?;

            if entry.name() == "hide" {
                model.hidden = maybe_absent_bool(entry, true, ctx)?;
                continue;
            }

            let Entry::List(child) = entry else {
                return Err(entry.unexpected());
            };

            match child.head() {
                // Before KiCad 5, the offset was in inches.
                "at" => {
                    model.offset = decode_xyz(child, ctx)?.map(|inches| as_written(inches * 25.4));
                }
                "opacity" => model.opacity = opacity_as_written(child.single(ctx)?),
                "offset" => model.offset = decode_xyz(child, ctx)?,
                "scale" => model.scale = decode_xyz(child, ctx)?,
                "rotate" => model.rotation = decode_xyz(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(model)
    }
}

/// The opacity as KiCad writes it, with four decimal places, so that what is written reads back
/// the same.
fn opacity_as_written(opacity: f64) -> f64 {
    if opacity.is_finite() { format!("{opacity:.4}").parse().unwrap_or(opacity) } else { opacity }
}

/// Writes `(model "file" ...)` as KiCad's footprint writer does.
impl ToSexpr for Model3D {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("model")?.with(self.filename.to_sexpr(ctx)?);
        push_flag(&mut list, "hide", self.hidden, ctx)?;

        if self.opacity != 1.0 {
            // KiCad writes the opacity with four decimal places.
            if !self.opacity.is_finite() {
                return Err(EncodeError::Invalid(format!(
                    "a 3D model's opacity is {}",
                    self.opacity
                )));
            }

            list.push(List::named("opacity")?.with(Atom::number(format!("{:.4}", self.opacity))?));
        }

        list.push(encode_xyz("offset", &self.offset, ctx)?);
        list.push(encode_xyz("scale", &self.scale, ctx)?);
        list.push(encode_xyz("rotate", &self.rotation, ctx)?);
        Ok(list.into())
    }
}

/// The layer an extruded body's outline is taken from.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BodyLayer {
    /// Chosen by KiCad. `auto`.
    #[default]
    Auto,

    /// The box around the pads. `pad_bbox`.
    PadBoundingBox,

    /// The shapes on a layer, such as `F.CrtYd`.
    Layer(Layer),
}

/// What an extruded body looks like it is made of.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BodyMaterial {
    /// `plastic`.
    #[default]
    Plastic,

    /// `matte`.
    Matte,

    /// `metal`.
    Metal,

    /// `copper`.
    Copper,
}

impl BodyMaterial {
    /// The keyword written for the material.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Plastic => "plastic",
            Self::Matte => "matte",
            Self::Metal => "metal",
            Self::Copper => "copper",
        }
    }
}

/// A 3D body KiCad makes by extruding an outline, for footprints without a model file:
/// `(model (type extruded) (overall_height h) ...)` (KiCad's `EXTRUDED_3D_BODY`).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtrudedBody {
    /// The body's UUID. KiCad gives a body without one a random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// Whether the body is hidden. `(hide yes)`.
    pub hidden: bool,

    /// The height of the top of the body above the board. KiCad does not write a body that is
    /// not above the board.
    pub height: PcbCoord,

    /// The gap between the board and the bottom of the body. `(body_pcb_gap ...)`.
    pub standoff: PcbCoord,

    /// Where the outline comes from.
    pub layer: BodyLayer,

    /// What the body looks like it is made of.
    pub material: BodyMaterial,

    /// The color as red, green, blue, and alpha from 0 to 1, or `None` for the material's own.
    /// `(color unspecified)`.
    pub color: Option<[f64; 4]>,

    /// Where the body is, relative to the footprint, in millimeters.
    pub offset: [f64; 3],

    /// The body's scale along each axis.
    pub scale: [f64; 3],

    /// The body's rotation about each axis, in degrees.
    pub rotation: [f64; 3],
}

impl Default for ExtrudedBody {
    fn default() -> Self {
        Self {
            uuid: None,
            hidden: false,
            height: PcbCoord::ZERO,
            standoff: PcbCoord::ZERO,
            layer: BodyLayer::Auto,
            material: BodyMaterial::Plastic,
            color: None,
            offset: [0.0; 3],
            scale: [1.0; 3],
            rotation: [0.0; 3],
        }
    }
}

impl ExtrudedBody {
    /// Reads the rest of `(model (type extruded) ...)` onto the body, as KiCad's footprint
    /// parser does: a footprint has one body, which each such entry updates.
    pub(crate) fn decode_onto(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "hide" => self.hidden = maybe_absent_bool(Entry::List(child), true, ctx)?,
                "uuid" => self.uuid = decode_uuid(child, ctx)?,
                "overall_height" => self.height = child.single(ctx)?,
                "body_pcb_gap" => self.standoff = child.single(ctx)?,
                "layer" => {
                    let name: String = child.single(ctx)?;

                    // KiCad keeps the layer it had for a name it does not know.
                    match name.as_str() {
                        "auto" => self.layer = BodyLayer::Auto,
                        "pad_bbox" => self.layer = BodyLayer::PadBoundingBox,
                        name => {
                            if let Some(layer) = Layer::from_name(name) {
                                self.layer = BodyLayer::Layer(layer);
                            }
                        }
                    }
                }
                "material" => {
                    let name: String = child.single(ctx)?;
                    self.material = match name.as_str() {
                        "matte" => BodyMaterial::Matte,
                        "metal" => BodyMaterial::Metal,
                        "copper" => BodyMaterial::Copper,
                        _ => BodyMaterial::Plastic,
                    };
                }
                "color" => {
                    if child.peek().and_then(Value::as_atom).map(Atom::text) == Some("unspecified")
                    {
                        child.next_value();
                        self.color = None;
                    } else {
                        let color = [
                            child.next(ctx)?,
                            child.next(ctx)?,
                            child.next(ctx)?,
                            child.next(ctx)?,
                        ];

                        // All zeros is KiCad's unspecified color.
                        self.color = Some(color).filter(|color| color != &[0.0; 4]);
                    }

                    child.finish()?;
                }
                "offset" => self.offset = decode_xyz(child, ctx)?,
                "scale" => self.scale = decode_xyz(child, ctx)?,
                "rotate" => self.rotation = decode_xyz(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(())
    }
}

/// Writes `(model (type extruded) ...)` as KiCad's footprint writer does.
impl ToSexpr for ExtrudedBody {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list =
            List::named("model")?.with(List::named("type")?.with(Atom::symbol("extruded")?));
        push_uuid(&mut list, self.uuid, ctx)?;
        list.push(pair("hide", &self.hidden, ctx)?);
        list.push(pair("overall_height", &self.height, ctx)?);
        list.push(pair("body_pcb_gap", &self.standoff, ctx)?);

        let layer = List::named("layer")?;
        list.push(match self.layer {
            BodyLayer::Auto => layer.with(Atom::symbol("auto")?),
            BodyLayer::PadBoundingBox => layer.with(Atom::symbol("pad_bbox")?),
            BodyLayer::Layer(l) => layer.with(l.to_sexpr(ctx)?),
        });

        list.push(List::named("material")?.with(Atom::symbol(self.material.keyword())?));

        let mut color = List::named("color")?;

        match self.color.filter(|color| color != &[0.0; 4]) {
            Some(rgba) => {
                for component in rgba {
                    color.push(component.to_sexpr(ctx)?);
                }
            }
            None => color.push(Atom::symbol("unspecified")?),
        }

        list.push(color);
        list.push(encode_xyz("offset", &self.offset, ctx)?);
        list.push(encode_xyz("scale", &self.scale, ctx)?);
        list.push(encode_xyz("rotate", &self.rotation, ctx)?);
        Ok(list.into())
    }
}

/// Reads `(model ...)` of either kind, as KiCad's footprint parser does: a model file is
/// returned, and an extruded body updates `body`.
pub(crate) fn decode_model(
    value: &Value,
    body: &mut Option<ExtrudedBody>,
    ctx: &Context,
) -> Result<Option<Model3D>, DecodeError> {
    let mut d = ListDecoder::new(value, "model")?;
    let first = d.next_value().ok_or_else(|| d.missing("a file name or `(type extruded)`"))?;

    if first.as_list().is_some() {
        let ty = ListDecoder::new(first, "type")?;
        let kind: Value = ty.single(ctx)?;

        if kind.as_symbol() != Some("extruded") {
            return Err(DecodeError::expected("extruded", &kind));
        }

        body.get_or_insert_with(ExtrudedBody::default).decode_onto(d, ctx)?;
        return Ok(None);
    }

    Model3D::decode_rest(String::from_sexpr(first, ctx)?, d, ctx).map(Some)
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    #[test]
    fn models() {
        let src = "(model \"${KICAD9_3DMODEL_DIR}/R.step\" (hide yes) (opacity 0.5000) (offset \
                   (xyz 0 0 0.1)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 90)))";
        let mut body = None;
        let model = decode_model(&parse(src).unwrap(), &mut body, &CTX).unwrap().unwrap();
        assert!(model.hidden);
        assert_eq!(model.opacity, 0.5);
        assert_eq!(model.to_sexpr(&CTX).unwrap().to_string(), src);

        // The legacy offset is in inches; the defaults are written in full.
        let legacy =
            decode_model(&parse("(model x.wrl hide (at (xyz 1 0 0)))").unwrap(), &mut body, &CTX)
                .unwrap()
                .unwrap();
        assert_eq!(legacy.offset, [25.4, 0.0, 0.0]);

        // Converted and overlong values are kept as they are written.
        let src = "(model x.wrl (at (xyz 0.3 0 0)) (scale (xyz 1.00000000001 1 1)))";
        let model = decode_model(&parse(src).unwrap(), &mut body, &CTX).unwrap().unwrap();
        assert_eq!((model.offset[0], model.scale[0]), (7.62, 1.0));
        let reread = decode_model(&model.to_sexpr(&CTX).unwrap(), &mut body, &CTX);
        assert_eq!(reread.unwrap().unwrap(), model);
        assert_eq!(
            Model3D::new("x").to_sexpr(&CTX).unwrap().to_string(),
            "(model \"x\" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))"
        );
        assert!(body.is_none());

        // The opacity is kept as it is written.
        let opacity = |text: &str| {
            let src = format!("(model x.wrl (opacity {text}))");
            decode_model(&parse(&src).unwrap(), &mut None, &CTX).unwrap().unwrap().opacity
        };
        assert_eq!(opacity("0.123456"), 0.1235);
        assert_eq!(opacity("0.999999"), 1.0);
    }

    #[test]
    fn extruded_bodies() {
        let src = "(model (type extruded) (uuid \"11111111-1111-1111-1111-111111111111\") (hide \
                   no) (overall_height 1.2) (body_pcb_gap 0.1) (layer \"F.CrtYd\") (material \
                   metal) (color 0.5 0.25 0 1) (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate \
                   (xyz 0 0 0)))";
        let mut body = None;
        assert!(decode_model(&parse(src).unwrap(), &mut body, &CTX).unwrap().is_none());
        let decoded = body.clone().unwrap();
        assert_eq!(decoded.layer, BodyLayer::Layer(Layer::F_CRTYD));
        assert_eq!(decoded.material, BodyMaterial::Metal);
        assert_eq!(decoded.to_sexpr(&CTX).unwrap().to_string(), src);

        // A second entry updates the body; unknown layers and materials are as KiCad reads them.
        let update = "(model (type extruded) (layer \"Nowhere\") (material wood) (color 0 0 0 0))";
        decode_model(&parse(update).unwrap(), &mut body, &CTX).unwrap();
        let updated = body.unwrap();
        assert_eq!(updated.layer, BodyLayer::Layer(Layer::F_CRTYD));
        assert_eq!(updated.material, BodyMaterial::Plastic);
        assert_eq!(updated.color, None);
        assert_eq!(updated.height, PcbCoord::from_mm(1.2));

        let mut body = None;
        assert!(decode_model(&parse("(model (type box))").unwrap(), &mut body, &CTX).is_err());
        assert!(
            decode_model(&parse("(model (type extruded) (depth 1))").unwrap(), &mut body, &CTX)
                .is_err()
        );
    }
}
