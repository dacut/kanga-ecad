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
    let mut out = String::with_capacity(source.len());
    unescape_into(&mut out, source, 0);
    out
}

/// Adds the text that `source` stands for. Only that is made, however deeply braces are nested.
fn unescape_into(out: &mut String, source: &str, depth: usize) {
    // The shortest escape is three characters.
    if depth >= MAX_DEPTH || source.chars().nth(2).is_none() {
        out.push_str(source);
        return;
    }

    let mut start = 0;

    while let Some(open) = source[start..].find('{').map(|at| start + at) {
        out.push_str(&source[start..open]);

        let inner = &source[open + 1..];
        let end = closing_brace(inner);
        let token = &inner[..end.unwrap_or(inner.len())];
        let is_kept = matches!(source[..open].bytes().last(), Some(b'$' | b'~' | b'^' | b'_'));

        match escaped(token).filter(|_| end.is_some() && !is_kept) {
            Some(c) => out.push(c),
            None => {
                out.push('{');
                unescape_into(out, token, depth + 1);

                if end.is_some() {
                    out.push('}');
                }
            }
        }

        start = open + 1 + token.len() + usize::from(end.is_some());
    }

    out.push_str(&source[start..]);
}

/// Where the brace is closed that was opened just before `text`, counting nested ones.
fn closing_brace(text: &str) -> Option<usize> {
    let mut nesting = 1;

    text.bytes().position(|byte| {
        match byte {
            b'{' => nesting += 1,
            b'}' => nesting -= 1,
            _ => {}
        }
        nesting == 0
    })
}

/// The character that an escape stands for, given the text between its braces.
fn escaped(token: &str) -> Option<char> {
    Some(match token {
        "dblquote" => '"',
        "quote" => '\'',
        "lt" => '<',
        "gt" => '>',
        "backslash" => '\\',
        "slash" => '/',
        "bar" => '|',
        "comma" => ',',
        "colon" => ':',
        "space" => ' ',
        "dollar" => '$',
        "tab" => '\t',
        "return" => '\n',
        "brace" => '{',
        _ => return None,
    })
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
        assert_eq!(unescape("é{{slash}ü}{lt}~{{gt}}{bar"), "é{/ü}<~{>}{bar");
        assert_eq!(unescape("{}"), "{}");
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
