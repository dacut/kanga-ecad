//! Tokenizing and parsing, following KiCad's `DSNLEXER` (non-Specctra mode) in
//! `common/dsnlexer.cpp`.

use {
    crate::{
        Atom, AtomKind, Comment, Document, Item, List, ParseError, ParseErrorKind, Span, Value,
    },
    std::cell::Cell,
};

/// The deepest list nesting the parser accepts.
///
/// KiCad files nest no more than a dozen or so levels. The limit keeps hostile input from
/// building trees deep enough to overflow the stack in recursive operations such as dropping,
/// cloning, comparing, or writing.
pub const MAX_DEPTH: usize = 256;

/// Options controlling how text is parsed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ParseOptions {
    /// How quoted strings are read.
    pub strings: StringSyntax,

    /// The most memory that reading the text can take, in bytes, or `None` if there is no limit.
    /// Lists of short values take many times the memory that their text does. What a value counts
    /// as is its [`parsing_memory`](Value::parsing_memory).
    pub max_memory: Option<u64>,
}

impl ParseOptions {
    /// The default options, suitable for all KiCad files except library tables.
    pub const fn new() -> Self {
        Self { strings: StringSyntax::Standard, max_memory: None }
    }

    /// Returns these options with `strings` set.
    pub const fn with_strings(mut self, strings: StringSyntax) -> Self {
        self.strings = strings;
        self
    }

    /// Returns these options with `max_memory` set.
    pub const fn with_max_memory(mut self, bytes: u64) -> Self {
        self.max_memory = Some(bytes);
        self
    }
}

/// The syntax of quoted strings. KiCad reads most files with `DSNLEXER`, but library tables with
/// a separate PEGTL grammar whose strings differ.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum StringSyntax {
    /// `DSNLEXER`'s strings: escapes `\"`, `\\`, `\a`, `\b`, `\f`, `\n`, `\r`, `\t`, `\v`,
    /// `\x` with one or two hex digits, and `\` with one to three octal digits. A malformed `\x`
    /// yields `x`; a backslash before any other character is kept. Strings cannot span lines.
    #[default]
    Standard,

    /// Library-table strings (`fp-lib-table`, `sym-lib-table`, `design-block-lib-table`): only
    /// `\n`, `\r`, `\\`, and `\"` are escapes; a backslash before any other character is kept,
    /// so Windows paths such as `C:\libs\foo` read as written. Strings may span lines.
    ///
    /// The rest of the text is also read as KiCad's library-table grammar reads it: `#` never
    /// starts a comment, and NUL is not whitespace.
    LibraryTable,
}

/// Parses text that must contain exactly one S-expression (plus optional whitespace and top-level
/// comments, which are discarded), with default options.
pub fn parse(source: &str) -> Result<Value, ParseError> {
    parse_with(source, &ParseOptions::new())
}

/// Parses text that must contain exactly one S-expression (plus optional whitespace and top-level
/// comments, which are discarded).
pub fn parse_with(source: &str, options: &ParseOptions) -> Result<Value, ParseError> {
    let doc = parse_document_with(source, options)?;
    let mut values = doc.items.into_iter().filter_map(|item| match item {
        Item::Value(v) => Some(v),
        Item::Comment(_) => None,
    });

    let Some(first) = values.next() else {
        return Err(ParseError::new(ParseErrorKind::NoValue, source, source.len()));
    };

    if let Some(extra) = values.next() {
        let offset = extra.span().map_or(source.len(), |s| s.start);
        return Err(ParseError::new(ParseErrorKind::TrailingContent, source, offset));
    }

    Ok(first)
}

/// Parses text containing any number of top-level S-expressions and `#` comments, with default
/// options.
pub fn parse_document(source: &str) -> Result<Document, ParseError> {
    parse_document_with(source, &ParseOptions::new())
}

