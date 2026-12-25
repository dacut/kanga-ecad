//! Packages in memory.

use {
    super::*,
    kanga_kicad_project::{MemoryFiles, Problem},
};

/// An archive of `entries`: deflated, but `mimetype` stored, and a name ending in `/` a
/// directory.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    edit(None, &[], entries)
}

/// The archive `bytes` (or an empty one) with the entries named in `remove` left out and
/// `add` appended.
fn edit(bytes: Option<&[u8]>, remove: &[&str], add: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));

    if let Some(bytes) = bytes {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();

        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).unwrap();

            if !remove.contains(&&*entry.name().unwrap()) {
                writer.raw_copy_file(entry).unwrap();
            }
        }
    }

    for (name, data) in add {
        let options = SimpleFileOptions::default().last_modified_time(DateTime::default());

        if let Some(directory) = name.strip_suffix('/') {
            writer.add_directory(directory, options).unwrap();
        } else {
            let method = if *name == "mimetype" {
                CompressionMethod::Stored
            } else {
                CompressionMethod::Deflated
            };
            writer.start_file(*name, options.compression_method(method)).unwrap();
            writer.write_all(data).unwrap();
        }
    }

    writer.finish().unwrap().into_inner()
}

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
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len()).map(|i| archive.by_index_raw(i).unwrap().name().unwrap().into()).collect()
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
    let edited =
        edit(Some(&bytes), &["sub/child.kicad_sch"], &[("notes.kicad_wks", b"(kicad_wks)")]);

    let package = Package::from_bytes(&edited).unwrap();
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
    let archive = zip_of(&[
        ("demo.kicad_sch", root().as_bytes()),
        ("demo.kicad_pro", PROJECT.as_bytes()),
        ("sub/", b""),
        ("sub/child.kicad_sch", schematic(SUB_UUID, "").as_bytes()),
        ("sub/other.kicad_pro", b"{}"),
    ]);

    let package = Package::from_bytes(&archive).unwrap();
    assert_eq!(package.problems(), []);
    assert_eq!(package.project_path(), Some("demo.kicad_pro"));
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap().hierarchy.len(), 2);

    // Written as a package, it gains the mimetype and manifest.
    let bytes = package.to_bytes().unwrap();
    assert_eq!(&names(&bytes)[..3], ["mimetype", "META-INF/manifest.json", "demo.kicad_pro"]);

    // With two project files at the top, the project must be chosen.
    let archive = zip_of(&[("a.kicad_pro", b"{}"), ("b.kicad_pro", b"{}")]);
    let mut package = Package::from_bytes(&archive).unwrap();
    assert_eq!(
        package.problems(),
        [PackageProblem::AmbiguousProject(vec!["a.kicad_pro".into(), "b.kicad_pro".into()])]
    );
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap_err(), PackageError::NoProject);
    package.set_project_path("b.kicad_pro").unwrap();
    assert_eq!(package.load_project(&LoadOptions::default()).unwrap().name, "b");

    // The project file's extension is matched ignoring case, as packing does.
    let archive = zip_of(&[
        ("demo.KICAD_PRO", PROJECT.as_bytes()),
        ("demo.kicad_sch", root().as_bytes()),
        ("sub/child.kicad_sch", schematic(SUB_UUID, "").as_bytes()),
        (".kicad_pro", b"{}"),
    ]);
    let package = Package::from_bytes(&archive).unwrap();
    assert_eq!(package.project_path(), Some("demo.KICAD_PRO"));
    let project = package.load_project(&LoadOptions::default()).unwrap();
    assert_eq!((project.name.as_str(), project.hierarchy.len()), ("demo", 2));
}

#[test]
fn other_media_types_are_refused() {
    let archive = zip_of(&[("mimetype", b"application/vnd.oasis.opendocument.text")]);
    let error = Package::from_bytes(&archive).unwrap_err();
    assert_eq!(
        error,
        PackageError::WrongMediaType("application/vnd.oasis.opendocument.text".into())
    );

    assert!(matches!(Package::from_bytes(b"not a zip"), Err(PackageError::Zip(_))));

    let huge = vec![b' '; 1 << 20];
    let archive = zip_of(&[("mimetype", &huge)]);
    assert!(matches!(Package::from_bytes(&archive), Err(PackageError::WrongMediaType(_))));

    let newer = r#"{"format": 99, "files": []}"#;
    let archive = zip_of(&[("META-INF/manifest.json", newer.as_bytes())]);
    assert_eq!(Package::from_bytes(&archive).unwrap_err(), PackageError::UnsupportedFormat(99));
}

