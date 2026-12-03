//! Bills of materials for KiCad designs, as KiCad's symbol fields table and
//! `kicad-cli sch export bom` produce them.
//!
//! A [`BomPreset`] says which fields are columns, how symbols are grouped into rows, and which
//! are left out; a [`BomFormat`] says how the table is written (CSV, TSV, and so on). Both are
//! kept in the project file as KiCad keeps them, and KiCad's built-in ones are provided.
//! [`FieldList`] builds a preset from field names, as `kicad-cli` does from its options.
//!
//! ```
//! use {
//!     kanga_kicad_bom::{Bom, BomFormat, FieldList},
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//! };
//!
//! let resistor = |uuid: &str, reference: &str| {
//!     format!(
//!         r#"(symbol (lib_id "Device:R") (at 50 50 0) (unit 1) (uuid "{uuid}")
//!             (property "Reference" "{reference}") (property "Value" "10k")
//!             (property "Footprint" "R:0603") (property "Datasheet" "")
//!             (property "Description" ""))"#
//!     )
//! };
//! let schematic = format!(
//!     r#"(kicad_sch (version 20261123) (generator "eeschema")
//!         (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
//!         (lib_symbols (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
//!             (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27)
//!                 (name "~") (number "1")))))
//!         {} {} {} (sheet_instances (path "/" (page "1"))))"#,
//!     resistor("00000000-0000-0000-0000-000000000001", "R1"),
//!     resistor("00000000-0000-0000-0000-000000000002", "R2"),
//!     resistor("00000000-0000-0000-0000-000000000003", "R3"),
//! );
//! let files: MemoryFiles =
//!     [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic.as_str())].into_iter().collect();
//!
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! let design = Design::new(&project, &DesignOptions::default());
//! let preset = FieldList::default().with_group_by("Value,Footprint").to_preset(&design);
//! let bom = Bom::new(&design, &preset);
//!
//! assert_eq!(
//!     bom.write(&BomFormat::default()),
//!     "\"Refs\",\"Value\",\"Footprint\",\"Qty\",\"DNP\"\n\"R1-R3\",\"10k\",\"R:0603\",\"3\",\"\"\n"
//! );
//! ```
//!
//! Values are the design's ([`kanga_kicad_design`]), with text variables resolved as it
//! resolves them.

mod compare;
mod fields;
mod matcher;
mod preset;
mod refs;
mod table;

pub use {
    fields::FieldList,
    preset::{BomField, BomFormat, BomPreset, FilterScope},
    table::{
        Bom, BomColumn, BomRow, DNP, EXCLUDE_FROM_BOARD, EXCLUDE_FROM_BOM, EXCLUDE_FROM_POS_FILES,
        EXCLUDE_FROM_SIM, ITEM_NUMBER, QUANTITY, available_fields, default_label,
        is_generated_field,
    },
};

#[cfg(test)]
mod tests;
