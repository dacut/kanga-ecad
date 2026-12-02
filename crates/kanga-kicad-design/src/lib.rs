//! The resolved design of a KiCad project: every use of every sheet and symbol in the
//! hierarchy, with what each resolves to in that use.
//!
//! A schematic used by several sheets holds one copy of each symbol, with per-use ("instance")
//! data: the reference and unit, and variants' changes. [`Design`] walks the project's
//! hierarchy and gives each use of each symbol its reference, unit, fields, and attributes (do
//! not populate, excluded from the bill of materials, and so on) as KiCad resolves them, and
//! groups the units of each part into [`Component`]s. Bills of materials, netlists, and
//! annotation are built on it.
//!
//! ```
//! use {
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//! };
//!
//! let files: MemoryFiles = [
//!     ("demo.kicad_pro", "{}"),
//!     (
//!         "demo.kicad_sch",
//!         r#"(kicad_sch (version 20261123) (generator "eeschema")
//!             (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
//!             (lib_symbols
//!                 (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
//!                     (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27)
//!                         (name "~") (number "1")))))
//!             (symbol (lib_id "Device:R") (at 50 50 0) (unit 1)
//!                 (uuid "0e9c0f3b-6a8c-4f7e-8a51-6e1f4b8a2c11")
//!                 (property "Reference" "R1") (property "Value" "10k")
//!                 (property "Footprint" "Resistor_SMD:R_0603_1608Metric")
//!                 (property "Datasheet" "") (property "Description" "")
//!                 (property "MPN" "RC0603FR-0710KL"))
//!             (sheet_instances (path "/" (page "1"))))"#,
//!     ),
//! ]
//! .into_iter()
//! .collect();
//!
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! let design = Design::new(&project, &DesignOptions::default());
//!
//! let r1 = &design.components[0];
//! assert_eq!(r1.reference, "R1");
//! assert_eq!(r1.value, "10k");
//! assert_eq!(r1.field("MPN"), Some("RC0603FR-0710KL"));
//! assert!(!design.symbols[r1.units[0]].attributes.dnp);
//! ```
//!
//! # Not yet resolved
//!
//! - Text variables (`${VALUE}`, `${R1:VALUE}`, and the like) are left as written, except in
//!   sheets' reference suffixes.
//! - Rule areas' attributes (such as a rule area marking what it covers as not populated) are
//!   not applied to the symbols in them.
//! - A variant's replacement symbol is found only in the schematic's `lib_symbols`, not in
//!   symbol libraries.

mod component;
mod sheet;
mod symbol;
mod text;
mod units;

use kanga_kicad_project::Project;

pub use {component::Component, sheet::DesignSheet, symbol::DesignSymbol, units::UnitNaming};

/// How to resolve a design.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct DesignOptions {
    /// The variant to resolve, or `None` for the design without any variant's changes.
    pub variant: Option<String>,
}

impl DesignOptions {
    /// Returns these options with the variant `name`.
    pub fn variant(mut self, name: impl Into<String>) -> Self {
        self.variant = Some(name.into());
        self
    }
}

/// What a symbol or sheet is excluded from, in one use.
///
/// A symbol's attributes in a use combine its own with those of every sheet it is inside: it is
/// excluded if any of them is.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Attributes {
    /// Do not populate: placed on the board but not assembled.
    pub dnp: bool,

    /// Left out of the bill of materials.
    pub exclude_from_bom: bool,

    /// Left off the board.
    pub exclude_from_board: bool,

    /// Left out of position (pick-and-place) files. Sheets do not have this attribute.
    pub exclude_from_pos_files: bool,

    /// Left out of simulation.
    pub exclude_from_sim: bool,
}

impl Attributes {
    /// The attributes of something with these attributes inside something with `other`'s.
    pub fn or(self, other: Self) -> Self {
        Self {
            dnp: self.dnp || other.dnp,
            exclude_from_bom: self.exclude_from_bom || other.exclude_from_bom,
            exclude_from_board: self.exclude_from_board || other.exclude_from_board,
            exclude_from_pos_files: self.exclude_from_pos_files || other.exclude_from_pos_files,
            exclude_from_sim: self.exclude_from_sim || other.exclude_from_sim,
        }
    }
}

/// A field's name and its value in one use.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Field {
    /// The name.
    pub name: String,

    /// The value.
    pub value: String,

    /// Whether the field is private to the symbol definition.
    pub private: bool,
}

/// A project's design, resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Design<'a> {
    /// The project.
    pub project: &'a Project,

    /// The variant resolved, if any.
    pub variant: Option<String>,

    /// How units are named in references.
    pub unit_naming: UnitNaming,

    /// Every use of every sheet, in the hierarchy's (page) order.
    pub sheets: Vec<DesignSheet<'a>>,

    /// Every use of every placed symbol: by sheet use, in [`sheets`](Self::sheets) order, then
    /// in the order of the sheet's file.
    pub symbols: Vec<DesignSymbol<'a>>,

    /// The components (see [`Component`]), ordered by the first sheet use one of their units is
    /// on and then by reference.
    pub components: Vec<Component>,
}

impl<'a> Design<'a> {
    /// Resolves `project`'s design.
    ///
    /// The project's hierarchy and instances are used as they are; [`Project::load`] repairs
    /// them as KiCad does when it opens a project.
    pub fn new(project: &'a Project, options: &DesignOptions) -> Self {
        let variant = options.variant.clone();
        let unit_naming = UnitNaming::from_project_file(&project.file);
        let sheets = sheet::resolve_sheets(project, variant.as_deref());
        let symbols = symbol::resolve_symbols(project, &sheets, variant.as_deref(), &unit_naming);
        let components = component::group_components(&symbols);

        Self { project, variant, unit_naming, sheets, symbols, components }
    }

    /// The symbol uses on sheet use `sheet` (an index in [`sheets`](Self::sheets)).
    pub fn symbols_on(&self, sheet: usize) -> impl Iterator<Item = &DesignSymbol<'a>> {
        self.symbols.iter().filter(move |symbol| symbol.sheet == sheet)
    }

    /// The component with reference `reference`, if there is one.
    pub fn component(&self, reference: &str) -> Option<&Component> {
        self.components.iter().find(|component| component.reference == reference)
    }

    /// The units of `component`, by unit.
    pub fn units<'s>(
        &'s self,
        component: &'s Component,
    ) -> impl Iterator<Item = &'s DesignSymbol<'a>> + 's {
        component.units.iter().filter_map(|&index| self.symbols.get(index))
    }
}

#[cfg(test)]
mod tests;
