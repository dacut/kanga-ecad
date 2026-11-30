//! Compact (single-line) output. Pretty output is produced by running this through
//! [`prettify`](crate::prettify).

use crate::{Atom, AtomKind, List, Value};

pub(crate) fn compact(value: &Value, out: &mut String) {
    match value {
        Value::List(l) => compact_list(l, out),
        Value::Atom(a) => atom(a, out),
    }
}

pub(crate) fn compact_list(list: &List, out: &mut String) {
    out.push('(');

    for (i, item) in list.items.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }

        compact(item, out);
    }

    out.push(')');
}

pub(crate) fn atom(atom: &Atom, out: &mut String) {
    match atom.kind() {
        AtomKind::Symbol | AtomKind::Number => out.push_str(atom.text()),
        AtomKind::String => quote(atom.text(), out),
    }
}

/// Quotes a string the way KiCad's `OUTPUTFORMATTER::Quotes` does: only newline, carriage return,
/// backslash, and double quote are escaped.
fn quote(s: &str, out: &mut String) {
    out.reserve(s.len() + 2);
    out.push('"');

    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }

    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        let mut out = String::new();
        quote("a\"b\\c\nd\re\tf", &mut out);
        assert_eq!(out, "\"a\\\"b\\\\c\\nd\\re\tf\"");
    }
}
