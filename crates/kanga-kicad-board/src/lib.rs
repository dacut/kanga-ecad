//! KiCad board files (`.kicad_pcb`): the board's layers, settings, stackup, and nets, and the
//! footprints, tracks, vias, zones, and other items on it.
//!
//! ```
//! use kanga_kicad_board::{Board, TrackItem};
//! use kanga_kicad_common::PcbCoord;
//!
//! let source = r#"(kicad_pcb (version 20261031) (generator "pcbnew")
//!     (general (thickness 1.6) (legacy_teardrops no))
//!     (paper "A4")
//!     (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
//!     (setup (pad_to_mask_clearance 0))
//!     (segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net "GND"))
//!     (via (at 10 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "GND")))"#;
//!
//! let board = Board::parse(source).unwrap();
//! assert_eq!(board.copper_layer_count(), 2);
//! assert_eq!(board.tracks.len(), 2);
//! assert!(matches!(&board.tracks[0], TrackItem::Track(t) if t.width == PcbCoord::from_mm(0.25)));
//!
//! // What is written reads back the same.
//! assert_eq!(Board::parse(&board.to_kicad_string().unwrap()).unwrap(), board);
//! ```
//!
//! Reading follows KiCad's board parser (`PCB_IO_KICAD_SEXPR_PARSER::parseBOARD`) and writing its
//! writer (`PCB_IO_KICAD_SEXPR::format`), back to KiCad 7 ([`MIN_BOARD_VERSION`]). What is read
//! is normalized to what KiCad writes, so that reading what is written gives the same board;
//! [`Board`] lists how. Items are those of [`kanga_kicad_board_item`], with footprints from
//! [`kanga_kicad_footprint`]. [`Board::parse_lenient`] keeps items it cannot read and writes them
//! back unchanged.
//!
//! [`MIN_BOARD_VERSION`]: kanga_kicad_common::MIN_BOARD_VERSION

mod board;
mod items;
mod layers;
mod plot;
mod setup;
mod stackup;
mod util;

pub use {
    board::{
        Board, BoardDrawing, BoardVariant, GENERATOR, ITEMS_UNCHANGED_SINCE, NetChain, TrackItem,
    },
    items::{DrillMap, DrillSpan, Generator, GeneratorValue, GridGeometry, GridItem, Target},
    kanga_kicad_common::InvalidItem,
    layers::{BoardLayer, LayerType},
    plot::{DrillMarks, PlotFormat, PlotParams},
    setup::{
        DrillGroupKey, DrillMark, DrillMarkPolicy, DrillSymbolAssignment, DrillSymbolProfile,
        Setup, Sides,
    },
    stackup::{
        DielectricModel, EdgeConnector, Stackup, StackupLayer, StackupLayerKind, StackupSublayer,
    },
};