/// Parses text containing any number of top-level S-expressions and `#` comments.
pub fn parse_document_with(source: &str, options: &ParseOptions) -> Result<Document, ParseError> {
    let bytes = source.as_bytes();
    let mut pos = 0;

    // A '#' is only a comment if it is the first non-blank character on its line (and library
    // tables have no comments).
    let mut at_line_start = true;
    let comments = options.strings == StringSyntax::Standard;
    let space = space_for(options.strings);

    let mut items = Vec::new();

    // Open lists: offset of the '(' and the items collected so far.
    let mut stack: Vec<(usize, Vec<Value>)> = Vec::new();
    let memory_left = Cell::new(options.max_memory.unwrap_or(u64::MAX));

    // Uses up what something at an offset takes.
    let count = |bytes: u64, offset| {
        let left = memory_left.get().checked_sub(bytes);
        memory_left
            .set(left.ok_or_else(|| ParseError::new(ParseErrorKind::TooLarge, source, offset))?);
        Ok(())
    };

    loop {
        while pos < bytes.len() && space(bytes[pos]) {
            if bytes[pos] == b'\n' {
                at_line_start = true;
            }

            pos += 1;
        }

        if pos >= bytes.len() {
            break;
        }

        let start = pos;

        if comments && at_line_start && bytes[pos] == b'#' {
            let line_end = memchr(b'\n', &bytes[pos..]).map_or(bytes.len(), |i| pos + i);
            let mut text_end = line_end;

            while text_end > pos + 1 && bytes[text_end - 1] == b'\r' {
                text_end -= 1;
            }

            // KiCad ignores comments entirely; keep the ones that can be written back.
            if stack.is_empty() {
                let text = &source[pos + 1..text_end];
                count(LIST_MEMORY + text_memory(text), start)?;
                let text = text.to_owned();
                items.push(Item::Comment(Comment::parsed(text, Span::new(start, text_end))));
            }

            pos = line_end;
            continue;
        }

        at_line_start = false;

        let value = match bytes[pos] {
            b'(' => {
                if stack.len() >= MAX_DEPTH {
                    return Err(ParseError::new(ParseErrorKind::TooDeep, source, pos));
                }

                count(LIST_MEMORY, start)?;
                stack.push((pos, Vec::new()));
                pos += 1;
                continue;
            }

            b')' => {
                let Some((open, list_items)) = stack.pop() else {
                    return Err(ParseError::new(ParseErrorKind::UnexpectedCloseParen, source, pos));
                };

                pos += 1;
                Value::List(List { items: list_items, span: Some(Span::new(open, pos)) })
            }

            b'"' => {
                // Its length is only known once it was read, so that stops when it is too long.
                let max_len = usize::try_from(memory_left.get() / 2).unwrap_or(usize::MAX);
                let (text, end) = match options.strings {
                    StringSyntax::Standard => lex_string(source, pos, max_len)?,
                    StringSyntax::LibraryTable => lex_library_table_string(source, pos, max_len)?,
                };
                pos = end;
                count(ATOM_MEMORY + text_memory(&text), start)?;
                Value::Atom(Atom::parsed(AtomKind::String, text, Span::new(start, end)))
            }

            _ => {
                while pos < bytes.len() && !space(bytes[pos]) && !matches!(bytes[pos], b'(' | b')')
                {
                    pos += 1;
                }

                let token = &bytes[start..pos];
                let kind = if is_number(token) { AtomKind::Number } else { AtomKind::Symbol };
                let text = &source[start..pos];
                count(ATOM_MEMORY + text_memory(text), start)?;
                let text = text.to_owned();
                Value::Atom(Atom::parsed(kind, text, Span::new(start, pos)))
            }
        };

        match stack.last_mut() {
            Some((_, list_items)) => list_items.push(value),
            None => items.push(Item::Value(value)),
        }
    }

    if let Some(&(open, _)) = stack.last() {
        return Err(ParseError::new(ParseErrorKind::UnclosedList, source, open));
    }

    Ok(Document { items })
}

/// The most memory that a value takes in the list it is in: while that grows, there is the old room
/// and the new, which is twice as large.
const ATOM_MEMORY: u64 = 3 * size_of::<Value>() as u64;

/// The same for a list, which has room for four values at first.
const LIST_MEMORY: u64 = ATOM_MEMORY + 4 * size_of::<Value>() as u64;

/// The most memory that the text of an atom takes. It may have more room than it needs.
fn text_memory(text: &str) -> u64 {
    2 * text.len() as u64 + 8
}

impl Value {
    /// The most memory that parsing the value takes, in bytes, roughly. See
    /// [`ParseOptions::max_memory`].
    pub fn parsing_memory(&self) -> u64 {
        match self {
            Self::Atom(atom) => ATOM_MEMORY + text_memory(atom.text()),
            Self::List(list) => {
                LIST_MEMORY + list.items.iter().map(Self::parsing_memory).sum::<u64>()
            }
        }
    }
}

