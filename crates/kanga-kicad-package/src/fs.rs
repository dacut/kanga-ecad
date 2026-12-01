//! Packing project directories, and extracting packages into them.

use {
    crate::{DateTime, Package, PackageError, PackageProblem, paths},
    kanga_kicad_project::{DirectoryFiles, LoadOptions, Problem, Project},
    std::{
        fs,
        io::{self, Write as _},
        path::{Path, PathBuf},
        time::{Duration, UNIX_EPOCH},
    },
    time::{OffsetDateTime, PrimitiveDateTime},
};

/// A file found when packing: its path in the package, contents, modification time, and Unix
/// mode.
type Found = (String, Vec<u8>, DateTime, Option<u32>);

/// The extensions of the files KiCad's *Archive Project* includes
/// (`PROJECT_ARCHIVER::Archive`).
const PROJECT_EXTENSIONS: &[&str] = &[
    "kicad_pro",
    "kicad_prl",
    "kicad_sch",
    "kicad_sym",
    "kicad_pcb",
    "kicad_mod",
    "kicad_dru",
    "kicad_wks",
    "kicad_jobset",
    "json",
    "wbk",
];

/// Files without extensions it includes.
const PROJECT_FILES: &[&str] = &["fp-lib-table", "sym-lib-table", "design-block-lib-table"];

/// The extensions it includes when asked for extra files: legacy formats, 3D models, simulation
/// models, and fabrication outputs.
const EXTRA_EXTENSIONS: &[&str] = &[
    "pro", "sch", "lib", "dcm", "cmp", "brd", "mod", "stp", "step", "wrl", "gbrjob", "pos", "drl",
    "nc", "xnc", "d356", "rpt", "net", "py", "pdf", "txt", "cir", "sub", "model", "ibs", "pkg",
    "cad", "hyp",
];

/// How to pack a directory.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct PackOptions {
    /// Also pack legacy files, 3D models, simulation models, and fabrication outputs (KiCad's
    /// "include extra files"). Otherwise only the project's KiCad files are packed.
    pub include_extra_files: bool,

    /// The project file, relative to the directory, if the directory has more than one.
    pub project: Option<String>,
}

impl PackOptions {
    /// Returns these options with extra files included or not.
    pub fn include_extra_files(mut self, include: bool) -> Self {
        self.include_extra_files = include;
        self
    }

    /// Returns these options with the project file named.
    pub fn project(mut self, project: impl Into<String>) -> Self {
        self.project = Some(project.into());
        self
    }
}

fn io_error(path: &Path) -> impl Fn(io::Error) -> PackageError + '_ {
    move |e| PackageError::Io(format!("{}: {e}", path.display()))
}

/// Whether KiCad's *Archive Project* would include a file (extensions compared ignoring case;
/// Gerber files only with the extras).
fn is_project_file(name: &str, extras: bool) -> bool {
    let Some((_, extension)) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) else {
        return PROJECT_FILES.contains(&name.to_lowercase().as_str());
    };

    let extension = extension.to_lowercase();

    PROJECT_EXTENSIONS.contains(&extension.as_str())
        || (extras && (EXTRA_EXTENSIONS.contains(&extension.as_str()) || is_gerber(&extension)))
}

/// KiCad's Gerber extensions: `gbr`, `gko`, `pho`, `g[tb][alops]`, `g[m]<digits>`, and
/// `gp[tb]`.
fn is_gerber(extension: &str) -> bool {
    let rest = |prefix: &str| extension.strip_prefix(prefix).unwrap_or("");
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());

    matches!(extension, "gbr" | "gko" | "pho" | "gpt" | "gpb")
        || (extension.len() == 3
            && extension.starts_with('g')
            && matches!(extension.as_bytes()[1], b't' | b'b')
            && matches!(extension.as_bytes()[2], b'a' | b'l' | b'o' | b'p' | b's'))
        || digits(rest("gm"))
        || digits(rest("g"))
}

