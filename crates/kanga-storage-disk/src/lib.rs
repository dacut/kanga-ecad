//! KiCad projects in a directory on a local disk, as a [`Storage`]. It has to be used from a Tokio
//! runtime.
//!
//! The directory and those in it are ordinary: KiCad can open the projects, and changes that KiCad
//! or others make show up as new [versions](Version) of the files.
//!
//! Nothing outside the directory can be read. Symbolic links in it work if they lead to somewhere
//! else in it, but projects are not looked for in linked directories. This is no protection from
//! someone who can change the directory while the server runs: they could replace a file with a
//! link between when it is checked and when it is read, or with a pipe, which reading would wait
//! for.

use {
    kanga_kicad_project::{FileError, FileErrorKind},
    kanga_storage::{BoxFuture, Storage, StoredFile, Version, check_path, is_project, too_large},
    std::{
        fs::{self, File, Metadata},
        io::{self, ErrorKind, Read as _},
        path::{Path, PathBuf},
        sync::Arc,
        time::{SystemTime, UNIX_EPOCH},
    },
    tokio::task::spawn_blocking,
};

/// How many files and directories to look at for projects, so that a directory that is much too
/// large, such as a whole disk, is an error and does not take forever.
const MAX_ENTRIES: usize = 500_000;

/// How often to read a file again that changes while it is read.
const MAX_TRIES: usize = 3;

/// Projects in a directory.
#[derive(Clone, Debug)]
pub struct DiskStorage {
    root: Arc<Root>,
}

/// The directory that a storage is.
#[derive(Debug)]
struct Root {
    /// Where it is, without symbolic links.
    path: PathBuf,

    /// What tells it from another directory in its place.
    id: Option<u64>,
}

impl Root {
    fn new(path: &Path) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        let metadata = fs::metadata(&path)?;
        if !metadata.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        Ok(Self { path, id: directory_id(&metadata) })
    }

    /// Checks that the directory is still there. If it is not, such as when a disk was removed and
    /// only the empty directory where it was mounted is left, no file is known to be missing.
    /// `path` is what was looked for.
    fn check(&self, path: &str) -> Result<(), FileError> {
        let message = match fs::metadata(&self.path) {
            Ok(metadata) if metadata.is_dir() && directory_id(&metadata) == self.id => {
                return Ok(());
            }
            Ok(_) => "the directory of this storage was replaced".to_owned(),
            Err(error) => format!("the directory of this storage cannot be found: {error}"),
        };
        Err(FileError::new(path, FileErrorKind::Unavailable, message))
    }
}

/// The number of a directory on its disk, on Unix. The number of the disk is left out, as it can be
/// another one when the same disk is mounted again, and the storage should work again then.
/// Elsewhere, nothing tells directories apart.
fn directory_id(metadata: &Metadata) -> Option<u64> {
    #[cfg(unix)]
    let id = Some(std::os::unix::fs::MetadataExt::ino(metadata));
    #[cfg(not(unix))]
    let id = {
        let _ = metadata;
        None
    };
    id
}

impl DiskStorage {
    /// The projects in the directory `root`, which has to exist. If it is removed or, on Unix,
    /// replaced by another, the storage is unavailable until it is back.
    pub fn new(root: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self { root: Root::new(root.as_ref())?.into() })
    }

    /// The directory, without symbolic links.
    pub fn root(&self) -> &Path {
        &self.root.path
    }

    /// Runs `work` where it can wait for the disk.
    fn run<'a, T: Send + 'static>(
        &self,
        path: &'a str,
        work: impl FnOnce(&Root, &str) -> Result<T, FileError> + Send + 'static,
    ) -> BoxFuture<'a, Result<T, FileError>> {
        let root = self.root.clone();
        Box::pin(async move {
            let owned = path.to_owned();
            spawn_blocking(move || work(&root, &owned)).await.unwrap_or_else(|error| {
                Err(FileError::new(path, FileErrorKind::Other, error.to_string()))
            })
        })
    }
}

