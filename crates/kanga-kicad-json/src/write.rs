//! nlohmann's `dump(2)` layout.

use crate::{Json, number::format_float};

const INDENT: usize = 2;

pub(crate) fn write(value: &Json, level: usize, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(n) => out.push_str(&n.to_string()),
        Json::UInt(n) => out.push_str(&n.to_string()),
        Json::Float(n) => out.push_str(&format_float(*n)),
        Json::String(s) => write_string(s, out),

        Json::Array(items) if items.is_empty() => out.push_str("[]"),
        Json::Array(items) => {
            out.push_str("[\n");

            for (i, item) in items.iter().enumerate() {
                indent(level + 1, out);
                write(item, level + 1, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }

            indent(level, out);
            out.push(']');
        }

        Json::Object(members) if members.is_empty() => out.push_str("{}"),
        Json::Object(members) => {
            out.push_str("{\n");

            for (i, (key, item)) in members.iter().enumerate() {
                indent(level + 1, out);
                write_string(key, out);
                out.push_str(": ");
                write(item, level + 1, out);
                out.push_str(if i + 1 < members.len() { ",\n" } else { "\n" });
            }

            indent(level, out);
            out.push('}');
        }
    }
}

fn indent(level: usize, out: &mut String) {
    out.extend(std::iter::repeat_n(' ', level * INDENT));
}

/// Escapes a string as nlohmann does without `ensure_ascii`: the named escapes, `\u00xx` for
/// other control characters, and everything else (including non-ASCII) as is.
fn write_string(s: &str, out: &mut String) {
    out.push('"');

    for c in s.chars() {
        match c {
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) <= 0x1F => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }

    out.push('"');
}
