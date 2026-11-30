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
