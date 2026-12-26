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
//! Nets are in the [net classes](Net::class) of the project whose patterns match their names, and in
//! those that labels and rule areas give them.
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
//! - Net chains, and so the net classes they put nets in.
//! - `${CONNECTION_TYPE}` in labels; other text variables are resolved.
//! - Unannotated symbols' nets are named with a hash of the symbol's UUID that may differ from
//!   KiCad's (which depends on the version of Boost it is built with).

mod area;
mod bus;
mod geometry;
mod graph;
mod names;
mod points;

use {
    crate::graph::{ItemKey, NetKind as GraphKind},
    kanga_kicad_common::{Point, SchCoord, Uuid},
    kanga_kicad_design::{Design, ItemNets},
    kanga_kicad_net_class::{Assignments, EffectiveClass, NetClasses},
    kanga_kicad_symbol::PinType,
    std::{collections::HashMap, sync::Arc},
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
#[derive(Clone, Debug, PartialEq)]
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

    /// The net class, made of all that it is in.
    pub class: Arc<EffectiveClass>,
}

/// The nets and buses of a design.
#[derive(Clone, Debug, Default)]
pub struct Connectivity {
    /// The nets and buses with a name, sorted by name as KiCad's netlist sorts them.
    pub nets: Vec<Net>,

    by_item: HashMap<NetItem, usize>,
    short_names: HashMap<NetItem, Arc<str>>,
    net_classes: NetClasses,
}

impl Connectivity {
    /// Works out the nets and buses of `design` (in its variant).
    ///
    /// Bus aliases are the project's ([`Project::bus_aliases`]), and so are net classes, to which
    /// labels and rule areas in the schematics add nets.
    ///
    /// There are no nets if the design's [budget](Design::budget) is not enough.
    ///
    /// [`Project::bus_aliases`]: kanga_kicad_project::Project::bus_aliases
    pub fn new(design: &Design<'_>) -> Self {
        let budget = design.budget();
        let Ok(aliases) = design.project.bus_aliases(budget) else { return Self::default() };
        if budget.is_exceeded() {
            return Self::default();
        }
        let Ok(graph) = graph::build(design, &aliases) else { return Self::default() };

        // Names are used to sort the nets and to find their classes.
        let names = graph.components.iter().filter_map(|component| component.name.as_ref());
        if budget.spend_all(names.map(|name| size_of::<Net>() + 3 * name.len())).is_err() {
            return Self::default();
        }
        let mut named: Vec<(String, usize)> = graph
            .components
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.items.is_empty())
            .filter_map(|(i, c)| Some((c.name.as_deref()?.to_owned(), i)))
            .collect();
        graph::sort_by_name(&mut named);

        let net_classes = NetClasses::from_project_file(&design.project.file, budget);
        if budget.is_exceeded() {
            return Self::default();
        }
        let mut assignments = Assignments::new();

        for component in graph.components.iter().filter(|c| !c.classes.is_empty()) {
            if let Some(name) = &component.name {
                assignments.insert(name.to_string(), component.classes.clone());
            }
        }

        let short_names = graph.short_names.iter();
        let mut connectivity = Connectivity {
            short_names: short_names
                .map(|(key, name)| (NetItem { sheet: key.sheet, uuid: key.uuid }, name.clone()))
                .collect(),
            nets: Vec::with_capacity(named.len()),
            ..Connectivity::default()
        };
        let mut classes = net_classes.resolver(&assignments, budget);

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
                class: classes.effective(&name),
                name,
                kind: if component.kind == GraphKind::Bundle { NetKind::Bus } else { NetKind::Net },
                code: position + 1,
                items,
                pins,
                no_connect: component.no_connect,
            });
        }

        drop(classes);
        connectivity.net_classes = net_classes;
        connectivity
    }

    /// The net or bus the item `uuid` in sheet use `sheet` is on, if it is on a named one.
    pub fn net_of(&self, sheet: usize, uuid: Uuid) -> Option<&Net> {
        self.by_item.get(&NetItem { sheet, uuid }).and_then(|&index| self.nets.get(index))
    }

    /// The name that the net or bus of the item `uuid` has on its own sheet, in sheet use `sheet`,
    /// which KiCad shows for `${SHORT_NET_NAME}`: without a path, and that of the strongest name on
    /// the sheet, even if one on another names the net. It is escaped like [`Net::name`].
    pub fn short_name_of(&self, sheet: usize, uuid: Uuid) -> Option<&str> {
        self.net_of(sheet, uuid)?;
        self.short_names.get(&NetItem { sheet, uuid }).map(|name| &**name)
    }

    /// The net class of the item `uuid` in sheet use `sheet`: that of the net or bus it is on, or else
    /// the default one.
    pub fn class_of(&self, sheet: usize, uuid: Uuid) -> &EffectiveClass {
        self.net_of(sheet, uuid).map_or(self.net_classes.default_effective(), |net| &net.class)
    }

    /// The net classes of the project.
    pub fn net_classes(&self) -> &NetClasses {
        &self.net_classes
    }

    /// The net or bus named `name`.
    pub fn net(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|net| net.name == name)
    }
}

