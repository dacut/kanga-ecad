//! KiCad's `{token}` string escapes (`EscapeString` and `UnescapeString` in
//! `common/string_utils.cpp`).

/// Beyond this nesting depth, braces are kept literally rather than unescaped recursively, so
/// hostile input cannot exhaust the stack. KiCad has no limit, but no real string comes close.
const MAX_DEPTH: usize = 32;

/// Replaces escape tokens such as `{slash}` and `{space}` with the characters they stand for, as
/// KiCad's `UnescapeString` does. Unknown tokens, and tokens directly after `$`, `~`, `^`, or `_`
/// (variable references and text markup), are kept.
pub(crate) fn unescape(source: &str) -> String {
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

/// Escapes spaces as `{space}`, as KiCad's `EscapeString` does in its `CTX_NO_SPACE` context.
pub(crate) fn escape_spaces(source: &str) -> String {
    source.replace(' ', "{space}")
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
        assert_eq!(escape_spaces("SOIC 8*"), "SOIC{space}8*");
        assert_eq!(unescape(&escape_spaces("a b")), "a b");
    }
}