/// Lexes a [`StringSyntax::Standard`] string starting at the opening quote at `start`. Returns
/// the decoded contents and the offset just past the closing quote. Stops if the contents are
/// longer than `max_len` bytes.
fn lex_string(source: &str, start: usize, max_len: usize) -> Result<(String, usize), ParseError> {
    let bytes = source.as_bytes();
    let unterminated = || ParseError::new(ParseErrorKind::UnterminatedString, source, start);
    let mut buf = Vec::new();
    let mut i = start + 1;

    loop {
        if buf.len() > max_len {
            return Err(ParseError::new(ParseErrorKind::TooLarge, source, start));
        }

        match bytes.get(i).copied() {
            None | Some(b'\n') => return Err(unterminated()),

            Some(b'"') => {
                i += 1;
                break;
            }

            Some(b'\\') => {
                i += 1;

                let Some(escape) = bytes.get(i).copied() else {
                    return Err(unterminated());
                };

                i += 1;

                match escape {
                    b'"' | b'\\' => buf.push(escape),
                    b'a' => buf.push(0x07),
                    b'b' => buf.push(0x08),
                    b'f' => buf.push(0x0c),
                    b'n' => buf.push(b'\n'),
                    b'r' => buf.push(b'\r'),
                    b't' => buf.push(b'\t'),
                    b'v' => buf.push(0x0b),

                    b'x' => {
                        let (value, len) = read_digits(&bytes[i..], 2, 16);
                        buf.push(if len > 0 { value } else { b'x' });
                        i += len;
                    }

                    _ => {
                        // Not a recognized escape letter: try octal starting at this character.
                        i -= 1;
                        let (value, len) = read_digits(&bytes[i..], 3, 8);
                        buf.push(if len > 0 { value } else { b'\\' });
                        i += len;
                    }
                }
            }

            Some(b) => {
                buf.push(b);
                i += 1;
            }
        }
    }

    finish_string(source, start, buf, i)
}

/// Lexes a [`StringSyntax::LibraryTable`] string, following `QUOTED_TEXT` in KiCad's
/// `library_table_grammar.h` and its unescaping in `library_table_parser.cpp`.
fn lex_library_table_string(
    source: &str,
    start: usize,
    max_len: usize,
) -> Result<(String, usize), ParseError> {
    let bytes = source.as_bytes();
    let unterminated = || ParseError::new(ParseErrorKind::UnterminatedString, source, start);
    let mut buf = Vec::new();
    let mut i = start + 1;

    loop {
        if buf.len() > max_len {
            return Err(ParseError::new(ParseErrorKind::TooLarge, source, start));
        }

        match bytes.get(i).copied() {
            None => return Err(unterminated()),

            Some(b'"') => {
                i += 1;
                break;
            }

            Some(b'\\') => {
                let Some(escape) = bytes.get(i + 1).copied() else {
                    return Err(unterminated());
                };

                match escape {
                    b'n' => buf.push(b'\n'),
                    b'r' => buf.push(b'\r'),
                    b'\\' | b'"' => buf.push(escape),
                    _ => buf.extend_from_slice(&[b'\\', escape]),
                }

                i += 2;
            }

            Some(b) => {
                buf.push(b);
                i += 1;
            }
        }
    }

    finish_string(source, start, buf, i)
}

fn finish_string(
    source: &str,
    start: usize,
    buf: Vec<u8>,
    end: usize,
) -> Result<(String, usize), ParseError> {
    match String::from_utf8(buf) {
        Ok(text) => Ok((text, end)),
        Err(_) => Err(ParseError::new(ParseErrorKind::InvalidUtf8, source, start)),
    }
}

/// Reads up to `max` digits in `radix` from the front of `bytes`. Returns the value truncated to
/// a byte (as KiCad's `(char) strtoul(...)` does) and the number of digits consumed.
fn read_digits(bytes: &[u8], max: usize, radix: u32) -> (u8, usize) {
    let mut value = 0u32;
    let mut len = 0;

    while len < max {
        match bytes.get(len).and_then(|&b| (b as char).to_digit(radix)) {
            Some(d) => value = value * radix + d,
            None => break,
        }

        len += 1;
    }

    (value as u8, len)
}

/// Whitespace as `DSNLEXER` defines it. NUL is included because PCAD files contain it.
pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0)
}

/// Characters that end a bare token.
pub(crate) fn is_sep(b: u8) -> bool {
    is_space(b) || b == b'(' || b == b')'
}

/// Whitespace in library tables: what KiCad's PEGTL grammar ends tokens at, besides parentheses.
pub(crate) fn is_table_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t')
}

