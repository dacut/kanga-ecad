//! Dimensions: `(dimension (type aligned) ...)` and the other kinds (KiCad's
//! `PCB_DIMENSION_BASE` and its subclasses).

use {
    crate::{
        Text,
        util::{Pt, decode_point, decode_uuid, maybe_absent_bool, push_flag, push_uuid},
    },
    kanga_kicad_common::{CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FileFormat, FromSexpr, List, ListDecoder,
        ToSexpr, Value, pair,
    },
};

/// The default arrow length, 50 mils.
const DEFAULT_ARROW_LENGTH: PcbCoord = PcbCoord(1_270_000);

/// The default extension height of aligned dimensions: the arrow length times sin 27.5°,
/// truncated, as KiCad computes it.
const DEFAULT_EXTENSION_HEIGHT: PcbCoord = PcbCoord(586_412);

/// The direction an orthogonal dimension measures in.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Orientation {
    /// Horizontally (`0`).
    #[default]
    Horizontal,

    /// Vertically (`1`).
    Vertical,
}

/// The frame drawn around a leader's text.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TextFrame {
    /// None (`0`).
    #[default]
    None,
    /// A rectangle (`1`).
    Rectangle,
    /// A circle (`2`).
    Circle,
    /// A rounded rectangle (`3`).
    RoundedRectangle,
}

/// The kind of dimension, with the properties only that kind has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DimensionKind {
    /// The distance between two points, measured along the line between them.
    Aligned {
        /// How far the dimension line is offset from the measured points.
        height: PcbCoord,
        /// How far the extension lines go past the dimension line.
        extension_height: PcbCoord,
    },

    /// The horizontal or vertical distance between two points.
    Orthogonal {
        /// How far the dimension line is offset from the measured points.
        height: PcbCoord,
        /// How far the extension lines go past the dimension line.
        extension_height: PcbCoord,
        /// Which distance is measured.
        orientation: Orientation,
    },

    /// An arrow pointing at something, with text.
    Leader {
        /// The frame around the text.
        text_frame: TextFrame,
    },

    /// A center mark.
    Center,

    /// The radius of an arc or circle.
    Radial {
        /// The length of the leader line to the text.
        leader_length: PcbCoord,
    },
}

impl DimensionKind {
    fn keyword(&self) -> &'static str {
        match self {
            Self::Aligned { .. } => "aligned",
            Self::Orthogonal { .. } => "orthogonal",
            Self::Leader { .. } => "leader",
            Self::Center => "center",
            Self::Radial { .. } => "radial",
        }
    }
}

/// The units a dimension shows its value in.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DimensionUnits {
    /// Inches (`0`).
    #[default]
    Inches,
    /// Mils (`1`).
    Mils,
    /// Millimeters (`2`).
    Millimeters,
    /// The board's units (`3`).
    Automatic,
}

/// How the units follow a dimension's value.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum UnitsFormat {
    /// Not shown: `1234.0` (`0`).
    NoSuffix,
    /// After the value: `1234.0 mm` (`1`).
    #[default]
    BareSuffix,
    /// In parentheses: `1234.0 (mm)` (`2`).
    ParenSuffix,
}

/// Where a dimension's text goes.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TextPosition {
    /// Beside the dimension line (`0`).
    #[default]
    Outside,
    /// In the dimension line (`1`).
    Inline,
    /// Where the user put it (`2`).
    Manual,
}

/// How a dimension's value is shown: `(format (prefix "") (suffix "") (units 3) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct DimensionFormat {
    /// Text before the value.
    pub prefix: String,

    /// Text after the value.
    pub suffix: String,

    /// The units.
    pub units: DimensionUnits,

    /// How the units are shown.
    pub units_format: UnitsFormat,

    /// The precision, as KiCad's `DIM_PRECISION`: 0 to 5 for that many decimal places, and 6
    /// to 9 for 2 to 5 places in millimeters scaled to the units shown.
    pub precision: u8,

    /// Text shown instead of the value. `(override_value "...")`.
    pub override_value: Option<String>,

    /// Whether trailing zeros are dropped. `(suppress_zeroes yes)`.
    pub suppress_zeroes: bool,
}

