//! KiCad footprints: the footprints on boards (`(footprint ...)` in a `.kicad_pcb`) and in
//! footprint library files (`.kicad_mod`).
//!
//! ```
//! use kanga_kicad_footprint::FootprintFile;
//!
//! let source = r#"(footprint "R_0402" (version 20261031) (generator "pcbnew")
//!     (layer "F.Cu")
//!     (property "Reference" "REF**" (at 0 -1.17 0) (layer "F.SilkS")
//!         (effects (font (size 1 1) (thickness 0.15))))
//!     (property "Value" "R_0402" (at 0 1.17 0) (layer "F.Fab")
//!         (effects (font (size 1 1) (thickness 0.15))))
//!     (attr smd)
//!     (pad "1" smd roundrect (at -0.51 0) (size 0.54 0.64) (layers "F.Cu" "F.Mask" "F.Paste")
//!         (roundrect_rratio 0.25))
//!     (pad "2" smd roundrect (at 0.51 0) (size 0.54 0.64) (layers "F.Cu" "F.Mask" "F.Paste")
//!         (roundrect_rratio 0.25)))"#;
//!
//! let file = FootprintFile::parse(source).unwrap();
//! let footprint = &file.footprint;
//! assert_eq!(footprint.lib_id.name, "R_0402");
//! assert_eq!(footprint.reference(), "REF**");
//! assert_eq!(footprint.pads.len(), 2);
//! assert!(footprint.attributes.smd);
//!
//! // What is written reads back the same.
//! assert_eq!(FootprintFile::parse(&file.to_kicad_string().unwrap()).unwrap(), file);
//! ```
//!
//! Reading follows KiCad's board parser (`PCB_IO_KICAD_SEXPR_PARSER::parseFOOTPRINT`) and
//! writing its writer (`PCB_IO_KICAD_SEXPR::format`), back to KiCad 7
//! ([`MIN_BOARD_VERSION`]). What is read is normalized to what KiCad writes, so that reading what
//! is written gives the same footprint; [`Footprint`] lists how. The items a footprint holds are
//! those of [`kanga_kicad_board_item`] and [`kanga_kicad_pad`].
//!
//! # Footprints on boards and in libraries
//!
//! A [`Footprint`] is a footprint as a board has it, placed and connected to nets. A
//! [`FootprintFile`] is a footprint library file, whose footprint has none of the board's data.
//!
//! # Differences from KiCad
//!
//! - KiCad gives fields from files before KiCad 8 without text effects the board's default text
//!   style; without the board, they keep KiCad's default here.
//! - KiCad keeps the embedded files of a footprint it could read before a malformed one; here,
//!   a malformed `(embedded_files ...)` is skipped as a whole.
//! - Saving to a library, KiCad turns footprints to the front and unrotates them; see
//!   [`FootprintFile`].
//!
//! [`MIN_BOARD_VERSION`]: kanga_kicad_common::MIN_BOARD_VERSION

mod drawing;
mod file;
mod footprint;
mod lib_id;
mod model;
mod transform;
mod variant;

pub use {
    drawing::Drawing,
    file::{FootprintFile, GENERATOR},
    footprint::{
        DATASHEET_FIELD, DESCRIPTION_FIELD, Field, Footprint, FootprintAttributes, FootprintUnit,
        REFERENCE_FIELD, VALUE_FIELD,
    },
    lib_id::LibId,
    model::{BodyLayer, BodyMaterial, ExtrudedBody, Model3D},
    variant::FootprintVariant,
};
