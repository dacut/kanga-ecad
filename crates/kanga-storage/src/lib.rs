//! Where a server keeps designs: on a local disk, in object storage, or elsewhere.
//!
//! [`Storage`] is the interface. It is asynchronous but needs no particular runtime. For now, it
//! only reads. `kanga-storage-disk` has the one for local disks, and [`MemoryStorage`] is for
//! tests.
//!
//! Every file has a [`Version`], which changes when the file does, as far as the storage can tell.
//! It tells whether a design has to be loaded again.
//!
//! # Paths
//!
//! Paths are relative to the root of the storage and use `/` between their steps, whatever the
//! platform. They cannot lead out of the root ([`check_path`]), even though KiCad allows that: the
//! files that a design refers to can be anything its author wrote.

mod memory;

use {
    kanga_kicad_project::{FileError, FileErrorKind},
    std::{fmt, pin::Pin},
};

pub use memory::MemoryStorage;

/// What the methods of [`Storage`] return, so that it can be used as `dyn Storage`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A place where designs are kept.
pub trait Storage: Send + Sync {
    /// The paths of the project files (`.kicad_pro`), sorted. A storage can leave out those that
    /// are hidden, those it is not allowed to read, and those whose paths are not
    /// [allowed](check_path). If it cannot look for others, that is an error.
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>>;

    /// Reads the file at `path`, or gives `Ok(None)` if there is no such file. If the storage
    /// itself is gone, that is an error ([`FileErrorKind::Unavailable`]), here and in the other
    /// methods.
    ///
    /// A file of more than `max_bytes` is an error ([`FileErrorKind::TooLarge`]), without reading
    /// all of it.
    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>>;

    /// The version of the file at `path`, or `Ok(None)` if there is no such file. This does not
    /// read it.
    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>>;
}

/// A file as it was read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredFile {
    /// What is in it.
    pub contents: Vec<u8>,

    /// Which version of the file this is.
    pub version: Version,
}

/// Which version of a file something is. Two are equal if the file has not changed between them,
/// and differ if it has, as far as the storage can tell without reading it. A file system does not
/// record every change, so equal versions are no proof of equal contents. They say nothing else,
/// such as which is newer.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Version(String);

impl Version {
    /// A version that is told from others of the same file by `text`.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The most bytes a path can have. This is the limit of S3, and that of macOS.
pub const MAX_PATH_BYTES: usize = 1024;

/// Checks that `path` is a path in a storage: one or more names with `/` between them, of at most
/// [`MAX_PATH_BYTES`] in all. It cannot be absolute or have the steps `.` and `..`. It also cannot
/// have characters that separate steps, or name drives or streams, on some platforms only (`\` and
/// `:`), or that end names (NUL).
pub fn check_path(path: &str) -> Result<(), FileError> {
    let is_name =
        |step: &str| !matches!(step, "" | "." | "..") && !step.contains(['\\', ':', '\0']);
    if path.len() <= MAX_PATH_BYTES && path.split('/').all(is_name) {
        Ok(())
    } else {
        Err(FileError::new(path, FileErrorKind::InvalidPath, "not a path in this storage"))
    }
}

/// Whether `path` is that of a project file.
pub fn is_project(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.len()
        .checked_sub(PROJECT_EXTENSION.len())
        .and_then(|at| name.get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(PROJECT_EXTENSION))
}

const PROJECT_EXTENSION: &str = ".kicad_pro";

/// The error for a file of more than `max_bytes`.
pub fn too_large(path: &str, max_bytes: usize) -> FileError {
    let message = format!("larger than the limit of {max_bytes} bytes");
    FileError::new(path, FileErrorKind::TooLarge, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        for path in ["a.kicad_pro", "a/b c/d.kicad_sch", "..a/b..", "é/~"] {
            assert_eq!(check_path(path), Ok(()), "{path}");
        }
        let bad = [
            "", "/", "/a", "a/", "a//b", ".", "..", "../a", "a/../b", "a/./b", "a\\b", "C:/a",
            "C:a", "a:b", "a\0",
        ];
        for path in bad {
            let error = check_path(path).unwrap_err();
            assert_eq!((error.path.as_str(), error.kind), (path, FileErrorKind::InvalidPath));
        }
    }

    #[test]
    fn long_paths() {
        assert_eq!(check_path(&"a".repeat(MAX_PATH_BYTES)), Ok(()));
        assert!(check_path(&"a/".repeat(MAX_PATH_BYTES / 2 + 1)[1..]).is_err());
        assert!(check_path(&"a".repeat(MAX_PATH_BYTES + 1)).is_err());
    }

    #[test]
    fn projects() {
        assert!(
            is_project("a/b.kicad_pro") && is_project("B.KICAD_PRO") && is_project("é.kicad_pro")
        );
        assert!(!is_project("a.kicad_pro/b") && !is_project("kicad_pro") && !is_project("ééééé"));
    }
}