/// The whitespace of text in a given syntax.
pub(crate) fn space_for(syntax: StringSyntax) -> fn(u8) -> bool {
    match syntax {
        StringSyntax::Standard => is_space,
        StringSyntax::LibraryTable => is_table_space,
    }
}

/// `DSNLEXER::isNumber`: `[-+]?[0-9]*\.?[0-9]*([eE][-+]?[0-9]+)?`, requiring at least one digit
/// in the mantissa, and matching the whole token.
pub(crate) fn is_number(s: &[u8]) -> bool {
    let mut i = 0;
    let mut saw_number = false;

    if matches!(s.first(), Some(b'-' | b'+')) {
        i += 1;
    }

    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
        saw_number = true;
    }

    if i < s.len() && s[i] == b'.' {
        i += 1;

        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
            saw_number = true;
        }
    }

    if saw_number && i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        i += 1;
        saw_number = false;

        if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
            i += 1;
        }

        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
            saw_number = true;
        }
    }

    saw_number && i == s.len()
}

fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

#[cfg(test)]
mod tests {
    use {super::*, crate::Location};

    fn atom(src: &str) -> Atom {
        parse(src).unwrap().as_atom().unwrap().clone()
    }

    fn err(src: &str) -> ParseError {
        parse_document(src).unwrap_err()
    }

    #[test]
    fn atom_kinds() {
        assert_eq!(atom("abc").kind(), AtomKind::Symbol);
        assert_eq!(atom("1.27").kind(), AtomKind::Number);
        assert_eq!(atom("-1e-3").kind(), AtomKind::Number);
        assert_eq!(atom("0.254mm").kind(), AtomKind::Symbol);
        assert_eq!(atom("\"1.27\"").kind(), AtomKind::String);
        assert_eq!(atom("a\"b").text(), "a\"b");
    }

    #[test]
    fn nested_lists_and_spans() {
        let src = "(kicad_pcb (version 20240108)\n\t(generator \"pcbnew\"))";
        let value = parse(src).unwrap();
        let root = value.as_list().unwrap();

        assert!(root.is("kicad_pcb"));
        assert_eq!(root.span, Some(Span::new(0, src.len())));

        let version = root.child("version").unwrap();
        assert_eq!(version.args()[0].as_i64(), Some(20240108));
        assert_eq!(
            &src[version.span.unwrap().start..version.span.unwrap().end],
            "(version 20240108)"
        );

        let generator = root.child("generator").unwrap();
        assert_eq!(generator.args()[0].as_string(), Some("pcbnew"));
        assert_eq!(generator.span.unwrap().location(src), Location { line: 2, column: 2 });
    }

    #[test]
    fn whitespace_includes_nul() {
        let value = parse("(a\0b)").unwrap();
        assert_eq!(value.as_list().unwrap().items.len(), 2);
    }

    #[test]
    fn library_tables_have_no_comments() {
        // As KiCad's library-table grammar reads them: `#` is a token and NUL is not whitespace.
        let table = ParseOptions::new().with_strings(StringSyntax::LibraryTable);
        let document =
            parse_document_with("# not a comment\n(t\n  #(lib x)\n a\0b)", &table).unwrap();
        let values: Vec<String> = document.values().map(Value::to_string).collect();
        assert_eq!(values, ["#", "not", "a", "comment", "(t # (lib x) a\0b)"]);
    }

