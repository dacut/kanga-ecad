//! Access to a project's files, and the path handling KiCad uses between them.

use std::{collections::BTreeMap, fmt, io, path::PathBuf};

/// Where a project's files are read from.
///
/// Paths are relative to the source's root and use `/` separators. Implement this to read from
/// anywhere that can answer at once (an archive, a cache); [`MemoryFiles`] and
/// [`DirectoryFiles`] are provided. Where reading has to wait, as over a network, use
/// [`ProjectLoader`](crate::ProjectLoader), which leaves the reading to its caller.
pub trait FileSource {
    /// Reads the file at `path`, or `Ok(None)` if there is no such file.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError>;
}

/// Where a project's files are written.
///
/// Paths are as for [`FileSource`]. [`MemoryFiles`] and [`DirectoryFiles`] implement this, as
/// do containers such as `kanga-kicad-package`'s.
pub trait FileStore {
    /// Writes `contents` as the file at `path`, replacing any file there.
    fn write(&mut self, path: &str, contents: &[u8]) -> Result<(), FileError>;

    /// Removes the file at `path`. Returns whether there was one.
    fn remove(&mut self, path: &str) -> Result<bool, FileError>;
}

/// Files held in memory, by path.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MemoryFiles(pub BTreeMap<String, Vec<u8>>);

impl MemoryFiles {
    /// Creates an empty set of files.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a file.
    pub fn insert(&mut self, path: impl Into<String>, contents: impl Into<Vec<u8>>) {
        self.0.insert(path.into(), contents.into());
    }
}

impl FileSource for MemoryFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        Ok(self.0.get(path).cloned())
    }
}

impl FileStore for MemoryFiles {
    fn write(&mut self, path: &str, contents: &[u8]) -> Result<(), FileError> {
        self.insert(path, contents);
        Ok(())
    }

    fn remove(&mut self, path: &str) -> Result<bool, FileError> {
        Ok(self.0.remove(path).is_some())
    }
}

impl<'a> FromIterator<(&'a str, &'a str)> for MemoryFiles {
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(iter: I) -> Self {
        Self(iter.into_iter().map(|(k, v)| (k.to_owned(), v.into())).collect())
    }
}

/// Files in a directory on the local file system.
///
/// Paths are not confined to the directory: `..` steps and absolute paths reach outside it, as
/// they do in KiCad.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryFiles {
    /// The directory paths are relative to.
    pub root: PathBuf,
}

impl DirectoryFiles {
    /// Reads files relative to `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl FileSource for DirectoryFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        match std::fs::read(self.root.join(path)) {
            Ok(contents) => Ok(Some(contents)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(FileError::from_io(path, &e)),
        }
    }
}

/// Creates directories as needed when writing, and leaves them when removing files.
impl FileStore for DirectoryFiles {
    fn write(&mut self, path: &str, contents: &[u8]) -> Result<(), FileError> {
        let target = self.root.join(path);

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| FileError::from_io(path, &e))?;
        }

        std::fs::write(&target, contents).map_err(|e| FileError::from_io(path, &e))
    }

    fn remove(&mut self, path: &str) -> Result<bool, FileError> {
        match std::fs::remove_file(self.root.join(path)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(FileError::from_io(path, &e)),
        }
    }
}

/// An error reading, writing, or removing a file. A file that does not exist is not an error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileError {
    /// The file.
    pub path: String,

    /// What kind of error it is, for deciding what to do about it.
    pub kind: FileErrorKind,

    /// What went wrong, for people.
    pub message: String,
}

/// The kinds of [`FileError`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum FileErrorKind {
    /// Access to the file is not allowed.
    PermissionDenied,

    /// The path is not one the source or store can have.
    InvalidPath,

    /// The file is not the UTF-8 text it should be.
    NotText,

    /// The file is larger than its reader allows.
    TooLarge,

    /// The storage could not be reached or did not answer; trying again may work.
    Unavailable,

    /// Anything else.
    Other,
}

impl FileError {
    /// Creates an error about the file at `path`.
    pub fn new(path: impl Into<String>, kind: FileErrorKind, message: impl Into<String>) -> Self {
        Self { path: path.into(), kind, message: message.into() }
    }

