//! The items of KiCad boards and footprints: graphic shapes, text, zones, dimensions, tracks, vias,
//! and the rest (KiCad's `BOARD_ITEM`s), with the settings pads and vias share.
//!
//! Each item reads and writes its S-expression form ([`FromSexpr`], [`ToSexpr`]) as KiCad's
//! board parser (`PCB_IO_KICAD_SEXPR_PARSER`) and writer (`PCB_IO_KICAD_SEXPR`) do, including
//! KiCad's migration of older files back to [`MIN_BOARD_VERSION`]. Lengths are in board units of
//! 1 nm ([`PcbCoord`]).
//!
//! Items are read and written with a [`Context`] whose format is [`FileFormat::Board`] or
//! [`FileFormat::Footprint`]: inside footprints, graphic items are written `fp_line`, `fp_text`,
//! and so on, and on boards `gr_line`, `gr_text`.
//!
//! ```
//! use kanga_kicad_board_item::{Shape, ShapeGeometry};
//! use kanga_kicad_common::{BOARD_VERSION, PcbCoord};
//! use kanga_kicad_layer::Layer;
//! use kanga_kicad_sexpr::{Context, FileFormat, FromSexpr, ToSexpr, parse};
//!
//! let board = Context::for_format(FileFormat::Board, BOARD_VERSION);
//! let value = parse(r#"(gr_line (start 0 0) (end 10 0) (stroke (width 0.1) (type solid))
//!     (layer "Edge.Cuts"))"#).unwrap();
//! let line = Shape::from_sexpr(&value, &board).unwrap();
//! assert_eq!(line.layer, Layer::EDGE_CUTS);
//! assert_eq!(line.stroke.width, PcbCoord::from_mm(0.1));
//! assert!(matches!(line.geometry, ShapeGeometry::Line { .. }));
//!
//! // In a footprint, the same shape is an `fp_line`.
//! let footprint = board.with_format(FileFormat::Footprint);
//! assert!(line.to_sexpr(&footprint).unwrap().to_string().starts_with("(fp_line "));
//! ```
//!
//! # Differences from KiCad
//!
//! Items are kept as written where KiCad recomputes them on loading: arcs are not re-derived
//! from their points, dimension text is not re-measured, outlines keep repeated points, and
//! barcodes and text render caches are not regenerated. Files saved by KiCad already have these
//! in the form KiCad would give them. Other differences are described on each item.
//!
//! [`FromSexpr`]: kanga_kicad_sexpr::FromSexpr
//! [`ToSexpr`]: kanga_kicad_sexpr::ToSexpr
//! [`Context`]: kanga_kicad_sexpr::Context
//! [`FileFormat::Board`]: kanga_kicad_sexpr::FileFormat::Board
//! [`FileFormat::Footprint`]: kanga_kicad_sexpr::FileFormat::Footprint
//! [`MIN_BOARD_VERSION`]: kanga_kicad_common::MIN_BOARD_VERSION
//! [`PcbCoord`]: kanga_kicad_common::PcbCoord

mod barcode;
mod dimension;
mod drill;
mod front_back;
mod geometry;
mod group;
mod image;
mod net;
mod shape;
mod table;
mod teardrop;
mod text;
mod text_box;
mod track;
mod util;
mod via;
mod zone;

pub use {
    barcode::{Barcode, BarcodeKind, ErrorCorrection},
    dimension::{
        Dimension, DimensionFormat, DimensionKind, DimensionStyle, DimensionUnits, Orientation,
        TextFrame, TextPosition, UnitsFormat,
    },
    drill::{LayerDrill, PostMachining, PostMachiningMode},
    front_back::FrontBack,
    geometry::{OutlinePoint, decode_outline, encode_outline},
    group::{Constraint, ConstraintAnchor, ConstraintMember, ConstraintType, Group},
    image::{BoardPoint, ReferenceImage},
    net::NetRef,
    shape::{DEFAULT_LINE_WIDTH, Shape, ShapeFill, ShapeGeometry},
    table::{Table, TableCell},
    teardrop::TeardropParameters,
    text::{FootprintTextKind, RenderCache, Text},
    text_box::{TextBox, TextBoxShape},
    track::{DEFAULT_TRACK_WIDTH, Track},
    util::{decode_point, decode_uuid, maybe_absent_bool, point_list, push_flag, push_uuid},
    via::{Via, ViaPadstack, ViaType, ViaUnusedLayers},
    zone::{
        CornerSmoothing, FilledPolygon, HatchFill, HatchStyle, IslandRemoval, PadConnection,
        PlacementSource, RepeatLayout, RuleArea, TeardropType, Thieving, ThievingPattern, Zone,
        ZoneFillMode,
    },
};
