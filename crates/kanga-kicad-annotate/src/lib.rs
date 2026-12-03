//! Annotating KiCad schematics, giving symbols their references (`R1`, `U2B`), and checking
//! annotation, as KiCad's schematic editor does.
//!
//! [`annotate`] works out the references a design's symbols get, as a list of [`Change`]s that
//! [`Annotation::apply`] records in the project; [`check_annotation`] finds unannotated,
//! duplicate, and inconsistent references.
//!
//! ```
//! use {
//!     kanga_kicad_annotate::{AnnotateOptions, annotate, check_annotation},
//!     kanga_kicad_design::{Design, DesignOptions},
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//! };
//!
//! let resistor = |uuid: &str, x: u32| {
//!     format!(
//!         r#"(symbol (lib_id "Device:R") (at {x} 50 0) (unit 1) (uuid "{uuid}")
//!             (property "Reference" "R?") (property "Value" "10k"))"#
//!     )
//! };
//! let schematic = format!(
//!     r#"(kicad_sch (version 20261123) (generator "eeschema")
//!         (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
//!         (lib_symbols (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
//!             (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27)
//!                 (name "~") (number "1")))))
//!         {} {} (sheet_instances (path "/" (page "1"))))"#,
//!     resistor("00000000-0000-0000-0000-000000000001", 80),
//!     resistor("00000000-0000-0000-0000-000000000002", 40),
//! );
//! let files: MemoryFiles =
//!     [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic.as_str())].into_iter().collect();
//! let mut project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//!
//! let design = Design::new(&project, &DesignOptions::default());
//! assert_eq!(check_annotation(&design)[0].message, "Item not annotated: R?");
//!
//! // Numbered left to right.
//! let annotation = annotate(&design, &AnnotateOptions::default()).unwrap();
//! let report: Vec<String> = annotation.changes.iter().map(ToString::to_string).collect();
//! assert_eq!(report, ["Annotated 10k as R1.", "Annotated 10k as R2."]);
//!
//! annotation.apply(&mut project);
//! let design = Design::new(&project, &DesignOptions::default());
//! assert!(check_annotation(&design).is_empty());
//! ```
//!
//! Annotating reused sheets with reference suffixes (KiCad's
//! `schematic.annotation.reused_sheet_suffixes`) is not supported.

mod annotate;
mod check;
mod reference;
mod tracker;

pub use {
    annotate::{
        AnnotateError, AnnotateOptions, Annotation, Change, Numbering, Order, Scope, annotate,
    },
    check::{Problem, ProblemKind, check_annotation},
    tracker::UsedDesignators,
};

#[cfg(test)]
mod tests;
