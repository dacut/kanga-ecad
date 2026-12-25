//! KiCad's text markup: `^{superscript}`, `_{subscript}`, and `~{overbar}`.
//!
//! Marks may be nested. One that is never closed is ordinary text. So is anything in a web address
//! outside marks, up to the next space.

/// What a mark does to the text inside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mark {
    /// `^{...}`.
    Superscript,

    /// `_{...}`.
    Subscript,

    /// `~{...}`.
    Overbar,
}

impl Mark {
    /// The character that comes before the mark's opening brace.
    pub(crate) const fn symbol(self) -> char {
        match self {
            Self::Superscript => '^',
            Self::Subscript => '_',
            Self::Overbar => '~',
        }
    }

    const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            b'^' => Some(Self::Superscript),
            b'_' => Some(Self::Subscript),
            b'~' => Some(Self::Overbar),
            _ => None,
        }
    }
}

/// A piece of marked-up text.
///
/// A flat list of these stands in for a tree, so that deeply nested marks cannot exhaust the stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Piece<'a> {
    /// The start of a mark.
    Open(Mark),

    /// Text without marks in it. Never empty.
    Text(&'a str),

    /// The end of the last open mark.
    Close,
}

/// Splits text at its marks. Marks with nothing in them are left out.
pub(crate) fn parse(text: &str) -> Vec<Piece<'_>> {
    let bytes = text.as_bytes();
    let ends = mark_ends(bytes);
    let mark_at = |at: usize| {
        let end = *ends.get(at)?;
        if end == NOT_CLOSED { None } else { Mark::from_byte(bytes[at]) }
    };

    let mut pieces = Vec::new();
    let mut open = 0;
    let mut start = 0;
    let mut at = 0;

    while at < bytes.len() {
        if let Some(mark) = mark_at(at) {
            push_text(&mut pieces, &text[start..at]);
            pieces.push(Piece::Open(mark));
            open += 1;
            at += 2;
            start = at;
        } else if open > 0 && bytes[at] == b'}' {
            push_text(&mut pieces, &text[start..at]);
            open -= 1;
            at += 1;
            start = at;

            if matches!(pieces.last(), Some(Piece::Open(_))) {
                pieces.pop();
            } else {
                pieces.push(Piece::Close);
            }
        } else if open > 0
            && let Some(end) = escape_end(bytes, at)
        {
            at = end;
        } else if open == 0
            && let Some(end) = url_end(bytes, at)
        {
            push_text(&mut pieces, &text[start..at]);
            push_text(&mut pieces, &text[at..end]);
            at = end;
            start = at;
        } else {
            at += 1;
        }
    }

    push_text(&mut pieces, &text[start..]);
    pieces
}

fn push_text<'a>(pieces: &mut Vec<Piece<'a>>, text: &'a str) {
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
}

/// In [`mark_ends`], a position where no mark starts, or one that is not closed.
const NOT_CLOSED: usize = usize::MAX;

/// For each position, where the mark starting there ends, or [`NOT_CLOSED`]. Empty if the text has
/// no marks.
///
/// Whether a mark is closed depends on whether those inside it are. Working backwards settles the
/// inner ones first, so this takes time proportional to the text's length however they are nested.
fn mark_ends(bytes: &[u8]) -> Vec<usize> {
    if !bytes.windows(2).any(|pair| pair[1] == b'{' && Mark::from_byte(pair[0]).is_some()) {
        return Vec::new();
    }

    let mut ends = vec![NOT_CLOSED; bytes.len()];

    // For each position, taken to be inside a mark, where that mark ends.
    let mut closes = vec![NOT_CLOSED; bytes.len() + 1];

    for at in (0..bytes.len()).rev() {
        if Mark::from_byte(bytes[at]).is_some() && bytes.get(at + 1) == Some(&b'{') {
            ends[at] = closes[at + 2];
        }

        closes[at] = if bytes[at] == b'}' {
            at + 1
        } else if ends[at] != NOT_CLOSED {
            closes[ends[at]]
        } else if let Some(end) = escape_end(bytes, at) {
            closes[end]
        } else {
            closes[at + 1]
        };
    }

    ends
}

