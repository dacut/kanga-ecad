//! Packages in memory.

use {
    super::*,
    kanga_kicad_project::{MemoryFiles, Problem},
};

const PROJECT: &str = r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#;

fn schematic(uuid: &str, body: &str) -> String {
    format!(
        "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid \"{uuid}\") (paper \"A4\") (lib_symbols)\n{body})"
    )
}

const ROOT_UUID: &str = "00000000-0000-0000-0000-000000000001";
const SUB_UUID: &str = "00000000-0000-0000-0000-000000000002";

fn root() -> String {
    let sheet = r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-00000000000a")
        (property "Sheetname" "Sub" (at 10 9 0) (effects (font (size 1.27 1.27))))
        (property "Sheetfile" "sub/child.kicad_sch" (at 10 31 0) (effects (font (size 1.27 1.27))))
        (instances (project "demo" (path "/00000000-0000-0000-0000-000000000001" (page "2")))))
        (sheet_instances (path "/" (page "1")))"#;
    schematic(ROOT_UUID, sheet)
}

fn demo_files() -> MemoryFiles {
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", PROJECT);
    files.insert("demo.kicad_sch", root());
    files.insert("sub/child.kicad_sch", schematic(SUB_UUID, ""));
    files
}

fn demo_package() -> (Project, Vec<u8>) {
    let mut project =
        Project::load(&demo_files(), "demo.kicad_pro", &LoadOptions::default()).unwrap();
    project.normalize();

    let mut package = Package::new();
    package.save_project(&project).unwrap();
    package.write("sym-lib-table", b"(sym_lib_table (version 7))\n").unwrap();
    (project, package.to_bytes().unwrap())
}

fn names(bytes: &[u8]) -> Vec<String> {
    ZipArchive::read(bytes).unwrap().entries().iter().map(|e| e.name().to_owned()).collect()
}

#[test]
fn round_trip() {
    let (project, bytes) = demo_package();

    // The layout: mimetype at a fixed offset, the manifest, the project file, then the rest.
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(&bytes[38..38 + MEDIA_TYPE.len()], MEDIA_TYPE.as_bytes());
    assert_eq!(
        names(&bytes),
        [
            "mimetype",
            "META-INF/manifest.json",
            "demo.kicad_pro",
            "demo.kicad_sch",
            "sub/child.kicad_sch",
            "sym-lib-table"
        ]
    );

    let package = Package::from_bytes(&bytes).unwrap();
    assert_eq!(package.problems(), []);
    assert_eq!(package.project_path(), Some("demo.kicad_pro"));
    assert_eq!(package.read("sym-lib-table").unwrap().unwrap(), b"(sym_lib_table (version 7))\n");

    let loaded = package.load_project(&LoadOptions::default()).unwrap();
    assert_eq!(loaded.problems, []);
    assert_eq!(loaded.schematics, project.schematics);
    assert_eq!(loaded.hierarchy, project.hierarchy);

    // Opening and writing again gives the same bytes; nothing is recompressed or re-dated.
    assert_eq!(package.to_bytes().unwrap(), bytes);
}

#[test]
fn manifest_reports_lost_and_added_files() {
    let (_, bytes) = demo_package();
    let mut archive = ZipArchive::read(&bytes).unwrap();
    archive.remove("sub/child.kicad_sch");
    archive.push(ZipEntry::new("notes.kicad_wks", b"(kicad_wks)"));

    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(
        package.problems(),
        [
            PackageProblem::MissingFile("sub/child.kicad_sch".into()),
            PackageProblem::UnlistedFile("notes.kicad_wks".into()),
        ]
    );

    // The lost sheet shows up as missing when the project loads.
    let project = package.load_project(&LoadOptions::default()).unwrap();
    assert_eq!(
        project.problems,
        [Problem::MissingFile {
            file: "sub/child.kicad_sch".into(),
            referenced_by: Some("demo.kicad_sch".into())
        }]
    );

    // Writing it again lists what it now holds.
    let rewritten = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert_eq!(rewritten.problems(), []);
}