/// A file's modification time as a ZIP time, in UTC; the start of 1980 if it has none or it is
/// outside the years a ZIP time holds.
fn modified_time(metadata: &fs::Metadata) -> DateTime {
    let seconds = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    seconds
        .and_then(|d| OffsetDateTime::from_unix_timestamp(i64::try_from(d.as_secs()).ok()?).ok())
        .and_then(|time| DateTime::try_from(PrimitiveDateTime::new(time.date(), time.time())).ok())
        .unwrap_or_default()
}

/// A ZIP time, taken as UTC, as seconds since 1970.
fn unix_seconds(time: DateTime) -> u64 {
    PrimitiveDateTime::try_from(time)
        .ok()
        .and_then(|time| u64::try_from(time.assume_utc().unix_timestamp()).ok())
        .unwrap_or(0)
}

#[cfg(unix)]
fn unix_mode(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    Some(metadata.permissions().mode())
}

#[cfg(not(unix))]
fn unix_mode(_: &fs::Metadata) -> Option<u32> {
    None
}

impl Package {
    /// Packs the project in directory `dir`: its project file and the files KiCad's *Archive
    /// Project* would include, from it and its subdirectories, skipping hidden files and
    /// directories. Files keep their modification times (as UTC) and Unix permissions.
    ///
    /// The project is loaded to find the files it uses outside the directory (which a package
    /// cannot hold); they are listed in [`problems`](Self::problems).
    pub fn from_directory(
        dir: impl AsRef<Path>,
        options: &PackOptions,
    ) -> Result<Self, PackageError> {
        let dir = dir.as_ref();
        let mut package = Self::new();
        let mut found = Vec::new();
        collect(dir, "", options.include_extra_files, &mut found)?;

        // Through `write_file`, so paths are checked as for any other file; the package's own
        // (as left by extracting a package with another tool) are skipped.
        for (path, data, modified, unix_mode) in found {
            // Names that differ on disk can be the same in a package (`a/b` and, on Unix, a file
            // named `a\\b`); the first is kept.
            if paths::normalize(&path).is_some_and(|normal| package.files.contains_key(&normal)) {
                package.problems.push(PackageProblem::DuplicateFile(path));
                continue;
            }

            match package.write_file(&path, &data, modified, unix_mode) {
                Ok(()) => {}
                Err(PackageError::Reserved(_)) => {
                    package.problems.push(PackageProblem::ReservedPath(path))
                }
                Err(PackageError::InvalidPath(_)) => {
                    package.problems.push(PackageProblem::UnsafePath(path))
                }
                Err(e) => return Err(e),
            }
        }

        package.project = match &options.project {
            Some(project) => Some(Self::file_path(project)?),
            None => package.find_project(),
        };

        if let Some(project) = &package.project {
            let loaded = Project::load(
                &DirectoryFiles::new(dir),
                project,
                &LoadOptions::default().lenient(true),
            )
            .map_err(PackageError::Load)?;

            // Schematics it read, and ones it found but could not read.
            let unread = loaded.problems.iter().filter_map(|problem| match problem {
                Problem::Invalid { file, .. } | Problem::Unreadable { file, .. } => Some(file),
                _ => None,
            });

            for file in loaded.schematics.keys().chain(unread) {
                match paths::normalize(file) {
                    None => package.problems.push(PackageProblem::OutsideProject(file.clone())),
                    Some(path) if !package.files.contains_key(&path) => {
                        package.problems.push(PackageProblem::NotPacked(path));
                    }
                    Some(_) => {}
                }
            }
        }

        Ok(package)
    }

    /// Writes the project's files into directory `dir` (creating it and subdirectories as
    /// needed), with their modification times and Unix permissions. The package's own
    /// `mimetype` and manifest are not written, so the result is an ordinary KiCad project.
    ///
    /// Symbolic links inside the destination are never followed: `dir` being one, or a link
    /// where a subdirectory or a file would go, is an error, and an existing file is replaced
    /// rather than written through. (This is checked as each file is written; another process
    /// changing `dir` at the same time could still get around it.) Links among `dir`'s own
    /// ancestors are the caller's choice of destination, and are followed as in any path (on
    /// macOS, `/tmp` and `/var` are such links).
    pub fn extract_to(&self, dir: impl AsRef<Path>) -> Result<(), PackageError> {
        // Without any trailing separator, which would make the check below follow a link.
        let dir: PathBuf = dir.as_ref().components().collect();

        // Nor is the destination itself followed, if it is a link.
        if fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(not_followed(&dir));
        }