/// How a dimension is drawn: `(style (thickness 0.1) (arrow_length 1.27) ...)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DimensionStyle {
    /// The line width.
    pub thickness: PcbCoord,

    /// The arrowheads' length.
    pub arrow_length: PcbCoord,

    /// Where the text goes.
    pub text_position: TextPosition,

    /// Whether the arrows of an aligned or orthogonal dimension point out from the dimension
    /// line (`outward`) or in (`inward`).
    pub arrows_outward: bool,

    /// The gap between the measured points and the extension lines.
    pub extension_offset: PcbCoord,

    /// Whether the text is kept parallel to the dimension line. `(keep_text_aligned yes)`.
    pub keep_text_aligned: bool,
}

/// A dimension on a board or in a footprint (KiCad's `PCB_DIMENSION_BASE`).
///
/// KiCad recomputes a dimension's text (and, unless placed manually, its position) from its
/// points and format when loading it. They are kept as written here; files saved by KiCad already
/// have them computed.
#[derive(Clone, Debug, PartialEq)]
pub struct Dimension {
    /// The kind of dimension.
    pub kind: DimensionKind,

    /// Whether the dimension is locked. `(locked yes)`.
    pub locked: bool,

    /// The layer.
    pub layer: Layer,

    /// The dimension's UUID. KiCad gives a dimension without one (or with one it cannot read) a
    /// random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// The first measured point (a center mark's or radial dimension's center).
    pub start: Pt,

    /// The second measured point.
    pub end: Pt,

    /// How the value is shown. Center marks have no text, so this is not written for them.
    pub format: DimensionFormat,

    /// How the dimension is drawn.
    pub style: DimensionStyle,

    /// The dimension's text. Its layer, UUID, and lock are the dimension's: KiCad writes them in
    /// both places and reads the text's last. Center marks have no text.
    pub text: Text,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Dimension {
    /// A dimension of `kind` from `start` to `end`, with KiCad's defaults for that kind.
    pub fn new(kind: DimensionKind, start: Pt, end: Pt) -> Self {
        let mut dimension = Self {
            kind,
            locked: false,
            layer: Layer::DWGS_USER,
            uuid: None,
            start,
            end,
            format: DimensionFormat {
                prefix: String::new(),
                suffix: String::new(),
                units: DimensionUnits::Inches,
                units_format: UnitsFormat::BareSuffix,
                precision: 4,
                override_value: None,
                suppress_zeroes: false,
            },
            style: DimensionStyle {
                thickness: PcbCoord(200_000),
                arrow_length: DEFAULT_ARROW_LENGTH,
                text_position: TextPosition::Outside,
                arrows_outward: true,
                extension_offset: PcbCoord::ZERO,
                keep_text_aligned: true,
            },
            text: Text::new(String::new(), Layer::DWGS_USER),
            custom_properties: CustomProperties::default(),
        };

        match kind {
            DimensionKind::Leader { .. } => {
                dimension.format.units_format = UnitsFormat::NoSuffix;
                dimension.format.override_value = Some("Leader".to_owned());
                dimension.style.keep_text_aligned = false;
            }
            DimensionKind::Radial { .. } => {
                dimension.format.units_format = UnitsFormat::NoSuffix;
                dimension.format.prefix = "R ".to_owned();
            }
            DimensionKind::Center => dimension.format.units_format = UnitsFormat::NoSuffix,
            DimensionKind::Aligned { .. } | DimensionKind::Orthogonal { .. } => {}
        }

        dimension
    }

    /// The default properties of each kind, before a file sets them.
    fn default_kind(keyword: &str) -> Option<DimensionKind> {
        let aligned = (PcbCoord::ZERO, DEFAULT_EXTENSION_HEIGHT);

        Some(match keyword {
            "aligned" => DimensionKind::Aligned { height: aligned.0, extension_height: aligned.1 },
            "orthogonal" => DimensionKind::Orthogonal {
                height: aligned.0,
                extension_height: aligned.1,
                orientation: Orientation::Horizontal,
            },
            "leader" => DimensionKind::Leader { text_frame: TextFrame::None },
            "center" => DimensionKind::Center,
            "radial" => {
                DimensionKind::Radial { leader_length: PcbCoord(3 * DEFAULT_ARROW_LENGTH.0) }
            }
            _ => return None,
        })
    }
}

/// Reads an integer and clamps it to `0..=max`, as KiCad does for most dimension enums.
fn clamped(d: ListDecoder<'_>, max: i64, ctx: &Context) -> Result<i64, DecodeError> {
    Ok(d.single::<i64>(ctx)?.clamp(0, max))
}

impl DimensionFormat {
    fn decode(&mut self, mut d: ListDecoder<'_>, ctx: &Context) -> Result<(), DecodeError> {
        for entry in d.entries() {
            let entry = entry?;

            match (entry.name(), entry) {
                ("suppress_zeroes", entry) => {
                    self.suppress_zeroes = maybe_absent_bool(entry, true, ctx)?
                }
                ("prefix", Entry::List(child)) => self.prefix = child.single(ctx)?,
                ("suffix", Entry::List(child)) => self.suffix = child.single(ctx)?,
                ("override_value", Entry::List(child)) => {
                    self.override_value = Some(child.single(ctx)?)
                }
                ("units", Entry::List(child)) => {
                    // KiCad clamps to 0–4 and ignores 4.
                    self.units = match clamped(child, 4, ctx)? {
                        0 => DimensionUnits::Inches,
                        1 => DimensionUnits::Mils,
                        2 => DimensionUnits::Millimeters,
                        3 => DimensionUnits::Automatic,
                        _ => self.units,
                    };
                }
                ("units_format", Entry::List(child)) => {
                    self.units_format = match clamped(child, 3, ctx)? {
                        0 => UnitsFormat::NoSuffix,
                        1 => UnitsFormat::BareSuffix,
                        _ => UnitsFormat::ParenSuffix,
                    };
                }
                ("precision", Entry::List(child)) => {
                    let value = child.value();
                    self.precision =
                        child.single::<u8>(ctx).ok().filter(|p| *p <= 9).ok_or_else(|| {
                            DecodeError::invalid("dimension precision must be 0 to 9", value)
                        })?;
                }
                (_, entry) => return Err(entry.unexpected()),
            }
        }

        Ok(())
    }

    fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let units = match self.units {
            DimensionUnits::Inches => 0,
            DimensionUnits::Mils => 1,
            DimensionUnits::Millimeters => 2,
            DimensionUnits::Automatic => 3,
        };
        let units_format = match self.units_format {
            UnitsFormat::NoSuffix => 0,
            UnitsFormat::BareSuffix => 1,
            UnitsFormat::ParenSuffix => 2,
        };

        let mut list = List::named("format")?
            .with(pair("prefix", &self.prefix, ctx)?)
            .with(pair("suffix", &self.suffix, ctx)?)
            .with(pair("units", &units, ctx)?)
            .with(pair("units_format", &units_format, ctx)?)
            .with(pair("precision", &self.precision, ctx)?);

        if let Some(value) = &self.override_value {
            list.push(pair("override_value", value, ctx)?);
        }

        push_flag(&mut list, "suppress_zeroes", self.suppress_zeroes, ctx)?;
        Ok(list)
    }
}

/// Reads `(dimension ...)` as KiCad's `parseDIMENSION` does. Dimensions in the form before
/// KiCad 6, with `(width ...)` in place of `(type ...)`, are not read.
impl FromSexpr for Dimension {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "dimension")?;
        let locked_before = d.next_flag("locked");

        let type_value = d.next_value().ok_or_else(|| d.missing("`(type ...)`"))?;
        let type_list = ListDecoder::new(type_value, "type")?;
        let keyword_value = type_list.clone().single::<Value>(ctx).ok();
        let kind = keyword_value
            .as_ref()
            .and_then(Value::as_symbol)
            .and_then(Dimension::default_kind)
            .ok_or_else(|| {
                DecodeError::expected("aligned, orthogonal, leader, center, or radial", type_value)
            })?;

        let mut dim = Dimension::new(kind, Pt::ORIGIN, Pt::ORIGIN);
        let text_ctx = ctx.with_format(FileFormat::Board);
        let mut text: Option<Text> = None;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "layer" => dim.layer = child.single(ctx)?,
                "uuid" | "tstamp" => dim.uuid = decode_uuid(child, ctx)?,
                "locked" => dim.locked = maybe_absent_bool(Entry::List(child), true, ctx)?,
                "gr_text" => {
                    // The text is the dimension's own, read onto it: a layer, UUID, or lock in it
                    // replaces the dimension's. KiCad reads it as board text even in a footprint.
                    let mut base = text.take().unwrap_or_else(|| dim.text.clone());
                    (base.layer, base.uuid, base.locked) = (dim.layer, dim.uuid, dim.locked);
                    let (_, read) = Text::decode_onto(base, child.value(), &text_ctx)?;
                    (dim.layer, dim.uuid, dim.locked) = (read.layer, read.uuid, read.locked);
                    text = Some(read);
                }
                "pts" => {
                    dim.start = decode_point(
                        ListDecoder::new(
                            child.next_value().ok_or_else(|| child.missing("`(xy ...)`"))?,
                            "xy",
                        )?,
                        ctx,
                    )?;
                    dim.end = decode_point(
                        ListDecoder::new(
                            child.next_value().ok_or_else(|| child.missing("`(xy ...)`"))?,
                            "xy",
                        )?,
                        ctx,
                    )?;
                    child.finish()?;
                }
                "height" => {
                    let value: PcbCoord = child.single(ctx)?;
                    if let DimensionKind::Aligned { height, .. }
                    | DimensionKind::Orthogonal { height, .. } = &mut dim.kind
                    {
                        *height = value;
                    }
                }
                "leader_length" => {
                    let value: PcbCoord = child.single(ctx)?;
                    if let DimensionKind::Radial { leader_length } = &mut dim.kind {
                        *leader_length = value;
                    }
                }
                "orientation" => {
                    let value = clamped(child, 1, ctx)?;
                    if let DimensionKind::Orthogonal { orientation, .. } = &mut dim.kind {
                        *orientation = if value == 0 {
                            Orientation::Horizontal
                        } else {
                            Orientation::Vertical
                        };
                    }
                }
                "format" => dim.format.decode(child, ctx)?,
                "style" => decode_style(&mut dim, child, ctx)?,
                "custom_property" => dim.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        dim.locked |= locked_before;

        // The text carries the dimension's identity, as it is written, whether or not the file had
        // any.
        if let Some(text) = text {
            dim.text = text;
        }

        (dim.text.layer, dim.text.uuid, dim.text.locked) = (dim.layer, dim.uuid, dim.locked);

        Ok(dim)
    }
}

