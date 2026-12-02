//! KiCad's `{token}` string escapes (`EscapeString` and `UnescapeString` in
//! `common/string_utils.cpp`).

/// Beyond this nesting depth, braces are kept literally rather than unescaped recursively, so
/// hostile input cannot exhaust the stack. KiCad has no limit, but no real string comes close.
const MAX_DEPTH: usize = 32;

/// Replaces escape tokens such as `{slash}` and `{space}` with the characters they stand for, as
/// KiCad's `UnescapeString` does. Unknown tokens, and tokens directly after `$`, `~`, `^`, or `_`
/// (variable references and text markup), are kept.
///
/// ```
/// use kanga_kicad_symbol::unescape;
///
/// assert_eq!(unescape("A{slash}B{space}${X}"), "A/B ${X}");
/// ```
pub fn unescape(source: &str) -> String {
    unescape_at_depth(source, 0)
}

fn unescape_at_depth(source: &str, depth: usize) -> String {
    let chars: Vec<char> = source.chars().collect();

    // The shortest escape is three characters.
    if chars.len() <= 2 || depth >= MAX_DEPTH {
        return source.to_owned();
    }

    let mut out = String::with_capacity(source.len());
    let mut ch = '\0';
    let mut i = 0;

    while i < chars.len() {
        let prev = ch;
        ch = chars[i];

        if ch == '{' {
            let mut token = String::new();
            let mut nesting = 1;
            let mut terminated = false;
            i += 1;

            while i < chars.len() {
                ch = chars[i];

                match ch {
                    '{' => nesting += 1,
                    '}' => nesting -= 1,
                    _ => {}
                }

                if nesting <= 0 {
                    terminated = true;
                    break;
                }

                token.push(ch);
                i += 1;
            }

            let inner = || unescape_at_depth(&token, depth + 1);

            if !terminated {
                out.push('{');
                out.push_str(&inner());
            } else if matches!(prev, '$' | '~' | '^' | '_') {
                out.push('{');
                out.push_str(&inner());
                out.push('}');
            } else {
                match token.as_str() {
                    "dblquote" => out.push('"'),
                    "quote" => out.push('\''),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "backslash" => out.push('\\'),
                    "slash" => out.push('/'),
                    "bar" => out.push('|'),
                    "comma" => out.push(','),
                    "colon" => out.push(':'),
                    "space" => out.push(' '),
                    "dollar" => out.push('$'),
                    "tab" => out.push('\t'),
                    "return" => out.push('\n'),
                    "brace" => out.push('{'),
                    _ => {
                        out.push('{');
                        out.push_str(&inner());
                        out.push('}');
                    }
                }
            }
        } else {
            out.push(ch);
        }

        i += 1;
    }

    out
}

/// Escapes a footprint filter for the space-separated `ki_fp_filters` field, so that it reads back
/// as the same filter: whitespace (which KiCad splits the field at) as `{space}`, `{tab}`, or
/// `{return}`, and a `{` that would start an escape as `{brace}`. A `{` after `$`, `~`, `^`, or `_`
/// is kept, as unescaping keeps it. A `$` directly before an escape is written as `{dollar}`, since
/// it would otherwise stop the escape from being read. `None` if the filter cannot be written so
/// that it reads back the same (a carriage return, which has no escape, or whitespace after `~`,
/// `^`, or `_`).
///
/// KiCad's own `EscapeString(..., CTX_NO_SPACE)` escapes only spaces, so a filter with a tab or an
/// escape-like `{...}` does not survive it; for other filters the result is the same.
pub(crate) fn escape_filter(filter: &str) -> Option<String> {
    let chars: Vec<char> = filter.chars().collect();

    // Whether each `$` must be written as `{dollar}`: it comes before an escape, which is
    // whitespace or another such `$`. Found from the end, so a run of dollars is handled.
    let mut dollar_escaped = vec![false; chars.len()];
    let mut next_is_escape = false;

    for (i, &c) in chars.iter().enumerate().rev() {
        next_is_escape = match c {
            ' ' | '\t' | '\n' => true,
            '$' => next_is_escape,
            _ => false,
        };
        dollar_escaped[i] = c == '$' && next_is_escape;
    }

    let mut out = String::with_capacity(filter.len());

    for (&c, &escape_dollar) in chars.iter().zip(&dollar_escaped) {
        match c {
            ' ' => out.push_str("{space}"),
            '\t' => out.push_str("{tab}"),
            '\n' => out.push_str("{return}"),
            '$' if escape_dollar => out.push_str("{dollar}"),
            '{' if !out.ends_with(['$', '~', '^', '_']) => out.push_str("{brace}"),
            c => out.push(c),
        }
    }

    (unescape(&out) == filter && !out.contains(['\r'])).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescaping() {
        assert_eq!(unescape("a{space}b{slash}c"), "a b/c");
        assert_eq!(unescape("x{dblquote}{lt}{gt}{brace}"), "x\"<>{");
        assert_eq!(unescape("${VAR}"), "${VAR}");
        assert_eq!(unescape("~{over}"), "~{over}");
        assert_eq!(unescape("{unknown}"), "{unknown}");
        assert_eq!(unescape("{a{space}b}"), "{a b}");
        assert_eq!(unescape("open{space"), "open{space");
        assert_eq!(unescape("ab"), "ab");
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let hostile = "{".repeat(100_000);
        assert_eq!(unescape(&hostile).len(), hostile.len());
    }

    #[test]
    fn escaping() {
        assert_eq!(escape_filter("SOIC 8*").as_deref(), Some("SOIC{space}8*"));
        assert_eq!(escape_filter("A\tB*").as_deref(), Some("A{tab}B*"));
        assert_eq!(escape_filter("A{slash}B*").as_deref(), Some("A{brace}slash}B*"));
        assert_eq!(escape_filter("${VAR}_~{over}").as_deref(), Some("${VAR}_~{over}"));
        assert_eq!(escape_filter("A$ B*").as_deref(), Some("A{dollar}{space}B*"));
        assert_eq!(escape_filter("A$$\tB").as_deref(), Some("A{dollar}{dollar}{tab}B"));
        assert_eq!(escape_filter("a\rb"), None);
        assert_eq!(escape_filter("a_ b"), None);

        for filter in [
            "a b",
            "A\tB*",
            "A{slash}B*",
            "x\ny",
            "{unknown}",
            "${VAR}",
            "~{over}",
            "{",
            "a{b",
            "A$ B*",
            "$$ $",
            "$",
            "${",
            "$ {x}",
        ] {
            let escaped = escape_filter(filter).unwrap();
            assert_eq!(unescape(&escaped), filter, "{escaped}");
            assert!(!escaped.contains([' ', '\t', '\n']), "{escaped}");
        }
    }
}
