//! The net classes of KiCad projects, and which nets are in them, worked out as KiCad's
//! `NET_SETTINGS` does.
//!
//! A project lists its classes, and patterns for the names of the nets in them. Labels and rule areas
//! in its schematics can add nets to classes too. A net can be in several classes: what one of them
//! does not set comes from the next, by priority, and in the end from the class `Default`.
//!
//! ```
//! use {
//!     kanga_kicad_common::{Budget, SchCoord},
//!     kanga_kicad_net_class::{Assignments, ClassNames, NetClasses},
//!     kanga_kicad_project::ProjectFile,
//! };
//!
//! let file = ProjectFile::parse(
//!     r#"{ "net_settings": {
//!         "classes": [
//!             { "name": "Default", "wire_width": 6, "bus_width": 12 },
//!             { "name": "Power", "priority": 0, "wire_width": 20 }
//!         ],
//!         "netclass_patterns": [{ "netclass": "Power", "pattern": "+*V" }],
//!         "meta": { "version": 5 }
//!     } }"#,
//! )
//! .unwrap();
//! // Projects from strangers can have a limit for the memory this takes.
//! let budget = Budget::unlimited();
//! let classes = NetClasses::from_project_file(&file, &budget);
//!
//! // What a label in the schematic says of a net.
//! let mut assignments = Assignments::new();
//! assignments.insert("/CLK".to_owned(), ClassNames::from_iter(["Fast"]));
//!
//! let mut classes = classes.resolver(&assignments, &budget);
//! let power = classes.effective("+5V");
//! assert_eq!(power.name, "Power,Default");
//! assert_eq!(power.wire_width(), SchCoord::from_mils(20));
//! assert_eq!(power.bus_width(), SchCoord::from_mils(12));
//! assert_eq!(classes.effective("/CLK").name, "Fast,Default");
//! assert_eq!(classes.effective("/D0").name, "Default");
//! ```
//!
//! # Not yet handled
//!
//! - The classes of net chains (`net_chain_netclasses`, and those chains have in schematics).
//! - The assignments in the project file (`netclass_assignments`), which KiCad copies there from the
//!   schematics.
//! - Patterns that are regular expressions with lookaround or backreferences: they only match as
//!   wildcards.

mod class;
mod names;
mod pattern;
mod settings;

pub use {
    class::{ClassSettings, DEFAULT_CLASS, EffectiveClass, NetClass},
    names::{ClassNames, ClassNamesMerger},
    settings::{Assignments, NetClasses, Resolver},
};