#[test]
fn plain_archives_open() {
    // As KiCad's Archive Project writes: project files at the top, nothing else.
    let archive: ZipArchive = [
        ZipEntry::new("demo.kicad_sch", root().as_bytes()),
        ZipEntry::new("demo.kicad_pro", PROJECT.as_bytes()),
        ZipEntry::directory("sub"),
        ZipEntry::new("sub/child.kicad_sch", schematic(SUB_UUID, "").as_bytes()),
        ZipEntry::new("sub/other.kicad_pro", b"{}"),
    ]
    .into_iter()
    .collect();

    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(package.problems(), []);
    assert_eq!(package.project_path(), Some("demo.kicad_pro"));
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap().hierarchy.len(), 2);

    // Written as a package, it gains the mimetype and manifest.
    let bytes = package.to_bytes().unwrap();
    assert_eq!(&names(&bytes)[..3], ["mimetype", "META-INF/manifest.json", "demo.kicad_pro"]);

    // With two project files at the top, the project must be chosen.
    let archive: ZipArchive =
        [ZipEntry::new("a.kicad_pro", b"{}"), ZipEntry::new("b.kicad_pro", b"{}")]
            .into_iter()
            .collect();
    let mut package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(
        package.problems(),
        [PackageProblem::AmbiguousProject(vec!["a.kicad_pro".into(), "b.kicad_pro".into()])]
    );
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap_err(), PackageError::NoProject);
    package.set_project_path("b.kicad_pro").unwrap();
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap().name, "b");

    // The project file's extension is matched ignoring case, as packing does.
    let archive: ZipArchive = [
        ZipEntry::new("demo.KICAD_PRO", PROJECT.as_bytes()),
        ZipEntry::new("demo.kicad_sch", root().as_bytes()),
        ZipEntry::new("sub/child.kicad_sch", schematic(SUB_UUID, "").as_bytes()),
        ZipEntry::new(".kicad_pro", b"{}"),
    ]
    .into_iter()
    .collect();
    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(package.project_path(), Some("demo.KICAD_PRO"));
    let project = package.load_project(&LoadOptions::default()).unwrap();
    assert_eq!((project.name.as_str(), project.hierarchy.len()), ("demo", 2));
}

#[test]
fn other_media_types_are_refused() {
    let archive: ZipArchive =
        [ZipEntry::stored("mimetype", b"application/vnd.oasis.opendocument.text")]
            .into_iter()
            .collect();
    let error = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap_err();
    assert_eq!(
        error,
        PackageError::WrongMediaType("application/vnd.oasis.opendocument.text".into())
    );

    assert!(matches!(Package::from_bytes(b"not a zip"), Err(PackageError::Zip(ZipError::NotZip))));

    let huge = vec![b' '; 1 << 20];
    let archive: ZipArchive = [ZipEntry::new("mimetype", &huge)].into_iter().collect();
    assert!(matches!(
        Package::from_bytes(&archive.to_bytes().unwrap()),
        Err(PackageError::WrongMediaType(_))
    ));

    let newer = r#"{"format": 99, "files": []}"#;
    let archive: ZipArchive =
        [ZipEntry::new("META-INF/manifest.json", newer.as_bytes())].into_iter().collect();
    assert_eq!(
        Package::from_bytes(&archive.to_bytes().unwrap()).unwrap_err(),
        PackageError::UnsupportedFormat(99)
    );
}

#[test]
fn unsafe_and_odd_entries() {
    let archive: ZipArchive = [
        ZipEntry::new("../escape.kicad_sch", b"x"),
        ZipEntry::new("/etc/passwd", b"x"),
        ZipEntry::new("C:\\Windows\\x.kicad_sch", b"x"),
        ZipEntry::new("lib\\fp.pretty\\R.kicad_mod", b"(footprint \"R\")"),
        ZipEntry::new("./a/./b.kicad_sym", b"first"),
        ZipEntry::new("a/b.kicad_sym", b"second"),
        ZipEntry::new("META-INF/signatures.xml", b"<kept/>"),
        ZipEntry::new("META-INF/manifest.json", b"{ broken"),
    ]
    .into_iter()
    .collect();

    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    let paths: Vec<&str> = package.paths().collect();
    assert_eq!(paths, ["a/b.kicad_sym", "lib/fp.pretty/R.kicad_mod"]);
    assert_eq!(package.read("a/b.kicad_sym").unwrap().unwrap(), b"first");

    assert!(matches!(package.problems(), [
        PackageProblem::UnsafePath(a),
        PackageProblem::UnsafePath(b),
        PackageProblem::UnsafePath(c),
        PackageProblem::DuplicateFile(d),
        PackageProblem::InvalidManifest(_),
    ] if a == "../escape.kicad_sch" && b == "/etc/passwd" && c.starts_with("C:") && d == "a/b.kicad_sym"));

    // Other META-INF entries are kept.
    assert!(names(&package.to_bytes().unwrap()).contains(&"META-INF/signatures.xml".to_owned()));
}

