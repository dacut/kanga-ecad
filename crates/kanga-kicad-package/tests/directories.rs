//! Packing directories and extracting packages.

#![cfg(feature = "fs")]

use {
    kanga_kicad_package::{PackOptions, Package, PackageProblem},
    kanga_kicad_project::LoadOptions,
    std::{
        fs,
        path::{Path, PathBuf},
        time::{Duration, UNIX_EPOCH},
    },
};

const SCHEMATIC: &str = r#"(kicad_sch (version 20261123) (generator "eeschema")
    (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols)
    (sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-00000000000a")
        (property "Sheetname" "Shared" (at 10 9 0) (effects (font (size 1.27 1.27))))
        (property "Sheetfile" "../shared.kicad_sch" (at 10 31 0) (effects (font (size 1.27 1.27)))))
    (sheet_instances (path "/" (page "1"))))"#;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, contents: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn pack_and_extract() {
    let root = scratch("pack_and_extract");
    let project = root.join("demo");

    write(&project.join("demo.kicad_pro"), b"{}");
    write(&project.join("demo.kicad_sch"), SCHEMATIC.as_bytes());
    write(&project.join("sym-lib-table"), b"(sym_lib_table (version 7))\n");
    write(&project.join("lib/parts.pretty/R.kicad_mod"), b"(footprint \"R\")\n");
    write(&project.join("fab/board-F_Cu.gtl"), b"G04 gerber*\n");
    write(&project.join("models/r.step"), b"ISO-10303-21;\n");
    write(&project.join("photo.png"), b"\x89PNG");
    write(&project.join(".hidden.kicad_sch"), b"");
    write(&project.join(".git/config.json"), b"{}");
    write(&project.join("demo-backups/demo-2026-11-29.zip"), b"PK");
    let shared = r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000002") (paper "A4") (lib_symbols))"#;
    write(&root.join("shared.kicad_sch"), shared.as_bytes());

    // A known modification time and permissions survive the round trip.
    let modified = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::File::options()
        .write(true)
        .open(project.join("demo.kicad_sch"))
        .unwrap()
        .set_modified(modified)
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(project.join("sym-lib-table"), fs::Permissions::from_mode(0o600))
            .unwrap();
    }

    let package = Package::from_directory(&project, &PackOptions::default()).unwrap();
    let paths: Vec<&str> = package.paths().collect();
    assert_eq!(
        paths,
        ["demo.kicad_pro", "demo.kicad_sch", "lib/parts.pretty/R.kicad_mod", "sym-lib-table"]
    );
    assert_eq!(package.project_path(), Some("demo.kicad_pro"));
    assert_eq!(package.problems(), [PackageProblem::OutsideProject("../shared.kicad_sch".into())]);

    let with_extras =
        Package::from_directory(&project, &PackOptions::default().include_extra_files(true))
            .unwrap();
    assert!(with_extras.contains("fab/board-F_Cu.gtl") && with_extras.contains("models/r.step"));
    assert!(!with_extras.contains("photo.png"));

    // Through bytes and back out to a directory.
    let opened = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert_eq!(opened.problems(), []);

    let extracted = root.join("extracted");
    opened.extract_to(&extracted).unwrap();

    for path in package.paths() {
        assert_eq!(
            fs::read(extracted.join(path)).unwrap(),
            fs::read(project.join(path)).unwrap(),
            "{path}"
        );
    }

    assert!(!extracted.join("mimetype").exists() && !extracted.join("META-INF").exists());
    assert_eq!(
        fs::metadata(extracted.join("demo.kicad_sch")).unwrap().modified().unwrap(),
        modified
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(extracted.join("sym-lib-table")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // The project loads from the package, with the sheet outside it missing.
    let loaded = opened.load_project(&LoadOptions::default()).unwrap();
    assert_eq!(loaded.problems.len(), 1);
}

#[test]
fn reserved_files_are_not_packed() {
    // As left by extracting a package with a tool that writes its own files too.
    let dir = scratch("reserved_files_are_not_packed");
    write(&dir.join("demo.kicad_pro"), b"{}");
    write(&dir.join("META-INF/manifest.json"), br#"{"format": 1, "files": []}"#);

    let package = Package::from_directory(&dir, &PackOptions::default()).unwrap();
    assert_eq!(package.paths().collect::<Vec<_>>(), ["demo.kicad_pro"]);
    assert_eq!(package.problems(), [PackageProblem::ReservedPath("META-INF/manifest.json".into())]);
}

#[cfg(unix)]
#[test]
fn names_that_meet_in_the_package_are_reported() {
    // On Unix, a backslash is part of a file name; in a package it separates directories.
    let project = scratch("names_that_meet").join("demo");
    write(&project.join("demo.kicad_pro"), b"{}");
    write(&project.join("lib/part.kicad_sym"), b"(kicad_symbol_lib)\n");
    write(&project.join("lib\\part.kicad_sym"), b"other");

    let package = Package::from_directory(&project, &PackOptions::default()).unwrap();
    assert!(
        package.problems().contains(&PackageProblem::DuplicateFile("lib\\part.kicad_sym".into()))
    );
    assert_eq!(package.read("lib/part.kicad_sym").unwrap().unwrap(), b"(kicad_symbol_lib)\n");
}

#[cfg(unix)]
#[test]
fn files_reached_through_links_are_reported() {
    use std::os::unix::fs::symlink;

    let root = scratch("files_reached_through_links_are_reported");
    let project = root.join("demo");
    let child = r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "00000000-0000-0000-0000-000000000002") (paper "A4") (lib_symbols))"#;
    let parent = SCHEMATIC.replace("../shared.kicad_sch", "linked/child.kicad_sch");

    write(&project.join("demo.kicad_pro"), b"{}");
    write(&project.join("demo.kicad_sch"), parent.as_bytes());
    write(&root.join("elsewhere/child.kicad_sch"), child.as_bytes());
    symlink(root.join("elsewhere"), project.join("linked")).unwrap();

    // The project reads the sheet through the link, but packing does not follow links.
    let package = Package::from_directory(&project, &PackOptions::default()).unwrap();
    assert!(!package.contains("linked/child.kicad_sch"));
    assert_eq!(package.problems(), [PackageProblem::NotPacked("linked/child.kicad_sch".into())]);
}

