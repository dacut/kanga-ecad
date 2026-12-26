//! Tests of views that do not need KiCad.

use {
    kanga_kicad_common::Uuid,
    kanga_kicad_design::DesignOptions,
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
    kanga_live::{LiveProject, SheetChanges, View},
    kanga_scene::{Scene, SceneChange},
};

/// The UUID in these files that ends in a number.
fn uuid(number: u8) -> String {
    format!("00000000-0000-0000-0000-0000000000{number:02}")
}

fn sheet_box(number: u8, name: &str, file: &str, page: &str) -> String {
    format!(
        r#"(sheet (at {number}0 100) (size 5 5) (exclude_from_sim no) (in_bom yes) (on_board yes)
            (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "{name}" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Sheetfile" "{file}" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (instances (project "test" (path "/{}" (page "{page}")))))"#,
        uuid(number),
        uuid(1),
    )
}

fn schematic(number: u8, paper: &str, items: &str) -> String {
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "{}") (paper {paper})
            (lib_symbols) {items} (sheet_instances (path "/" (page "1"))))"#,
        uuid(number)
    )
}

fn root() -> String {
    let boxes = [
        sheet_box(2, "Left ${SIDE}", "sub/child.kicad_sch", "3"),
        sheet_box(3, "Right", "sub/child.kicad_sch", "2"),
        sheet_box(4, "", "sub/none.kicad_sch", "4"),
    ];
    schematic(1, "\"A4\"", &boxes.concat())
}

/// A sheet with two wires, of which one ends at `end`. With only one, a change to it would not be
/// less than the whole sheet.
fn child(end: u32) -> String {
    let wire = |number, y, end| {
        format!(
            r#"(wire (pts (xy 10 {y}) (xy {end} {y})) (stroke (width 0) (type default))
                (uuid "{}"))"#,
            uuid(number)
        )
    };
    schematic(10, "\"A3\" portrait", &[wire(11, 10, end), wire(12, 20, 20)].concat())
}

fn view(root: &str, child: &str) -> View {
    let project = r#"{"text_variables": {"SIDE": "one"}}"#;
    let files: MemoryFiles =
        [("test.kicad_pro", project), ("test.kicad_sch", root), ("sub/child.kicad_sch", child)]
            .into_iter()
            .collect();
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    View::new(&project, &DesignOptions::default())
}

#[test]
fn sheets() {
    let project = LiveProject::new(Uuid([1; 16]), view(&root(), &child(20)));
    assert_eq!(project.name(), "test");
    assert_eq!(project.problems(), ["sub/none.kicad_sch (used by test.kicad_sch) does not exist"]);

    let sheets: Vec<_> = project.sheets().iter().map(|sheet| sheet.info()).collect();
    let shown: Vec<_> = sheets.iter().map(|i| (i.name.as_str(), i.page.as_str())).collect();
    // What has no name is called after its file.
    assert_eq!(shown, [("test", "1"), ("Right", "2"), ("Left one", "3"), ("none", "4")]);
    let files: Vec<_> = sheets.iter().map(|info| info.file.as_str()).collect();
    let child = "sub/child.kicad_sch";
    assert_eq!(files, ["test.kicad_sch", child, child, "sub/none.kicad_sch"]);
    let sizes: Vec<_> = sheets.iter().map(|info| info.size_mm).collect();
    assert_eq!(sizes, [Some([297.0, 210.0]), Some([297.0, 420.0]), Some([297.0, 420.0]), None]);

    let root_id = format!("/{}", uuid(1));
    let ids: Vec<_> = sheets.iter().map(|info| info.id.clone()).collect();
    let expected = [3, 2, 4].map(|number| format!("{root_id}/{}", uuid(number)));
    assert_eq!((&ids[0], &ids[1..]), (&root_id, &expected[..]));
    let parents: Vec<_> = sheets.iter().map(|info| info.parent.as_ref()).collect();
    assert_eq!(parents, [None, Some(&root_id), Some(&root_id), Some(&root_id)]);

    let items: Vec<_> = project
        .sheets()
        .iter()
        .map(|sheet| Scene::decode(sheet.scene()).unwrap().items.len())
        .collect();
    assert!(items[0] > 0);
    assert_eq!(items[1..], [2, 2, 0]);
}

/// A change to a file changes every use of it, and no other sheets.
#[test]
fn changes() {
    let first = LiveProject::new(Uuid([1; 16]), view(&root(), &child(20)));
    assert!(first.updated(view(&root(), &child(20))).is_none());

    let second = first.updated(view(&root(), &child(30))).unwrap();
    assert_eq!(second.info_revision(), 1);
    let revisions: Vec<_> = second.sheets().iter().map(|sheet| sheet.revision()).collect();
    assert_eq!(revisions, [1, 2, 2, 1]);
    for (old, new) in first.sheets().iter().zip(second.sheets()) {
        let mut shown = Scene::decode(old.scene()).unwrap();
        match second.changes_since(&old.info().id, first.position()).unwrap() {
            SheetChanges::None => {}
            SheetChanges::Steps(steps) => {
                for step in steps {
                    SceneChange::decode(&step.change).unwrap().apply(&mut shown).unwrap();
                }
            }
            SheetChanges::Reload => panic!("{} is loaded again", new.info().name),
        }
        assert_eq!(shown.encode(), new.scene()[..]);
    }

    // Another name is seen in the list and on the sheet it is on.
    let third = second.updated(view(&root().replace("Right", "Middle"), &child(30))).unwrap();
    assert_eq!((third.info_revision(), third.sheets()[1].info().name.as_str()), (3, "Middle"));
    let revisions: Vec<_> = third.sheets().iter().map(|sheet| sheet.revision()).collect();
    assert_eq!(revisions, [3, 2, 2, 1]);
}

/// Top-level sheets that have the same UUID are still told apart.
#[test]
fn sheets_with_the_same_path() {
    let sheet = |name| {
        format!(r#"{{"uuid": "{}", "name": "{name}", "filename": "{name}.kicad_sch"}}"#, uuid(1))
    };
    let project =
        format!(r#"{{"schematic": {{"top_level_sheets": [{}, {}]}}}}"#, sheet("a"), sheet("b"));
    let (a, b) = (child(20), child(30));
    let files = [("test.kicad_pro", project.as_str()), ("a.kicad_sch", &a), ("b.kicad_sch", &b)];
    let files: MemoryFiles = files.into_iter().collect();
    let project = Project::load(&files, "test.kicad_pro", &LoadOptions::default()).unwrap();
    let project = LiveProject::new(Uuid([1; 16]), View::new(&project, &DesignOptions::default()));
    let ids: Vec<_> = project.sheets().iter().map(|sheet| sheet.info().id.as_str()).collect();
    let id = format!("/{}", uuid(1));
    assert_eq!(ids, [id.clone(), format!("{id}#2")]);
}