/// The end of an escape such as `{slash}` starting at a position. Its closing brace does not close
/// the mark around it.
fn escape_end(bytes: &[u8], at: usize) -> Option<usize> {
    let name = bytes[at..].strip_prefix(b"{")?;
    let len = name.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
    let closed = len > 0 && !name[0].is_ascii_digit() && name.get(len) == Some(&b'}');
    closed.then_some(at + len + 2)
}

/// The end of a web address starting at a position.
fn url_end(bytes: &[u8], at: usize) -> Option<usize> {
    let rest = &bytes[at..];
    let address = rest.strip_prefix(b"http://").or_else(|| rest.strip_prefix(b"https://"))?;
    let len = address.iter().take_while(|b| **b != b' ').count();
    (len > 0).then_some(bytes.len() - address.len() + len)
}

#[cfg(test)]
mod tests {
    use {super::*, Mark::*, Piece::*};

    #[test]
    fn plain_text() {
        assert_eq!(parse(""), []);
        assert_eq!(parse("a_b^c~d {e}"), [Text("a_b^c~d {e}")]);
        assert_eq!(parse("é{"), [Text("é{")]);
    }

    #[test]
    fn marks() {
        assert_eq!(
            parse("V_{CC}+x^{2}~{CS}"),
            [
                Text("V"),
                Open(Subscript),
                Text("CC"),
                Close,
                Text("+x"),
                Open(Superscript),
                Text("2"),
                Close,
                Open(Overbar),
                Text("CS"),
                Close,
            ]
        );
    }

    #[test]
    fn nested_marks() {
        assert_eq!(
            parse("~{A_{0}é}"),
            [Open(Overbar), Text("A"), Open(Subscript), Text("0"), Close, Text("é"), Close]
        );
    }

    #[test]
    fn unclosed_marks_are_text() {
        assert_eq!(parse("~{A"), [Text("~{A")]);
        assert_eq!(parse("~{A_{0}"), [Text("~{A"), Open(Subscript), Text("0"), Close]);

        // The first brace closes the inner mark, so the outer one is never closed.
        assert_eq!(parse("_{~{A} b"), [Text("_{"), Open(Overbar), Text("A"), Close, Text(" b")]);
    }

    #[test]
    fn empty_marks_are_dropped() {
        assert_eq!(parse("a~{}b"), [Text("a"), Text("b")]);
        assert_eq!(parse("~{_{}^{}}"), []);
    }

    #[test]
    fn escapes_do_not_close_marks() {
        assert_eq!(parse("~{RD{slash}WR}"), [Open(Overbar), Text("RD{slash}WR"), Close]);
        assert_eq!(parse("~{a{b}"), [Text("~{a{b}")]);
        assert_eq!(parse("~{a{1}}"), [Open(Overbar), Text("a{1"), Close, Text("}")]);
    }

    #[test]
    fn web_addresses_hold_no_marks() {
        assert_eq!(
            parse("see http://x/~{a} ~{b}"),
            [Text("see "), Text("http://x/~{a}"), Text(" "), Open(Overbar), Text("b"), Close]
        );
        assert_eq!(parse("https:// ~{b}"), [Text("https:// "), Open(Overbar), Text("b"), Close]);
        assert_eq!(parse("~{http://x}"), [Open(Overbar), Text("http://x"), Close]);
    }

    /// Trying each mark by reading ahead would take exponential time here, and following the
    /// nesting with function calls would exhaust the stack.
    #[test]
    fn hostile_nesting() {
        let unclosed = "~{".repeat(200_000);
        assert_eq!(parse(&unclosed), [Text(&unclosed)]);

        let closed = format!("{}x{}", "~{".repeat(200_000), "}".repeat(200_000));
        assert_eq!(parse(&closed).len(), 400_001);
    }
}
