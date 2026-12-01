//! Barcodes: `(barcode ...)` (KiCad's `PCB_BARCODE`).

use {
    crate::util::{Pt, decode_uuid, maybe_absent_bool, push_flag, push_uuid},
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder,
        ToSexpr, Value, pair,
    },
};

/// The kind of barcode.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BarcodeKind {
    /// Code 39. `code39`.
    Code39,
    /// Code 128. `code128`.
    Code128,
    /// Data Matrix. `datamatrix`; also read from `data_matrix`.
    DataMatrix,
    /// QR code. `qr`; also read from `qrcode`.
    #[default]
    Qr,
    /// Micro QR code. `microqr`; also read from `micro_qr`.
    MicroQr,
}

impl BarcodeKind {
    fn keyword(self) -> &'static str {
        match self {
            Self::Code39 => "code39",
            Self::Code128 => "code128",
            Self::DataMatrix => "datamatrix",
            Self::Qr => "qr",
            Self::MicroQr => "microqr",
        }
    }

    /// Whether the kind has an error-correction level.
    pub fn is_qr(self) -> bool {
        matches!(self, Self::Qr | Self::MicroQr)
    }
}

/// A QR code's error-correction level.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ErrorCorrection {
    /// Low. `L`.
    #[default]
    L,
    /// Medium. `M`.
    M,
    /// Quartile. `Q`.
    Q,
    /// High. `H`.
    H,
}

/// A barcode on a board or in a footprint.
///
/// KiCad draws the code from its text when loading it; only its settings are stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Barcode {
    /// Whether the barcode is locked. `(locked yes)`.
    pub locked: bool,

    /// Where it is.
    pub position: Pt,

    /// Its rotation.
    pub angle: Angle,

    /// The layer.
    pub layer: Layer,

    /// Its width.
    pub width: PcbCoord,

    /// Its height.
    pub height: PcbCoord,

    /// The encoded text.
    pub text: String,

    /// The height of the text shown with it.
    pub text_height: PcbCoord,

    /// The kind of barcode.
    pub kind: BarcodeKind,

    /// The error-correction level of a QR code; not written for other kinds, so read as
    /// [`ErrorCorrection::L`] for them.
    pub error_correction: ErrorCorrection,

    /// Whether the text is hidden. `(hide yes)`.
    pub hide_text: bool,

    /// Whether the code is knocked out of a filled box. `(knockout yes)`.
    pub knockout: bool,

    /// The space around the code, horizontally and vertically. Written when either is set.
    pub margins: Pt,

    /// The barcode's UUID. KiCad gives a barcode without one (or with one it cannot read) a
    /// random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Default for Barcode {
    fn default() -> Self {
        Self {
            locked: false,
            position: Pt::ORIGIN,
            angle: Angle::ZERO,
            layer: Layer::DWGS_USER,
            width: PcbCoord(40_000_000),
            height: PcbCoord(40_000_000),
            text: String::new(),
            text_height: crate::Text::new("", Layer::F_CU).effects.font.size.height,
            kind: BarcodeKind::Qr,
            error_correction: ErrorCorrection::L,
            hide_text: false,
            knockout: false,
            margins: Pt::ORIGIN,
            uuid: None,
            custom_properties: CustomProperties::default(),
        }
    }
}

/// Reads the symbol in `d`, failing with `expected` for anything else.
fn keyword(
    d: ListDecoder<'_>,
    expected: &str,
    ctx: &Context,
) -> Result<(Value, String), DecodeError> {
    let value: Value = d.single(ctx)?;
    let text = value
        .as_symbol()
        .map(str::to_owned)
        .ok_or_else(|| DecodeError::expected(expected, &value))?;
    Ok((value, text))
}

