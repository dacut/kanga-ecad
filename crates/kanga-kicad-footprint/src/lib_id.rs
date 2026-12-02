//! Footprint library IDs: `Library:Name`.

use std::fmt;

/// Characters KiCad does not allow in a library item name (`GetLibIdForbiddenChars`).
const FORBIDDEN: [char; 8] = ['<', '>', '"', '\\', ':', '\t', '\n', '\r'];

/// Which footprint a footprint was made from: a library nickname and a name, written
/// `Library:Name` (KiCad's `LIB_ID`).
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LibId {
    /// The library's nickname in the footprint library table; empty for none, as in footprint
    /// library files.
    pub library: String,

    /// The footprint's name in its library.
    pub name: String,
}

impl LibId {
    /// An ID from a library nickname (empty for none) and a footprint name, as given.
    pub fn new(library: impl Into<String>, name: impl Into<String>) -> Self {
        Self { library: library.into(), name: name.into() }
    }

    /// Reads `Library:Name` or `Name` as KiCad's `LIB_ID::Parse` does when fixing names: the
    /// library is everything before the first `:`, and characters not allowed in a name
    /// (`<>"\:`, tab, and line breaks) become `_`.
    pub fn parse(text: &str) -> Self {
        let (library, name) = text.split_once(':').unwrap_or(("", text));
        let name = name.chars().map(|c| if FORBIDDEN.contains(&c) { '_' } else { c }).collect();
        Self { library: library.to_owned(), name }
    }
}

/// Writes `Library:Name`, or `Name` without a library.
impl fmt::Display for LibId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.library.is_empty() {
            write!(f, "{}:", self.library)?;
        }

        f.write_str(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display() {
        let id = LibId::parse("Resistor_SMD:R_0402_1005Metric");
        assert_eq!(id, LibId::new("Resistor_SMD", "R_0402_1005Metric"));
        assert_eq!(id.to_string(), "Resistor_SMD:R_0402_1005Metric");

        assert_eq!(LibId::parse("R_0402"), LibId::new("", "R_0402"));
        assert_eq!(LibId::parse(":R").to_string(), "R");
        assert_eq!(LibId::parse("a:b:c<d>").name, "b_c_d_");
        assert_eq!(LibId::parse(""), LibId::default());
    }
}
