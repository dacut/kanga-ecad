//! Netlists of KiCad designs, as KiCad's netlist exporters write them: the components with their
//! fields, the library parts they come from, and the nets joining their pins.
//!
//! A [`Netlist`] is built from a resolved [`Design`] and its [`Connectivity`], in one of KiCad's
//! [flavors](Flavor), and written as:
//!
//! - KiCad's S-expression netlist ([`to_kicad_sexpr`](Netlist::to_kicad_sexpr)), the `.net` file
//!   the board editor reads (`kicad-cli sch export netlist --format kicadsexpr`);
//! - KiCad's XML netlist ([`to_xml`](Netlist::to_xml)), which bill-of-materials scripts and other
//!   tools read (`--format kicadxml`);
//! - JSON (`to_json`, with the `json` feature), the same content in a
//!   versioned format of this crate's own, for tools such as `jq`.
//!
//! ```
//! use {
//!     kanga_kicad_connectivity::Connectivity,
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_netlist::{Netlist, NetlistOptions},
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
//! let netlist = Netlist::new(&design, &connectivity, &NetlistOptions::default());
//!
//! let mid = &netlist.nets[0];
//! assert_eq!((mid.code, mid.name.as_str()), (1, "/MID"));
//! let nodes: Vec<(&str, &str)> =
//!     mid.nodes.iter().map(|node| (node.reference.as_str(), node.pin.as_str())).collect();
//! assert_eq!(nodes, [("R1", "2"), ("R2", "1")]);
//!
//! let text = netlist.to_kicad_sexpr();
//! assert!(text.starts_with("(export\n\t(version \"E\")\n"));
//! assert!(netlist.to_xml().contains(r#"<net code="1" name="/MID" class="Default">"#));
//! ```
//!
//! # Not yet handled
//!
//! - Text variables that show nets (`${NET_NAME(1)}`) in fields, which are left as written.
//! - Pin-to-pad maps and stacked pin numbers (`[1-3]`): a pin's pad is its number. KiCad also
//!   checks pins against their footprints' pads, which needs the footprint libraries.
//! - Component classes from rule areas: only those in symbols' own `Component Class` fields are
//!   listed.
//! - Net chains.
//! - Units of a symbol spread over sheets with different reference suffixes (KiCad's
//!   `packageOwnedElsewhere`): the first sheet's unit stands for the package.
//! - Library URIs come from [`NetlistOptions::library_uris`]; the library tables are not read.

mod build;
#[cfg(feature = "json")]
mod json;
mod tree;

#[cfg(test)]
mod tests;

use {
    kanga_kicad_connectivity::Connectivity, kanga_kicad_design::Design, std::collections::BTreeMap,
};

#[cfg(feature = "json")]
pub use json::{JSON_FORMAT, JSON_VERSION};

/// Which of KiCad's netlists to make; they differ in what they leave out.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize), serde(rename_all = "snake_case"))]
pub enum Flavor {
    /// The netlist for the board editor (KiCad's `GNL_OPT_KICAD`, written as `.net`): symbols
    /// excluded from the board are left out, groups and variants are listed, and fields are those
    /// of the design without any variant's changes, with each variant's differences listed
    /// separately. Net names keep KiCad's escapes (`{slash}`).
    #[default]
    Board,

    /// The netlist for other tools (written as XML by `kicad-cli`): every symbol is listed, with
    /// the fields of the design's variant, and net names are unescaped.
    Generic,

    /// The netlist for bill-of-materials scripts (KiCad's `GNL_OPT_BOM`): as
    /// [`Generic`](Self::Generic), but symbols excluded from the bill of materials are left out.
    Bom,
}

/// How to make a netlist.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct NetlistOptions {
    /// Which netlist to make.
    pub flavor: Flavor,

    /// The design's source, as written in the header: KiCad writes the root schematic's full path.
    pub source: String,

    /// When the netlist was made, as written in the header: KiCad writes the local time in ISO
    /// 8601 form (`2026-10-08T07:11:54`).
    pub date: String,

    /// The program that made it, as written in the header.
    pub tool: String,

    /// The URIs of symbol libraries, by nickname, for the `libraries` list (KiCad looks them up in
    /// the library tables, with variables expanded). Libraries without one are not listed.
    pub library_uris: BTreeMap<String, String>,
}

impl Default for NetlistOptions {
    fn default() -> Self {
        Self {
            flavor: Flavor::default(),
            source: String::new(),
            date: String::new(),
            tool: concat!("kanga-ecad ", env!("CARGO_PKG_VERSION")).to_owned(),
            library_uris: BTreeMap::new(),
        }
    }
}