impl Storage for DiskStorage {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        self.run("", |root, _| find_projects(root, MAX_ENTRIES))
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        self.run(path, move |root, path| read(root, path, max_bytes))
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        self.run(path, |root, path| Ok(find(root, path)?.map(|(_, metadata)| version(&metadata))))
    }
}

/// Finds the file at `path`. Gives its real path, or `None` if there is none.
fn find(root: &Root, path: &str) -> Result<Option<(PathBuf, Metadata)>, FileError> {
    let found = find_in_root(&root.path, path)?;
    root.check(path)?;
    Ok(found)
}

fn find_in_root(root: &Path, path: &str) -> Result<Option<(PathBuf, Metadata)>, FileError> {
    let Some(real) = resolve(root, path)? else { return Ok(None) };
    let metadata = match fs::metadata(&real) {
        Ok(metadata) => metadata,
        Err(error) if is_missing(&error) => return Ok(None),
        Err(error) => return Err(FileError::from_io(path, &error)),
    };

    // Others, such as pipes, could make reading wait forever.
    if !metadata.is_file() {
        return Err(FileError::new(path, FileErrorKind::InvalidPath, "not a file"));
    }
    Ok(Some((real, metadata)))
}

/// Follows the links in `path`. Gives `None` if nothing is there.
///
/// No step can lead outside, not even if a later one leads back. Links that lead to nothing and
/// those that lead outside are the same error, so that nobody can find out what there is outside.
fn resolve(root: &Path, path: &str) -> Result<Option<PathBuf>, FileError> {
    check_path(path)?;
    let mut at = root.to_owned();
    for step in path.split('/') {
        at.push(step);
        match fs::symlink_metadata(&at) {
            Ok(metadata) if metadata.is_symlink() => {
                let real = fs::canonicalize(&at).ok().filter(|real| real.starts_with(root));
                at = real.ok_or_else(|| {
                    let message = "a link that does not lead to anything in this storage";
                    FileError::new(path, FileErrorKind::PermissionDenied, message)
                })?;
            }
            Ok(_) => {}
            Err(error) if is_missing(&error) => return Ok(None),
            Err(error) => return Err(FileError::from_io(path, &error)),
        }
    }
    Ok(Some(at))
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn read(root: &Root, path: &str, max_bytes: usize) -> Result<Option<StoredFile>, FileError> {
    for _ in 0..MAX_TRIES {
        let Some((real, metadata)) = find(root, path)? else { return Ok(None) };
        let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX);
        if metadata.len() > limit {
            return Err(too_large(path, max_bytes));
        }

        let read = || {
            let mut contents = Vec::with_capacity(metadata.len() as usize);
            let file = File::open(&real)?;
            // The file can have grown since.
            (&file).take(limit.saturating_add(1)).read_to_end(&mut contents)?;
            io::Result::Ok((contents, version(&file.metadata()?)))
        };
        let (contents, after) = match read() {
            Ok(result) => result,
            Err(error) if is_missing(&error) => continue,
            Err(error) => return Err(FileError::from_io(path, &error)),
        };

        // If this is not so, some of the contents may be from before a change and some from after
        // it. If the path leads to another file by now, this is still a version that was there, and
        // asking for the version again shows the change.
        if after == version(&metadata) {
            if contents.len() > max_bytes {
                return Err(too_large(path, max_bytes));
            }
            return Ok(Some(StoredFile { contents, version: after }));
        }
    }
    let message = "the file kept changing while it was read";
    Err(FileError::new(path, FileErrorKind::Unavailable, message))
}

/// The version of a file: when it was modified and its size, and what tells if it was replaced by
/// one where these are the same. On Unix, that is its number and when anything about it changed.
/// Elsewhere, it is when the file was created, which is less certain: Windows can give a file the
/// time of the one it replaces.
///
/// Changes that none of these show go unnoticed. On Linux, those are writes through a memory map to
/// a part that was just written to, and writes so soon after another that the clock of the file
/// system has not moved on. KiCad does not write designs through memory maps.
fn version(metadata: &Metadata) -> Version {
    let nanoseconds = |time: io::Result<SystemTime>| {
        time.ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |t| t.as_nanos())
    };
    let modified = nanoseconds(metadata.modified());
    #[cfg(unix)]
    let replaced = {
        use std::os::unix::fs::MetadataExt as _;
        format!("{}-{}.{}", metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
    };
    #[cfg(not(unix))]
    let replaced = nanoseconds(metadata.created());
    Version::new(format!("{modified}-{}-{replaced}", metadata.len()))
}

