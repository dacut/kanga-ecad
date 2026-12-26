//! Patterns for the names of nets, matched as KiCad's `EDA_COMBINED_MATCHER` does for net classes: as
//! regular expressions and as wildcards, of which either has to match the whole name.

use {
    kanga_kicad_common::Budget,
    regex_automata::{
        meta::{Config, Regex},
        nfa::thompson::WhichCaptures,
        util::syntax,
    },
};

/// The characters that mean something in a pattern. One with none of them matches only itself.
const SPECIAL: &str = ".*+?^${}()|[]\\";

/// The largest size of a regular expression once compiled, in bytes.
const MAX_REGEX_SIZE: usize = 1 << 22;

/// The largest size of all those of a project.
pub(crate) const MAX_REGEX_BYTES: usize = 1 << 26;

/// About the most that reading a regular expression takes for each byte of it, before its size once
/// compiled is known and limited.
const READING_BYTES: usize = 512;

/// The same for a class of characters by their properties, such as `\p{L}`, which can have hundreds of
/// ranges.
const PROPERTY_BYTES: usize = 1 << 16;

/// How many times its size a regular expression takes while it is compiled, and then with what is needed
/// to match it.
const SIZES: usize = 4;

/// The longest text that an escape in a pattern is replaced with.
const MAX_ESCAPE_BYTES: usize = 80;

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
    /// Reads a pattern. `regex_bytes` is how large regular expressions may still get in all. Those that
    /// are too large only match as wildcards, as do those that `budget` is not enough for.
    pub fn new(pattern: &str, regex_bytes: &mut usize, budget: &Budget) -> Self {
        // There is a token for each character, for each of the two ways to match.
        if budget.spend_each(pattern.len(), 2 * size_of::<Token>()).is_err() {
            return Self { wildcard: Vec::new(), expression: Expression::Invalid };
        }
        let tokens = |token: fn(char) -> Token| {
            let mut tokens = Vec::with_capacity(pattern.len());
            tokens.extend(pattern.chars().map(token));
            tokens
        };
        let wildcard = tokens(|c| match c {
            '?' => Token::AnyChar,
            '*' => Token::AnyText,
            c => Token::Char(c),
        });

        let expression = if pattern.contains(|c| SPECIAL.contains(c) && c != '.') {
            regex(pattern, regex_bytes, budget).map_or(Expression::Invalid, Expression::Regex)
        } else {
            Expression::Simple(tokens(|c| match c {
                '.' => Token::AnyChar,
                c => Token::Char(c),
            }))
        };
        Self { wildcard, expression }
    }

    pub fn matches(&self, name: &str) -> bool {
        matches(&self.wildcard, name)
            || match &self.expression {
                Expression::Invalid => false,
                Expression::Simple(tokens) => matches(tokens, name),
                // An alternative (`a|b`) might not start or end with the name, and KiCad only looks
                // at the start.
                Expression::Regex(regex) => {
                    regex.find(name.as_bytes()).is_some_and(|found| found.start() == 0)
                }
            }
    }
}

/// Reads a pattern as a regular expression, if it is one and there is enough memory for it.
fn regex(pattern: &str, bytes: &mut usize, budget: &Budget) -> Option<Regex> {
    // There are two lists of characters and the source, which can have two for each in the pattern, and
    // up to three times as much while they grow.
    let escapes = pattern.matches('\\').count().saturating_mul(3 * MAX_ESCAPE_BYTES);
    let copies = (pattern.len() + 2).saturating_mul(3 * 2 * (2 * size_of::<char>() + 1));
    let _copies = budget.lend(copies.saturating_add(escapes)).ok()?;
    let source = regex_source(pattern)?;

    let properties = [r"\p", r"\P"].map(|class| source.matches(class).count());
    let properties = (properties[0] + properties[1]).saturating_mul(PROPERTY_BYTES);
    let _reading =
        budget.lend(source.len().saturating_mul(READING_BYTES).saturating_add(properties)).ok()?;
    compile(&source, bytes, budget)
}

