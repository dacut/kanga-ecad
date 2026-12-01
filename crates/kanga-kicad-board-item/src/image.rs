//! Reference images and points: `(image ...)` and `(point ...)` (KiCad's `PCB_REFERENCE_IMAGE`
//! and `PCB_POINT`).

use {
    crate::util::{Pt, decode_point, decode_uuid, push_flag, push_uuid},
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr,
        Value, number::format_general, pair,
    },
};

/// KiCad writes image data in lines of this many base64 characters.
const BASE64_LINE_LENGTH: usize = 76;

/// A bitmap image placed for reference: `(image (at x y) (layer "...") (data "...") ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReferenceImage {
    /// The image's center.
    pub position: Pt,

    /// The layer.
    pub layer: Layer,

    /// The rotation.
    pub rotation: Angle,

    /// The scale factor.
    ///
    /// For files before version `20260623`, KiCad corrects the scale for a pixel density it used
    /// to misread from the image's own metadata; that is not applied here.
    pub scale: f64,

    /// The opacity, from 0 to 1.
    pub opacity: f64,

    /// Whether the image is locked. `(locked yes)`.
    pub locked: bool,

    /// The image file (typically PNG), base64-encoded.
    pub data: String,

    /// The image's UUID. KiCad gives an image without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(image ...)` as KiCad's `parsePCB_REFERENCE_IMAGE` does. The data is not checked to be
/// an image.
impl FromSexpr for ReferenceImage {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "image")?;
        let mut image = Self {
            position: Pt::ORIGIN,
            layer: Layer::F_CU,
            rotation: Angle::ZERO,
            scale: 1.0,
            opacity: 1.0,
            locked: false,
            data: String::new(),
            uuid: None,
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "at" => image.position = decode_point(child, ctx)?,
                "layer" => image.layer = child.single(ctx)?,
                "rotate" => image.rotation = child.single(ctx)?,
                "opacity" => image.opacity = child.single(ctx)?,
                "scale" => {
                    let scale: f64 = child.single(ctx)?;
                    image.scale = if scale.is_normal() { scale } else { 1.0 };
                }
                "data" => {
                    while let Some(chunk) = child.next_value() {
                        let atom =
                            chunk
                                .as_atom()
                                .filter(|atom| atom.kind() != AtomKind::Number)
                                .ok_or_else(|| DecodeError::expected("base64 image data", chunk))?;
                        image.data.push_str(atom.text());
                    }
                }
                "locked" => image.locked = child.single(ctx)?,
                "uuid" => image.uuid = decode_uuid(child, ctx)?,
                "custom_property" => image.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(image)
    }
}

/// Writes `(image ...)` as KiCad's writer does.
impl ToSexpr for ReferenceImage {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        let mut list = List::named("image")?.with(at).with(pair("layer", &self.layer, ctx)?);

        if self.rotation != Angle::ZERO {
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

        push_flag(&mut list, "locked", self.locked, ctx)?;

        let mut data = List::named("data")?;
        let mut rest = self.data.as_str();

        while !rest.is_empty() {
            let split = rest.char_indices().nth(BASE64_LINE_LENGTH).map_or(rest.len(), |(i, _)| i);
            let (line, tail) = rest.split_at(split);
            data.push(Atom::string(line));
            rest = tail;
        }

        list.push(data);
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// A named point on a board or in a footprint, for snapping and measuring:
/// `(point (at x y) (size s) (layer "...") (uuid ...))` (KiCad's `PCB_POINT`).
#[derive(Clone, Debug, PartialEq)]
pub struct BoardPoint {
    /// Where the point is.
    pub position: Pt,

    /// The size of its marker.
    pub size: PcbCoord,

    /// The layer.
    pub layer: Layer,

    /// The point's UUID. KiCad gives a point without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(point ...)` as KiCad's `parsePCB_POINT` does.
impl FromSexpr for BoardPoint {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "point")?;
        let mut point = Self {
            position: Pt::ORIGIN,
            size: PcbCoord::ZERO,
            layer: Layer::F_CU,
            uuid: None,
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "at" => point.position = decode_point(child, ctx)?,
                "size" => point.size = child.single(ctx)?,
                "layer" => point.layer = child.single(ctx)?,
                "uuid" => point.uuid = decode_uuid(child, ctx)?,
                "custom_property" => point.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(point)
    }
}

/// Writes `(point ...)` as KiCad's writer does.
impl ToSexpr for BoardPoint {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        let mut list = List::named("point")?
            .with(at)
            .with(pair("size", &self.size, ctx)?)
            .with(pair("layer", &self.layer, ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    #[test]
    fn images() {
        let long = "A".repeat(80);
        let src = format!(
            "(image (at 1 2) (layer \"User.1\") (rotate 90) (scale 0.5) (opacity 0.25) (locked yes) \
             (data \"{}\" \"AAAA\") (uuid \"11111111-1111-1111-1111-111111111111\"))",
            &long[..76]
        );
        let image = ReferenceImage::from_sexpr(&parse(&src).unwrap(), &BOARD).unwrap();
        assert_eq!(image.data.len(), 80);
        assert_eq!(image.to_sexpr(&BOARD).unwrap().to_string(), src);

        let mut odd = image.clone();
        odd.opacity = 2.0;
        assert!(odd.to_sexpr(&BOARD).is_err());

        let bad = |src: &str| ReferenceImage::from_sexpr(&parse(src).unwrap(), &BOARD).is_err();
        assert!(bad("(image (data 1234))"));
        assert!(bad("(image (locked))"));
        assert!(bad("(image (size 1))"));
        let zero =
            ReferenceImage::from_sexpr(&parse("(image (scale 0))").unwrap(), &BOARD).unwrap();
        assert_eq!(zero.scale, 1.0);
    }

    #[test]
    fn points() {
        let src = "(point (at 1 2) (size 0.5) (layer \"F.Fab\") (uuid \"11111111-1111-1111-1111-111111111111\") \
                   (custom_property \"k\" \"v\"))";
        let point = BoardPoint::from_sexpr(&parse(src).unwrap(), &BOARD).unwrap();
        assert_eq!(point.size, PcbCoord(500_000));
        assert_eq!(point.to_sexpr(&BOARD).unwrap().to_string(), src);
        assert!(BoardPoint::from_sexpr(&parse("(point (shape x))").unwrap(), &BOARD).is_err());
    }
}
