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
//! Items are told apart by their UUIDs, which must be unique within each schematic, as
//! [`Project::load`](kanga_kicad_project::Project::load) makes them (as KiCad does when it reads
//! a file). Items and pins whose UUIDs the schematic does not record get made-up version 8
//! UUIDs (KiCad gives them random ones).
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
    std::collections::HashMap,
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
    /// Bus aliases are the project's ([`Project::bus_aliases`]).
    ///
    /// [`Project::bus_aliases`]: kanga_kicad_project::Project::bus_aliases
    pub fn new(design: &Design<'_>) -> Self {
        let aliases = design.project.bus_aliases();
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

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_design::DesignOptions,
        kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
        std::collections::BTreeSet,
    };

    /// Pins recorded without UUIDs, or with nil ones, each get their own, and keep their
    /// alternates.
    #[test]
    fn pins_without_uuids() {
        let resistor = |uuid: &str, x: u32, reference: &str, pins: &str| {
            format!(
                r#"(symbol (lib_id "Device:R") (at {x} 50 90) (unit 1) (uuid "{uuid}")
                    (property "Reference" "{reference}") (property "Value" "10k") {pins})"#
            )
        };
        let schematic = |pins: &str| {
            format!(
                r#"(kicad_sch (version 20261123) (generator "eeschema")
                    (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
                    (lib_symbols (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
                        (symbol "R_1_1"
                            (pin passive line (at 0 3.81 270) (length 1.27) (name "") (number "1")
                                (alternate "NC" no_connect line))
                            (pin passive line (at 0 -3.81 90) (length 1.27) (name "") (number "2")))))
                    {} {}
                    (wire (pts (xy 53.81 50) (xy 66.19 50)) (uuid "00000000-0000-0000-0000-0000000000a1"))
                    (sheet_instances (path "/" (page "1"))))"#,
                resistor("00000000-0000-0000-0000-000000000001", 50, "R1", pins),
                resistor("00000000-0000-0000-0000-000000000002", 70, "R2", pins),
            )
        };

        let cases = [
            r#"(pin "1" (alternate "NC")) (pin "2")"#,
            r#"(pin "1" (uuid "00000000-0000-0000-0000-000000000000") (alternate "NC"))
               (pin "2" (uuid "00000000-0000-0000-0000-000000000000"))"#,
        ];

        for records in cases {
            let source = schematic(records);
            let files: MemoryFiles =
                [("demo.kicad_pro", "{}"), ("demo.kicad_sch", source.as_str())]
                    .into_iter()
                    .collect();
            let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
            let design = Design::new(&project, &DesignOptions::default());
            let connectivity = Connectivity::new(&design);

            let names: Vec<&str> = connectivity.nets.iter().map(|net| net.name.as_str()).collect();
            // R2's pin 1, a no-connect pin by its alternate, does not join the wire.
            assert_eq!(
                names,
                [
                    "unconnected-(R1-Pad1)",
                    "unconnected-(R1-Pad2)",
                    "unconnected-(R2-Pad1)",
                    "unconnected-(R2-Pad2)"
                ],
                "{records}"
            );

            let pins: Vec<&NetPin> = connectivity.nets.iter().flat_map(|net| &net.pins).collect();
            let uuids: BTreeSet<Uuid> = pins.iter().map(|pin| pin.uuid).collect();
            assert_eq!((pins.len(), uuids.len()), (4, 4), "{records}");

            // Pin 1 of each resistor is switched to its no-connect alternate.
            let no_connect = pins.iter().filter(|pin| pin.pin_type == PinType::NoConnect).count();
            assert_eq!(no_connect, 2, "{records}");
        }
    }

    /// Labels can be named after their fields, which are not buses because of that.
    #[test]
    fn labels_with_fields() {
        let source = r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
            (wire (pts (xy 10 10) (xy 20 10)))
            (label "${Name}" (at 10 10 0)
                (property "Name" "A${Number}" (at 10 10 0))
                (property "Number" "1" (at 10 10 0)))
            (wire (pts (xy 10 30) (xy 20 30)))
            (global_label "B${NET_NAME}" (shape input) (at 10 30 0))
            (sheet_instances (path "/" (page "1"))))"#;
        let files: MemoryFiles =
            [("demo.kicad_pro", "{}"), ("demo.kicad_sch", source)].into_iter().collect();
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);

        let nets: BTreeSet<(&str, bool)> = connectivity
            .nets
            .iter()
            .map(|net| (net.name.as_str(), net.kind == NetKind::Bus))
            .collect();
        assert_eq!(nets, BTreeSet::from([("/A1", false), ("B", false)]));
    }

    /// Items recorded without UUIDs each get their own.
    #[test]
    fn items_without_uuids() {
        let source = r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
            (wire (pts (xy 10 10) (xy 20 10)))
            (label "A" (at 10 10 0))
            (wire (pts (xy 10 30) (xy 20 30)))
            (label "B" (at 10 30 0))
            (sheet_instances (path "/" (page "1"))))"#;
        let files: MemoryFiles =
            [("demo.kicad_pro", "{}"), ("demo.kicad_sch", source)].into_iter().collect();
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);

        let nets: Vec<(&str, usize)> =
            connectivity.nets.iter().map(|net| (net.name.as_str(), net.items.len())).collect();
        assert_eq!(nets, [("/A", 2), ("/B", 2)]);

        let items: BTreeSet<NetItem> =
            connectivity.nets.iter().flat_map(|net| net.items.iter().copied()).collect();
        assert_eq!(items.len(), 4);
        assert!(items.iter().all(|item| !item.uuid.is_nil()));
    }
}
