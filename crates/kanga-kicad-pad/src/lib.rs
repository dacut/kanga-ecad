//! KiCad footprint pads: `(pad "1" thru_hole circle ...)` (KiCad's `PAD`), with their drills,
//! padstacks, custom-shape primitives, and teardrop settings.
//!
//! A [`Pad`] reads and writes its S-expression form ([`FromSexpr`], [`ToSexpr`]) as KiCad's
//! board parser (`PCB_IO_KICAD_SEXPR_PARSER::parsePAD`) and writer do, back to
//! [`MIN_BOARD_VERSION`]. What is read is normalized to what KiCad writes, so that reading what is
//! written gives the same pad; [`Pad`] lists how. Lengths are in board units of 1 nm
//! ([`PcbCoord`]), relative to the footprint.
//!
//! ```
//! use kanga_kicad_common::{BOARD_VERSION, PcbCoord};
//! use kanga_kicad_pad::{Pad, PadKind, PadShape};
//! use kanga_kicad_sexpr::{Context, FileFormat, FromSexpr, ToSexpr, parse};
//!
//! let footprint = Context::for_format(FileFormat::Footprint, BOARD_VERSION);
//! let value = parse(r#"(pad "1" thru_hole roundrect (at 2.54 0) (size 1.7 1.7) (drill 1)
//!     (layers "*.Cu" "*.Mask") (remove_unused_layers no) (roundrect_rratio 0.15)
//!     (uuid "6a4f3d5e-0a3b-4f3c-9a43-2f0c3f8a2b11"))"#).unwrap();
//! let pad = Pad::from_sexpr(&value, &footprint).unwrap();
//! assert_eq!(pad.number, "1");
//! assert_eq!((pad.kind, pad.shape), (PadKind::ThroughHole, PadShape::RoundRect));
//! assert_eq!(pad.drill.size.x, PcbCoord::from_mm(1.0));
//! assert_eq!(pad.to_sexpr(&footprint).unwrap(), value);
//! ```
//!
//! # Padstacks
//!
//! A pad's own shape is its front copper layer's. A pad whose copper differs between layers has
//! a [`Padstack`], which keeps each layer's entry as written: KiCad copies the pad's own
//! properties to a layer when reading it, and a property the entry leaves out is the pad's (see
//! [`PadstackLayer`]). KiCad writes a layer for every copper layer of the board, which only the
//! board knows.
//!
//! [`FromSexpr`]: kanga_kicad_sexpr::FromSexpr
//! [`ToSexpr`]: kanga_kicad_sexpr::ToSexpr
//! [`MIN_BOARD_VERSION`]: kanga_kicad_common::MIN_BOARD_VERSION
//! [`PcbCoord`]: kanga_kicad_common::PcbCoord

mod drill;
mod pad;
mod padstack;
mod primitive;

// Types pads share with vias are re-exported from `kanga_kicad_board_item` for convenience.
pub use {
    drill::{Drill, DrillShape},
    kanga_kicad_board_item::{
        FrontBack, LayerDrill, PostMachining, PostMachiningMode, TeardropParameters,
    },
    pad::{
        AnchorShape, Chamfers, CustomShapeClearance, Delay, Pad, PadKind, PadProperty, PadShape,
        SimElectricalType, UnusedLayers, ZoneConnection,
    },
    padstack::{Padstack, PadstackLayer, PadstackLayerId, PadstackMode},
    primitive::PadPrimitive,
};
