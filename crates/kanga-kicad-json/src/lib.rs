//! JSON values read and written the way KiCad handles its JSON files (`.kicad_pro`,
//! `.kicad_prl`, and others).
//!
//! KiCad reads JSON with `nlohmann::json` (allowing `//` and `/* */` comments) and writes it with
//! `dump(2)`: two-space indentation, object keys in sorted order, and nlohmann's own number
//! formatting (`1.0`, `0.05`, `1e-05`). [`Json::to_kicad_string`] reproduces that output, so
//! files saved by KiCad round-trip byte for byte.
//!
//! ```
//! use kanga_kicad_json::Json;
//!
//! let json = Json::parse(r#"{"meta": {"version": 3, "filename": "demo.kicad_pro"}}"#).unwrap();
//! assert_eq!(json.pointer(&["meta", "version"]).and_then(Json::as_i64), Some(3));
//! assert_eq!(
//!     json.to_kicad_string(),
//!     "{\n  \"meta\": {\n    \"filename\": \"demo.kicad_pro\",\n    \"version\": 3\n  }\n}\n"
//! );
//! ```

mod grisu;
mod number;
mod parse;
mod write;

use std::{collections::BTreeMap, error::Error, fmt};

pub use number::format_float;

/// The deepest nesting of arrays and objects the parser accepts.
pub const MAX_DEPTH: usize = 512;

/// A JSON value.
///
/// Numbers keep the kind nlohmann gives them: integers without a sign or fraction are unsigned,
/// negative integers are signed, and anything with a fraction or exponent (or out of integer
/// range) is floating point. The kind decides how a number is written (`1` versus `1.0`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Json {
    /// `null`.
    #[default]
    Null,

    /// `true` or `false`.
    Bool(bool),

    /// A negative integer.
    Int(i64),

    /// A non-negative integer.
    UInt(u64),

    /// A floating-point number.
    Float(f64),

    /// A string.
    String(String),

    /// An array.
    Array(Vec<Json>),

    /// An object. Keys are kept sorted, as KiCad writes them.
    Object(BTreeMap<String, Json>),
}

impl Json {
    /// An empty object.
    pub fn object() -> Self {
        Self::Object(BTreeMap::new())
    }

    /// Parses JSON text, allowing comments as KiCad does.
    pub fn parse(source: &str) -> Result<Self, ParseError> {
        parse::parse(source)
    }

    /// Formats the value as KiCad writes JSON files: nlohmann's `dump(2)` and a final newline.
    pub fn to_kicad_string(&self) -> String {
        let mut out = String::new();
        write::write(self, 0, &mut out);
        out.push('\n');
        out
    }

    /// Whether this is `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The value if this is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The value if this is an integer that fits in `i64`.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::UInt(n) => i64::try_from(*n).ok(),
            _ => None,
        }
    }

    /// The value as a float if this is any number.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(n) => Some(*n as f64),
            Self::UInt(n) => Some(*n as f64),
            Self::Float(n) => Some(*n),
            _ => None,
        }
    }

    /// The value if this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// The elements if this is an array.
    pub fn as_array(&self) -> Option<&Vec<Json>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The members if this is an object.
    pub fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Self::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The members if this is an object, mutably.
    pub fn as_object_mut(&mut self) -> Option<&mut BTreeMap<String, Json>> {
        match self {
            Self::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The member `key` if this is an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.get(key)
    }

    /// Follows object keys from this value, as in `["schematic", "bus_aliases"]`.
    pub fn pointer(&self, path: &[&str]) -> Option<&Json> {
        path.iter().try_fold(self, |value, key| value.get(key))
    }

    /// Sets the value at `path`, creating objects along the way and replacing anything that is
    /// not an object. An empty path replaces this value.
    pub fn set(&mut self, path: &[&str], value: Json) {
        let Some((last, parents)) = path.split_last() else {
            *self = value;
            return;
        };

        let mut current = self;

        for key in parents {
            if !matches!(current, Self::Object(_)) {
                *current = Self::object();
            }

            let Self::Object(members) = current else { return };
            current = members.entry((*key).to_owned()).or_insert_with(Self::object);
        }

        if !matches!(current, Self::Object(_)) {
            *current = Self::object();
        }

        if let Self::Object(members) = current {
            members.insert((*last).to_owned(), value);
        }
    }

    /// Removes and returns the value at `path`, if there is one.
    pub fn remove(&mut self, path: &[&str]) -> Option<Json> {
        let (last, parents) = path.split_last()?;
        let mut current = self;

        for key in parents {
            current = current.as_object_mut()?.get_mut(*key)?;
        }

        current.as_object_mut()?.remove(*last)
    }
}

impl From<bool> for Json {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}

impl From<&str> for Json {
    fn from(s: &str) -> Self {
        Self::String(s.to_owned())
    }
}

impl From<String> for Json {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}

/// Integers become [`Json::UInt`] when non-negative and [`Json::Int`] otherwise, as in nlohmann.
impl From<i64> for Json {
    fn from(n: i64) -> Self {
        u64::try_from(n).map_or(Self::Int(n), Self::UInt)
    }
}

impl From<f64> for Json {
    fn from(n: f64) -> Self {
        Self::Float(n)
    }
}

impl From<Vec<Json>> for Json {
    fn from(items: Vec<Json>) -> Self {
        Self::Array(items)
    }
}