    #[test]
    fn adjacent_tokens() {
        let value = parse("(a(b)c\"d\")").unwrap();
        let items = &value.as_list().unwrap().items;
        // A '"' inside a bare token does not start a string.
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].as_symbol(), Some("c\"d\""));
    }

    #[test]
    fn string_escapes() {
        assert_eq!(atom(r#""a\"b\\c""#).text(), "a\"b\\c");
        assert_eq!(atom(r#""\a\b\f\n\r\t\v""#).text(), "\x07\x08\x0c\n\r\t\x0b");
        assert_eq!(atom(r#""\x41\x4a\x4""#).text(), "AJ\x04");
        assert_eq!(atom(r#""\xg""#).text(), "xg");
        assert_eq!(atom(r#""\101\0""#).text(), "A\0");
        assert_eq!(atom(r#""\8\q""#).text(), "\\8\\q");
        assert_eq!(atom(r#""\303\251""#).text(), "é");
        assert_eq!(atom("\"tab\there\"").text(), "tab\there");
    }

    #[test]
    fn library_table_strings() {
        let options = ParseOptions::new().with_strings(StringSyntax::LibraryTable);
        let atom = |src: &str| parse_with(src, &options).unwrap().as_atom().unwrap().clone();

        assert_eq!(atom(r#""C:\libs\foo\bar""#).text(), r"C:\libs\foo\bar");
        assert_eq!(atom(r#""a\"b\\c\nd\re""#).text(), "a\"b\\c\nd\re");
        assert_eq!(atom(r#""\t\101\x41""#).text(), r"\t\101\x41");
        assert_eq!(atom("\"two\nlines\"").text(), "two\nlines");
        assert_eq!(
            parse_with("\"abc\\", &options).unwrap_err().kind(),
            ParseErrorKind::UnterminatedString
        );
    }

    #[test]
    fn string_errors() {
        assert_eq!(err("\"abc").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("(a \"abc\ndef\")").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("(a \"abc\ndef\")").offset(), 3);
        assert_eq!(err("\"abc\\").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("\"\\xff\"").kind(), ParseErrorKind::InvalidUtf8);
    }

    #[test]
    fn paren_errors() {
        let e = err("(a (b)\n  (c");
        assert_eq!(e.kind(), ParseErrorKind::UnclosedList);
        assert_eq!(e.location(), Location { line: 2, column: 3 });

        let e = err("(a))");
        assert_eq!(e.kind(), ParseErrorKind::UnexpectedCloseParen);
        assert_eq!(e.offset(), 3);

        let deep = "(".repeat(MAX_DEPTH + 1);
        assert_eq!(err(&deep).kind(), ParseErrorKind::TooDeep);

        let ok = format!("{}{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert!(parse(&ok).is_ok());
    }

    #[test]
    fn limited_memory() {
        let text = "(a \"b\" (c 1.5 ()))";
        let value = parse(text).unwrap();
        let memory = value.parsing_memory();
        let parse =
            |text, memory| parse_document_with(text, &ParseOptions::new().with_max_memory(memory));
        assert_eq!(parse(text, memory).unwrap().values().next(), Some(&value));

        let error = parse(text, memory - 1).unwrap_err();
        assert_eq!((error.kind(), error.offset()), (ParseErrorKind::TooLarge, 14));
        assert_eq!(parse(text, 0).unwrap_err().offset(), 0);
        // Comments count too.
        assert_eq!(parse("#a", 10).unwrap_err().kind(), ParseErrorKind::TooLarge);
    }

    /// What a string has inside is limited while it is read.
    #[test]
    fn limited_strings() {
        for syntax in [StringSyntax::Standard, StringSyntax::LibraryTable] {
            let read = |text: &str, len: u64| {
                let memory = ATOM_MEMORY + 2 * len + 8;
                let options = ParseOptions::new().with_strings(syntax).with_max_memory(memory);
                parse_with(text, &options).map(|_| ()).map_err(|error| error.kind())
            };
            let text = format!("\"{}\"", "a".repeat(1_000));
            assert_eq!(read(&text, 1_000), Ok(()));
            assert_eq!(read(&text, 999), Err(ParseErrorKind::TooLarge));
            // It stops long before the end, where it would find that there is no quote.
            let unterminated = &text[..1_001];
            assert_eq!(read(unterminated, 1_000), Err(ParseErrorKind::UnterminatedString));
            assert_eq!(read(unterminated, 500), Err(ParseErrorKind::TooLarge));
        }
    }

    #[test]
    fn single_value() {
        assert_eq!(parse("  \n").unwrap_err().kind(), ParseErrorKind::NoValue);
        assert_eq!(parse("# only a comment\n").unwrap_err().kind(), ParseErrorKind::NoValue);
        let e = parse("(a) (b)").unwrap_err();
        assert_eq!(e.kind(), ParseErrorKind::TrailingContent);
        assert_eq!(e.offset(), 4);
    }

    #[test]
    fn comments() {
        let src =
            "# header\r\n(rule a\n  # inner comment (\n  (x))\n   #indented\n(b #notcomment)\n";
        let doc = parse_document(src).unwrap();

        let comments: Vec<_> = doc
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Comment(c) => Some(c.text()),
                Item::Value(_) => None,
            })
            .collect();
        assert_eq!(comments, [" header", "indented"]);

        let values: Vec<_> = doc.values().collect();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].to_string(), "(rule a (x))");
        assert_eq!(values[1].to_string(), "(b #notcomment)");
    }
}
