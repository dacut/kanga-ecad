//! KiCad's `{token}` string escapes (`EscapeString` and `UnescapeString` in
//! `common/string_utils.cpp`).

use {kanga_kicad_common::Budget, std::borrow::Cow};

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

/// [Unescapes](unescape) text that can be long, which only copies it if there can be escapes. Copies
/// are charged to `budget`, and there is no text if that is not enough for one.
pub fn unescape_within<'t>(source: &'t str, budget: &Budget) -> Cow<'t, str> {
    if !source.contains('{') {
        return source.into();
    }

    // The result is no longer than this, and is all that is made.
    if budget.spend(source.len()).is_ok() { unescape(source).into() } else { "".into() }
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
        let is_escape = end.is_some() && !keeps_brace(&source[..open]);

        match escaped(token).filter(|_| is_escape) {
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

/// Where the `{` is in an escaped text that has `prefix` before it once it is unescaped (in bytes),
/// or `None` if there is none.
///
/// ```
/// use kanga_kicad_symbol::find_unescaped_brace;
///
/// assert_eq!(find_unescaped_brace("A{slash}B{C D}", "A/B"), Some(9));
/// ```
pub fn find_unescaped_brace(escaped_text: &str, prefix: &str) -> Option<usize> {
    let mut nesting: usize = 0;

    // How long what is before a brace is once it is unescaped. This only gets longer from one `{`
    // to the next, so there is only one to compare.
    let mut length = 0;

    // The last `{`, if it is not closed yet, and the length there. Nothing with other braces in it
    // is an escape.
    let mut last: Option<(usize, usize)> = None;

    for (at, byte) in escaped_text.bytes().enumerate() {
        match byte {
            b'{' if length == prefix.len() => {
                return (unescape(&escaped_text[..at]) == prefix).then_some(at);
            }
            b'{' => {
                last = Some((at, length));
                nesting += 1;
            }
            b'}' => {
                nesting = nesting.saturating_sub(1);

                if let Some((open, before)) = last.take()
                    && nesting < MAX_DEPTH
                    && !keeps_brace(&escaped_text[..open])
                    && let Some(c) = escaped(&escaped_text[open + 1..at])
                {
                    length = before + c.len_utf8();
                    continue;
                }
            }
            _ => {}
        }

        length += 1;
    }

    None
}

/// Whether a `{` after some text is never that of an escape.
fn keeps_brace(before: &str) -> bool {
    matches!(before.bytes().last(), Some(b'$' | b'~' | b'^' | b'_'))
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
    fn braces_after_a_prefix() {
        let deep = "{".repeat(MAX_DEPTH + 1) + "slash" + &"}".repeat(MAX_DEPTH + 1) + "{";
        for text in [
            "I2C{SDA SCL}",
            "A{slash}B{slash}C{D E{F}}",
            "~{A{slash}}_{x}{lt}{B}",
            "{{slash}{gt}}{C}",
            "}{a}}{{b}",
            "${slash}{unknown}{dollar}{x}",
            "é{quote}ü{é}{slash",
            &deep,
        ] {
            let mut prefixes = Vec::new();
            for (at, _) in text.match_indices('{') {
                let prefix = unescape(&text[..at]);
                assert_eq!(find_unescaped_brace(text, &prefix), Some(at), "{text}: {prefix}");
                prefixes.push(prefix);
            }
            for other in ["", "x", "I2C{SDA", "A/B/C/", "{/}"] {
                if !prefixes.iter().any(|prefix| prefix == other) {
                    assert_eq!(find_unescaped_brace(text, other), None, "{text}: {other}");
                }
            }
        }
    }

    #[test]
    fn unescaping_within_a_budget() {
        let budget = Budget::new(1_000);
        assert!(matches!(unescape_within("a", &budget), Cow::Borrowed("a")));
        assert_eq!(unescape_within(&"a".repeat(1_000), &budget).len(), 1_000);
        assert_eq!(budget.spent(), 0);

        // All copies can be kept, so they add up.
        let copies = ["{slash}"; 2].map(|text| unescape_within(text, &budget));
        assert_eq!((copies, budget.spent()), (["/", "/"].map(Cow::from), 14));
        assert!(!budget.is_exceeded());
        assert_eq!(unescape_within(&"{lt}".repeat(1_000), &budget), "");
        assert!(budget.is_exceeded());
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
