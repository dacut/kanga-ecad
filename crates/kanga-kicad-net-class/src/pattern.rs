//! Patterns for the names of nets, matched as KiCad's `EDA_COMBINED_MATCHER` does for net classes: as
//! regular expressions and as wildcards, of which either has to match the whole name.

use regex::{Regex, RegexBuilder};

/// The characters that mean something in a pattern. One with none of them matches only itself.
const SPECIAL: &str = ".*+?^${}()|[]/\\";

/// The largest size of a regular expression once compiled, in bytes.
const MAX_REGEX_SIZE: usize = 1 << 22;

/// Whether a pattern only matches the name that is the same.
pub(crate) fn is_literal(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.contains(|c| SPECIAL.contains(c))
}

/// A pattern for the names of nets.
#[derive(Clone, Debug)]
pub(crate) struct Pattern {
    wildcard: Vec<Token>,
    expression: Expression,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Token {
    Char(char),
    AnyChar,
    AnyText,
}

/// A pattern as a regular expression.
#[derive(Clone, Debug)]
enum Expression {
    /// It is not one.
    Invalid,

    /// It has only characters and dots.
    Simple(Vec<Token>),

    Regex(Regex),
}

impl Pattern {
    pub fn new(pattern: &str) -> Self {
        let wildcard = pattern.chars().map(|c| match c {
            '?' => Token::AnyChar,
            '*' => Token::AnyText,
            c => Token::Char(c),
        });

        let expression = if pattern.contains(|c| SPECIAL.contains(c) && c != '.' && c != '/') {
            regex_source(pattern)
                .and_then(|source| {
                    RegexBuilder::new(&source).size_limit(MAX_REGEX_SIZE).build().ok()
                })
                .map_or(Expression::Invalid, Expression::Regex)
        } else {
            let tokens = pattern.chars().map(|c| match c {
                '.' => Token::AnyChar,
                c => Token::Char(c),
            });
            Expression::Simple(tokens.collect())
        };
        Self { wildcard: wildcard.collect(), expression }
    }

    pub fn matches(&self, name: &str) -> bool {
        matches(&self.wildcard, name)
            || match &self.expression {
                Expression::Invalid => false,
                Expression::Simple(tokens) => matches(tokens, name),
                // An alternative (`a|b`) might not start or end with the name, and KiCad only looks
                // at the start.
                Expression::Regex(regex) => {
                    regex.find(name).is_some_and(|found| found.start() == 0)
                }
            }
    }
}

fn matches(tokens: &[Token], name: &str) -> bool {
    let mut rest = name.chars();
    let mut at = 0;
    // Where to go on from if what follows the last `AnyText` does not match: with one more character
    // in that.
    let mut retry = None;

    loop {
        let after = rest.clone();
        let is_match = match (tokens.get(at), rest.next()) {
            (Some(Token::AnyText), _) => {
                rest = after;
                retry = Some((at + 1, rest.clone()));
                true
            }
            (Some(Token::AnyChar), Some(_)) => true,
            (Some(Token::Char(expected)), Some(c)) => *expected == c,
            (None, None) => return true,
            _ => false,
        };
        if is_match {
            at += 1;
            continue;
        }

        let Some((next, from)) = &mut retry else { return false };
        if from.next().is_none() {
            return false;
        }
        (at, rest) = (*next, from.clone());
    }
}

/// The pattern in the syntax of the `regex` crate, which differs in places from that of PCRE, which
/// KiCad uses. Gives `None` for some of those that are not valid in PCRE; the rest are not valid in
/// either.
fn regex_source(pattern: &str) -> Option<String> {
    let start = if pattern.starts_with('^') { "" } else { "^" };
    let end = if pattern.ends_with('$') { "" } else { "$" };
    let chars: Vec<char> = format!("{start}{pattern}{end}").chars().collect();

    let mut source = String::with_capacity(chars.len() + 8);
    let mut in_class = false;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        at += 1;
        match c {
            '\\' => {
                let escaped = next?;
                at += 1;
                // These would be the edges of words.
                if !matches!(escaped, '<' | '>') {
                    source.push('\\');
                }
                source.push(escaped);
            }

            // In a class, these do not mean anything in PCRE.
            '[' if in_class && next != Some(':') => source.push_str("\\["),
            '&' | '~' if in_class => source.extend(['\\', c]),
            '-' if in_class && source.ends_with('-') => source.push_str("\\-"),
            '[' if in_class => {
                // The name of a kind of characters, such as `[:digit:]`.
                let length = chars[at..].iter().position(|&c| c == ']')?;
                source.push('[');
                source.extend(&chars[at..=at + length]);
                at += length + 1;
            }
            ']' if in_class => {
                in_class = false;
                source.push(']');
            }
            _ if in_class => source.push(c),

            '[' => {
                in_class = true;
                source.push('[');
                if next == Some('^') {
                    source.push('^');
                    at += 1;
                }
                // This does not end the class if it comes first.
                if chars.get(at) == Some(&']') {
                    source.push_str("\\]");
                    at += 1;
                }
            }

            // Other braces, as in `{slash}`, are just that.
            '{' if !is_repetition(&chars[at..]) => source.push_str("\\{"),
            '^' | '$' => {
                let repeats = match next {
                    Some('*' | '+' | '?') => true,
                    Some('{') => is_repetition(&chars[at + 1..]),
                    _ => false,
                };
                if repeats {
                    return None;
                }
                source.push(c);
            }
            c => source.push(c),
        }
    }
    Some(source)
}

