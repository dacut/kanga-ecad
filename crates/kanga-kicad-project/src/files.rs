//! Access to a project's files, and the path handling KiCad uses between them.

use std::{collections::BTreeMap, fmt, io, path::PathBuf};

/// Where a project's files are read from.
///
/// Paths are relative to the source's root and use `/` separators. Implement this to read from
/// anywhere (a browser's file API, an archive, a network store); [`MemoryFiles`] and
/// [`DirectoryFiles`] are provided.
pub trait FileSource {
    /// Reads the text of the file at `path`, or `Ok(None)` if there is no such file.
    fn read(&self, path: &str) -> Result<Option<String>, FileError>;
}

/// Where a project's files are written.
///
/// Paths are as for [`FileSource`]. [`MemoryFiles`] and [`DirectoryFiles`] implement this, as
/// do containers such as `kanga-kicad-package`'s.
pub trait FileStore {
    /// Writes `contents` as the file at `path`, replacing any file there.
    fn write(&mut self, path: &str, contents: &str) -> Result<(), FileError>;
}

/// Files held in memory, by path.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MemoryFiles(pub BTreeMap<String, String>);

impl MemoryFiles {
    /// Creates an empty set of files.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a file.
    pub fn insert(&mut self, path: impl Into<String>, contents: impl Into<String>) {
        self.0.insert(path.into(), contents.into());
    }
}

impl FileSource for MemoryFiles {
    fn read(&self, path: &str) -> Result<Option<String>, FileError> {
        Ok(self.0.get(path).cloned())
    }
}

impl FileStore for MemoryFiles {
    fn write(&mut self, path: &str, contents: &str) -> Result<(), FileError> {
        self.insert(path, contents);
        Ok(())
    }
}

impl<'a> FromIterator<(&'a str, &'a str)> for MemoryFiles {
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(iter: I) -> Self {
        Self(iter.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
    }
}

/// Files in a directory on the local file system.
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
    fn read(&self, path: &str) -> Result<Option<String>, FileError> {
        match std::fs::read_to_string(self.root.join(path)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(FileError(format!("{path}: {e}"))),
        }
    }
}

/// Creates directories as needed.
impl FileStore for DirectoryFiles {
    fn write(&mut self, path: &str, contents: &str) -> Result<(), FileError> {
        let target = self.root.join(path);
        let error = |e: io::Error| FileError(format!("{path}: {e}"));

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(error)?;
        }

        std::fs::write(&target, contents).map_err(error)
    }
}

/// An error reading or writing a file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileError(pub String);

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FileError {}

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

/// Replaces `${NAME}` with the project's text variable `NAME`, leaving unknown names as they are.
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
                    Some(value) => out.push_str(value),
                    None => out.push_str(&rest[start..start + 2 + end + 1]),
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
    }
}
