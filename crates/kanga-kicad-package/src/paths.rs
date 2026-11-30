//! Paths of files in a package.

/// The package's own entries, which are not project files.
pub(crate) const MIMETYPE: &str = "mimetype";
pub(crate) const META_INF: &str = "META-INF/";
pub(crate) const MANIFEST: &str = "META-INF/manifest.json";

/// A safe relative path for an entry name: `\` read as `/`, `.` and empty steps removed. `None`
/// for a name that is absolute, has a `..` step, has a `:` in any step (a Windows drive, as in
/// `C:`, or stream), or is empty, since extracting it could write outside the destination.
pub(crate) fn normalize(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");

    if name.starts_with('/') || name.contains('\0') || name.contains(':') {
        return None;
    }

    let mut steps = Vec::new();

    for step in name.split('/') {
        match step {
            "" | "." => {}
            ".." => return None,
            step => steps.push(step),
        }
    }

    (!steps.is_empty()).then(|| steps.join("/"))
}

/// Whether a (normalized) path is one of the package's own.
pub(crate) fn is_reserved(path: &str) -> bool {
    path == MIMETYPE || path.starts_with(META_INF) || path == META_INF.trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizing() {
        assert_eq!(normalize("a/./b//c.kicad_sch").as_deref(), Some("a/b/c.kicad_sch"));
        assert_eq!(normalize("sub\\x.kicad_sch").as_deref(), Some("sub/x.kicad_sch"));

        for unsafe_name in [
            "../x",
            "a/../../x",
            "a/..",
            "/etc/passwd",
            "C:/x",
            "c:x",
            "./C:/outside.kicad_sch",
            "a/b:stream",
            "",
            "./",
            "a\0b",
        ] {
            assert_eq!(normalize(unsafe_name), None, "{unsafe_name:?}");
        }

        assert!(
            is_reserved("mimetype")
                && is_reserved("META-INF/manifest.json")
                && is_reserved("META-INF")
        );
        assert!(!is_reserved("mimetype.txt") && !is_reserved("META-INFO/x"));
    }
}
