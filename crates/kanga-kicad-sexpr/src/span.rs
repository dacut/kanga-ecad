use std::fmt;

/// A half-open byte range `start..end` into the source text a node was parsed from.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Span {
    /// Byte offset of the first byte of the node.
    pub start: usize,

    /// Byte offset one past the last byte of the node.
    pub end: usize,
}

impl Span {
    /// Creates a span covering `start..end`.
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The length of the span in bytes (zero if `end` is before `start`).
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Returns `true` if the span covers no bytes.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The line and column where this span starts within `source`.
    ///
    /// `source` must be the text the span was produced from.
    pub fn location(&self, source: &str) -> Location {
        Location::of(source, self.start)
    }
}

/// A human-readable position in source text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Location {
    /// 1-based line number.
    pub line: usize,

    /// 1-based column, counted in characters (not bytes).
    pub column: usize,
}

impl Location {
    /// Computes the location of byte `offset` within `source`.
    ///
    /// Offsets past the end of `source` are clamped to the end, and offsets that fall inside a
    /// multi-byte character are moved back to the start of that character.
    pub fn of(source: &str, offset: usize) -> Self {
        let mut offset = offset.min(source.len());

        while !source.is_char_boundary(offset) {
            offset -= 1;
        }

        let before = &source[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);

        Self {
            line: before.bytes().filter(|&b| b == b'\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_of() {
        let src = "(a\n  (bé c)\n)";
        assert_eq!(Location::of(src, 0), Location { line: 1, column: 1 });
        assert_eq!(Location::of(src, 3), Location { line: 2, column: 1 });
        assert_eq!(Location::of(src, 9), Location { line: 2, column: 6 });
        // Inside the two-byte 'é': snaps back to the start of the character.
        assert_eq!(Location::of(src, 8), Location { line: 2, column: 5 });
        assert_eq!(Location::of(src, 1000), Location { line: 3, column: 2 });
    }
}
