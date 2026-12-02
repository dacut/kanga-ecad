//! Text variable references (`${NAME}`), expanded as KiCad's `ExpandTextVars` does.

/// How deeply references inside references are expanded (KiCad's default
/// `ResolveTextRecursionDepth`).
pub(crate) const MAX_DEPTH: usize = 6;

/// Expands each `${token}` in `source` with `resolve`, leaving a token it cannot resolve as
/// `${token}`, as KiCad's `ExpandTextVars` does in its ERC context.
///
/// - A token that itself contains `${` or `@{` is expanded first, while `depth` is below
///   [`MAX_DEPTH`].
/// - `@{expression}` keeps its expression, with references inside it expanded but not
///   evaluated.
/// - An escaped reference (`\${...}` or `\@{...}`) is kept as written.
/// - An unterminated reference takes the rest of the text, and an empty one (`${}`) is dropped.
pub(crate) fn expand_text_vars(
    source: &str,
    depth: usize,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        let opens =
            |at: usize| matches!(chars.get(at), Some('$' | '@')) && chars.get(at + 1) == Some(&'{');

        // An escaped reference is copied through its closing brace.
        if c == '\\' && opens(i + 1) {
            let end = closing_brace(&chars, i + 3).map_or(chars.len(), |end| end + 1);
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }

        if !opens(i) {
            out.push(c);
            i += 1;
            continue;
        }

        let is_expression = c == '@';
        let start = i + 2;
        let end = closing_brace(&chars, start);
        let mut token: String = chars[start..end.unwrap_or(chars.len())].iter().collect();
        i = end.map_or(chars.len(), |end| end + 1);

        if token.is_empty() {
            continue;
        }

        if (token.contains("${") || token.contains("@{")) && depth < MAX_DEPTH {
            token = expand_text_vars(&token, depth + 1, resolve);
        }

        if is_expression {
            out.push_str("@{");
            out.push_str(&token);
            out.push('}');
        } else {
            match resolve(&token) {
                Some(value) => out.push_str(&value),
                None => {
                    out.push_str("${");
                    out.push_str(&token);
                    out.push('}');
                }
            }
        }
    }

    out
}

/// The index of the brace closing one opened just before `start`, counting nested braces.
fn closing_brace(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 1;

    for (at, c) in chars.iter().enumerate().skip(start) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;

                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(source: &str) -> String {
        let resolve = |token: &str| match token {
            "A" => Some("1".to_owned()),
            "B1" => Some("two".to_owned()),
            _ => None,
        };

        expand_text_vars(source, 0, &resolve)
    }

    #[test]
    fn references() {
        assert_eq!(expand("x${A}y"), "x1y");
        assert_eq!(expand("${C}"), "${C}");
        assert_eq!(expand("${B${A}}"), "two");
        assert_eq!(expand("@{${A}+1}"), "@{1+1}");
        assert_eq!(expand(r"\${A}${A}"), r"\${A}1");
        assert_eq!(expand("${}z"), "z");
        assert_eq!(expand("${A"), "1");
        assert_eq!(expand("${C"), "${C}");
        assert_eq!(expand("$A {A}"), "$A {A}");
    }
}