    /// The error for one from the file system.
    pub fn from_io(path: impl Into<String>, error: &io::Error) -> Self {
        let kind = match error.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                FileErrorKind::PermissionDenied
            }
            io::ErrorKind::InvalidFilename | io::ErrorKind::InvalidInput => {
                FileErrorKind::InvalidPath
            }
            io::ErrorKind::TimedOut => FileErrorKind::Unavailable,
            _ => FileErrorKind::Other,
        };

        Self::new(path, kind, error.to_string())
    }
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for FileError {}

/// The text of the file at `path`, given its contents.
pub(crate) fn into_text(path: &str, contents: Vec<u8>) -> Result<String, FileError> {
    String::from_utf8(contents)
        .map_err(|_| FileError::new(path, FileErrorKind::NotText, "not UTF-8 text"))
}

/// The directory part of `path`: empty for a file at the root of the file source, and `/` for one
/// at the root of the file system.
pub(crate) fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(i) => &path[..i],
        None => "",
    }
}

/// Whether `path` is absolute (Unix, UNC, or a Windows drive).
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
}

/// Resolves `path` relative to directory `dir`, as KiCad resolves a subsheet's file name relative
/// to the sheet that contains it. Backslashes become slashes, and `.` and `..` steps are removed
/// where possible.
pub(crate) fn resolve(dir: &str, path: &str) -> String {
    let path = path.replace('\\', "/");

    let joined = if is_absolute(&path) || dir.is_empty() {
        path
    } else if dir.ends_with('/') {
        format!("{dir}{path}")
    } else {
        format!("{dir}/{path}")
    };

    normalize(&joined)
}

/// `path` (relative to the file source, like `dir`) relative to directory `dir`, with `..` steps
/// where it is outside `dir`; an absolute `path` is returned as it is. `None` if it cannot be
/// expressed, because `dir` climbs out of the file source further than `path` does.
pub(crate) fn relative_to(dir: &str, path: &str) -> Option<String> {
    if is_absolute(path) {
        return Some(path.to_owned());
    }

    let dir = normalize(dir);
    let steps =
        |s: &str| s.split('/').filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let (dir, path) = (steps(&dir), steps(&normalize(path)));
    let common = dir.iter().zip(&path).take_while(|(a, b)| a == b).count();

    // Climbing out of a directory named `..` would need the name of the one it is in.
    if dir[common..].iter().any(|step| step == "..") {
        return None;
    }

    let up = std::iter::repeat_n("..".to_owned(), dir.len() - common);
    Some(up.chain(path[common..].iter().cloned()).collect::<Vec<_>>().join("/"))
}

/// Removes `.` steps and empty steps, and `..` steps after a named step. A `..` at a root (`/`,
/// a drive such as `C:/`, or a network share such as `//server/share`) is dropped, as the root's
/// parent is the root; a relative path keeps its leading `..` steps.
pub(crate) fn normalize(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();

    // The root, the rest, and how many of the rest's first steps belong to the root.
    let (root, rest, fixed) = if let Some(rest) = path.strip_prefix("//") {
        ("//".to_owned(), rest, 2)
    } else if drive {
        (format!("{}/", &path[..2]), path[2..].trim_start_matches('/'), 0)
    } else if let Some(rest) = path.strip_prefix('/') {
        ("/".to_owned(), rest, 0)
    } else {
        (String::new(), path, 0)
    };

    let mut steps: Vec<&str> = Vec::new();

    for step in rest.split('/') {
        match step {
            "" | "." => {}
            ".." if steps.len() > fixed && steps.last().is_some_and(|last| *last != "..") => {
                steps.pop();
            }
            ".." if !root.is_empty() => {}
            step => steps.push(step),
        }
    }

    root + &steps.join("/")
}

/// The longest path that variables are put into, in bytes. No system has longer ones.
const MAX_EXPANDED_BYTES: usize = 32_768;

