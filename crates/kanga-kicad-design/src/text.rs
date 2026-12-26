//! Text variable references (`${NAME}`), expanded as KiCad's `ExpandTextVars` does.

use {
    kanga_kicad_common::Budget,
    std::{borrow::Cow, cell::Cell},
};

/// How deeply references inside references are expanded (KiCad's default
/// `ResolveTextRecursionDepth`).
pub(crate) const MAX_DEPTH: usize = 6;

/// How much text resolving one piece of text may produce, in bytes. KiCad has no limit, so a
/// value referring to itself many times grows exponentially with [`MAX_DEPTH`].
pub(crate) const MAX_EXPANSION: usize = 64 * 1024;

/// How much text can still be found for the variables in one piece of text.
pub(crate) struct TextBudget<'a> {
    /// The rest of [`MAX_EXPANSION`].
    left: Cell<usize>,

    /// That of the design.
    all: &'a Budget,
}

impl<'a> TextBudget<'a> {
    pub(crate) fn new(all: &'a Budget) -> Self {
        Self { left: Cell::new(if all.is_exceeded() { 0 } else { MAX_EXPANSION }), all }
    }

    /// The budget that this is part of.
    pub(crate) fn all(&self) -> &'a Budget {
        self.all
    }

    pub(crate) fn is_used_up(&self) -> bool {
        self.left.get() == 0
    }

    /// `text`, if the budget covers its length, which is then taken from it; otherwise `None`, with
    /// the budget used up. Text that is borrowed is not copied for this.
    pub(crate) fn charge<'t>(&self, text: Cow<'t, str>) -> Option<Cow<'t, str>> {
        // The design's comes first: the text can be made already, even if there is too much of it.
        let is_in_all = self.all.spend(text.len()).is_ok();
        let left = self.left.get().checked_sub(text.len());
        let left = left.filter(|_| is_in_all && !self.is_used_up());
        self.left.set(left.unwrap_or(0));
        left.map(|_| text)
    }

    /// Text made of some parts, or nothing if there is not enough memory for it in the design's
    /// budget. This is for the values of variables, which are [charged](Self::charge) next.
    pub(crate) fn join<'t>(
        &self,
        parts: impl IntoIterator<Item = &'t str, IntoIter: Clone>,
    ) -> String {
        let parts = parts.into_iter();
        let length = parts.clone().map(str::len).fold(0, usize::saturating_add);
        let Ok(_loan) = self.all.lend(length) else { return String::new() };
        let mut text = String::with_capacity(length);
        text.extend(parts);
        text
    }
}

