//! KiCad projects in a single file: a ZIP container, in the manner of Office and OpenDocument
//! files, so a project's files travel together and cannot be separated by accident.
//!
//! ```
//! use kanga_kicad_package::Package;
//! use kanga_kicad_project::{LoadOptions, MemoryFiles, Project};
//!
//! let files: MemoryFiles = [
//!     ("demo.kicad_pro", "{}"),
//!     (
//!         "demo.kicad_sch",
//!         r#"(kicad_sch (version 20261123) (generator "eeschema")
//!             (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!             (sheet_instances (path "/" (page "1"))))"#,
//!     ),
//! ]
//! .into_iter()
//! .collect();
//! let mut project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! project.normalize();
//!
//! let mut package = Package::new();
//! package.save_project(&project).unwrap();
//! let bytes = package.to_bytes().unwrap();
//!
//! let opened = Package::from_bytes(&bytes).unwrap();
//! assert!(opened.problems().is_empty());
//! assert_eq!(opened.project_path(), Some("demo.kicad_pro"));
//! let reloaded = opened.load_project(&LoadOptions::default()).unwrap();
//! assert_eq!(reloaded.schematics, project.schematics);
//! ```
//!
//! # The format
//!
//! A package is a ZIP archive holding the project's files at their paths relative to the
//! project directory, so any unzip tool, or KiCad's own *Unarchive Project*, turns it back into
//! an ordinary project directory. In addition:
//!
//! - The first entry is `mimetype`, stored uncompressed, holding [`MEDIA_TYPE`]. As in
//!   OpenDocument, its name and contents are at fixed offsets (30 and 38), so a package can be
//!   recognized from its first bytes.
//! - `META-INF/manifest.json` names the project file and lists every file, so a file lost from
//!   the package (say, by a tool that rewrote it) is reported rather than silently missing.
//!   Other `META-INF/` entries are reserved, and kept as they are.
//! - The project file comes next, then the other files in path order. Files that are not
//!   changed are copied as they were stored, and new ones are written with
//!   [`Package::write_time`], so writing the same project gives the same bytes.
//!
//! The ZIP format itself is read and written with the [`zip`] crate.
//!
//! Plain ZIP archives, such as KiCad's *Archive Project* writes, open too; their project file is
//! the one `.kicad_pro` nearest the top.
//!
//! Paths in a package are relative and stay inside it: entries with absolute paths or `..`
//! steps are skipped when a package is opened, and a project's references to files outside its
//! directory (such as a sheet at `../shared.kicad_sch`) are reported as missing when it loads.

#[cfg(feature = "fs")]
mod fs;
mod manifest;
mod paths;

use {
    kanga_kicad_project::{
        FileError, FileErrorKind, FileSource, FileStore, LoadError, LoadOptions, Project, SaveError,
    },
    manifest::Manifest,
    paths::{MANIFEST, MIMETYPE},
    std::{
        collections::{BTreeMap, BTreeSet, btree_map::Entry},
        error::Error,
        fmt,
        io::{Cursor, Read as _, Write as _},
        sync::Arc,
    },
    zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions},
};

#[cfg(feature = "fs")]
pub use fs::PackOptions;
pub use zip::DateTime;

/// The media type in a package's `mimetype` entry.
pub const MEDIA_TYPE: &str = "application/vnd.kanga.kicad-project+zip";

/// The file name extension for packages (KiCad/Kanga Project ZIP), without the dot.
pub const EXTENSION: &str = "kpz";

/// The Unix file type of a regular file, in a mode.
const REGULAR_FILE: u32 = 0o100_000;

/// The largest `mimetype` entry read when opening a package. Larger ones are not a package's.
const MAX_MIMETYPE_SIZE: u64 = 1024;

/// The largest manifest read when opening a package (room for some 200,000 paths), so that a
/// small, highly compressed archive cannot take much memory before its entries can be looked
/// at. A larger manifest is reported as invalid and ignored; writing one is an error.
const MAX_MANIFEST_SIZE: u64 = 16 << 20;

/// An archive a package was opened from. Cloning it shares the bytes and the directory.
type Archive = ZipArchive<Cursor<Arc<[u8]>>>;

/// What a file in a package holds.
#[derive(Clone, Debug)]
enum Contents {
    /// An entry of the archive the package was opened from, by index, copied as it is stored.
    Archived(usize),

    /// New contents, compressed when the package is written.
    New(Vec<u8>),
}