        fs::create_dir_all(&dir).map_err(io_error(&dir))?;

        for (path, file) in &self.files {
            let data = self.contents(path, file)?;

            let (parents, name) = path.rsplit_once('/').unwrap_or(("", path));
            let mut target = dir.clone();

            for step in parents.split('/').filter(|s| !s.is_empty()) {
                target.push(step);
                make_directory(&target)?;
            }

            target.push(name);
            remove_existing_file(&target)?;

            // `create_new` fails rather than follow a link, should one appear here meanwhile.
            let mut output = fs::File::options()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(io_error(&target))?;
            output.write_all(&data).map_err(io_error(&target))?;

            let modified = UNIX_EPOCH + Duration::from_secs(unix_seconds(file.info.modified));
            output.set_modified(modified).map_err(io_error(&target))?;
            set_mode(&output, &target, file.info.unix_mode)?;
        }

        Ok(())
    }
}

fn not_followed(path: &Path) -> PackageError {
    PackageError::Io(format!("{}: a symbolic link, which is not followed", path.display()))
}

/// Makes the directory at `path` unless there is one, refusing a link.
fn make_directory(path: &PathBuf) -> Result<(), PackageError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(not_followed(path)),
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(PackageError::Io(format!("{}: not a directory", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path).map_err(io_error(path))
        }
        Err(e) => Err(io_error(path)(e)),
    }
}

/// Removes a file at `path` so that it can be created anew, refusing a link or a directory.
fn remove_existing_file(path: &PathBuf) -> Result<(), PackageError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(not_followed(path)),
        Ok(metadata) if metadata.is_dir() => {
            Err(PackageError::Io(format!("{}: a directory, not a file", path.display())))
        }
        Ok(_) => fs::remove_file(path).map_err(io_error(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(path)(e)),
    }
}

#[cfg(unix)]
fn set_mode(file: &fs::File, path: &Path, mode: Option<u32>) -> Result<(), PackageError> {
    use std::os::unix::fs::PermissionsExt as _;

    match mode {
        // Only permission bits, and never more than the owner could already do.
        Some(mode) => {
            file.set_permissions(fs::Permissions::from_mode(mode & 0o755)).map_err(io_error(path))
        }
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn set_mode(_: &fs::File, _: &Path, _: Option<u32>) -> Result<(), PackageError> {
    Ok(())
}

/// Adds the project files in `dir` (at `prefix` in the package) and its subdirectories to
/// `out`, in path order. Symbolic links to directories are not followed.
fn collect(
    dir: &Path,
    prefix: &str,
    extras: bool,
    out: &mut Vec<Found>,
) -> Result<(), PackageError> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(io_error(dir))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(io_error(dir))?;
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };

        if name.starts_with('.') {
            continue;
        }

        let package_path =
            if prefix.is_empty() { name.to_owned() } else { format!("{prefix}/{name}") };
        let link = fs::symlink_metadata(&path).map_err(io_error(&path))?;

        if link.is_dir() {
            collect(&path, &package_path, extras, out)?;
        } else if is_project_file(name, extras) {
            let metadata = fs::metadata(&path).map_err(io_error(&path))?;

            if !metadata.is_file() {
                continue;
            }

            let data = fs::read(&path).map_err(io_error(&path))?;
            out.push((package_path, data, modified_time(&metadata), unix_mode(&metadata)));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_selection() {
        for name in
            ["demo.kicad_pro", "a.KICAD_SCH", "fp-lib-table", "Sym-Lib-Table", "blocks.json"]
        {
            assert!(is_project_file(name, false), "{name}");
        }

        for name in ["board.gbr", "board.gtl", "board.g2", "board.gm12", "board.step", "notes.txt"]
        {
            assert!(!is_project_file(name, false) && is_project_file(name, true), "{name}");
        }

        for name in ["photo.png", "README", "archive.zip", "board.gx", ".kicad_pro"] {
            assert!(!is_project_file(name, true), "{name}");
        }
    }
}