/// Compiles a regular expression, and takes what it needs, or up to four times that, from `bytes`.
///
/// The `regex` crate always keeps what each group in it matches, for each of its states, which takes
/// gigabytes if there are thousands of groups. Only the whole match is needed here, so this uses what
/// is behind that crate.
fn compile(source: &str, bytes: &mut usize, budget: &Budget) -> Option<Regex> {
    // What the other engines could keep to be faster has limits of its own, or none.
    let config = Config::new().utf8_empty(false).which_captures(WhichCaptures::Implicit);
    let config = config.auto_prefilter(false).hybrid(false).dfa(false);
    let config = config.onepass(false).backtrack(false);

    // The size is only known to be below the limit, so this tries larger and larger ones.
    let mut size = 1 << 10;
    while size <= MAX_REGEX_SIZE.min(*bytes) {
        let _compiling = budget.lend(SIZES * size).ok()?;
        let config = config.clone().nfa_size_limit(Some(size));
        let syntax = syntax::Config::new().utf8(false);
        match Regex::builder().configure(config).syntax(syntax).build(source) {
            Ok(regex) => {
                *bytes -= size;
                budget.spend(SIZES * regex.memory_usage()).ok()?;
                return Some(regex);
            }
            Err(error) if error.size_limit().is_some() => size *= 4,
            Err(_) => return None,
        }
    }
    None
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
///
/// Like KiCad, this leaves out the `$` at the end if the pattern ends with one, even if that is `\$`,
/// which is not an anchor.
fn regex_source(pattern: &str) -> Option<String> {
    let start = if pattern.starts_with('^') { "" } else { "^" };
    let end = if pattern.ends_with('$') { "" } else { "$" };
    let chars = escape_quoted(&format!("{start}{pattern}{end}"));

    let mut source = String::with_capacity(chars.len() + 8);
    let mut in_class = false;
    let mut range = Range::Closed;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        at += 1;
        match c {
            '\\' => {
                let escaped = next?;
                at += 1;
                let kind = kind_of_characters(escaped);
                if kind.is_some() || matches!(escaped, 'p' | 'P') {
                    if range == Range::Started && in_class {
                        return None;
                    }
                    range = Range::AfterKind;
                }
                if let Some(kind) = kind {
                    source.push_str(kind);
                    continue;
                }
                let assertion = match escaped {
                    _ if in_class => None,
                    'b' => Some(r"(?-u:\b)"),
                    'B' => Some(r"(?-u:\B)"),
                    'G' => Some(r"\A"),
                    'Z' => Some(r"\z"),
                    'N' => Some(r"[^\n]"),
                    'R' => Some(r"(?:\r\n|[\n-\r\u{85}\u{2028}\u{2029}])"),
                    _ => None,
                };
                if let Some(assertion) = assertion {
                    source.push_str(assertion);
                    continue;
                }
                // What belongs to it, as in `\p{L}` and `\x41`.
                let length = match escaped {
                    'p' | 'P' if chars.get(at) == Some(&'{') => {
                        chars[at..].iter().position(|&c| c == '}')? + 1
                    }
                    'p' | 'P' => 1,
                    'x' if is_hex(&chars[at..], 2) => 2,
                    'u' if is_hex(&chars[at..], 4) => 4,
                    _ => 0,
                };
                // Without a number, `x` and `u` are only letters, and `\<` would be the edge of a word.
                if length > 0 || !matches!(escaped, '<' | '>' | 'x' | 'u' | 'U') {
                    source.push('\\');
                }
                source.push(escaped);
                source.extend(chars.get(at..at + length)?);
                at += length;
                if !matches!(escaped, 'p' | 'P') {
                    range = range.after_character();
                }
            }

            // In a class, these do not mean anything in PCRE.
            '-' if in_class && range == Range::AfterKind && next != Some(']') => return None,
            '-' if in_class && range == Range::Open && next != Some(']') => {
                range = Range::Started;
                source.push('-');
            }
            '[' if in_class && next == Some(':') => {
                // The name of a kind of characters, such as `[:digit:]`.
                let length = chars[at..].iter().position(|&c| c == ']')?;
                source.push('[');
                source.extend(&chars[at..=at + length]);
                at += length + 1;
                if range == Range::Started {
                    return None;
                }
                range = Range::AfterKind;
            }
            '[' | '&' | '~' | '-' if in_class => {
                source.extend(['\\', c]);
                range = range.after_character();
            }
            ']' if in_class => {
                in_class = false;
                source.push(']');
            }
            _ if in_class => {
                source.push(c);
                range = range.after_character();
            }

            '[' => {
                in_class = true;
                range = Range::Closed;
                source.push('[');
                if next == Some('^') {
                    source.push('^');
                    at += 1;
                }
                // This does not end the class if it comes first.
                if chars.get(at) == Some(&']') {
                    source.push_str("\\]");
                    range = Range::Open;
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

/// What a hyphen in a class of characters would be, by what is before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Range {
    /// Only itself: it is the first in the class, or follows a range.
    Closed,

    /// An error, unless it is the last in the class: it follows a kind of characters, such as `\d`.
    AfterKind,

    /// It makes a range that starts with the character before it.
    Open,

    /// The end of a range: it follows the hyphen of one.
    Started,
}

impl Range {
    fn after_character(self) -> Self {
        if self == Self::Started { Self::Closed } else { Self::Open }
    }
}

/// The characters of a pattern, with a backslash before each of those that `\Q` and `\E` quote, if they
/// could mean something.
fn escape_quoted(pattern: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(pattern.len());
    let mut in_quotes = false;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some('E')) => {
                chars.next();
                in_quotes = false;
            }
            (c, _) if in_quotes => {
                if c.is_ascii_punctuation() {
                    out.push('\\');
                }
                out.push(c);
            }
            ('\\', Some('Q')) => {
                chars.next();
                in_quotes = true;
            }
            ('\\', Some(_)) => {
                out.push(c);
                out.extend(chars.next());
            }
            _ => out.push(c),
        }
    }
    out
}

/// The characters that `\d` and the like stand for. For KiCad, `\d`, `\w`, and `\s` are only those of
/// ASCII.
fn kind_of_characters(escaped: char) -> Option<&'static str> {
    Some(match escaped {
        'd' => "[0-9]",
        'D' => "[^0-9]",
        'w' => "[0-9A-Za-z_]",
        'W' => "[^0-9A-Za-z_]",
        's' => r"[ \t-\r]",
        'S' => r"[^ \t-\r]",
        'h' => r"[ \t\u{A0}\u{1680}\u{180E}\u{2000}-\u{200A}\u{202F}\u{205F}\u{3000}]",
        'H' => r"[^ \t\u{A0}\u{1680}\u{180E}\u{2000}-\u{200A}\u{202F}\u{205F}\u{3000}]",
        'v' => r"[\n-\r\u{85}\u{2028}\u{2029}]",
        'V' => r"[^\n-\r\u{85}\u{2028}\u{2029}]",
        _ => return None,
    })
}