#[derive(Clone, Debug)]
struct File {
    contents: Contents,
    info: FileInfo,
}

/// What a package records about a file besides its contents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct FileInfo {
    /// When the file was last modified (a ZIP time: local, to two seconds).
    pub modified: DateTime,

    /// The size of the contents.
    pub size: u64,

    /// The Unix file type and permissions, if recorded.
    pub unix_mode: Option<u32>,
}

/// A project's files in one ZIP container.
#[derive(Clone, Debug, Default)]
pub struct Package {
    /// The archive the package was opened from, if any.
    archive: Option<Archive>,

    /// The project's files, by path.
    files: BTreeMap<String, File>,

    /// Entries under `META-INF/` other than the manifest, kept as they are: their paths and
    /// indexes in the archive.
    reserved: Vec<(String, usize)>,

    project: Option<String>,
    write_time: DateTime,
    problems: Vec<PackageProblem>,
}

/// The general-purpose flags specific to a compression method (bits 1 and 2), which Implode and
/// LZMA data cannot be decoded without.
const METHOD_FLAGS: u16 = 0b110;

/// Writes `data` as a new, deflated entry at `path`.
fn write_new(
    writer: &mut ZipWriter<Cursor<Vec<u8>>>,
    path: &str,
    data: &[u8],
    info: FileInfo,
) -> Result<(), PackageError> {
    let mut options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(info.modified)
        .large_file(data.len() as u64 >= u64::from(u32::MAX));

    if let Some(mode) = info.unix_mode {
        options = options.unix_permissions(mode);
    }

    writer.start_file(path, options).map_err(zip_error)?;
    writer.write_all(data).map_err(zip_error)
}

fn zip_error(error: impl fmt::Display) -> PackageError {
    PackageError::Zip(error.to_string())
}

/// Decompresses entry `index` of `archive`, refusing more than `limit` bytes whatever its header
/// says.
fn read_entry(archive: &Archive, index: usize, limit: u64) -> Result<Vec<u8>, String> {
    let mut archive = archive.clone();
    let file = archive.by_index(index).map_err(|e| e.to_string())?;

    if file.size() > limit {
        return Err(format!("larger than {limit} bytes"));
    }

    let mut data = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut data).map_err(|e| e.to_string())?;

    if data.len() as u64 > limit {
        return Err(format!("larger than {limit} bytes"));
    }

    Ok(data)
}

impl Package {
    /// An empty package.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a package, or a plain ZIP archive of a project.
    ///
    /// Entries are not decompressed until they are read. What is wrong with the package but
    /// does not stop it opening (a file missing from the manifest, an unsafe path) is in
    /// [`problems`](Self::problems).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PackageError> {
        let archive: Archive = ZipArchive::new(Cursor::new(Arc::from(bytes))).map_err(zip_error)?;
        let mut package = Self::new();
        let mut manifest = None;

        // The archive keeps one entry of each name; the others cannot be reached.
        if archive.has_duplicate_names() {
            package.problems.push(PackageProblem::DuplicateNames);
        }

        let (mut seen_mimetype, mut seen_manifest) = (false, false);

