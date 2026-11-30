//! Building blocks shared by KiCad's file formats: coordinates, angles, UUIDs, colors, strokes,
//! fills, text effects, properties, paper sizes, and title blocks.
//!
//! Each type reads and writes its S-expression form (via [`FromSexpr`] and [`ToSexpr`]) the way
//! KiCad's schematic and symbol-library code does, including KiCad's defaults and its handling of
//! older format versions back to [`MIN_SCHEMATIC_VERSION`].
//!
//! Lengths are integers in KiCad's internal units ([`SchCoord`]), so values read from a file are
//! written back with exactly the text KiCad would write.
//!
//! # Scope
//!
//! These types currently implement the schematic and symbol-library forms. Board files share most
//! of this syntax but use 1 nm units and their own version history; supporting them will
//! generalize the length type.
//!
//! [`FromSexpr`]: kanga_kicad_sexpr::FromSexpr
//! [`ToSexpr`]: kanga_kicad_sexpr::ToSexpr

mod angle;
mod color;
mod fill;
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
    paper::{Paper, PaperSize},
    property::{CustomProperties, Property},
    stroke::{LineStyle, Stroke},
    text::{Font, HorizontalAlign, Justify, TextEffects, TextSize, VerticalAlign},
    title_block::{COMMENT_COUNT, TitleBlock},
    units::{Point, SchCoord},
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