#[test]
fn unsafe_and_odd_entries() {
    let archive = zip_of(&[
        ("../escape.kicad_sch", b"x"),
        ("/etc/passwd", b"x"),
        ("C:\\Windows\\x.kicad_sch", b"x"),
        ("lib\\fp.pretty\\R.kicad_mod", b"(footprint \"R\")"),
        ("./a/./b.kicad_sym", b"first"),
        ("a/b.kicad_sym", b"second"),
        ("META-INF/signatures.xml", b"<kept/>"),
        ("./META-INF/signatures.xml", b"<alias/>"),
        ("META-INF/manifest.json", b"{ broken"),
    ]);

    let package = Package::from_bytes(&archive).unwrap();
    let paths: Vec<&str> = package.paths().collect();
    assert_eq!(paths, ["a/b.kicad_sym", "lib/fp.pretty/R.kicad_mod"]);
    assert_eq!(package.read("a/b.kicad_sym").unwrap().unwrap(), b"first");

    assert!(matches!(package.problems(), [
        PackageProblem::UnsafePath(a),
        PackageProblem::UnsafePath(b),
        PackageProblem::UnsafePath(c),
        PackageProblem::DuplicateFile(d),
        PackageProblem::DuplicateFile(e),
        PackageProblem::InvalidManifest(_),
    ] if a == "../escape.kicad_sch" && b == "/etc/passwd" && c.starts_with("C:") && d == "a/b.kicad_sym"
        && e == "META-INF/signatures.xml"));

    // Other META-INF entries are kept, once.
    let written = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert!(!written.problems().iter().any(|p| matches!(p, PackageProblem::DuplicateFile(_))));
    let names = names(&package.to_bytes().unwrap());
    assert_eq!(names.iter().filter(|n| n.ends_with("signatures.xml")).count(), 1);
}

#[test]
fn reserved_names_are_checked_like_others() {
    let (_, bytes) = demo_package();

    // An alias of the manifest, after the real one; an escape through META-INF; a drive after
    // a `.` step.
    let edited = edit(
        Some(&bytes),
        &[],
        &[
            ("./META-INF/manifest.json", br#"{"format": 1, "files": []}"#),
            ("META-INF/../../escape.kicad_sch", b"x"),
            ("./C:/outside.kicad_sch", b"x"),
        ],
    );

    let package = Package::from_bytes(&edited).unwrap();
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

    const MANIFEST_NAME: &str = "META-INF/manifest.json";

    // A package without its manifest says so, as lost files can no longer be detected.
    let package = Package::from_bytes(&edit(Some(&bytes), &[MANIFEST_NAME], &[])).unwrap();
    assert!(matches!(package.problems(), [PackageProblem::InvalidManifest(_)]));

    // A manifest naming a file by an alias still lists it.
    let listed = r#"{"format": 1, "project": "demo.kicad_pro", "files": ["./demo.kicad_pro", "demo.kicad_sch",
        "sub//child.kicad_sch", "sym-lib-table", "demo.kicad_sch"]}"#;
    let edited = edit(Some(&bytes), &[MANIFEST_NAME], &[(MANIFEST_NAME, listed.as_bytes())]);
    let package = Package::from_bytes(&edited).unwrap();
    assert_eq!(package.problems(), []);

    // A manifest too large to read safely is ignored, though it compresses small.
    let huge = format!(r#"{{"format": 1, "files": []}}{}"#, " ".repeat(17 << 20));
    let bytes = edit(Some(&bytes), &[MANIFEST_NAME], &[(MANIFEST_NAME, huge.as_bytes())]);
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
    package.write_file("run.sh", b"#!/bin/sh\n", DateTime::default(), Some(0o104_755)).unwrap();
    assert_eq!(package.info("run.sh").unwrap().unix_mode, Some(0o100_755));

    // A symbolic link from another archive, replaced with contents, becomes a regular file.
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer.add_symlink("link", "target", SimpleFileOptions::default()).unwrap();
    let mut linked = Package::from_bytes(&writer.finish().unwrap().into_inner()).unwrap();
    assert_eq!(linked.info("link").unwrap().unix_mode.map(|m| m & 0o170_000), Some(0o120_000));
    linked.write("link", b"contents").unwrap();
    assert_eq!(linked.info("link").unwrap().unix_mode.map(|m| m & 0o170_000), Some(0o100_000));

    // As written.
    let reopened = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
    assert_eq!(reopened.info("run.sh").unwrap().unix_mode, Some(0o100_755));
    let reopened = Package::from_bytes(&linked.to_bytes().unwrap()).unwrap();
    assert_eq!(reopened.info("link").unwrap().unix_mode.map(|m| m & 0o170_000), Some(0o100_000));
    assert_eq!(reopened.read("link").unwrap().unwrap(), b"contents");
}

#[test]
fn reopening_keeps_the_write_time() {
    let mut package = Package::new();
    package.set_write_time(DateTime::from_date_and_time(2026, 11, 29, 12, 0, 0).unwrap());
    package.write("a.kicad_sch", b"(kicad_sch)").unwrap();
    let bytes = package.to_bytes().unwrap();

    let reopened = Package::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.write_time(), package.write_time());
    assert_eq!(reopened.to_bytes().unwrap(), bytes);
}