        for index in 0..archive.len() {
            let (name, is_dir, info) = {
                let mut archive = archive.clone();
                let entry = archive.by_index_raw(index).map_err(zip_error)?;
                let name = entry
                    .name()
                    .map(|name| name.into_owned())
                    .map_err(|_| String::from_utf8_lossy(entry.name_raw()).into_owned());
                let info = FileInfo {
                    modified: entry.last_modified().unwrap_or_default(),
                    size: entry.size(),
                    unix_mode: entry.unix_mode(),
                };
                (name, entry.is_dir(), info)
            };

            if is_dir {
                continue;
            }

            // Every name is made safe first, the package's own included, so that an alias such
            // as `./META-INF/manifest.json` is recognized and `META-INF/../../x` is refused.
            let Some(path) = name.as_deref().ok().and_then(paths::normalize) else {
                package.problems.push(PackageProblem::UnsafePath(name.unwrap_or_else(|n| n)));
                continue;
            };

            if path == MIMETYPE {
                if std::mem::replace(&mut seen_mimetype, true) {
                    package.problems.push(PackageProblem::DuplicateFile(path));
                    continue;
                }

                if info.size > MAX_MIMETYPE_SIZE {
                    return Err(PackageError::WrongMediaType(format!("<{} bytes>", info.size)));
                }

                let data = read_entry(&archive, index, MAX_MIMETYPE_SIZE)
                    .map_err(|error| PackageError::Corrupt { path, error })?;
                let media_type = String::from_utf8_lossy(&data).trim().to_owned();

                if media_type != MEDIA_TYPE {
                    return Err(PackageError::WrongMediaType(media_type));
                }

                // Writing the package again dates its own entries as they were.
                package.write_time = info.modified;
            } else if path == MANIFEST {
                if std::mem::replace(&mut seen_manifest, true) {
                    package.problems.push(PackageProblem::DuplicateFile(path));
                    continue;
                }

                let parsed = read_entry(&archive, index, MAX_MANIFEST_SIZE)
                    .and_then(|data| String::from_utf8(data).map_err(|e| e.to_string()))
                    .and_then(|text| Manifest::parse(&text));

                match parsed {
                    Ok(parsed) if parsed.format > manifest::FORMAT => {
                        return Err(PackageError::UnsupportedFormat(parsed.format));
                    }
                    Ok(parsed) => manifest = Some(parsed),
                    Err(e) => package.problems.push(PackageProblem::InvalidManifest(e)),
                }
            } else if paths::is_reserved(&path) {
                if package.reserved.iter().any(|(reserved, _)| *reserved == path) {
                    package.problems.push(PackageProblem::DuplicateFile(path));
                } else {
                    package.reserved.push((path, index));
                }
            } else {
                match package.files.entry(path) {
                    Entry::Occupied(entry) => {
                        package.problems.push(PackageProblem::DuplicateFile(entry.key().clone()));
                    }
                    Entry::Vacant(entry) => {
                        entry.insert(File { contents: Contents::Archived(index), info });
                    }
                }
            }
        }

        package.archive = Some(archive);

        if let Some(manifest) = &manifest {
            // Listed paths are made safe as entry names are, so that an alias such as
            // `./demo.kicad_pro` matches the entry it names; unsafe ones are kept as written, and
            // so are reported as missing.
            let mut listed: Vec<String> = Vec::new();
            let mut seen = BTreeSet::new();

            for file in &manifest.files {
                let path = paths::normalize(file).unwrap_or_else(|| file.clone());

                if seen.insert(path.clone()) {
                    listed.push(path);
                }
            }

            for file in &listed {
                if !package.files.contains_key(file) {
                    package.problems.push(PackageProblem::MissingFile(file.clone()));
                }
            }

            for file in package.files.keys() {
                if !seen.contains(file) {
                    package.problems.push(PackageProblem::UnlistedFile(file.clone()));
                }
            }
        } else if seen_mimetype && !seen_manifest {
            // A package (as its `mimetype` says) always has a manifest; without it, lost files
            // cannot be detected.
            package.problems.push(PackageProblem::InvalidManifest("there is none".to_owned()));
        }

        package.project = match manifest.and_then(|m| m.project).and_then(|p| paths::normalize(&p))
        {
            Some(project) => Some(project),
            None => package.find_project(),
        };

