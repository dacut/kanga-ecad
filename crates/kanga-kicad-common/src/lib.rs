//! Building blocks shared by KiCad's file formats: coordinates, angles, UUIDs, colors, strokes,
//! fills, text effects, properties, paper sizes, title blocks, and embedded files.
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
//! A default type parameter does not guide type inference, so a standalone
//! `Point::default()` needs its length type spelled out. Aliases name each form: [`SchPoint`],
//! [`SchStroke`], [`SchLineEnding`], [`SchTextSize`], [`SchFont`], [`SchTextEffects`], and
//! [`SchMargins`] in schematic units, and [`PcbPoint`], [`PcbStroke`], [`PcbLineEnding`],
//! [`PcbTextSize`], [`PcbFont`], [`PcbTextEffects`], and [`PcbMargins`] in board units:
//!
//! ```
//! use kanga_kicad_common::{PcbCoord, PcbTextSize, SchCoord, SchPoint, SchTextEffects};
//!
//! let origin = SchPoint::default();
//! assert_eq!(origin.x, SchCoord::ZERO);
//! assert!(SchTextEffects::default().hyperlink.is_none());
//! assert_eq!(PcbTextSize::default().height, PcbCoord::from_mils(60));
//! ```
//!
//! # Scope
//!
//! [`Stroke`], [`LineEnding`], [`TextEffects`], [`Uuid`], [`Color`], [`Paper`], [`TitleBlock`],
//! and [`EmbeddedFiles`] are shared by all of these formats. [`Fill`] and [`Property`] are the schematic forms; boards write fills and
//! properties differently.
//!
//! [`Context::format`]: kanga_kicad_sexpr::Context::format
//! [`FromSexpr`]: kanga_kicad_sexpr::FromSexpr
//! [`ToSexpr`]: kanga_kicad_sexpr::ToSexpr

mod angle;
mod budget;
mod color;
mod embedded_files;
mod fill;
mod invalid_item;
mod line_ending;
mod paper;
mod property;
mod sort;
mod strings;
mod stroke;
mod text;
mod title_block;
mod units;
mod util;
mod uuid;

pub use {
    angle::Angle,
    budget::{Budget, Loan, OverBudget},
    color::Color,
    embedded_files::{EmbeddedFile, EmbeddedFileType, EmbeddedFiles},
    fill::{Fill, FillType},
    invalid_item::InvalidItem,
    line_ending::{LineEnding, LineEndingStyle},
    paper::{Paper, PaperSize},
    property::{CustomProperties, FieldNames, Property},
    sort::sort_leniently,
    strings::str_num_cmp,
    stroke::{LineStyle, Stroke},
    text::{Font, HorizontalAlign, Justify, Margins, TextEffects, TextSize, VerticalAlign},
    title_block::{COMMENT_COUNT, TitleBlock},
    units::{Coord, PcbCoord, Point, SchCoord},
    uuid::{ParseUuidError, Uuid},
};

/// A [`Point`] in schematic units.
pub type SchPoint = Point<SchCoord>;

/// A [`Stroke`] in schematic units.
pub type SchStroke = Stroke<SchCoord>;

/// A [`LineEnding`] in schematic units.
pub type SchLineEnding = LineEnding<SchCoord>;

/// A [`TextSize`] in schematic units.
pub type SchTextSize = TextSize<SchCoord>;

/// A [`Font`] in schematic units.
pub type SchFont = Font<SchCoord>;

/// [`TextEffects`] in schematic units.
pub type SchTextEffects = TextEffects<SchCoord>;

/// [`Margins`] in schematic units.
pub type SchMargins = Margins<SchCoord>;

/// A [`Point`] in board units.
pub type PcbPoint = Point<PcbCoord>;

/// A [`Stroke`] in board units.
pub type PcbStroke = Stroke<PcbCoord>;

/// A [`LineEnding`] in board units.
pub type PcbLineEnding = LineEnding<PcbCoord>;

/// A [`TextSize`] in board units.
pub type PcbTextSize = TextSize<PcbCoord>;

/// A [`Font`] in board units.
pub type PcbFont = Font<PcbCoord>;

/// [`TextEffects`] in board units.
pub type PcbTextEffects = TextEffects<PcbCoord>;

/// [`Margins`] in board units.
pub type PcbMargins = Margins<PcbCoord>;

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