/// Replaces `${NAME}` in a path with the project's text variable `NAME`, leaving unknown names as
/// they are, and also those that would make it longer than any path.
pub(crate) fn expand_variables(text: &str, variables: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];

        match after.find('}') {
            Some(end) => {
                let name = &after[..end];

                match variables.get(name) {
                    Some(value) if out.len() + value.len() <= MAX_EXPANDED_BYTES => {
                        out.push_str(value);
                    }
                    _ => out.push_str(&rest[start..start + 2 + end + 1]),
                }

                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories() {
        let root = std::env::temp_dir().join(format!("kanga-files-{}", std::process::id()));
        let mut files = DirectoryFiles::new(&root);

        assert_eq!(files.read("sub/a.bin"), Ok(None));
        assert_eq!(files.remove("sub/a.bin"), Ok(false));

        // Contents need not be text.
        files.write("sub/a.bin", &[0xff, 0x00]).unwrap();
        assert_eq!(files.read("sub/a.bin"), Ok(Some(vec![0xff, 0x00])));
        assert_eq!(files.remove("sub/a.bin"), Ok(true));
        assert_eq!(files.read("sub/a.bin"), Ok(None));

        // A path the file system cannot have, such as one with a NUL.
        for error in [
            files.read("a\0b").unwrap_err(),
            files.write("a\0b", b"").unwrap_err(),
            files.write("a\0b/c", b"").unwrap_err(),
            files.remove("a\0b").unwrap_err(),
        ] {
            assert_eq!(error.kind, FileErrorKind::InvalidPath, "{error}");
        }

        // A directory is there, but is not a file.
        let error = files.read("sub").unwrap_err();
        assert_eq!((error.path.as_str(), error.kind), ("sub", FileErrorKind::Other));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn paths() {
        assert_eq!(resolve("", "sub/a.kicad_sch"), "sub/a.kicad_sch");
        assert_eq!(resolve("sub", "../b.kicad_sch"), "b.kicad_sch");
        assert_eq!(resolve("sub", "./c\\d.kicad_sch"), "sub/c/d.kicad_sch");
        assert_eq!(resolve("sub", "/abs/e.kicad_sch"), "/abs/e.kicad_sch");
        assert_eq!(resolve("", "../up.kicad_sch"), "../up.kicad_sch");
        assert_eq!(parent("a/b/c.kicad_sch"), "a/b");
        assert_eq!(parent("c.kicad_sch"), "");

        // The root of the file system, and network shares.
        assert_eq!(parent("/demo.kicad_pro"), "/");
        assert_eq!(resolve("/", "demo.kicad_sch"), "/demo.kicad_sch");
        assert_eq!(
            resolve("sub", "\\\\server\\share\\root.kicad_sch"),
            "//server/share/root.kicad_sch"
        );
        assert_eq!(resolve("//server/share", "a/../b.kicad_sch"), "//server/share/b.kicad_sch");
    }

    #[test]
    fn parents_of_roots() {
        assert_eq!(resolve("/", "../demo.kicad_sch"), "/demo.kicad_sch");
        assert_eq!(normalize("/../../a"), "/a");
        assert_eq!(normalize("C:/../demo.kicad_sch"), "C:/demo.kicad_sch");
        assert_eq!(normalize("C:\\x".replace('\\', "/").as_str()), "C:/x");
        assert_eq!(normalize("//server/share/../../x"), "//server/share/x");
        assert_eq!(normalize("../../a/b/.."), "../../a");
        assert_eq!(normalize("a/../../b"), "../b");
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative_to("proj", "proj/a.kicad_sch").as_deref(), Some("a.kicad_sch"));
        assert_eq!(
            relative_to("proj", "shared/root.kicad_sch").as_deref(),
            Some("../shared/root.kicad_sch")
        );
        assert_eq!(relative_to("a/b", "a/c/d.kicad_sch").as_deref(), Some("../c/d.kicad_sch"));
        assert_eq!(relative_to("", "a.kicad_sch").as_deref(), Some("a.kicad_sch"));
        assert_eq!(relative_to("proj", "../up.kicad_sch").as_deref(), Some("../../up.kicad_sch"));
        assert_eq!(relative_to("proj", "/abs/x.kicad_sch").as_deref(), Some("/abs/x.kicad_sch"));
        assert_eq!(relative_to("../proj", "x.kicad_sch"), None);
        assert_eq!(relative_to("../proj", "../proj/x.kicad_sch").as_deref(), Some("x.kicad_sch"));
    }

    #[test]
    fn variables() {
        let vars: BTreeMap<String, String> = [("DIR".to_owned(), "lib".to_owned())].into();
        assert_eq!(
            expand_variables("${DIR}/x_${MISSING}.kicad_sch", &vars),
            "lib/x_${MISSING}.kicad_sch"
        );
        assert_eq!(expand_variables("${open", &vars), "${open");

        let vars = [("A".to_owned(), "a".repeat(20_000))].into_iter().collect();
        let expanded = expand_variables(&"${A}".repeat(1_000), &vars);
        assert_eq!(expanded.len(), 20_000 + 999 * "${A}".len());
    }
}