#[test]
fn duplicate_names_are_reported() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer.start_file("a.kicad_sch", SimpleFileOptions::default()).unwrap();
    writer.write_all(b"first").unwrap();
    let bytes = writer.finish().unwrap().into_inner();

    // The same entry listed twice in the central directory.
    let end = bytes.len() - 22;
    let directory = u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap()) as usize;
    let header = bytes[directory..end].to_vec();
    let mut doubled = bytes[..end].to_vec();
    doubled.extend(&header);
    let mut record = bytes[end..].to_vec();
    record[8..10].copy_from_slice(&2u16.to_le_bytes());
    record[10..12].copy_from_slice(&2u16.to_le_bytes());
    record[12..16].copy_from_slice(&(2 * header.len() as u32).to_le_bytes());
    doubled.extend(record);

    let package = Package::from_bytes(&doubled).unwrap();
    assert_eq!(package.problems(), [PackageProblem::DuplicateNames]);
    assert_eq!(package.read("a.kicad_sch").unwrap().unwrap(), b"first");
}

#[test]
fn file_access() {
    let mut package = Package::new();
    package.set_write_time(DateTime::from_date_and_time(2026, 11, 29, 12, 0, 0).unwrap());
    package.write("dir/./x.kicad_sch", b"text").unwrap();

    assert!(package.contains("dir/x.kicad_sch"));
    assert_eq!(package.info("dir/x.kicad_sch").unwrap().modified, package.write_time());
    assert_eq!(
        FileSource::read(&package, "dir/x.kicad_sch").unwrap().as_deref(),
        Some(&b"text"[..])
    );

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
    assert_eq!(FileSource::read(&package, "binary.step").unwrap().unwrap(), [0xff, 0xfe, 0x00]);
    let error = FileStore::write(&mut package, "mimetype", b"").unwrap_err();
    assert_eq!((error.path.as_str(), error.kind), ("mimetype", FileErrorKind::InvalidPath));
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

/// Sets entry `name`'s compression method, and ORs `flags` into its general-purpose flags, in
/// both its headers.
fn patch(bytes: &mut [u8], name: &str, method: u16, flags: u16) {
    for (signature, name_at, flags_at) in [(b"PK\x03\x04", 30, 6), (b"PK\x01\x02", 46, 8)] {
        for at in 0..bytes.len().saturating_sub(4) {
            let name_len = |at: usize, offset| {
                u16::from_le_bytes([bytes[at + offset], bytes[at + offset + 1]]) as usize
            };

            if bytes[at..at + 4] != signature[..] {
                continue;
            }

            let len = name_len(at, if name_at == 30 { 26 } else { 28 });

            if bytes.get(at + name_at..at + name_at + len) == Some(name.as_bytes()) {
                let old = u16::from_le_bytes([bytes[at + flags_at], bytes[at + flags_at + 1]]);
                bytes[at + flags_at..at + flags_at + 2]
                    .copy_from_slice(&(old | flags).to_le_bytes());
                bytes[at + flags_at + 2..at + flags_at + 4].copy_from_slice(&method.to_le_bytes());
            }
        }
    }
}

#[test]
fn entries_needing_their_method_flags_are_rewritten() {
    // LZMA with its end-of-stream flag (bit 1), as Python's `zipfile` writes it: written again
    // with Deflate, as the flag cannot be.
    let package = Package::from_bytes(include_bytes!("../tests/data/lzma.zip")).unwrap();
    let contents = package.read("notes.txt").unwrap().unwrap();
    assert_eq!(contents, b"LZMA in a package ".repeat(20));

    let bytes = package.to_bytes().unwrap();
    let mut archive = ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    assert_eq!(archive.by_name("notes.txt").unwrap().compression(), CompressionMethod::Deflated);
    let reopened = Package::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.read("notes.txt").unwrap().unwrap(), contents);
    // Its time and permissions are kept (as a regular file's: Python records no file type).
    let (before, after) = (package.info("notes.txt").unwrap(), reopened.info("notes.txt").unwrap());
    assert_eq!((after.modified, after.size), (before.modified, before.size));
    assert_eq!(after.unix_mode, before.unix_mode.map(|mode| 0o100_000 | (mode & 0o777)));

    // Implode with its flags, which cannot be decompressed here, is refused.
    let mut imploded = zip_of(&[("old.txt", b"pretend this is imploded")]);
    patch(&mut imploded, "old.txt", 6, 0b110);
    let package = Package::from_bytes(&imploded).unwrap();
    assert!(
        matches!(package.to_bytes(), Err(PackageError::CannotCopy { path, .. }) if path == "old.txt")
    );

    // Without them, it is copied as it is.
    let mut imploded = zip_of(&[("old.txt", b"pretend this is imploded")]);
    patch(&mut imploded, "old.txt", 6, 0);
    let bytes = Package::from_bytes(&imploded).unwrap().to_bytes().unwrap();
    let mut archive = ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    assert_eq!(archive.by_name("old.txt").unwrap().compression(), CompressionMethod::IMPLODE);
}
