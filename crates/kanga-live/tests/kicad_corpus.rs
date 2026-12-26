//! Tests with the projects in a KiCad source checkout. They skip themselves if there is none.

use {
    kanga_kicad_cli::kicad_source_dir,
    kanga_kicad_common::Uuid,
    kanga_kicad_design::DesignOptions,
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Project},
    kanga_live::{LiveProject, SheetChanges, View},
    kanga_scene::{Scene, SceneChange},
    std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    },
};

fn collect(dir: &Path, projects: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, projects);
        } else if path.extension().is_some_and(|extension| extension == "kicad_pro") {
            projects.push(path);
        }
    }
}

fn load(path: &Path) -> Option<Project> {
    let files = DirectoryFiles::new(path.parent()?);
    let options = LoadOptions::default().lenient(true);
    Project::load(&files, path.file_name()?.to_str()?, &options).ok()
}

/// Loading a project again changes nothing, and what a viewer gets after an item is removed from
/// each of its files leads to the right scenes. Gives the number of sheets that changed.
fn check(path: &Path) -> usize {
    let Some(mut project) = load(path) else { return 0 };
    let view = |project: &Project| View::new(project, &DesignOptions::default()).unwrap();
    let first = LiveProject::new(Uuid([1; 16]), view(&project));
    let again = load(path).map(|project| view(&project)).unwrap();
    assert!(first.updated(again).is_none(), "{} changes by itself", path.display());

    for schematic in project.schematics.values_mut() {
        schematic.items.truncate(schematic.items.len().saturating_sub(1));
    }
    let Some(second) = first.updated(view(&project)) else { return 0 };
    let mut changed = 0;
    for new in second.sheets() {
        let id = &new.info().id;
        let Some(old) = first.sheet(id) else { continue };
        let SheetChanges::Steps(steps) = second.changes_since(id, first.position()).unwrap() else {
            continue;
        };
        let mut shown = Scene::decode(old.scene()).unwrap();
        for step in steps {
            SceneChange::decode(&step.change).unwrap().apply(&mut shown).unwrap();
        }
        assert!(shown.encode() == new.scene()[..], "{}: {id}", path.display());
        changed += 1;
    }
    changed
}

#[test]
fn projects() {
    let Some(kicad) = kicad_source_dir() else { return };
    let mut projects = Vec::new();
    for dir in ["qa/data", "demos"] {
        collect(&kicad.join(dir), &mut projects);
    }

    let (next, changed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    thread::scope(|scope| {
        for _ in 0..thread::available_parallelism().map_or(1, |count| count.get().min(8)) {
            scope.spawn(|| {
                while let Some(path) = projects.get(next.fetch_add(1, Ordering::Relaxed)) {
                    changed.fetch_add(check(path), Ordering::Relaxed);
                }
            });
        }
    });
    let changed = changed.into_inner();
    println!("{changed} sheets of {} projects changed", projects.len());
    assert!(changed > 100, "only {changed} sheets changed");
}