/// Whether what follows a brace makes it a number of repetitions, such as `{2}` or `{1,3}`.
fn is_repetition(rest: &[char]) -> bool {
    let digits = |rest: &[char]| rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let first = digits(rest);
    let rest = &rest[first..];
    first > 0
        && match rest {
            ['}', ..] => true,
            [',', rest @ ..] => rest.get(digits(rest)) == Some(&'}'),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(pattern: &str, matching: &[&str], others: &[&str]) {
        let compiled = Pattern::new(pattern);
        for name in matching {
            assert!(compiled.matches(name), "{pattern} does not match {name}: {compiled:?}");
        }
        for name in others {
            assert!(!compiled.matches(name), "{pattern} matches {name}: {compiled:?}");
        }
    }

    #[test]
    fn wildcards() {
        check("+?V", &["+5V"], &["+V", "+12V", "x+5V", "+5Vx"]);
        check("*1V*", &["+1V8", "1V", "/a/1Vb"], &["V", "+1", "1"]);
        check("/A*/*B", &["/A/B", "/Ax/y/B", "/A/BxB"], &["/A/Bx", "A/B"]);
        check("*", &["", "anything"], &[]);
        check("**a*b", &["ab", "xxaxbb"], &["a", "ba"]);
        check("a.b", &["a.b", "axb"], &["ab", "a..b"]);
        // A quantifier with nothing to repeat is an error, so this is only a wildcard.
        check("?ASN", &["RASN", "?ASN"], &["ASN"]);
        check("*é?", &["éé", "xéx"], &["é", "éxx"]);
    }

    #[test]
    fn expressions() {
        check(r"D\d+", &["D0", "D12"], &["D", "xD0", "D0x"]);
        check("^/(CS|WR)$", &["/CS", "/WR"], &["/C", "/CSx"]);
        check("CLK[+-]", &["CLK+", "CLK-"], &["CLK"]);
        check("D[]x]", &["D]", "Dx"], &["D"]);
        check("D[^[:digit:]]", &["Dx"], &["D1"]);
        check("D[a[&~]", &["D[", "D&", "D~", "Da"], &["Db"]);
        check("(A{2}|/B{slash}C)", &["AA", "/B{slash}C"], &["A", "B"]);
        check(r"\<A\>.*", &["<A>", "<A>b"], &["A"]);
        // What this starts with is enough.
        check("a|b", &["a", "ax"], &["xb"]);
        // These are not regular expressions, but still wildcards.
        check("(A*", &["(A", "(Ab"], &["A"]);
        check(r"A*\", &[r"A\", r"Ab\"], &["A"]);
        check("(a{1000}){1000}*", &["(a{1000}){1000}"], &["aaa"]);
    }

    #[test]
    fn literals() {
        assert!(is_literal("GND") && is_literal("Net-_R1_"));
        assert!(!is_literal("") && !is_literal("/GND") && !is_literal("V?"));
    }
}