impl NetlistOptions {
    /// Returns these options with flavor `flavor`.
    pub fn flavor(mut self, flavor: Flavor) -> Self {
        self.flavor = flavor;
        self
    }

    /// Returns these options with the source `source`.
    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// Returns these options with the date `date`.
    pub fn date(mut self, date: impl Into<String>) -> Self {
        self.date = date.into();
        self
    }

    /// Returns these options with the tool `tool`.
    pub fn tool(mut self, tool: impl Into<String>) -> Self {
        self.tool = tool.into();
        self
    }

    /// Returns these options with the URI `uri` for the library `nickname`.
    pub fn library_uri(mut self, nickname: impl Into<String>, uri: impl Into<String>) -> Self {
        self.library_uris.insert(nickname.into(), uri.into());
        self
    }
}

/// A design's netlist (KiCad's `export` document, version `E`).
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Netlist {
    /// Which netlist this is.
    pub flavor: Flavor,

    /// The header: where the design came from, and its sheets.
    pub design: Header,

    /// The components (one per part: a symbol with several units is listed once), sheet by
    /// sheet, by reference within a sheet.
    pub components: Vec<Component>,

    /// The groups of the schematic ([`Flavor::Board`] only).
    pub groups: Vec<Group>,

    /// The design's variants ([`Flavor::Board`] only).
    pub variants: Vec<VariantInfo>,

    /// The library parts the components use, by library and name.
    pub lib_parts: Vec<LibPart>,

    /// The libraries the parts come from, where their URIs are known.
    pub libraries: Vec<Library>,

    /// The nets with pins of listed components, by name.
    pub nets: Vec<Net>,
}

/// A netlist's header (`design`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Header {
    /// The design's source ([`NetlistOptions::source`]).
    pub source: String,

    /// When the netlist was made ([`NetlistOptions::date`]).
    pub date: String,

    /// The program that made it ([`NetlistOptions::tool`]).
    pub tool: String,

    /// The project's text variables, by name.
    pub text_variables: Vec<NameValue>,

    /// The uses of sheets, in hierarchy order.
    pub sheets: Vec<SheetInfo>,
}

/// A name and a value.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct NameValue {
    /// The name.
    pub name: String,

    /// The value.
    pub value: String,
}

/// A use of a sheet, in the header.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct SheetInfo {
    /// The position in the hierarchy, from 1.
    pub number: usize,

    /// The path by sheet names (`/`, `/Power/`).
    pub name: String,

    /// The path by sheet UUIDs (`/`, `/5c0f6ac6-…/`).
    pub tstamps: String,

    /// The sheet's title block, with the project's text variables resolved.
    pub title_block: TitleBlock,
}

/// A sheet's title block, in the header.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct TitleBlock {
    /// The title.
    pub title: String,

    /// The company.
    pub company: String,

    /// The revision.
    pub rev: String,

    /// The date.
    pub date: String,

    /// The schematic's file name, without directories.
    pub source: String,

    /// The nine comments.
    pub comments: Vec<String>,
}

/// A component: a part placed in the design, with all its units.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Component {
    /// The reference (`R1`, `U3`).
    pub reference: String,

    /// The `Value` field. For a part with several units, the first unit's (by unit number) that
    /// is not empty, as for the other fields.
    pub value: String,

    /// The `Footprint` field.
    pub footprint: String,

    /// The `Datasheet` field.
    pub datasheet: String,

    /// The `Description` field.
    pub description: String,

    /// The other fields (not private ones), then `Footprint`, `Datasheet`, and `Description`.
    pub fields: Vec<NameValue>,

    /// The library and part the symbol names (`libsource`).
    pub lib_source: LibSource,

    /// Properties: the symbol's fields (other than the five every symbol has), its sheet's
    /// fields, and its attributes (`dnp`, `exclude_from_bom`, and the like, without values).
    pub properties: Vec<Property>,

    /// How the variants differ from the design without them ([`Flavor::Board`] only).
    pub variants: Vec<ComponentVariant>,

    /// The library part's keywords (`ki_keywords`), if any.
    pub keywords: String,

    /// The library part's footprint filters (`ki_fp_filters`), separated by spaces.
    pub footprint_filters: String,

    /// Whether pins with the same number are joined (jumpers).
    pub duplicate_pin_numbers_are_jumpers: bool,

    /// Groups of pins, by number, that are joined (jumpers).
    pub jumper_pin_groups: Vec<Vec<String>>,

    /// The sheet path by names.
    pub sheet_names: String,

    /// The sheet path by UUIDs.
    pub sheet_tstamps: String,

    /// The component classes, sorted.
    pub component_classes: Vec<String>,

    /// The UUIDs of the units placed on the component's sheet: the others, then the one listed.
    pub tstamps: Vec<String>,

    /// The library part's units, with their pin numbers.
    pub units: Vec<UnitPins>,
}

