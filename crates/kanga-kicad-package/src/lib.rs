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
        FileError, FileSource, FileStore, LoadError, LoadOptions, Project, SaveError,
    },
    kanga_zip::{ZipArchive, ZipEntry, ZipError, ZipTime},
    manifest::Manifest,
    paths::{MANIFEST, MIMETYPE},
    std::{
        collections::{BTreeMap, BTreeSet},
        error::Error,
        fmt,
    },
};

#[cfg(feature = "fs")]
pub use fs::PackOptions;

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

/// A project's files in one ZIP container.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Package {
    /// The project's files, by path.
    files: BTreeMap<String, ZipEntry>,

    /// Entries under `META-INF/` other than the manifest, kept as they are.
    reserved: Vec<ZipEntry>,

    project: Option<String>,
    write_time: ZipTime,
    problems: Vec<PackageProblem>,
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
        let archive = ZipArchive::read(bytes).map_err(PackageError::Zip)?;
        let mut package = Self::new();
        let mut manifest = None;

        let (mut seen_mimetype, mut seen_manifest) = (false, false);

        for entry in archive.into_entries() {
            if entry.is_dir() {
                continue;
            }

            // Every name is made safe first, the package's own included, so that an alias such
            // as `./META-INF/manifest.json` is recognized and `META-INF/../../x` is refused.
            let name = entry.name().to_owned();
            let Some(path) = paths::normalize(&name) else {
                package.problems.push(PackageProblem::UnsafePath(name));
                continue;
            };

            if path == MIMETYPE {
                if std::mem::replace(&mut seen_mimetype, true) {
                    package.problems.push(PackageProblem::DuplicateFile(path));
                    continue;
                }

                if entry.size() > MAX_MIMETYPE_SIZE {
                    return Err(PackageError::WrongMediaType(format!("<{} bytes>", entry.size())));
                }

                let data = entry.data().map_err(|error| PackageError::Corrupt { path, error })?;
                let media_type = String::from_utf8_lossy(&data).trim().to_owned();

                if media_type != MEDIA_TYPE {
                    return Err(PackageError::WrongMediaType(media_type));
                }

                // Writing the package again dates its own entries as they were.
                package.write_time = entry.modified();
            } else if path == MANIFEST {
                if std::mem::replace(&mut seen_manifest, true) {
                    package.problems.push(PackageProblem::DuplicateFile(path));
                    continue;
                }

                let parsed = Some(entry.size())
                    .filter(|&size| size <= MAX_MANIFEST_SIZE)
                    .ok_or_else(|| format!("larger than {MAX_MANIFEST_SIZE} bytes"))
                    .and_then(|_| entry.data().map_err(|e| e.to_string()))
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
                package.reserved.push(entry.with_name(path));
            } else if package.files.contains_key(&path) {
                package.problems.push(PackageProblem::DuplicateFile(path));
            } else {
                package.files.insert(path.clone(), entry.with_name(path));
            }
        }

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
    pub fn to_bytes(&self) -> Result<Vec<u8>, PackageError> {
        let manifest = Manifest {
            format: manifest::FORMAT,
            project: self.project.clone(),
            files: self.ordered_files().map(|entry| entry.name().to_owned()).collect(),
        };

        // A manifest larger than opening reads would be ignored when the package is opened.
        let manifest = manifest.to_json();

        if manifest.len() as u64 > MAX_MANIFEST_SIZE {
            return Err(PackageError::ManifestTooLarge(manifest.len() as u64));
        }

        let mut archive = ZipArchive::new();
        archive
            .push(ZipEntry::stored(MIMETYPE, MEDIA_TYPE.as_bytes()).with_modified(self.write_time));
        archive.push(ZipEntry::new(MANIFEST, manifest.as_bytes()).with_modified(self.write_time));
        self.reserved.iter().cloned().for_each(|entry| archive.push(entry));
        self.ordered_files().cloned().for_each(|entry| archive.push(entry));

        archive.to_bytes().map_err(PackageError::Zip)
    }

    /// The files, with the project file first.
    fn ordered_files(&self) -> impl Iterator<Item = &ZipEntry> {
        let project = self.project.as_ref().and_then(|path| self.files.get(path));
        let others = self
            .files
            .iter()
            .filter(|(path, _)| Some(*path) != self.project.as_ref())
            .map(|(_, e)| e);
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

    /// The entry for a file, with its modification time and sizes.
    pub fn entry(&self, path: &str) -> Option<&ZipEntry> {
        self.files.get(&paths::normalize(path)?)
    }

    /// Whether the package has a file at `path`.
    pub fn contains(&self, path: &str) -> bool {
        self.entry(path).is_some()
    }

    /// The contents of the file at `path`, or `None` if there is none.
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, PackageError> {
        let Some(entry) = self.entry(path) else { return Ok(None) };
        entry
            .data()
            .map(Some)
            .map_err(|error| PackageError::Corrupt { path: entry.name().to_owned(), error })
    }

    /// Writes `data` as the file at `path`, modified at [`write_time`](Self::write_time).
    pub fn write(&mut self, path: &str, data: &[u8]) -> Result<(), PackageError> {
        let path = Self::file_path(path)?;

        // Keep the file's permissions if it is being replaced, but not its type (a symbolic
        // link's data is its target) or set-ID and sticky bits: the new entry is a regular file.
        let mut entry = ZipEntry::new(path.clone(), data).with_modified(self.write_time);

        if let Some(mode) = self.files.get(&path).and_then(ZipEntry::unix_mode) {
            entry = entry.with_unix_mode(REGULAR_FILE | (mode & 0o777));
        }

        self.files.insert(path, entry);
        Ok(())
    }

    /// Adds an entry as it is (keeping its time, permissions, and compressed data), under its
    /// name made safe. A directory entry is ignored.
    pub fn insert_entry(&mut self, entry: ZipEntry) -> Result<(), PackageError> {
        // A package holds files; directories follow from their paths.
        if entry.is_dir() {
            return Ok(());
        }

        let path = Self::file_path(entry.name())?;
        self.files.insert(path.clone(), entry.with_name(path));
        Ok(())
    }

    /// Removes the file at `path`, returning whether there was one.
    pub fn remove(&mut self, path: &str) -> bool {
        paths::normalize(path).is_some_and(|path| self.files.remove(&path).is_some())
    }

    /// The modification time given to files written to the package; [`ZipTime::MIN`] unless
    /// set. (A library cannot read the clock everywhere it runs, so set this to the current
    /// time where one is wanted.)
    pub fn write_time(&self) -> ZipTime {
        self.write_time
    }

    /// Sets the modification time given to files written to the package.
    pub fn set_write_time(&mut self, time: ZipTime) {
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
    fn read(&self, path: &str) -> Result<Option<String>, FileError> {
        let Some(data) = Package::read(self, path).map_err(|e| FileError(e.to_string()))? else {
            return Ok(None);
        };
        String::from_utf8(data).map(Some).map_err(|_| FileError(format!("{path}: not UTF-8 text")))
    }
}

impl FileStore for Package {
    fn write(&mut self, path: &str, contents: &str) -> Result<(), FileError> {
        Package::write(self, path, contents.as_bytes()).map_err(|e| FileError(e.to_string()))
    }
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
    /// The bytes are not a readable ZIP archive.
    Zip(ZipError),

    /// The archive's `mimetype` is for something other than a package.
    WrongMediaType(String),

    /// The package was written in a newer format than this crate reads.
    UnsupportedFormat(i64),

    /// A file's data is damaged.
    Corrupt {
        /// The file.
        path: String,

        /// Why.
        error: ZipError,
    },

    /// A path is absolute or leads outside the package.
    InvalidPath(String),

    /// A path is one of the package's own (`mimetype`, or under `META-INF/`).
    Reserved(String),

    /// The package has no project file.
    NoProject,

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
