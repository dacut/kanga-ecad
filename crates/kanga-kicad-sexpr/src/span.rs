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
    /// This reads all of `source` before `offset`; use a [`Locator`] for many locations.
    pub fn of(source: &str, offset: usize) -> Self {
        Locator::new(source).locate(offset)
    }
}

/// Computes many [`Location`]s in one source text.
///
/// Each search continues from the last, so that locating offsets in increasing order reads the
/// text once in all, however many there are. An offset before the last starts over.
#[derive(Clone, Debug)]
pub struct Locator<'a> {
    source: &'a str,

    /// The last offset located, and its location.
    offset: usize,
    location: Location,
}

impl<'a> Locator<'a> {
    /// Creates a locator for offsets in `source`.
    pub const fn new(source: &'a str) -> Self {
        Self { source, offset: 0, location: Location { line: 1, column: 1 } }
    }

    /// The location of byte `offset`, as [`Location::of`] gives it.
    pub fn locate(&mut self, offset: usize) -> Location {
        let mut offset = offset.min(self.source.len());

        while !self.source.is_char_boundary(offset) {
            offset -= 1;
        }

        if offset < self.offset {
            *self = Self::new(self.source);
        }

        let passed = &self.source[self.offset..offset];

        match passed.rfind('\n') {
            Some(newline) => {
                self.location.line += passed.bytes().filter(|&b| b == b'\n').count();
                self.location.column = passed[newline + 1..].chars().count() + 1;
            }
            None => self.location.column += passed.chars().count(),
        }

        self.offset = offset;
        self.location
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

    #[test]
    fn locator_continues_and_starts_over() {
        let src = "(a\n  (bé c)\n\né d)";

        // From every offset to every other, forwards and backwards.
        for from in 0..=src.len() + 1 {
            for to in 0..=src.len() + 1 {
                let mut locator = Locator::new(src);
                locator.locate(from);
                assert_eq!(locator.locate(to), Location::of(src, to), "{from} to {to}");
            }
        }
    }
}