        Ok(package)
    }

    /// The only project file among the shallowest ones, if there is exactly one. The extension
    /// is matched ignoring case, as packing a directory does.
    fn find_project(&mut self) -> Option<String> {
        let is_project = |path: &&String| {
            path.rsplit_once('.').is_some_and(|(stem, extension)| {
                !stem.ends_with('/')
                    && !stem.is_empty()
                    && extension.eq_ignore_ascii_case("kicad_pro")
            })
        };
        let projects: Vec<&String> = self.files.keys().filter(is_project).collect();
        let depth = |path: &str| path.matches('/').count();
        let shallowest = projects.iter().map(|path| depth(path)).min()?;
        let candidates: Vec<String> =
            projects.into_iter().filter(|path| depth(path) == shallowest).cloned().collect();

        match &candidates[..] {
            [project] => Some(project.clone()),
            [] => None,
            _ => {
                self.problems.push(PackageProblem::AmbiguousProject(candidates));
                None
            }
        }
    }

    /// The package's bytes: `mimetype`, the manifest, any other `META-INF/` entries, the
    /// project file, and the other files in path order.
    ///
    /// Files from the archive the package was opened from are copied without being
    /// decompressed, except Implode and LZMA entries whose decoding depends on flags that cannot
    /// be copied: those are decompressed and written with Deflate.
    pub fn to_bytes(&self) -> Result<Vec<u8>, PackageError> {
        let manifest = Manifest {
            format: manifest::FORMAT,
            project: self.project.clone(),
            files: self.ordered_files().map(|(path, _)| path.clone()).collect(),
        };

        // A manifest larger than opening reads would be ignored when the package is opened.
        let manifest = manifest.to_json();

        if manifest.len() as u64 > MAX_MANIFEST_SIZE {
            return Err(PackageError::ManifestTooLarge(manifest.len() as u64));
        }

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().last_modified_time(self.write_time);

        writer
            .start_file(MIMETYPE, options.compression_method(CompressionMethod::Stored))
            .map_err(zip_error)?;
        writer.write_all(MEDIA_TYPE.as_bytes()).map_err(zip_error)?;
        writer
            .start_file(MANIFEST, options.compression_method(CompressionMethod::Deflated))
            .map_err(zip_error)?;
        writer.write_all(manifest.as_bytes()).map_err(zip_error)?;

        for (path, index) in &self.reserved {
            self.copy_entry(&mut writer, *index, path)?;
        }

        for (path, file) in self.ordered_files() {
            match &file.contents {
                Contents::Archived(index) => self.copy_entry(&mut writer, *index, path)?,
                Contents::New(data) => write_new(&mut writer, path, data, file.info)?,
            }
        }

        Ok(writer.finish().map_err(zip_error)?.into_inner())
    }

    /// Copies entry `index` of the archive the package was opened from, as it is stored, under
    /// `path` (renaming it only if its name was not already that).
    ///
    /// The writer does not keep general-purpose flags specific to a compression method. Implode
    /// and LZMA data cannot be decoded without theirs, so such an entry is decompressed and
    /// written again with Deflate; if it cannot be decompressed, that is an error.
    fn copy_entry(
        &self,
        writer: &mut ZipWriter<Cursor<Vec<u8>>>,
        index: usize,
        path: &str,
    ) -> Result<(), PackageError> {
        let Some(archive) = &self.archive else {
            return Err(PackageError::Zip("the package's archive is missing".to_owned()));
        };

        let mut source = archive.clone();
        let entry = source.by_index_raw(index).map_err(zip_error)?;
        let method = entry.compression();
        let needs_flags = method == CompressionMethod::IMPLODE || method == CompressionMethod::LZMA;

        if needs_flags && entry.flags().as_u16() & METHOD_FLAGS != 0 {
            let info = FileInfo {
                modified: entry.last_modified().unwrap_or_default(),
                size: entry.size(),
                unix_mode: entry.unix_mode(),
            };
            drop(entry);

            let data = read_entry(archive, index, info.size).map_err(|error| {
                PackageError::CannotCopy {
                    path: path.to_owned(),
                    reason: format!(
                        "{method:?} compression needs flags that cannot be written, and the data \
                         cannot be decompressed ({error})"
                    ),
                }
            })?;

            return write_new(writer, path, &data, info);
        }

        if entry.name().is_ok_and(|name| name == path) {
            writer.raw_copy_file(entry)
        } else {
            writer.raw_copy_file_rename(entry, path)
        }
        .map_err(zip_error)
    }

    /// The files, with the project file first.
    fn ordered_files(&self) -> impl Iterator<Item = (&String, &File)> {
        let project = self.project.as_ref().and_then(|path| self.files.get_key_value(path));
        let others = self.files.iter().filter(|(path, _)| Some(*path) != self.project.as_ref());
        project.into_iter().chain(others)
    }

    /// The project file's path, if the package has one.
    pub fn project_path(&self) -> Option<&str> {
        self.project.as_deref()
    }

    /// Sets which file is the project file.
    pub fn set_project_path(&mut self, path: &str) -> Result<(), PackageError> {
        self.project = Some(Self::file_path(path)?);
        Ok(())
    }

    /// What was wrong with the package when it was opened or packed.
    pub fn problems(&self) -> &[PackageProblem] {
        &self.problems
    }

    /// The paths of the project's files, in order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// A file's modification time, size, and Unix mode.
    pub fn info(&self, path: &str) -> Option<FileInfo> {
        Some(self.files.get(&paths::normalize(path)?)?.info)
    }

    /// Whether the package has a file at `path`.
    pub fn contains(&self, path: &str) -> bool {
        self.info(path).is_some()
    }

    /// The contents of the file at `path`, or `None` if there is none.
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, PackageError> {
        let Some(path) = paths::normalize(path) else { return Ok(None) };
        let Some(file) = self.files.get(&path) else { return Ok(None) };
        self.contents(&path, file).map(Some)
    }

    /// The contents of `file`, at `path`.
    fn contents(&self, path: &str, file: &File) -> Result<Vec<u8>, PackageError> {
        let corrupt = |error: String| PackageError::Corrupt { path: path.to_owned(), error };

        match &file.contents {
            Contents::New(data) => Ok(data.clone()),
            Contents::Archived(index) => {
                let archive = self.archive.as_ref().ok_or_else(|| corrupt("not found".into()))?;
                read_entry(archive, *index, file.info.size).map_err(corrupt)
            }
        }
    }

    /// Writes `data` as the file at `path`, modified at [`write_time`](Self::write_time). A file
    /// being replaced keeps its permissions.
    pub fn write(&mut self, path: &str, data: &[u8]) -> Result<(), PackageError> {
        let path = Self::file_path(path)?;
        let unix_mode = self.files.get(&path).and_then(|file| file.info.unix_mode);
        self.write_file(&path, data, self.write_time, unix_mode)
    }

    /// Writes `data` as the file at `path`, with a modification time and Unix permissions. It
    /// is a regular file: only the permission bits of `unix_mode` are kept (not a file type, nor
    /// set-ID and sticky bits).
    pub fn write_file(
        &mut self,
        path: &str,
        data: &[u8],
        modified: DateTime,
        unix_mode: Option<u32>,
    ) -> Result<(), PackageError> {
        let path = Self::file_path(path)?;
        let info = FileInfo {
            modified,
            size: data.len() as u64,
            unix_mode: unix_mode.map(|mode| REGULAR_FILE | (mode & 0o777)),
        };
        self.files.insert(path, File { contents: Contents::New(data.to_vec()), info });
        Ok(())
    }

    /// Removes the file at `path`, returning whether there was one.
    pub fn remove(&mut self, path: &str) -> bool {
        paths::normalize(path).is_some_and(|path| self.files.remove(&path).is_some())
    }

    /// The modification time given to files written to the package; [`DateTime::default`]
    /// (the start of 1980) unless set. (A library cannot read the clock everywhere it runs, so
    /// set this to the current time where one is wanted.)
    pub fn write_time(&self) -> DateTime {
        self.write_time
    }

    /// Sets the modification time given to files written to the package.
    pub fn set_write_time(&mut self, time: DateTime) {
        self.write_time = time;
    }

    /// Loads the package's project.
    pub fn load_project(&self, options: &LoadOptions) -> Result<Project, PackageError> {
        let project = self.project.as_deref().ok_or(PackageError::NoProject)?;
        Project::load(self, project, options).map_err(PackageError::Load)
    }

    /// Writes a project's files into the package (other files are kept) and makes its project
    /// file the package's.
    pub fn save_project(&mut self, project: &Project) -> Result<(), PackageError> {
        let path = Self::file_path(&project.file_path)?;
        project.save(self).map_err(PackageError::Save)?;
        self.project = Some(path);
        Ok(())
    }

    /// A path for a project file: safe, and not one of the package's own.
    fn file_path(path: &str) -> Result<String, PackageError> {
        match paths::normalize(path) {
            Some(path) if paths::is_reserved(&path) => Err(PackageError::Reserved(path)),
            Some(path) => Ok(path),
            None => Err(PackageError::InvalidPath(path.to_owned())),
        }
    }
}

