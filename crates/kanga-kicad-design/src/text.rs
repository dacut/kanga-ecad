//! Text variable references (`${NAME}`), expanded as KiCad's `ExpandTextVars` does.

use std::cell::Cell;

/// How deeply references inside references are expanded (KiCad's default
/// `ResolveTextRecursionDepth`).
pub(crate) const MAX_DEPTH: usize = 6;

/// How much text resolving one piece of text may produce, in bytes. KiCad has no limit, so a
/// value referring to itself many times grows exponentially with [`MAX_DEPTH`].
pub(crate) const MAX_EXPANSION: usize = 64 * 1024;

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

/// Expands references in passes until none are left or `depth` exceeds [`MAX_DEPTH`], as
/// KiCad's `ResolveTextVars` does. `resolve` is given each token and the pass's depth, from
/// which nested resolution continues. Every value found is charged to `budget`; once it runs
/// out, tokens are left unresolved.
///
/// Expressions (`@{...}`) are not evaluated.
pub(crate) fn resolve_text_vars(
    source: &str,
    depth: usize,
    budget: &Cell<usize>,
    resolve: &dyn Fn(&str, usize) -> Option<String>,
) -> String {
    let mut text = source.to_owned();
    let mut depth = depth;

    while (text.contains("${") || text.contains("@{")) && budget.get() > 0 {
        depth += 1;

        if depth > MAX_DEPTH {
            break;
        }

        let pass = depth;
        let expanded = expand_text_vars(&text, 0, &|token| {
            resolve(token, pass).and_then(|value| charge(budget, value))
        });

        if expanded == text {
            break;
        }

        text = expanded;
    }

    text
}

/// Turns escaped references (`\${...}`, `\@{...}`) into the text they stand for, as KiCad does
/// for text it shows (`FinalizeTextVarExpansion`).
pub(crate) fn finalize(text: String) -> String {
    if text.contains("\\${") || text.contains("\\@{") {
        text.replace("\\${", "${").replace("\\@{", "@{")
    } else {
        text
    }
}

/// `text`, if `budget` covers its length, which is then taken from it; otherwise `None`, with
/// the budget used up.
pub(crate) fn charge(budget: &Cell<usize>, text: String) -> Option<String> {
    match budget.get().checked_sub(text.len()) {
        Some(left) if budget.get() > 0 => {
            budget.set(left);
            Some(text)
        }
        _ => {
            budget.set(0);
            None
        }
    }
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

    #[test]
    fn passes() {
        let budget = Cell::new(MAX_EXPANSION);
        let resolve = |token: &str, depth: usize| match token {
            "A" => Some("${B}".to_owned()),
            "B" => Some(format!("b{depth}")),
            "SELF" => Some("${SELF}${SELF}".to_owned()),
            _ => None,
        };

        assert_eq!(resolve_text_vars("${A}", 0, &budget, &resolve), "b2");
        assert_eq!(resolve_text_vars("${A}", 5, &budget, &resolve), "${B}");
        assert_eq!(finalize(resolve_text_vars(r"\${A}", 0, &budget, &resolve)), "${A}");

        // A value that grows each pass stops at the depth limit, within the budget.
        let budget = Cell::new(MAX_EXPANSION);
        let grown = resolve_text_vars("${SELF}", 0, &budget, &resolve);
        assert_eq!(grown.len(), "${SELF}".len() * 64);
    }
}