#[cfg(unix)]
#[test]
fn linked_destinations_are_not_followed() {
    use std::os::unix::fs::symlink;

    let root = scratch("linked_destinations_are_not_followed");
    let target = root.join("target");
    fs::create_dir_all(&target).unwrap();
    symlink(&target, root.join("link")).unwrap();

    let mut package = Package::new();
    package.write("demo.kicad_pro", b"{}").unwrap();

    for destination in
        [root.join("link"), PathBuf::from(format!("{}/", root.join("link").display()))]
    {
        assert!(package.extract_to(&destination).is_err(), "{}", destination.display());
    }

    assert!(!target.join("demo.kicad_pro").exists());
}

#[cfg(unix)]
#[test]
fn extraction_does_not_follow_links() {
    use std::os::unix::fs::symlink;

    let root = scratch("extraction_does_not_follow_links");
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let mut package = Package::new();
    package.write("sub/demo.kicad_pro", b"{}").unwrap();
    package.write("top.kicad_sch", b"new").unwrap();

    // A linked directory on the way to a file.
    let linked_dir = root.join("linked_dir");
    fs::create_dir_all(&linked_dir).unwrap();
    symlink(&outside, linked_dir.join("sub")).unwrap();
    assert!(package.extract_to(&linked_dir).is_err());
    assert!(!outside.join("demo.kicad_pro").exists());

    // A link where a file goes.
    let linked_file = root.join("linked_file");
    fs::create_dir_all(&linked_file).unwrap();
    fs::write(outside.join("victim"), b"old").unwrap();
    symlink(outside.join("victim"), linked_file.join("top.kicad_sch")).unwrap();
    assert!(package.extract_to(&linked_file).is_err());
    assert_eq!(fs::read(outside.join("victim")).unwrap(), b"old");

    // An existing ordinary file is replaced.
    let plain = root.join("plain");
    write(&plain.join("top.kicad_sch"), b"old");
    package.extract_to(&plain).unwrap();
    assert_eq!(fs::read(plain.join("top.kicad_sch")).unwrap(), b"new");
}

#[test]
fn choosing_a_project() {
    let dir = scratch("choosing_a_project");
    write(&dir.join("a.kicad_pro"), b"{}");
    write(&dir.join("b.kicad_pro"), b"{}");

    let package = Package::from_directory(&dir, &PackOptions::default()).unwrap();
    assert_eq!(package.project_path(), None);
    assert!(matches!(package.problems(), [PackageProblem::AmbiguousProject(_)]));

    let package =
        Package::from_directory(&dir, &PackOptions::default().project("b.kicad_pro")).unwrap();
    assert_eq!(package.project_path(), Some("b.kicad_pro"));
}