/// Files outside the package (paths with `..` steps, or absolute) do not exist.
impl FileSource for Package {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        Package::read(self, path).map_err(|e| file_error(path, &e))
    }
}

impl FileStore for Package {
    fn write(&mut self, path: &str, contents: &[u8]) -> Result<(), FileError> {
        Package::write(self, path, contents).map_err(|e| file_error(path, &e))
    }

    fn remove(&mut self, path: &str) -> Result<bool, FileError> {
        Ok(Package::remove(self, path))
    }
}

fn file_error(path: &str, error: &PackageError) -> FileError {
    let kind = match error {
        PackageError::InvalidPath(_) | PackageError::Reserved(_) => FileErrorKind::InvalidPath,
        _ => FileErrorKind::Other,
    };

    // A file error names its file already.
    let message = match error {
        PackageError::Corrupt { error, .. } => error.clone(),
        error => error.to_string(),
    };

    FileError::new(path, kind, message)
}

/// Something wrong with a package that did not stop it opening.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PackageProblem {
    /// The manifest lists a file the package does not have.
    MissingFile(String),

    /// The package has a file the manifest does not list (it was probably added by another
    /// tool). It is kept.
    UnlistedFile(String),

    /// An entry's path is absolute or leads outside the package, so it was skipped.
    UnsafePath(String),

    /// Several entries have this path; the first was used.
    DuplicateFile(String),

    /// Several entries have exactly the same name; only one of each can be read.
    DuplicateNames,

    /// The manifest could not be read, so it was ignored.
    InvalidManifest(String),

    /// No project file was named, and these are equally likely.
    AmbiguousProject(Vec<String>),

    /// When packing a directory: the project uses a file outside it, which a package cannot
    /// hold.
    OutsideProject(String),

    /// When packing a directory: the project uses a file in the directory that was not packed,
    /// because it is reached through a symbolic link (which packing does not follow) or is not one
    /// of the files packed.
    NotPacked(String),

    /// When packing a directory: a file's path is one the package reserves for itself
    /// (`mimetype`, or under `META-INF/`, as left by extracting a package with another tool), so
    /// it was skipped.
    ReservedPath(String),
}