impl ItemNets for Connectivity {
    fn net_name(&self, sheet: usize, item: Uuid) -> Option<&str> {
        self.net_of(sheet, item).map(|net| net.name.as_str())
    }

    fn short_net_name(&self, sheet: usize, item: Uuid) -> Option<&str> {
        self.short_name_of(sheet, item)
    }

    fn net_class(&self, sheet: usize, item: Uuid) -> Option<&str> {
        self.net_of(sheet, item).map(|net| net.class.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_design::{DesignOptions, Nets},
        kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
        std::collections::BTreeSet,
    };

    /// Rule areas are kept even if there is nothing in them.
    #[test]
    fn memory_of_empty_rule_areas() {
        let spent = |count: usize| {
            let areas = "(rule_area (polyline (pts)))".repeat(count);
            let source = format!(
                r#"(kicad_sch (version 20261123) (generator "eeschema") (paper "A4") (lib_symbols)
                    (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") {areas}
                    (sheet_instances (path "/" (page "1"))))"#
            );
            let files: MemoryFiles =
                [("demo.kicad_pro", "{}"), ("demo.kicad_sch", source.as_str())]
                    .into_iter()
                    .collect();
            let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
            assert_eq!(project.problems, []);
            let design = Design::new(&project, &DesignOptions::default());
            Connectivity::new(&design);
            design.budget().spent()
        };
        assert!(spent(100) - spent(0) >= 100 * size_of::<geometry::RuleAreaItems>() as u64);
    }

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

    /// Text can show the names of nets, in the design and on a sheet.
    #[test]
    fn names_in_text() {
        let library = r#"(lib_symbols (symbol "Test:U"
            (property "Reference" "U") (property "Value" "U")
            (symbol "U_1_1"
                (pin passive line (at 0 0 0) (length 1.27) (name "A") (number "1"))
                (pin passive line (at 0 5 0) (length 1.27) (name "B") (number "2")))
            (symbol "U_2_1"
                (pin passive line (at 0 0 0) (length 1.27) (name "C") (number "3")))))"#;
        let symbol = |id: u32, unit: u32, x: u32, reference: &str, path: &str| {
            format!(
                r#"(symbol (lib_id "Test:U") (at {x} 10 0) (unit {unit})
                    (uuid "00000000-0000-0000-0000-0000000000{id}")
                    (property "Reference" "{reference}" (at 0 0 0))
                    (property "Value" "V" (at 0 0 0))
                    (instances (project "demo"
                        (path "{path}" (reference "{reference}") (unit {unit})))))"#
            )
        };
        let root = "/00000000-0000-0000-0000-000000000001";
        let child = format!("{root}/00000000-0000-0000-0000-000000000002");
        let header = r#"(kicad_sch (version 20261123) (generator "eeschema") (paper "A4")"#;
        let root_file = format!(
            r#"{header} (uuid "00000000-0000-0000-0000-000000000001") {library}
                {} {} (label "A/B" (at 10 10 0))
                (sheet (at 50 50) (size 10 10) (uuid "00000000-0000-0000-0000-000000000002")
                    (property "Sheetname" "Sub" (at 0 0 0))
                    (property "Sheetfile" "child.kicad_sch" (at 0 0 0))
                    (pin "P" input (at 50 55 180))
                    (instances (project "demo" (path "{root}" (page "2")))))
                (label "TOP" (at 50 55 0))
                (sheet_instances (path "/" (page "1"))))"#,
            symbol(11, 1, 10, "U1", root),
            symbol(12, 2, 30, "U1", root),
        );
        // Unit 0 stands for all units.
        let root_file = root_file.replace(
            "(sheet_instances",
            &format!(
                "{} (label \"ALL\" (at 90 10 0)) (sheet_instances",
                symbol(14, 0, 90, "U3", root)
            ),
        );
        let child_file = format!(
            r#"{header} (uuid "00000000-0000-0000-0000-000000000003") {library} {}
                (hierarchical_label "P" (shape input) (at 10 10 0)))"#,
            symbol(13, 1, 10, "U2", &child),
        );
        let files: MemoryFiles = [
            ("demo.kicad_pro", "{}"),
            ("demo.kicad_sch", root_file.as_str()),
            ("child.kicad_sch", child_file.as_str()),
        ]
        .into_iter()
        .collect();
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);

        let find = |reference: &str, unit: i32| {
            let is_it = |s: &kanga_kicad_design::DesignSymbol<'_>| {
                s.reference == reference && s.unit == unit
            };
            design.symbols.iter().position(is_it).unwrap()
        };
        let (first, second, inner) = (find("U1", 1), find("U1", 2), find("U2", 1));
        let whole = find("U3", 0);
        for (symbol, variable, value) in [
            (first, "NET_NAME(1)", "/A{slash}B"),
            (first, "SHORT_NET_NAME(1)", "A{slash}B"),
            (first, "NET_CLASS(1)", "Default"),
            (first, "SHORT_NET_NAME(2)", "NC"),
            (first, "NET_NAME(3)", "unconnected-(U1B-C-Pad3)"),
            (second, "NET_NAME(1)", "/A{slash}B"),
            (first, "NET_NAME(9)", "<Unresolved: pin 9>"),
            (first, "OP", "--"),
            (first, "OP:9", "?"),
            (whole, "NET_NAME(1)", "/ALL"),
            (whole, "NET_NAME(3)", "/ALL"),
            (whole, "PIN_NAME(3)", "C"),
            (inner, "NET_NAME(1)", "/TOP"),
            (inner, "SHORT_NET_NAME(1)", "P"),
            (inner, "NET_NAME(3)", "<Unit B not placed>"),
            (inner, "U1:NET_NAME(1)", "/A{slash}B"),
        ] {
            let text = format!("${{{variable}}}");
            let known = design.text(Nets::Known(&connectivity));
            assert_eq!(known.resolve_symbol_text(symbol, &text), value, "{variable}");
        }

        let pending = design.text(Nets::Pending);
        assert_eq!(pending.resolve_symbol_text(first, "a${NET_NAME(1)}${OP}b"), "ab");
        assert_eq!(design.resolve_symbol_text(first, "${NET_NAME(1)}"), "${NET_NAME(1)}");
    }

    /// Labels, rule areas, and buses put nets in classes, besides the patterns of the project.
    #[test]
    fn net_classes() {
        let class = |name: &str| format!("(property \"Netclass\" \"{name}\" (at 0 0 0))");
        let wire = |x1: u32, y1: u32, x2: u32, y2: u32| {
            format!("(wire (pts (xy {x1} {y1}) (xy {x2} {y2})))")
        };
        let label = |text: &str, x: u32, y: u32, fields: &str| {
            format!("(label \"{text}\" (at {x} {y} 0) {fields})")
        };
        let flag = |x: u32, y: u32, name: &str| {
            format!("(netclass_flag \"\" (length 2) (shape round) (at {x} {y} 0) {})", class(name))
        };
        let items = [
            wire(0, 10, 20, 10) + &label("P1", 0, 10, ""),
            wire(0, 20, 20, 20) + &label("A", 0, 20, &class("Own")),
            wire(0, 30, 20, 30)
                + &label("B", 0, 30, "")
                + &flag(10, 30, "${Which}")
                    .replace("(length", "(property \"Which\" \"Flag\" (at 0 0 0)) (length"),
            // The same net elsewhere.
            wire(0, 40, 20, 40) + &label("B", 0, 40, &class("Own")),
            // Nothing names this one.
            wire(0, 50, 20, 50) + &flag(10, 50, "Flag"),
            // A bus, and a wire with one of its nets.
            "(bus (pts (xy 0 60) (xy 20 60)))".to_owned()
                + &label("D[0..1]", 0, 60, "")
                + &flag(10, 60, "Bus"),
            wire(0, 70, 20, 70) + &label("D1", 0, 70, ""),
            // A rule area with two labels on its edge, one of them at a corner, and one inside.
            "(rule_area (polyline (pts (xy 100 0) (xy 150 0) (xy 150 50) (xy 100 50))))".to_owned()
                + &flag(120, 0, "Area")
                + &flag(150, 50, "Corner")
                + &flag(120, 20, "Inside"),
            wire(90, 10, 160, 10) + &label("THROUGH", 160, 10, ""),
            wire(140, 40, 160, 40) + &label("INTO", 160, 40, ""),
            wire(160, 0, 160, 5) + &label("PAST", 160, 0, ""),
            label("POINT", 110, 45, ""),
        ]
        .concat();
        let source = format!(
            r#"(kicad_sch (version 20261123) (generator "eeschema") (paper "A4") (lib_symbols)
                (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") {items}
                (sheet_instances (path "/" (page "1"))))"#
        );
        let settings = r#"{ "net_settings": {
            "classes": [{ "name": "Own", "priority": 1 }, { "name": "Pattern", "priority": 0 }],
            "netclass_patterns": [
                { "pattern": "/P?", "netclass": "Pattern" }, { "pattern": "/A", "netclass": "Pattern" }
            ]
        } }"#;
        let files: MemoryFiles =
            [("demo.kicad_pro", settings), ("demo.kicad_sch", source.as_str())]
                .into_iter()
                .collect();
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let design = Design::new(&project, &DesignOptions::default());
        let connectivity = Connectivity::new(&design);

        let classes: Vec<(&str, &str)> = connectivity
            .nets
            .iter()
            .map(|net| (net.name.as_str(), net.class.name.strip_suffix(",Default").unwrap_or("")))
            .collect();
        assert_eq!(
            classes,
            [
                ("/A", "Pattern,Own"),
                ("/B", "Own,Flag"),
                ("/D1", "Bus"),
                ("/D[0..1]", "Bus"),
                ("/INTO", "Area,Corner"),
                ("/P1", "Pattern"),
                ("/PAST", ""),
                ("/POINT", "Area,Corner"),
                ("/THROUGH", "Area,Corner"),
            ]
        );

        let first = connectivity.nets[0].items[0];
        assert_eq!(connectivity.class_of(first.sheet, first.uuid).name, "Pattern,Own,Default");
        assert_eq!(connectivity.class_of(0, Uuid::NIL).name, "Default");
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
