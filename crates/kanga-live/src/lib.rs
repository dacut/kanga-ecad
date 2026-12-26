//! Designs that viewers can follow as they change.
//!
//! A [`View`] is what there is to see of a project: its sheets, drawn. A [`LiveProject`] is that at
//! one revision, with what changed in the revisions before it. When the project changes, a new view
//! gives the next revision:
//!
//! ```
//! use {
//!     kanga_kicad_common::Uuid,
//!     kanga_kicad_design::DesignOptions,
//!     kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
//!     kanga_live::{LiveProject, SheetChanges, View},
//!     kanga_scene::{Scene, SceneChange},
//! };
//!
//! let view = |end| {
//!     let schematic = format!(
//!         r#"(kicad_sch (version 20261123) (generator "eeschema")
//!             (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!             (wire (pts (xy 10 10) (xy {end} 10)) (stroke (width 0) (type default))
//!                 (uuid "0e9c0f3b-6a8c-4f7e-8a51-6e1f4b8a2c11"))
//!             (sheet_instances (path "/" (page "1"))))"#
//!     );
//!     let files: MemoryFiles =
//!         [("demo.kicad_pro", "{}"), ("demo.kicad_sch", &schematic)].into_iter().collect();
//!     let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//!     View::new(&project, &DesignOptions::default()).unwrap()
//! };
//!
//! // This should be another one each time.
//! let instance = Uuid([1; 16]);
//! let first = LiveProject::new(instance, view(20));
//! let sheet = &first.sheets()[0];
//! let mut shown = Scene::decode(sheet.scene()).unwrap();
//!
//! // The wire gets longer.
//! let second = first.updated(view(30)).unwrap();
//! match second.changes_since(&sheet.info().id, first.position()).unwrap() {
//!     SheetChanges::None => {}
//!     SheetChanges::Steps(steps) => {
//!         for step in steps {
//!             SceneChange::decode(&step.change).unwrap().apply(&mut shown).unwrap();
//!         }
//!     }
//!     // For a sheet as small as this one, that is less.
//!     SheetChanges::Reload => shown = Scene::decode(second.sheets()[0].scene()).unwrap(),
//! }
//! assert_eq!(shown.encode(), second.sheets()[0].scene()[..]);
//!
//! // Nothing is new.
//! assert!(second.updated(view(30)).is_none());
//! ```
//!
//! Nothing here waits or shares anything that changes: whoever has a [`LiveProject`] can go on
//! using it while others already have the next. A server keeps the latest and tells its viewers
//! when there is another. Each viewer then gets what it is missing, however many revisions that is.

mod live;
mod view;

pub use {
    live::{LiveProject, LiveSheet, Position, SheetChanges, Step},
    view::{SheetInfo, View},
};