#[test]
fn reserved_names_are_checked_like_others() {
    let (_, bytes) = demo_package();
    let mut archive = ZipArchive::read(&bytes).unwrap();

    // An alias of the manifest, after the real one; an escape through META-INF; a drive after
    // a `.` step.
    archive.push(ZipEntry::new("./META-INF/manifest.json", br#"{"format": 1, "files": []}"#));
    archive.push(ZipEntry::new("META-INF/../../escape.kicad_sch", b"x"));
    archive.push(ZipEntry::new("./C:/outside.kicad_sch", b"x"));

    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(
        package.problems(),
        [
            PackageProblem::DuplicateFile("META-INF/manifest.json".into()),
            PackageProblem::UnsafePath("META-INF/../../escape.kicad_sch".into()),
            PackageProblem::UnsafePath("./C:/outside.kicad_sch".into()),
        ]
    );

    // Nothing reserved became a project file, and one manifest is written.
    assert!(package.paths().all(|p| !p.starts_with("META-INF") && !p.contains(':')));
    let manifests =
        names(&package.to_bytes().unwrap()).iter().filter(|n| n.contains("manifest")).count();
    assert_eq!(manifests, 1);
}

#[test]
fn manifest_problems() {
    let (_, bytes) = demo_package();

    // A package without its manifest says so, as lost files can no longer be detected.
    let mut archive = ZipArchive::read(&bytes).unwrap();
    archive.remove("META-INF/manifest.json");
    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert!(matches!(package.problems(), [PackageProblem::InvalidManifest(_)]));

    // A manifest naming a file by an alias still lists it.
    let mut archive = ZipArchive::read(&bytes).unwrap();
    let listed = r#"{"format": 1, "project": "demo.kicad_pro", "files": ["./demo.kicad_pro", "demo.kicad_sch",
        "sub//child.kicad_sch", "sym-lib-table", "demo.kicad_sch"]}"#;
    archive.insert(ZipEntry::new("META-INF/manifest.json", listed.as_bytes()));
    let package = Package::from_bytes(&archive.to_bytes().unwrap()).unwrap();
    assert_eq!(package.problems(), []);

    // A manifest too large to read safely is ignored, though it compresses small.
    let mut archive = ZipArchive::read(&bytes).unwrap();
    let huge = format!(r#"{{"format": 1, "files": []}}{}"#, " ".repeat(17 << 20));
    archive.insert(ZipEntry::new("META-INF/manifest.json", huge.as_bytes()));
    let bytes = archive.to_bytes().unwrap();
    assert!(bytes.len() < 1 << 20);
    let package = Package::from_bytes(&bytes).unwrap();
    assert!(matches!(package.problems(), [PackageProblem::InvalidManifest(_)]));
    assert_eq!(package.project_path(), Some("demo.kicad_pro"));
}

#[test]
fn manifests_too_large_to_reopen_are_not_written() {
    let mut package = Package::new();
    let directory = vec!["d".repeat(200); 5].join("/");

    for i in 0..17_000 {
        package.write(&format!("{directory}/{i}.txt"), b"").unwrap();
    }

    assert!(
        matches!(package.to_bytes(), Err(PackageError::ManifestTooLarge(size)) if size > 16 << 20)
    );

    // Just under the limit, it is written and opens with its manifest.
    let paths: Vec<String> = package.paths().map(str::to_owned).collect();
    for path in &paths[15_000..] {
        package.remove(path);
    }

    let reopened = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert_eq!(reopened.problems(), []);
    assert_eq!(reopened.paths().count(), 15_000);
}

#[test]
fn rewriting_a_file_keeps_only_its_permissions() {
    let mut package = Package::new();
    package
        .insert_entry(ZipEntry::new("run.sh", b"#!/bin/sh\n").with_unix_mode(0o104_755))
        .unwrap();
    package.insert_entry(ZipEntry::new("link", b"target").with_unix_mode(0o120_777)).unwrap();

    package.write("run.sh", b"#!/bin/sh\nexit 0\n").unwrap();
    package.write("link", b"contents").unwrap();
    assert_eq!(package.entry("run.sh").unwrap().unix_mode(), Some(0o100_755));
    assert_eq!(package.entry("link").unwrap().unix_mode(), Some(0o100_777));
}

#[test]
fn reopening_keeps_the_write_time() {
    let mut package = Package::new();
    package.set_write_time(ZipTime::new(2026, 11, 29, 12, 0, 0).unwrap());
    package.write("a.kicad_sch", b"(kicad_sch)").unwrap();
    let bytes = package.to_bytes().unwrap();

    let reopened = Package::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.write_time(), package.write_time());
    assert_eq!(reopened.to_bytes().unwrap(), bytes);
}