/// Finds the project files in `root` and the directories in it, but not hidden files or those in
/// hidden directories, nor what cannot be read from this storage. On some disks, macOS puts a
/// hidden file `._x.kicad_pro` beside `x.kicad_pro`, for one.
fn find_projects(root: &Root, max_entries: usize) -> Result<Vec<String>, FileError> {
    root.check("")?;
    let mut projects = Vec::new();
    let mut entries = 0;
    // Links are not followed, so this ends.
    let mut directories = vec![(root.path.clone(), String::new())];

    while let Some((directory, prefix)) = directories.pop() {
        let listing = fs::read_dir(&directory);
        if let (Err(error), true) = (&listing, prefix.is_empty()) {
            return Err(FileError::from_io("", error));
        }

        for entry in or_skip(&prefix, listing)?.into_iter().flatten() {
            let Some(entry) = or_skip(&prefix, entry)? else { continue };
            entries += 1;
            if entries > max_entries {
                let message = format!("more than {max_entries} files to look for projects in");
                return Err(FileError::new("", FileErrorKind::TooLarge, message));
            }

            // Paths are text, so others cannot be named.
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else { continue };
            let path = format!("{prefix}{name}");
            // Nothing in a directory with such a path could be read either.
            if check_path(&path).is_err() {
                continue;
            }
            let Some(kind) = or_skip(&path, entry.file_type())? else { continue };
            if kind.is_dir() {
                if can_hold_projects(&path) {
                    directories.push((entry.path(), format!("{path}/")));
                }
            } else if is_project(&path) {
                match find(root, &path) {
                    Ok(Some(_)) => projects.push(path),
                    Ok(None) => {}
                    Err(error) if is_unreadable(error.kind) => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }

    // What was skipped as missing may only have been so because all of it is gone.
    root.check("")?;
    projects.sort_unstable();
    Ok(projects)
}

/// Whether the path of a project in the directory at `path` can be short enough.
fn can_hold_projects(path: &str) -> bool {
    check_path(&format!("{path}/x.kicad_pro")).is_ok()
}

/// Gives `None` for what is gone by now or not ours to read, such as `lost+found` on a disk of its
/// own.
fn or_skip<T>(path: &str, result: io::Result<T>) -> Result<Option<T>, FileError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => match FileError::from_io(path, &error) {
            error if is_unreadable(error.kind) => Ok(None),
            error => Err(error),
        },
    }
}

/// Whether an error says that a file cannot be read from this storage at all.
fn is_unreadable(kind: FileErrorKind) -> bool {
    matches!(kind, FileErrorKind::PermissionDenied | FileErrorKind::InvalidPath)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Directories whose names are not allowed do not count, however much is in them.
    #[cfg(unix)]
    #[test]
    fn names_that_are_not_allowed() {
        let root = std::env::temp_dir().join(format!("kanga-storage-disk-{}", std::process::id()));
        fs::create_dir_all(root.join("a:b")).unwrap();
        for index in 0..10 {
            fs::write(root.join(format!("a:b/{index}.kicad_pro")), "{}").unwrap();
        }
        fs::write(root.join("x.kicad_pro"), "{}").unwrap();
        let projects = find_projects(&Root::new(&root).unwrap(), 5);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(projects.unwrap(), ["x.kicad_pro"]);
    }

    #[test]
    fn long_directories() {
        let longest = kanga_storage::MAX_PATH_BYTES - "/x.kicad_pro".len();
        assert!(can_hold_projects(&"a".repeat(longest)));
        assert!(!can_hold_projects(&"a".repeat(longest + 1)));
    }

    #[test]
    fn too_many_files() {
        let root = &Root::new(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(find_projects(root, 100), Ok(Vec::new()));
        assert_eq!(find_projects(root, 2).unwrap_err().kind, FileErrorKind::TooLarge);
    }
}
