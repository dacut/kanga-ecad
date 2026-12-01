//! Building blocks shared by KiCad's file formats: coordinates, angles, UUIDs, colors, strokes,
//! fills, text effects, properties, paper sizes, and title blocks.
//!
//! Each type reads and writes its S-expression form (via [`FromSexpr`] and [`ToSexpr`]) the way
//! KiCad's schematic and symbol-library code does, including KiCad's defaults and its handling of
//! older format versions back to [`MIN_SCHEMATIC_VERSION`].
//!
//! Lengths are integers in KiCad's internal units, so values read from a file are written back
//! with exactly the text KiCad would write. Schematics and symbol libraries use units of 100 nm
//! ([`SchCoord`]); boards and footprints use 1 nm ([`PcbCoord`]). Types that hold lengths are
//! generic over the [`Coord`] type and default to [`SchCoord`]; the format being read
//! ([`Context::format`]) selects the format's syntax where it differs.
//!
//! # Scope
//!
//! [`Stroke`], [`LineEnding`], [`TextEffects`], [`Uuid`], [`Color`], [`Paper`], and [`TitleBlock`] are shared by
//! all of these formats. [`Fill`] and [`Property`] are the schematic forms; boards write fills and
//! properties differently.
//!
//! [`Context::format`]: kanga_kicad_sexpr::Context::format
//! [`FromSexpr`]: kanga_kicad_sexpr::FromSexpr
//! [`ToSexpr`]: kanga_kicad_sexpr::ToSexpr

mod angle;
mod color;
mod fill;
mod line_ending;
mod paper;
mod property;
mod stroke;
mod text;
mod title_block;
mod units;
mod util;
mod uuid;

pub use {
    angle::Angle,
    color::Color,
    fill::{Fill, FillType},
    line_ending::{LineEnding, LineEndingStyle},
    paper::{Paper, PaperSize},
    property::{CustomProperties, Property},
    stroke::{LineStyle, Stroke},
    text::{Font, HorizontalAlign, Justify, Margins, TextEffects, TextSize, VerticalAlign},
    title_block::{COMMENT_COUNT, TitleBlock},
    units::{Coord, PcbCoord, Point, SchCoord},
    uuid::{ParseUuidError, Uuid},
};

/// The oldest schematic and symbol-library format version these types read: the symbol-library
/// version written by KiCad 7.0 (KiCad 7 schematics are `20230121`).
///
/// Readers of whole files should reject older versions; these types do not handle the syntax
/// that preceded it.
pub const MIN_SCHEMATIC_VERSION: u32 = 20220914;

/// The schematic and symbol-library format version these types write.
pub const SCHEMATIC_VERSION: u32 = 20261123;

/// The oldest board and footprint format version these types read: the version written by
/// KiCad 7.0.
///
/// Readers of whole files should reject older versions; these types do not handle the syntax
/// that preceded it.
pub const MIN_BOARD_VERSION: u32 = 20221018;

/// The board format version these types write (KiCad's `SEXPR_BOARD_FILE_VERSION`). Footprint
/// libraries have their own version, which is never older.
pub const BOARD_VERSION: u32 = 20261031;