#[test]
fn directory_entries_are_ignored() {
    let mut package = Package::new();
    package.insert_entry(ZipEntry::directory("sub")).unwrap();
    package.insert_entry(ZipEntry::new("sub/child.kicad_sch", b"x")).unwrap();
    assert_eq!(package.paths().collect::<Vec<_>>(), ["sub/child.kicad_sch"]);
}

#[test]
fn file_access() {
    let mut package = Package::new();
    package.set_write_time(ZipTime::new(2026, 11, 29, 12, 0, 0).unwrap());
    package.write("dir/./x.kicad_sch", b"text").unwrap();

    assert!(package.contains("dir/x.kicad_sch"));
    assert_eq!(package.entry("dir/x.kicad_sch").unwrap().modified(), package.write_time());
    assert_eq!(FileSource::read(&package, "dir/x.kicad_sch").unwrap().as_deref(), Some("text"));

    // Paths outside the package are simply not there; writing them is an error.
    assert_eq!(FileSource::read(&package, "../x.kicad_sch").unwrap(), None);
    assert_eq!(package.write("../x", b"").unwrap_err(), PackageError::InvalidPath("../x".into()));
    assert_eq!(
        package.write("mimetype", b"").unwrap_err(),
        PackageError::Reserved("mimetype".into())
    );
    assert_eq!(
        package.write("META-INF/x", b"").unwrap_err(),
        PackageError::Reserved("META-INF/x".into())
    );

    package.write("binary.step", &[0xff, 0xfe, 0x00]).unwrap();
    assert!(FileSource::read(&package, "binary.step").is_err());
    assert_eq!(package.read("binary.step").unwrap().unwrap(), [0xff, 0xfe, 0x00]);

    assert!(package.remove("dir/x.kicad_sch"));
    assert!(!package.remove("dir/x.kicad_sch"));
    assert_eq!(package.read("dir/x.kicad_sch").unwrap(), None);
}

#[test]
fn saving_replaces_only_the_project_files() {
    let (_, bytes) = demo_package();
    let mut package = Package::from_bytes(&bytes).unwrap();
    let mut project = package.load_project(&LoadOptions::default()).unwrap();

    // Rename the project: its new project file is written, and the package points at it.
    project.name = "renamed".into();
    project.file_path = "renamed.kicad_pro".into();
    project.normalize();
    package.save_project(&project).unwrap();

    assert_eq!(package.project_path(), Some("renamed.kicad_pro"));
    assert!(package.contains("demo.kicad_pro") && package.contains("sym-lib-table"));

    let reopened = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert_eq!(reopened.project_path(), Some("renamed.kicad_pro"));
    assert_eq!(
        reopened.load_project(&LoadOptions::default()).unwrap().file.filename(),
        Some("renamed.kicad_pro")
    );
}
