//! The nets and buses of a KiCad design, worked out as KiCad's schematic connectivity engine
//! (`SCH_CONNECTIVITY`) does.
//!
//! Items connect where their connection points meet, or where a point lies on a wire or bus.
//! Each group of connected items on a sheet use is named by its strongest name (a global label,
//! a power symbol, a local or hierarchical label, a sheet pin, or else a pin, as in
//! `Net-(R1-Pad2)`); islands sharing a name join, across sheets for global names and through
//! sheet pins and hierarchical labels for others. Buses (`D[0..7]`, `I2C{SDA SCL}`, aliases) join
//! the nets named after their members. Nets that would share a name are told apart with a suffix
//! (`_1`).
//!
//! ```
//! use {
//!     kanga_kicad_connectivity::Connectivity,
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//! };
//!
//! // Two resistors, wired pin 2 to pin 1, with a label on the wire.
//! let resistor = |uuid: &str, x: u32, reference: &str| {
//!     format!(
//!         r#"(symbol (lib_id "Device:R") (at {x} 50 90) (unit 1) (uuid "{uuid}")
//!             (property "Reference" "{reference}") (property "Value" "10k"))"#
//!     )
//! };
//! let schematic = format!(
//!     r#"(kicad_sch (version 20261123) (generator "eeschema")
//!         (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
//!         (lib_symbols (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
//!             (symbol "R_1_1"
//!                 (pin passive line (at 0 3.81 270) (length 1.27) (name "") (number "1"))
//!                 (pin passive line (at 0 -3.81 90) (length 1.27) (name "") (number "2")))))
//!         {} {}
//!         (wire (pts (xy 53.81 50) (xy 66.19 50)) (uuid "00000000-0000-0000-0000-0000000000a1"))
//!         (label "MID" (at 60 50 0) (uuid "00000000-0000-0000-0000-0000000000a2"))
//!         (sheet_instances (path "/" (page "1"))))"#,
//!     resistor("00000000-0000-0000-0000-000000000001", 50, "R1"),
//!     resistor("00000000-0000-0000-0000-000000000002", 70, "R2"),
//! );
//! let files: MemoryFiles =
//!     [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic.as_str())].into_iter().collect();
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! let design = Design::new(&project, &DesignOptions::default());
//! let connectivity = Connectivity::new(&design);
//!
//! let names: Vec<&str> = connectivity.nets.iter().map(|net| net.name.as_str()).collect();
//! assert_eq!(names, ["/MID", "unconnected-(R1-Pad1)", "unconnected-(R2-Pad2)"]);
//!
//! let mid = &connectivity.nets[0];
//! let pins: Vec<(&str, &str)> = mid
//!     .pins
//!     .iter()
//!     .map(|pin| (design.symbols[pin.symbol].reference.as_str(), pin.number.as_str()))
//!     .collect();
//! assert_eq!(pins, [("R1", "2"), ("R2", "1")]);
//! ```
//!
//! A UUID repeated within one file is made unique as KiCad does when it reads the file: each
//! later use is increased until it is one not yet read. Items in [`NetItem`] and [`NetPin`] carry
//! these unique UUIDs.
//!
//! # Not yet handled
//!
//! - Stacked pin numbers (`[1-3]`) and pin-to-pad maps: a pin's pad is its number.
//! - Net classes, rule areas, and net chains.
//! - Labels' own text variables (fields of the label, `${CONNECTION_TYPE}`, and the like);
//!   other text variables in labels are resolved.
//! - Unannotated symbols' nets are named with a hash of the symbol's UUID that may differ from
//!   KiCad's (which depends on the version of Boost it is built with).

mod bus;
mod geometry;
mod graph;
mod names;

use {
    crate::graph::{ItemKey, NetKind as GraphKind},
    kanga_kicad_common::{Point, SchCoord, Uuid},
    kanga_kicad_design::Design,
    kanga_kicad_symbol::PinType,
    std::collections::{BTreeMap, HashMap},
};

/// A coordinate in internal units, saturated to the schematic's range.
fn coord(value: i64) -> SchCoord {
    SchCoord(i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX }))
}

/// Whether a connection is a net or a bus.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NetKind {
    /// A net.
    Net,

    /// A bus.
    Bus,
}