/// The library and part a component's symbol names.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct LibSource {
    /// The library nickname; empty for a symbol named only by its schematic's copy.
    pub lib: String,

    /// The part's name.
    pub part: String,

    /// The description.
    pub description: String,
}

/// A component's property: a name, with a value unless it is a flag.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Property {
    /// The name.
    pub name: String,

    /// The value; `None` for a flag such as `dnp`.
    pub value: Option<String>,
}

/// How a variant changes a component.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct ComponentVariant {
    /// The variant's name.
    pub name: String,

    /// Attributes that differ (`dnp`, `exclude_from_bom`, … with value `1` or `0`), and the
    /// replacement symbol (`symbol_override`).
    pub properties: Vec<Property>,

    /// Fields that differ.
    pub fields: Vec<NameValue>,
}

/// A unit of a library part, with its pins.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct UnitPins {
    /// The unit's name (`A`, or the library's name for it).
    pub name: String,

    /// The pin numbers, by position.
    pub pins: Vec<String>,
}

/// A group of items ([`Flavor::Board`] only).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Group {
    /// The name; with the sheet path after it for a sheet used more than once.
    pub name: String,

    /// The group's path: the sheet path by UUIDs, then the group's UUID.
    pub uuid: String,

    /// The design block it came from, if any.
    pub lib_id: String,

    /// The paths of its symbols and groups, and of the symbols in its sheets.
    pub members: Vec<String>,
}

/// A variant of the design.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct VariantInfo {
    /// The name.
    pub name: String,

    /// The description, if it has one.
    pub description: String,
}

/// A library part a component uses.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct LibPart {
    /// The library nickname.
    pub lib: String,

    /// The part's name.
    pub part: String,

    /// The description.
    pub description: String,

    /// The datasheet.
    pub docs: String,

    /// The footprint filters.
    pub footprints: Vec<String>,

    /// The fields, as written in the library.
    pub fields: Vec<NameValue>,

    /// The pins of all units, by number, each number once.
    pub pins: Vec<LibPin>,
}

/// A pin of a library part.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct LibPin {
    /// The number.
    pub num: String,

    /// The name.
    pub name: String,

    /// The electrical type (`passive`, `power_in`, …).
    pub pin_type: String,
}

/// A symbol library.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Library {
    /// The nickname.
    pub logical: String,

    /// Where it is.
    pub uri: String,
}

/// A net.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Net {
    /// The net's number: its position, from 1, among all nets (and buses) by name.
    pub code: usize,

    /// The name.
    pub name: String,

    /// The net class.
    pub class: String,

    /// The pins on it, by reference and pin number.
    pub nodes: Vec<Node>,
}

/// A pin on a net.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Node {
    /// The component's reference.
    pub reference: String,

    /// The pin (pad) number.
    pub pin: String,

    /// The pin's name and number (`IN_3`), if it has a name.
    pub pin_function: Option<String>,

    /// The electrical type, with `+no_connect` if the pin is marked as not connected.
    pub pin_type: String,
}

impl Netlist {
    /// Makes the netlist of `design`, whose nets are `connectivity`.
    ///
    /// For [`Flavor::Board`], fields and attributes are those of the design without any
    /// variant's changes (built from `design`'s project if `design` has a variant), but which
    /// symbols are left out follows `design`'s variant, as in KiCad.
    ///
    /// If the design's [budget](Design::budget) was not enough, symbols and nets are missing here, too,
    /// so check that first. The netlist itself has no limit.
    pub fn new(design: &Design<'_>, connectivity: &Connectivity, options: &NetlistOptions) -> Self {
        build::build(design, connectivity, options)
    }

    /// The netlist in KiCad's S-expression format (a `.net` file), laid out as KiCad lays it out.
    pub fn to_kicad_sexpr(&self) -> String {
        tree::to_kicad_sexpr(self)
    }

    /// The netlist in KiCad's XML format, laid out as KiCad (with wxWidgets) lays it out.
    pub fn to_xml(&self) -> String {
        tree::to_xml(self)
    }

    /// The netlist as JSON, in this crate's format ([`JSON_FORMAT`], version
    /// [`JSON_VERSION`]), pretty-printed.
    #[cfg(feature = "json")]
    pub fn to_json(&self) -> String {
        json::to_json(self)
    }
}
