//! Filters, matched as KiCad's `EDA_COMBINED_MATCHER` matches in its search context: as a
//! regular expression (if written as one), as a wildcard pattern, or as plain text.

/// A filter pattern, lowercased, ready to match lowercased text.
#[derive(Clone, Debug)]
pub(crate) struct Matcher {
    pattern: String,
    wildcard: Vec<char>,
    #[cfg(feature = "regex")]
    regex: Option<regex::Regex>,
}

impl Matcher {
    /// A matcher for `pattern` (lowercased, as KiCad lowercases filters).
    pub fn new(pattern: &str) -> Self {
        let pattern = pattern.to_lowercase();

        Self {
            wildcard: pattern.chars().collect(),
            #[cfg(feature = "regex")]
            regex: explicit_regex(&pattern).and_then(|source| regex::Regex::new(&source).ok()),
            pattern,
        }
    }

    /// Whether the (lowercased) `text` matches anywhere.
    pub fn find(&self, text: &str) -> bool {
        #[cfg(feature = "regex")]
        if self.regex.as_ref().is_some_and(|regex| regex.is_match(text)) {
            return true;
        }

        text.contains(&self.pattern) || wildcard_search(&self.wildcard, text)
    }
}

/// The regular expression a filter spells out: `^...$` as written, or `/.../` (closing slash
/// optional). Other filters are not regular expressions.
#[cfg(feature = "regex")]
fn explicit_regex(pattern: &str) -> Option<String> {
    if pattern.starts_with('^') && pattern.ends_with('$') {
        Some(pattern.to_owned())
    } else {
        let inner = pattern.strip_prefix('/')?;
        Some(inner.strip_suffix('/').unwrap_or(inner).to_owned())
    }
}

/// Whether `pattern`, with `?` matching any character and `*` any run of them, matches
/// somewhere in `text`.
fn wildcard_search(pattern: &[char], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();

    // reachable[i]: the pattern so far can end just before text[i]. Any start is allowed.
    let mut reachable = vec![true; text.len() + 1];

    for &p in pattern {
        let mut next = vec![false; text.len() + 1];

        match p {
            '*' => {
                let mut seen = false;

                for (i, slot) in next.iter_mut().enumerate() {
                    seen |= reachable[i];
                    *slot = seen;
                }
            }
            _ => {
                for i in 0..text.len() {
                    if reachable[i] && (p == '?' || p == text[i]) {
                        next[i + 1] = true;
                    }
                }
            }
        }

        reachable = next;

        if !reachable.contains(&true) {
            return false;
        }
    }

    reachable.contains(&true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        let matches = |pattern: &str, text: &str| Matcher::new(pattern).find(&text.to_lowercase());

        assert!(matches("10K", "R 10k 1%"));
        assert!(matches("r?", "R1"));
        assert!(matches("c*uf", "C1 100uF"));
        assert!(!matches("c*uf", "R1"));
        assert!(matches("", "anything"));
        assert!(!matches("x", ""));
        #[cfg(feature = "regex")]
        {
            assert!(matches("/^r[0-9]+$/", "R12"));
            assert!(!matches("/^r[0-9]+$/", "U12"));
            assert!(matches("^u1$", "U1"));
        }
    }
}