fn is_hex(rest: &[char], length: usize) -> bool {
    rest.get(..length).is_some_and(|digits| digits.iter().all(char::is_ascii_hexdigit))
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
        let compiled = Pattern::new(pattern, &mut MAX_REGEX_BYTES.clone(), &Budget::unlimited());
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
        check(r"[A-Z]\p{L}[\x41\p{Nd}]", &["AbA", "Zé7"], &["A7A", "AbB"]);
        check("D[--A]", &["D-", "D0", "DA"], &["D", "DB", "D+"]);
        check("D[+--]", &["D+", "D,", "D-"], &["D."]);
        check("D[a-c-e]", &["Da", "Db", "D-", "De"], &["Dd"]);
        check("D[a-]", &["Da", "D-"], &["Db"]);
        check(r"D[\d-]", &["D5", "D-"], &["D"]);
        check(r"D[\]-_]", &["D]", "D^", "D_"], &["D-"]);
        check(r"D[\x41-\u0043]", &["DB"], &["D4", "D-", "Dx"]);
        check(r"D\w[^\w]\s", &["D1- ", "D_é\t"], &["Dé- ", "D1a ", "D1--"]);
        // Without two digits, this is the letter `x`.
        check(r"D[\x{4}]\x{3}\U", &["DxxxxU", "D{xxxU"], &["D\u{4}\u{3}U"]);
        check(r"D\QA+B\E.*", &["DA+B", "DA+B7"], &["DAAB"]);
        // The end of this is quoted too.
        check(r"D\QA+B", &["DA+B$", "DA+B$x"], &["DA+B"]);
        check(r"D[1\Q]-_\E]", &["D]", "D-", "D1"], &["D^", "DE"]);
        check(r"D\E\QAB\E+", &["DABB"], &["DABAB"]);
        check(r"D1\b.*", &["D1", "D1é", "D1-"], &["D1a", "D11"]);
        check(r"D1\B.*", &["D1a"], &["D1", "D1é", "D1-"]);
        check(r"D\h\H\V", &["D\u{A0}ab", "D ab"], &["D  b", "Dhab", "D a\u{B}"]);
        check(r"D[1\h]\v?\N\R?", &["D\ta", "D1\u{B}a\n"], &["Dha", "D1"]);
        check(r"\GD\Z", &["D"], &["Dx"]);
        // Kinds of characters cannot be next to the hyphen of a range.
        for pattern in [r"D[\d-z]", r"D[a-\d]", r"D[\p{L}-z]", "D[[:digit:]-z]", "D[a-[:digit:]]"] {
            check(pattern, &[pattern], &["D5", "D-", "Da", "Dz"]);
        }
        check("D[]-_]", &["D]", "D^", "D_"], &["D-", "Da"]);
        // As in KiCad, this has no anchor at the end.
        check(r"/NET\$", &["/NET$", "/NET$extra"], &["/NET", "x/NET$"]);
        // What this starts with is enough.
        check("a|b", &["a", "ax"], &["xb"]);
        // These are not regular expressions, but still wildcards.
        check("(A*", &["(A", "(Ab"], &["A"]);
        check(r"A*\", &[r"A\", r"Ab\"], &["A"]);
        check("(a{1000}){1000}*", &["(a{1000}){1000}"], &["aaa"]);
    }

    /// What takes too much to read is not read at all, however small it would be once compiled.
    #[test]
    fn memory() {
        for escaped in ('A'..='z').filter_map(kind_of_characters) {
            assert!(escaped.len() <= MAX_ESCAPE_BYTES, "{escaped}");
        }
        for (part, count, fits) in
            [("[a]", 200, true), (r"\h", 200, false), (r"\PL", 20, false), ("a{0}", 2_000, false)]
        {
            let budget = Budget::new(1 << 20);
            let pattern = part.repeat(count);
            let pattern = Pattern::new(&pattern, &mut MAX_REGEX_BYTES.clone(), &budget);
            let is_regex = matches!(pattern.expression, Expression::Regex(_));
            assert_eq!((is_regex, budget.is_exceeded()), (fits, !fits), "{part}");
        }
    }

    /// Regular expressions share a limit.
    #[test]
    fn sizes() {
        let mut left = MAX_REGEX_BYTES;
        let budget = Budget::unlimited();
        Pattern::new(r"/D\d[0-7]", &mut left, &budget);
        assert!(MAX_REGEX_BYTES - left <= 1 << 14, "{left}");
        let is_regex = |pattern: &Pattern| matches!(pattern.expression, Expression::Regex(_));
        let large: Vec<Pattern> =
            (0..100).map(|_| Pattern::new("[A-Z]{10000}", &mut left, &budget)).collect();
        let count = large.iter().filter(|pattern| is_regex(pattern)).count();
        assert!((1..100).contains(&count), "{count}");
    }

    #[test]
    fn literals() {
        assert!(is_literal("GND") && is_literal("Net-_R1_") && is_literal("/D0"));
        assert!(!is_literal("") && !is_literal("/D.") && !is_literal("V?"));
    }
}
