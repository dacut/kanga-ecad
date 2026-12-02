//! Footprint library files: `.kicad_mod`.

use {
    crate::footprint::Footprint,
    kanga_kicad_common::{BOARD_VERSION, MIN_BOARD_VERSION},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FileFormat, FormatMode, FromSexpr, ListDecoder,
        ParseOptions, ReadError, ToSexpr, Value, from_str,
    },
};

/// The generator name written for footprint files created with [`FootprintFile::new`].
pub const GENERATOR: &str = "kanga-ecad";

/// A footprint library file (`.kicad_mod`): one footprint, with the format version and the
/// program that wrote it.
///
/// A footprint in a library is not placed on a board, so it is read and written as KiCad's
/// library reader and writer have it: without a library nickname in its name, a UUID, a
/// placement, a lock, a symbol path, component classes, nets, or pin functions and types. KiCad
/// does not read or write these in footprint libraries, so they are cleared when the file is
/// read and left out when it is written. KiCad also turns footprints to the front, unrotated,
/// when saving them to a library; that is not done here.
#[derive(Clone, Debug, PartialEq)]
pub struct FootprintFile {
    /// The format version read from the file. Footprints are always written in the current
    /// version, [`BOARD_VERSION`].
    pub version: u32,

    /// The program that wrote the file.
    pub generator: String,

    /// The version of that program, if recorded.
    pub generator_version: Option<String>,

    /// The footprint.
    pub footprint: Footprint,
}

impl FootprintFile {
    /// A file holding `footprint`, written by this crate.
    pub fn new(footprint: Footprint) -> Self {
        Self {
            version: BOARD_VERSION,
            generator: GENERATOR.to_owned(),
            generator_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            footprint,
        }
    }

    /// Parses the text of a `.kicad_mod` file.
    pub fn parse(source: &str) -> Result<Self, ReadError> {
        from_str(source, &ParseOptions::new(), &Context::default())
    }

    /// Writes the file as KiCad formats it.
    pub fn to_kicad_string(&self) -> Result<String, EncodeError> {
        let ctx = Context::for_format(FileFormat::Footprint, BOARD_VERSION);
        Ok(self.to_sexpr(&ctx)?.to_kicad_string(FormatMode::Normal))
    }
}

/// Reads `(footprint "name" (version ...) (generator ...) ...)` as KiCad's footprint library
/// reader does. Files older than [`MIN_BOARD_VERSION`] (KiCad 7), newer than [`BOARD_VERSION`],
/// or without a version cannot be read.
impl FromSexpr for FootprintFile {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        let d = ListDecoder::any(value)?;

        if !matches!(d.head(), "footprint" | "module") {
            return Err(DecodeError::expected("`(footprint ...)`", value));
        }

        let ctx = Context::for_format(FileFormat::Footprint, BOARD_VERSION);
        let child = |name: &str| {
            d.list().items.iter().find(|item| item.as_list().is_some_and(|list| list.is(name)))
        };

        let Some(version_value) = child("version") else {
            return Err(DecodeError::invalid(
                format!(
                    "the footprint has no version; footprints before version {MIN_BOARD_VERSION} \
                     (KiCad 7) are not supported"
                ),
                value,
            ));
        };

        let version: u32 = ListDecoder::new(version_value, "version")?.single(&ctx)?;

        if version < MIN_BOARD_VERSION {
            return Err(DecodeError::invalid(
                format!(
                    "footprint version {version} is older than the oldest supported version \
                     {MIN_BOARD_VERSION} (KiCad 7)"
                ),
                version_value,
            ));
        }

        if version > BOARD_VERSION {
            return Err(DecodeError::unsupported_version(version, BOARD_VERSION, version_value));
        }

        let text = |name: &str| -> Result<Option<String>, DecodeError> {
            child(name).map(|item| ListDecoder::new(item, name)?.single(&ctx)).transpose()
        };

        let mut footprint = Footprint::decode(value, &ctx.with_version(version))?;
        footprint.normalize_for_library();

        Ok(Self {
            version,
            generator: text("generator")?.unwrap_or_default(),
            generator_version: text("generator_version")?,
            footprint,
        })
    }
}

/// Writes the file in the current format version, as KiCad's footprint library writer does.
impl ToSexpr for FootprintFile {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let ctx = ctx.with_format(FileFormat::Footprint).with_version(BOARD_VERSION);
        let header = (self.generator.as_str(), self.generator_version.as_deref());
        Ok(self.footprint.encode(Some(header), &ctx)?.into())
    }
}