/// Reads `(style ...)`. Its presence turns off keeping the text aligned unless it says so.
fn decode_style(
    dim: &mut Dimension,
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(), DecodeError> {
    dim.style.keep_text_aligned = false;

    for entry in d.entries() {
        let entry = entry?;

        match (entry.name(), entry) {
            ("keep_text_aligned", entry) => {
                dim.style.keep_text_aligned = maybe_absent_bool(entry, true, ctx)?
            }
            ("thickness", Entry::List(child)) => dim.style.thickness = child.single(ctx)?,
            ("arrow_length", Entry::List(child)) => dim.style.arrow_length = child.single(ctx)?,
            ("extension_offset", Entry::List(child)) => {
                dim.style.extension_offset = child.single(ctx)?
            }
            ("arrow_direction", Entry::List(child)) => {
                let value = child.value();
                dim.style.arrows_outward = match child.single::<Value>(ctx)?.as_symbol() {
                    Some("outward") => true,
                    Some("inward") => false,
                    _ => return Err(DecodeError::expected("inward or outward", value)),
                };
            }
            ("text_position_mode", Entry::List(child)) => {
                dim.style.text_position = match clamped(child, 3, ctx)? {
                    0 => TextPosition::Outside,
                    1 => TextPosition::Inline,
                    _ => TextPosition::Manual,
                };
            }
            ("extension_height", Entry::List(child)) => match &mut dim.kind {
                DimensionKind::Aligned { extension_height, .. }
                | DimensionKind::Orthogonal { extension_height, .. } => {
                    *extension_height = child.single(ctx)?
                }
                _ => return Err(child.unexpected()),
            },
            ("text_frame", Entry::List(child)) => match &mut dim.kind {
                DimensionKind::Leader { text_frame } => {
                    *text_frame = match clamped(child, 3, ctx)? {
                        0 => TextFrame::None,
                        1 => TextFrame::Rectangle,
                        2 => TextFrame::Circle,
                        _ => TextFrame::RoundedRectangle,
                    };
                }
                _ => return Err(child.unexpected()),
            },
            (_, entry) => return Err(entry.unexpected()),
        }
    }

    Ok(())
}

/// Writes `(dimension ...)` as KiCad's writer does.
impl ToSexpr for Dimension {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("dimension")?
            .with(List::named("type")?.with(Atom::symbol(self.kind.keyword())?));
        push_flag(&mut list, "locked", self.locked, ctx)?;
        list.push(pair("layer", &self.layer, ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;

        let mut pts = List::named("pts")?;
        for point in [&self.start, &self.end] {
            let mut xy = List::named("xy")?;
            point.encode_into(&mut xy, ctx)?;
            pts.push(xy);
        }
        list.push(pts);

        match self.kind {
            DimensionKind::Aligned { height, .. } => list.push(pair("height", &height, ctx)?),
            DimensionKind::Orthogonal { height, orientation, .. } => {
                list.push(pair("height", &height, ctx)?);
                let orientation = i32::from(orientation == Orientation::Vertical);
                list.push(pair("orientation", &orientation, ctx)?);
            }
            DimensionKind::Radial { leader_length } => {
                list.push(pair("leader_length", &leader_length, ctx)?)
            }
            DimensionKind::Leader { .. } | DimensionKind::Center => {}
        }

        let center = self.kind == DimensionKind::Center;

        if !center {
            list.push(self.format.encode(ctx)?);
        }

        let text_position = match self.style.text_position {
            TextPosition::Outside => 0,
            TextPosition::Inline => 1,
            TextPosition::Manual => 2,
        };
        let mut style = List::named("style")?
            .with(pair("thickness", &self.style.thickness, ctx)?)
            .with(pair("arrow_length", &self.style.arrow_length, ctx)?)
            .with(pair("text_position_mode", &text_position, ctx)?);

        match self.kind {
            DimensionKind::Aligned { extension_height, .. }
            | DimensionKind::Orthogonal { extension_height, .. } => {
                let direction = if self.style.arrows_outward { "outward" } else { "inward" };
                style.push(List::named("arrow_direction")?.with(Atom::symbol(direction)?));
                style.push(pair("extension_height", &extension_height, ctx)?);
            }
            DimensionKind::Leader { text_frame } => {
                let frame = match text_frame {
                    TextFrame::None => 0,
                    TextFrame::Rectangle => 1,
                    TextFrame::Circle => 2,
                    TextFrame::RoundedRectangle => 3,
                };
                style.push(pair("text_frame", &frame, ctx)?);
            }
            DimensionKind::Center | DimensionKind::Radial { .. } => {}
        }

        style.push(pair("extension_offset", &self.style.extension_offset, ctx)?);
        push_flag(&mut style, "keep_text_aligned", self.style.keep_text_aligned, ctx)?;
        list.push(style);

        if !center {
            let mut text = self.text.clone();
            text.layer = self.layer;
            text.uuid = self.uuid;
            text.locked = self.locked;
            list.push(text.to_sexpr(&ctx.with_format(FileFormat::Board))?);
        }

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
    const FOOTPRINT: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    fn decode(src: &str, ctx: &Context) -> Dimension {
        Dimension::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    #[test]
    fn round_trips() {
        let aligned = "(dimension (type aligned) (locked yes) (layer \"Dwgs.User\") (uuid \
                       \"11111111-1111-1111-1111-111111111111\") (pts (xy 0 0) (xy 10 0)) (height 2) (format \
                       (prefix \"\") (suffix \"\") (units 2) (units_format 1) (precision 4) (suppress_zeroes \
                       yes)) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) \
                       (arrow_direction inward) (extension_height 0.58642) (extension_offset 0.5) \
                       (keep_text_aligned yes)) (gr_text \"10.0000 mm\" (locked yes) (at 5 -2 0) (layer \
                       \"Dwgs.User\") (uuid \"11111111-1111-1111-1111-111111111111\") (effects (font (size 1 \
                       1) (thickness 0.15)))))";
        let center = "(dimension (type center) (layer \"F.Fab\") (pts (xy 0 0) (xy 1 1)) (style (thickness \
                      0.1) (arrow_length 1.27) (text_position_mode 0) (extension_offset 0)))";
        let leader = "(dimension (type leader) (layer \"F.Fab\") (pts (xy 0 0) (xy 1 1)) (format (prefix \
                      \"\") (suffix \"\") (units 0) (units_format 0) (precision 4) (override_value \"See \
                      note\")) (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 2) (text_frame \
                      1) (extension_offset 0)) (gr_text \"See note\" (at 1 1 0) (layer \"F.Fab\") (effects \
                      (font (size 1 1)))))";

        for (src, ctx) in [(aligned, &BOARD), (center, &FOOTPRINT), (leader, &FOOTPRINT)] {
            assert_eq!(decode(src, ctx).to_sexpr(ctx).unwrap().to_string(), src);
        }
    }

    #[test]
    fn text_owns_the_identity() {
        let src = "(dimension (type radial) (layer \"F.Fab\") (uuid \"11111111-1111-1111-1111-111111111111\") \
                   (pts (xy 0 0) (xy 1 0)) (gr_text \"R 1\" (locked yes) (at 0 0 0) (layer \"B.Fab\") \
                   (uuid \"22222222-2222-2222-2222-222222222222\")))";
        let dim = decode(src, &FOOTPRINT);
        assert_eq!(dim.layer, Layer::B_FAB);
        assert!(dim.locked);
        assert_eq!(dim.uuid.unwrap().to_string(), "22222222-2222-2222-2222-222222222222");
        assert_eq!(dim.kind, DimensionKind::Radial { leader_length: PcbCoord(3_810_000) });

        // Without a style list, the kind's default keeps the text aligned.
        assert!(dim.style.keep_text_aligned);

        // What the text leaves out stays the dimension's.
        let src = "(dimension locked (type center) (layer \"F.Fab\") (pts (xy 0 0) (xy 1 0)) (gr_text \"\" \
                   (at 0 0 0)))";
        let dim = decode(src, &FOOTPRINT);
        assert_eq!((dim.layer, dim.locked), (Layer::F_FAB, true));
    }

    #[test]
    fn text_identity_without_text_is_stable() {
        let src = "(dimension locked (type aligned) (layer \"F.Fab\") (uuid \
                   \"11111111-1111-1111-1111-111111111111\") (pts (xy 0 0) (xy 1 0)))";
        let dim = decode(src, &BOARD);
        assert_eq!((dim.text.layer, dim.text.uuid, dim.text.locked), (dim.layer, dim.uuid, true));

        let written = dim.to_sexpr(&BOARD).unwrap();
        assert_eq!(Dimension::from_sexpr(&written, &BOARD).unwrap(), dim);
    }

    #[test]
    fn clamping_and_errors() {
        let src = "(dimension (type orthogonal) (pts (xy 0 0) (xy 1 0)) (orientation 7) (format (units 9) \
                   (units_format -2)) (style (text_position_mode 3)))";
        let dim = decode(src, &BOARD);
        assert!(matches!(
            dim.kind,
            DimensionKind::Orthogonal { orientation: Orientation::Vertical, .. }
        ));
        assert_eq!(dim.format.units, DimensionUnits::Inches);
        assert_eq!(dim.format.units_format, UnitsFormat::NoSuffix);
        assert_eq!(dim.style.text_position, TextPosition::Manual);

        let bad = |src: &str| Dimension::from_sexpr(&parse(src).unwrap(), &BOARD).is_err();
        assert!(bad("(dimension (width 0.1))"));
        assert!(bad("(dimension (type diagonal))"));
        assert!(bad("(dimension (type leader) (style (extension_height 1)))"));
        assert!(bad("(dimension (type aligned) (style (text_frame 1)))"));
        assert!(bad("(dimension (type aligned) (style (arrow_direction up)))"));
        assert!(bad("(dimension (type aligned) (format (precision 12)))"));
        assert!(bad("(dimension (type aligned) (pts (xy 0 0)))"));
        assert!(bad("(dimension (type aligned) (feature1 (pts (xy 0 0) (xy 1 1))))"));
    }
}