/// Reads `(barcode ...)` as KiCad's `parsePCB_BARCODE` does.
impl FromSexpr for Barcode {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "barcode")?;
        let mut barcode = Self::default();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // KiCad requires the angle.
                "at" => {
                    barcode.position = Pt::decode_from(&mut child, ctx)?;
                    barcode.angle = child.next(ctx)?;
                    child.finish()?;
                }
                "layer" => barcode.layer = child.single(ctx)?,
                "size" => {
                    barcode.width = child.next(ctx)?;
                    barcode.height = child.next(ctx)?;
                    child.finish()?;
                }
                "text" => {
                    let text = child.value();
                    let value: Value = child.single(ctx)?;
                    barcode.text = value
                        .as_atom()
                        .filter(|atom| atom.kind() == AtomKind::String)
                        .map(|atom| atom.text().to_owned())
                        .ok_or_else(|| DecodeError::expected("a quoted string", text))?;
                }
                "text_height" => barcode.text_height = child.single(ctx)?,
                "type" => {
                    barcode.kind = match keyword(child, "barcode type", ctx)? {
                        (_, text) if text == "code39" => BarcodeKind::Code39,
                        (_, text) if text == "code128" => BarcodeKind::Code128,
                        (_, text) if text == "datamatrix" || text == "data_matrix" => {
                            BarcodeKind::DataMatrix
                        }
                        (_, text) if text == "qr" || text == "qrcode" => BarcodeKind::Qr,
                        (_, text) if text == "microqr" || text == "micro_qr" => {
                            BarcodeKind::MicroQr
                        }
                        (value, _) => return Err(DecodeError::expected("barcode type", &value)),
                    };
                }
                "ecc_level" => {
                    barcode.error_correction = match keyword(child, "ecc level", ctx)? {
                        (_, text) if text.eq_ignore_ascii_case("l") => ErrorCorrection::L,
                        (_, text) if text.eq_ignore_ascii_case("m") => ErrorCorrection::M,
                        (_, text) if text.eq_ignore_ascii_case("q") => ErrorCorrection::Q,
                        (_, text) if text.eq_ignore_ascii_case("h") => ErrorCorrection::H,
                        (value, _) => return Err(DecodeError::expected("ecc level", &value)),
                    };
                }
                "locked" => barcode.locked = maybe_absent_bool(Entry::List(child), true, ctx)?,
                "uuid" | "tstamp" => barcode.uuid = decode_uuid(child, ctx)?,
                "hide" => barcode.hide_text = child.single(ctx)?,
                "knockout" => barcode.knockout = child.single(ctx)?,
                "margins" => {
                    barcode.margins = Pt::decode_from(&mut child, ctx)?;
                    child.finish()?;
                }
                "custom_property" => barcode.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // Only QR codes write their error correction.
        if !barcode.kind.is_qr() {
            barcode.error_correction = ErrorCorrection::L;
        }

        Ok(barcode)
    }
}

/// Writes `(barcode ...)` as KiCad's writer does.
impl ToSexpr for Barcode {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("barcode")?;
        push_flag(&mut list, "locked", self.locked, ctx)?;

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        list.push(at.with(self.angle.to_sexpr(ctx)?));
        list.push(pair("layer", &self.layer, ctx)?);
        list.push(
            List::named("size")?.with(self.width.to_sexpr(ctx)?).with(self.height.to_sexpr(ctx)?),
        );
        list.push(pair("text", &self.text, ctx)?);
        list.push(pair("text_height", &self.text_height, ctx)?);
        list.push(List::named("type")?.with(Atom::symbol(self.kind.keyword())?));

        if self.kind.is_qr() {
            let level = match self.error_correction {
                ErrorCorrection::L => "L",
                ErrorCorrection::M => "M",
                ErrorCorrection::Q => "Q",
                ErrorCorrection::H => "H",
            };
            list.push(List::named("ecc_level")?.with(Atom::symbol(level)?));
        }

        list.push(pair("hide", &self.hide_text, ctx)?);
        list.push(pair("knockout", &self.knockout, ctx)?);

        if self.margins != Pt::ORIGIN {
            let mut margins = List::named("margins")?;
            self.margins.encode_into(&mut margins, ctx)?;
            list.push(margins);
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
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    fn decode(src: &str) -> Result<Barcode, DecodeError> {
        Barcode::from_sexpr(&parse(src).unwrap(), &BOARD)
    }

    #[test]
    fn round_trips() {
        for src in [
            "(barcode (locked yes) (at 1 2 90) (layer \"F.SilkS\") (size 10 10) (text \"https://kicad.org\") \
             (text_height 1.5) (type qr) (ecc_level Q) (hide no) (knockout yes) (margins 0.5 0.5) (uuid \
             \"11111111-1111-1111-1111-111111111111\"))",
            "(barcode (at 0 0 0) (layer \"F.Fab\") (size 30 5) (text \"ABC\") (text_height 1) (type code128) \
             (hide yes) (knockout no))",
        ] {
            assert_eq!(decode(src).unwrap().to_sexpr(&BOARD).unwrap().to_string(), src);
        }
    }

    #[test]
    fn legacy_names_and_errors() {
        let barcode = decode("(barcode (type data_matrix) (ecc_level h) (at 0 0 0))").unwrap();
        assert_eq!(barcode.kind, BarcodeKind::DataMatrix);
        assert_eq!(barcode.error_correction, ErrorCorrection::L);
        assert_eq!(
            decode("(barcode (type micro_qr) (ecc_level m))").unwrap().error_correction,
            ErrorCorrection::M
        );

        assert!(decode("(barcode (at 0 0))").is_err());
        assert!(decode("(barcode (type ean13))").is_err());
        assert!(decode("(barcode (ecc_level X))").is_err());
        assert!(decode("(barcode (text ABC))").is_err());
        assert!(decode("(barcode (hide))").is_err());
    }
}