impl fmt::Display for PackageProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFile(path) => write!(f, "{path} is listed in the manifest but missing"),
            Self::UnlistedFile(path) => write!(f, "{path} is not listed in the manifest"),
            Self::UnsafePath(path) => write!(f, "{path} is outside the package; skipped"),
            Self::DuplicateFile(path) => {
                write!(f, "{path} appears more than once; the first was used")
            }
            Self::DuplicateNames => {
                f.write_str("several entries have the same name; only one of each was used")
            }
            Self::InvalidManifest(e) => write!(f, "the manifest cannot be read ({e}); ignored"),
            Self::AmbiguousProject(paths) => {
                write!(f, "several project files: {}", paths.join(", "))
            }
            Self::NotPacked(path) => write!(f, "{path} is used by the project but was not packed"),
            Self::ReservedPath(path) => {
                write!(f, "{path} is reserved for the package itself; skipped")
            }
            Self::OutsideProject(path) => {
                write!(f, "{path} is outside the project directory, so it is not packed")
            }
        }
    }
}

/// An error opening, reading, or writing a package.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PackageError {
    /// The bytes are not a readable ZIP archive, or the archive could not be written.
    Zip(String),

    /// The archive's `mimetype` is for something other than a package.
    WrongMediaType(String),

    /// The package was written in a newer format than this crate reads.
    UnsupportedFormat(i64),

    /// A file's data is damaged.
    Corrupt {
        /// The file.
        path: String,

        /// Why.
        error: String,
    },

    /// A path is absolute or leads outside the package.
    InvalidPath(String),

    /// A path is one of the package's own (`mimetype`, or under `META-INF/`).
    Reserved(String),

    /// The package has no project file.
    NoProject,

    /// A file from the archive the package was opened from cannot be written so that it reads
    /// back the same.
    CannotCopy {
        /// The file.
        path: String,

        /// Why.
        reason: String,
    },

    /// The package lists too many files, or paths too long, for its manifest to be read when it
    /// is opened: the manifest would be this many bytes.
    ManifestTooLarge(u64),

    /// The project could not be loaded.
    Load(LoadError),

    /// The project could not be saved.
    Save(SaveError),

    /// A file system error, packing or extracting a directory.
    Io(String),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zip(e) => write!(f, "{e}"),
            Self::WrongMediaType(media_type) => {
                write!(f, "not a KiCad project package (media type {media_type:?})")
            }
            Self::UnsupportedFormat(format) => {
                write!(f, "package format {format} is newer than this reader")
            }
            Self::Corrupt { path, error } => write!(f, "{path}: {error}"),
            Self::InvalidPath(path) => write!(f, "{path:?} is not a path inside the package"),
            Self::Reserved(path) => write!(f, "{path} is reserved for the package itself"),
            Self::NoProject => f.write_str("the package has no project file"),
            Self::CannotCopy { path, reason } => write!(f, "{path} cannot be copied: {reason}"),
            Self::ManifestTooLarge(size) => write!(
                f,
                "the package's manifest would be {size} bytes, more than the {MAX_MANIFEST_SIZE} \
                 that can be read"
            ),
            Self::Load(e) => write!(f, "{e}"),
            Self::Save(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl Error for PackageError {}

#[cfg(test)]
mod tests;
