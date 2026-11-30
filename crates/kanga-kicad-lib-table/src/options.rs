//! The `(options ...)` string of a library table row, following `LIBRARY_TABLE::ParseOptions`
//! and `LIBRARY_TABLE::FormatOptions` in KiCad's `common/libraries/library_table.cpp`.

use std::collections::BTreeMap;

/// Separates options in an options string. Escaped as `\|` inside values.
pub const OPTION_SEPARATOR: char = '|';

/// Splits an options string such as `name=value|flag` into a map.
///
/// Options are separated by `|`; leading whitespace before each option is skipped; `\|` is a
/// literal `|`. The first `=` separates an option's name from its value, and an option without
/// one has an empty value. Empty options are skipped and a repeated name takes its last value.
pub fn parse_options(options: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut chars = options.chars().peekable();

    while chars.peek().is_some() {
        while chars.next_if(|&c| is_c_space(c)).is_some() {}

        let mut pair = String::new();

        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&OPTION_SEPARATOR) => {
                    pair.push(OPTION_SEPARATOR);
                    chars.next();
                }
                OPTION_SEPARATOR => break,
                c => pair.push(c),
            }
        }

        if !pair.is_empty() {
            match pair.split_once('=') {
                Some((name, value)) => map.insert(name.to_owned(), value.to_owned()),
                None => map.insert(pair, String::new()),
            };
        }
    }

    map
}

/// C's `isspace`, which unlike `char::is_ascii_whitespace` includes vertical tab.
fn is_c_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// Joins options into an options string, in name order, escaping `|` in values. Options with an
/// empty value are written as just their name.
///
/// The format cannot hold every map (as in KiCad's `FormatOptions`, which writes them anyway): a
/// backslash just before a separator reads as an escape, so an option ending in `\\` can only be
/// last, and a name cannot contain `|` or `=`, start with whitespace, or be empty without a value.
/// For such options, this fails rather than writing text that reads back differently.
pub fn format_options(options: &BTreeMap<String, String>) -> Result<String, UnwritableOptions> {
    let text = write_options(options);

    if parse_options(&text) == *options { Ok(text) } else { Err(UnwritableOptions(text)) }
}

/// Options that the options-string format cannot hold (see [`format_options`]). Holds the text
/// they would have been written as.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnwritableOptions(pub String);

impl std::fmt::Display for UnwritableOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "options cannot be written so that they read back the same: {:?}", self.0)
    }
}

impl std::error::Error for UnwritableOptions {}

fn write_options(options: &BTreeMap<String, String>) -> String {
    let mut out = String::new();

    for (name, value) in options {
        if !out.is_empty() {
            out.push(OPTION_SEPARATOR);
        }

        out.push_str(name);

        if !value.is_empty() {
            out.push('=');

            for c in value.chars() {
                if c == OPTION_SEPARATOR {
                    out.push('\\');
                }

                out.push(c);
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect()
    }

    #[test]
    fn parsing() {
        assert!(parse_options("").is_empty());
        assert_eq!(
            parse_options("b=2| a=x=y|flag||c=p\\|q|b=3"),
            map(&[("a", "x=y"), ("b", "3"), ("c", "p|q"), ("flag", "")])
        );
        assert_eq!(parse_options("a=1\\"), map(&[("a", "1\\")]));
    }

    #[test]
    fn formatting() {
        let options = map(&[("z", "p|q"), ("flag", ""), ("a", "1")]);
        let text = format_options(&options).unwrap();
        assert_eq!(text, "a=1|flag|z=p\\|q");
        assert_eq!(parse_options(&text), options);

        // A trailing backslash is fine at the end.
        assert_eq!(format_options(&map(&[("a", "C:\\libs\\")])).unwrap(), "a=C:\\libs\\");
    }

    #[test]
    fn unwritable_options() {
        for options in [
            // The separator after `\` would read as an escaped `|`, losing `b`.
            map(&[("a", "C:\\libs\\"), ("b", "2")]),
            map(&[("a\\", ""), ("b", "")]),
            map(&[("a|b", "1")]),
            map(&[("a=b", "1")]),
            map(&[(" a", "1")]),
            map(&[("", "")]),
        ] {
            assert!(format_options(&options).is_err(), "{options:?}");
        }
    }
}