/// An item in one sheet use: the sheet use (an index in [`Design::sheets`]) and the item's
/// UUID (for a symbol pin, the pin's).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NetItem {
    /// The sheet use.
    pub sheet: usize,

    /// The item.
    pub uuid: Uuid,
}

/// A symbol pin on a net.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetPin {
    /// The symbol use (an index in [`Design::symbols`]).
    pub symbol: usize,

    /// The pin's UUID.
    pub uuid: Uuid,

    /// The pin's number.
    pub number: String,

    /// The pin's name, or its alternate function's if one is selected.
    pub name: String,

    /// The pin's electrical type, or its alternate function's.
    pub pin_type: PinType,

    /// Where the pin connects on its sheet.
    pub position: Point,
}

/// A net or bus.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Net {
    /// The name, escaped as KiCad escapes net names (`/` in a name is `{slash}`).
    pub name: String,

    /// Whether a net or a bus.
    pub kind: NetKind,

    /// The number KiCad's netlist gives it: its position, from 1, among all nets and buses
    /// sorted by name.
    pub code: usize,

    /// The items on it.
    pub items: Vec<NetItem>,

    /// The symbol pins on it, by reference and number.
    pub pins: Vec<NetPin>,

    /// Whether a no-connect marker is on it.
    pub no_connect: bool,
}

/// The nets and buses of a design.
#[derive(Clone, Debug, Default)]
pub struct Connectivity {
    /// The nets and buses with a name, sorted by name as KiCad's netlist sorts them.
    pub nets: Vec<Net>,

    by_item: HashMap<NetItem, usize>,
}

impl Connectivity {
    /// Works out the nets and buses of `design` (in its variant).
    ///
    /// Bus aliases are the project file's (`schematic.bus_aliases`), or, if it has none, those of
    /// the schematics.
    pub fn new(design: &Design<'_>) -> Self {
        let project = design.project;
        let aliases: BTreeMap<String, Vec<String>> =
            project.file.bus_aliases().unwrap_or_else(|| {
                project
                    .schematics
                    .values()
                    .flat_map(|schematic| &schematic.bus_aliases)
                    .map(|alias| (alias.name.clone(), alias.members.clone()))
                    .collect()
            });

        let graph = graph::build(design, &aliases);
        let mut named: Vec<(String, usize)> = graph
            .components
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.items.is_empty())
            .filter_map(|(i, c)| Some((c.name.clone()?, i)))
            .collect();
        graph::sort_by_name(&mut named);

        let mut connectivity = Connectivity::default();

        for (position, (name, index)) in named.into_iter().enumerate() {
            let component = &graph.components[index];
            let items: Vec<NetItem> = component
                .items
                .iter()
                .map(|key| NetItem { sheet: key.sheet, uuid: key.uuid })
                .collect();

            let mut pins: Vec<NetPin> = component
                .items
                .iter()
                .filter_map(|key| {
                    let pin = graph.pins.get(&ItemKey { uuid: key.uuid, sheet: key.sheet })?;
                    Some(NetPin {
                        symbol: pin.symbol,
                        uuid: key.uuid,
                        number: pin.number.clone(),
                        name: pin.name.clone(),
                        pin_type: pin.pin_type,
                        position: Point::new(coord(pin.position.0), coord(pin.position.1)),
                    })
                })
                .collect();

            // As KiCad's netlist orders them: by reference, then number.
            pins.sort_by(|a, b| {
                let reference = |pin: &NetPin| design.symbols[pin.symbol].reference.as_str();
                reference(a).cmp(reference(b)).then_with(|| a.number.cmp(&b.number))
            });

            for item in &items {
                connectivity.by_item.insert(*item, connectivity.nets.len());
            }

            connectivity.nets.push(Net {
                name,
                kind: if component.kind == GraphKind::Bundle { NetKind::Bus } else { NetKind::Net },
                code: position + 1,
                items,
                pins,
                no_connect: component.no_connect,
            });
        }

        connectivity
    }

    /// The net or bus the item `uuid` in sheet use `sheet` is on, if it is on a named one.
    pub fn net_of(&self, sheet: usize, uuid: Uuid) -> Option<&Net> {
        self.by_item.get(&NetItem { sheet, uuid }).and_then(|&index| self.nets.get(index))
    }

    /// The net or bus named `name`.
    pub fn net(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|net| net.name == name)
    }
}
