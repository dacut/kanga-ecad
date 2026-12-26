use {
    crate::Location,
    std::{error::Error, fmt},
};

/// An error encountered while parsing S-expression text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseError {
    kind: ParseErrorKind,
    offset: usize,
    location: Location,
}

impl ParseError {
    pub(crate) fn new(kind: ParseErrorKind, source: &str, offset: usize) -> Self {
        Self { kind, offset, location: Location::of(source, offset) }
    }

    /// What went wrong.
    pub fn kind(&self) -> ParseErrorKind {
        self.kind
    }

    /// Byte offset in the source where the problem was detected.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Line and column in the source where the problem was detected.
    pub fn location(&self) -> Location {
        self.location
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.location, self.kind)
    }
}

impl Error for ParseError {}

/// The kind of a [`ParseError`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ParseErrorKind {
    /// A quoted string was not closed before the end of its line. The error offset points at the
    /// opening quote.
    UnterminatedString,

    /// The escape sequences in a quoted string decoded to bytes that are not valid UTF-8. The
    /// error offset points at the opening quote.
    InvalidUtf8,

    /// A `)` appeared with no matching `(`.
    UnexpectedCloseParen,

    /// The input ended while a list was still open. The error offset points at the innermost
    /// unclosed `(`.
    UnclosedList,

    /// Lists were nested more than [`MAX_DEPTH`](crate::MAX_DEPTH) levels deep.
    TooDeep,

    /// [`parse`](crate::parse) found no value in the input.
    NoValue,

    /// [`parse`](crate::parse) found more than one top-level value. The error offset points at
    /// the second one.
    TrailingContent,

    /// Reading the text takes more memory than
    /// [`ParseOptions::max_memory`](crate::ParseOptions::max_memory).
    TooLarge,
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnterminatedString => "unterminated quoted string",
            Self::InvalidUtf8 => "quoted string escapes produce invalid UTF-8",
            Self::UnexpectedCloseParen => "unexpected ')'",
            Self::UnclosedList => "unclosed '('",
            Self::TooDeep => "lists nested too deeply",
            Self::NoValue => "expected an S-expression",
            Self::TrailingContent => "unexpected content after S-expression",
            Self::TooLarge => "too large to read with the memory allowed",
        })
    }
}

/// An error building an atom or comment from text that cannot be written and read back as the
/// same kind of token.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BuildError {
    /// The text is not a valid bare symbol.
    InvalidSymbol(String),

    /// The text is not a valid number.
    InvalidNumber(String),

    /// The text cannot appear in a comment (it contains a line break).
    InvalidComment(String),

    /// A top-level symbol starting with `#` has no value before it on its line, so it would be
    /// written at the start of a line, where it reads back as a comment.
    CommentLikeSymbol(String),

    /// A comment cannot be written in a library table, whose grammar has none: it would read
    /// back as values.
    CommentInLibraryTable(String),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSymbol(s) => write!(f, "invalid symbol: {s:?}"),
            Self::InvalidNumber(s) => write!(f, "invalid number: {s:?}"),
            Self::InvalidComment(s) => write!(f, "invalid comment: {s:?}"),
            Self::CommentLikeSymbol(s) => {
                write!(f, "top-level symbol {s:?} would be written as a comment")
            }
            Self::CommentInLibraryTable(s) => {
                write!(f, "library tables cannot hold comments, such as {s:?}")
            }
        }
    }
}

impl Error for BuildError {}