/// Expands each `${token}` in `source` with `resolve`, leaving a token it cannot resolve as
/// `${token}`, as KiCad's `ExpandTextVars` does in its ERC context.
///
/// - A token that itself contains `${` or `@{` is expanded first, while `depth` is below
///   [`MAX_DEPTH`].
/// - `@{expression}` keeps its expression, with references inside it expanded but not
///   evaluated.
/// - An escaped reference (`\${...}` or `\@{...}`) is kept as written.
/// - An unterminated reference takes the rest of the text, and an empty one (`${}`) is dropped.
///
/// The caller reserves the memory for `source`'s own text, and `resolve` that for what it gives.
/// The result has no room for more than its text, which can be much shorter than `source`.
pub(crate) fn expand_text_vars<'v>(
    source: &str,
    depth: usize,
    resolve: &dyn Fn(&str) -> Option<Cow<'v, str>>,
) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;

    while let Some(at) = rest.find(['\\', '$', '@']) {
        let (before, found) = rest.split_at(at);
        out.push_str(before);

        // An escaped reference is copied through its closing brace.
        if let Some(inner) = found.strip_prefix('\\').and_then(strip_opening) {
            let end =
                closing_brace(inner).map_or(found.len(), |end| found.len() - inner.len() + end + 1);
            out.push_str(&found[..end]);
            rest = &found[end..];
            continue;
        }

        let Some(inner) = strip_opening(found) else {
            out.push_str(&found[..1]);
            rest = &found[1..];
            continue;
        };

        let is_expression = found.starts_with('@');
        let end = closing_brace(inner);
        let mut token = Cow::Borrowed(&inner[..end.unwrap_or(inner.len())]);
        rest = end.map_or("", |end| &inner[end + 1..]);

        if token.is_empty() {
            continue;
        }

        if (token.contains("${") || token.contains("@{")) && depth < MAX_DEPTH {
            token = Cow::Owned(expand_text_vars(&token, depth + 1, resolve));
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

    out.push_str(rest);
    out.shrink_to_fit();
    out
}

/// What comes after the `${` or `@{` that `text` starts with, if it does.
fn strip_opening(text: &str) -> Option<&str> {
    text.strip_prefix("${").or_else(|| text.strip_prefix("@{"))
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

/// Expands references in passes until none are left or `depth` exceeds [`MAX_DEPTH`], as
/// KiCad's `ResolveTextVars` does. `resolve` is given each token and the pass's depth, from
/// which nested resolution continues. Every value found is charged to `budget`; once it runs
/// out, tokens are left unresolved.
///
/// Expressions (`@{...}`) are not evaluated.
pub(crate) fn resolve_text_vars<'t, 'v>(
    source: Cow<'t, str>,
    depth: usize,
    budget: &TextBudget<'_>,
    resolve: &dyn Fn(&str, usize) -> Option<Cow<'v, str>>,
) -> Cow<'t, str> {
    let mut text = source;
    let mut depth = depth;

    while (text.contains("${") || text.contains("@{")) && !budget.is_used_up() {
        depth += 1;

        if depth > MAX_DEPTH {
            break;
        }

        let Ok(loan) = budget.all().lend_for_text(&text) else { break };
        let pass = depth;
        let expanded = expand_text_vars(&text, 0, &|token| {
            if budget.is_used_up() { None } else { budget.charge(resolve(token, pass)?) }
        });

        if expanded == text {
            break;
        }

        drop(loan);
        text = expanded.into();
    }

    text
}

/// Turns escaped references (`\${...}`, `\@{...}`) into the text they stand for, as KiCad does
/// for text it shows (`FinalizeTextVarExpansion`). A copy is charged to `budget`, and has no room
/// for more than its text. There is no text if the budget is not enough for it.
pub(crate) fn finalize<'t>(text: Cow<'t, str>, budget: &Budget) -> Cow<'t, str> {
    if !text.contains("\\${") && !text.contains("\\@{") {
        return text;
    }

    // There are two copies for a moment.
    match budget.lend(text.len()) {
        Ok(_loan) if budget.spend(text.len()).is_ok() => {
            let mut text = text.replace("\\${", "${").replace("\\@{", "@{");
            text.shrink_to_fit();
            text.into()
        }
        _ => "".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(source: &str) -> String {
        let resolve = |token: &str| match token {
            "A" => Some("1".into()),
            "B1" => Some("two".into()),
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
        assert_eq!(expand(r"é\${ü"), r"é\${ü");
        assert_eq!(expand(r"\é$@${A}\"), r"\é$@1\");
        assert_eq!(expand("${é${A}}ü"), "${é1}ü");
    }

    #[test]
    fn passes() {
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let resolve = |token: &str, depth: usize| match token {
            "A" => Some("${B}".into()),
            "B" => Some(format!("b{depth}").into()),
            "SELF" => Some("${SELF}${SELF}".into()),
            _ => None,
        };

        assert_eq!(resolve_text_vars("${A}".into(), 0, &budget, &resolve), "b2");
        assert_eq!(resolve_text_vars("${A}".into(), 5, &budget, &resolve), "${B}");
        let escaped = resolve_text_vars(r"\${A}".into(), 0, &budget, &resolve);
        assert_eq!(finalize(escaped, &all), "${A}");

        // A value that grows each pass stops at the depth limit, within the budget.
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let grown = resolve_text_vars("${SELF}".into(), 0, &budget, &resolve);
        assert_eq!(grown.len(), "${SELF}".len() * 64);
    }
}