/// Formats the value as KiCad does, without the final newline.
impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        write::write(self, 0, &mut out);
        f.write_str(&out)
    }
}

/// An error parsing JSON text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseError {
    message: String,
    line: usize,
    column: usize,
}

impl ParseError {
    pub(crate) fn new(message: impl Into<String>, source: &str, offset: usize) -> Self {
        let mut offset = offset.min(source.len());

        while !source.is_char_boundary(offset) {
            offset -= 1;
        }

        let before = &source[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);

        Self {
            message: message.into(),
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }

    /// What went wrong.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The 1-based line of the problem.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The 1-based column of the problem, in characters.
    pub fn column(&self) -> usize {
        self.column
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

impl Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let json = Json::parse(
            r#"{"b": [1, -2, 3.5, true, null, "x"], "a": {}, "c": [], "d": {"z": 1, "y": [ {} ]}}"#,
        )
        .unwrap();
        assert_eq!(
            json.to_kicad_string(),
            "{\n  \"a\": {},\n  \"b\": [\n    1,\n    -2,\n    3.5,\n    true,\n    null,\n    \"x\"\n  ],\n  \"c\": [],\n  \"d\": {\n    \"y\": [\n      {}\n    ],\n    \"z\": 1\n  }\n}\n"
        );
    }

    #[test]
    fn number_kinds() {
        let json = Json::parse(
            "[1, -1, 1.0, 1e2, 18446744073709551615, 18446744073709551616, -9223372036854775809]",
        )
        .unwrap();
        let Json::Array(items) = &json else { panic!() };
        assert_eq!(items[0], Json::UInt(1));
        assert_eq!(items[1], Json::Int(-1));
        assert_eq!(items[2], Json::Float(1.0));
        assert_eq!(items[3], Json::Float(100.0));
        assert_eq!(items[4], Json::UInt(u64::MAX));
        assert!(matches!(items[5], Json::Float(_)));
        assert!(matches!(items[6], Json::Float(_)));
        assert_eq!(
            json.to_string(),
            "[\n  1,\n  -1,\n  1.0,\n  100.0,\n  18446744073709551615,\n  1.8446744073709552e+19,\n  -9.223372036854776e+18\n]"
        );
    }

    #[test]
    fn strings() {
        let json = Json::parse(r#""a\"b\\c\/d\b\f\n\r\t\u0001\u00e9\ud83d\ude00\u007f""#).unwrap();
        assert_eq!(json, Json::String("a\"b\\c/d\u{8}\u{c}\n\r\t\u{1}é😀\u{7f}".to_owned()));
        assert_eq!(json.to_string(), "\"a\\\"b\\\\c/d\\b\\f\\n\\r\\t\\u0001é😀\u{7f}\"");
    }

    #[test]
    fn comments_and_bom() {
        let json =
            Json::parse("\u{feff}// header\n{ /* inline */ \"a\": 1 // trailing\n}").unwrap();
        assert_eq!(json.get("a"), Some(&Json::UInt(1)));
    }

    #[test]
    fn number_range() {
        let huge = format!("1{}", "0".repeat(400));

        for overflow in ["1e400", "-1e400", "[1.5e309]", huge.as_str(), &format!("-{huge}")] {
            let error = Json::parse(overflow).unwrap_err();
            assert_eq!(error.message(), "number overflow", "{overflow}");
        }

        // Too small becomes zero, as with nlohmann; integers too large for 64 bits are doubles.
        assert_eq!(Json::parse("1e-400").unwrap(), Json::Float(0.0));
        assert_eq!(
            Json::parse("18446744073709551616").unwrap(),
            Json::Float(18446744073709551616.0)
        );
    }

    #[test]
    fn errors() {
        for bad in [
            "",
            "{",
            "[1,]",
            "{\"a\" 1}",
            "01",
            "1.",
            "-",
            "\"\\x\"",
            "\"\\ud800\"",
            "tru",
            "[1] 2",
            "\"a\nb\"",
            "/* open",
        ] {
            assert!(Json::parse(bad).is_err(), "{bad:?}");
        }

        let deep = "[".repeat(MAX_DEPTH + 1);
        assert!(Json::parse(&deep).unwrap_err().message().contains("deep"));

        let error = Json::parse("{\n  \"a\": ?\n}").unwrap_err();
        assert_eq!((error.line(), error.column()), (2, 8));
    }

    #[test]
    fn duplicate_keys_keep_the_last() {
        assert_eq!(Json::parse(r#"{"a": 1, "a": 2}"#).unwrap().get("a"), Some(&Json::UInt(2)));
    }

    #[test]
    fn set_and_remove() {
        let mut json = Json::object();
        json.set(&["schematic", "bus_aliases", "DATA"], Json::Array(vec!["D0".into()]));
        assert_eq!(
            json.pointer(&["schematic", "bus_aliases", "DATA"])
                .and_then(Json::as_array)
                .map(Vec::len),
            Some(1)
        );
        assert!(json.remove(&["schematic", "bus_aliases"]).is_some());
        assert_eq!(json.pointer(&["schematic"]), Some(&Json::object()));
        assert_eq!(Json::from(-3), Json::Int(-3));
        assert_eq!(Json::from(3), Json::UInt(3));
    }
}
