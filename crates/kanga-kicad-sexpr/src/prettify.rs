//! Pretty-printing in the layout KiCad uses for its files.
//!
//! KiCad lays files out with `KICAD_FORMAT::Prettify` (`common/io/kicad/kicad_io_utils.cpp`). The
//! formatter here produces the same bytes for the same input, which keeps diffs against files
//! saved by KiCad clean. It works on text rather than on a [`Value`](crate::Value) tree because
//! KiCad's layout depends on things a tree does not record, such as the column a line has reached.
//!
//! It deliberately differs from KiCad where KiCad's layout would change what the text means when
//! it is read back (none of these occur in files KiCad writes), so that laying out text never
//! changes what [`parse`](crate::parse) reads from it:
//!
//! - Bare tokens end where the parser ends them. KiCad treats a `"` inside a bare token (as in
//!   `a"b`) as the start of a quoted string, so it would keep the whitespace after it and
//!   collapse whitespace inside the real string that follows; the parser reads the `"` as part of
//!   the token. KiCad also counts backslashes (to recognize `\"`) across token boundaries.
//! - A line never wraps just before a bare token starting with `#`, which would then read back as
//!   a comment.
//! - `#` comments are recognized where the parser recognizes them: at the start of a line, at any
//!   depth. KiCad recognizes them only outside lists, and only when its output is at the start of
//!   a line, so a comment inside a list became tokens (or, with a parenthesis in it, unbalanced
//!   the text), and one after a top-level value was joined onto that value's line. Here comments
//!   inside lists are dropped, as the parser drops them, and those outside lists are kept on lines
//!   of their own.
//! - Bare tokens outside lists stay apart. KiCad drops all whitespace outside lists, which would
//!   join `a b` into `ab`.
//! - KiCad treats a `#` after a raw newline inside a top-level quoted string as the start of a
//!   comment line. Here quoted strings are always copied whole.

use crate::{StringSyntax, parse::space_for};

/// Layout variants, matching KiCad's `KICAD_FORMAT::FORMAT_MODE`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FormatMode {
    /// The default, used for boards, footprints, schematics, and symbol libraries.
    #[default]
    Normal,

    /// Keeps the contents of `font`, `stroke`, `fill`, `teardrop`, `offset`, `rotate`, and `scale`
    /// lists on one line. KiCad uses this for clipboard data and, when the `CompactSave` advanced
    /// option is set, for files.
    CompactTextProperties,

    /// Keeps each `lib` row of a library table on one line. Used for `fp-lib-table`,
    /// `sym-lib-table`, and `design-block-lib-table`.
    ///
    /// Text is read as the library-table grammar reads it (as with
    /// [`StringSyntax::LibraryTable`](crate::StringSyntax::LibraryTable)): `#` never starts a
    /// comment, and NUL is not whitespace.
    LibraryTable,
}

/// Lists whose contents stay on one line in [`FormatMode::CompactTextProperties`].
const COMPACT_LISTS: &[&str] = &["font", "stroke", "fill", "teardrop", "offset", "rotate", "scale"];

/// Past this column, a space between two tokens becomes a line break.
const WRAP_COLUMN: usize = 72;

/// Consecutive `(xy ...)` lists share a line until it reaches this column.
const XY_RUN_COLUMN: usize = 99;

/// Lays out S-expression text the way KiCad does before writing a file.
///
/// - Whitespace between tokens becomes a single space; whitespace in quoted strings is kept.
/// - Every list starts on a new line, indented by one tab per level of nesting, so a list with no
///   child lists ends up on a single line.
/// - The `)` of a list that spans lines goes on its own line, at the list's indentation.
/// - Consecutive `(xy ...)` lists share a line until column 99.
/// - Long runs of tokens wrap after column 72 (but not before a token starting with `#`).
/// - A `#` comment line outside any list is copied through unchanged, on a line of its own; one
///   inside a list is dropped (the parser ignores it).
/// - The output ends with a newline.
pub fn prettify(source: &str, mode: FormatMode) -> String {
    let mut layout = Layout::new(source, mode);
    layout.run();
    layout.out
}

/// The state of a layout pass over the source text.
struct Layout<'a> {
    src: &'a str,
    pos: usize,
    mode: FormatMode,
    out: String,

    /// Number of currently open lists.
    depth: usize,

    /// Byte count since the last line break (tabs count as one), as KiCad measures it.
    column: usize,

    /// The last byte written that was not inserted whitespace. Starts as NUL.
    last: u8,

    /// A space was turned into a line break, so the list being closed spans lines.
    wrapped: bool,

    /// The most recently opened list was an `(xy ...)`.
    after_xy: bool,

    /// Inside a compact text-property list opened at this depth.
    compact_at: Option<usize>,

    /// Inside a library table row opened at this depth.
    lib_row_at: Option<usize>,

    /// Only whitespace has been read since the last line break in the source (or its start), so a
    /// `#` here starts a comment, as the parser reads it.
    line_start: bool,

    /// Whitespace, as the text's syntax defines it.
    space: fn(u8) -> bool,

    /// Whether `#` lines are comments (they are not in library tables).
    comments: bool,
}

impl<'a> Layout<'a> {
    fn new(src: &'a str, mode: FormatMode) -> Self {
        Self {
            src,
            pos: 0,
            mode,
            out: String::with_capacity(src.len() + src.len() / 4),
            depth: 0,
            column: 0,
            last: 0,
            wrapped: false,
            after_xy: false,
            compact_at: None,
            lib_row_at: None,
            line_start: true,
            space: space_for(Self::syntax(mode)),
            comments: Self::syntax(mode) == StringSyntax::Standard,
        }
    }

    /// The syntax text laid out in `mode` is read with.
    fn syntax(mode: FormatMode) -> StringSyntax {
        match mode {
            FormatMode::LibraryTable => StringSyntax::LibraryTable,
            FormatMode::Normal | FormatMode::CompactTextProperties => StringSyntax::Standard,
        }
    }

    fn run(&mut self) {
        while let Some(&byte) = self.src.as_bytes().get(self.pos) {
            if (self.space)(byte) {
                self.whitespace();
            } else if byte == b'#' && self.comments && self.depth == 0 && self.line_start {
                self.comment();
            } else {
                self.line_start = false;

                match byte {
                    b'(' => self.open(),
                    b')' => self.close(),
                    b'"' => self.quoted(),
                    _ => self.token(),
                }
            }
        }

        // POSIX text files end with a newline.
        self.out.push('\n');
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n')
    }

    /// Writes a line break and indentation for the current depth.
    fn line_break(&mut self) {
        self.out.push('\n');
        self.out.extend(std::iter::repeat_n('\t', self.depth));
        self.column = self.depth;
    }

    /// Copies `self.src[self.pos..end]` to the output.
    fn copy_to(&mut self, end: usize) {
        let text = &self.src[self.pos..end];
        self.out.push_str(text);
        self.column += text.len();
        self.last = text.as_bytes().last().copied().unwrap_or(self.last);
        self.pos = end;
    }

    /// A `#` line outside any list: copied as is, through the end of the line, on a line of its
    /// own.
    fn comment(&mut self) {
        if !self.at_line_start() {
            self.out.push('\n');
        }

        let rest = &self.src[self.pos..];
        let line_len = rest.find('\n').unwrap_or(rest.len());
        self.out.push_str(&rest[..line_len]);
        self.out.push('\n');
        self.pos += (line_len + 1).min(rest.len());
        self.line_start = true;
    }

    /// A run of whitespace between tokens, with any comment lines inside a list (which the
    /// parser discards): dropped, or replaced by one space or a line break.
    fn whitespace(&mut self) {
        let bytes = self.src.as_bytes();

        loop {
            while let Some(&b) = bytes.get(self.pos)
                && (self.space)(b)
            {
                self.line_start |= b == b'\n';
                self.pos += 1;
            }

            if self.comments
                && self.depth > 0
                && self.line_start
                && bytes.get(self.pos) == Some(&b'#')
            {
                let rest = &bytes[self.pos..];
                self.pos += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
                continue;
            }

            break;
        }

        // Never needed after `(`, or before a parenthesis (`(` starts its own line or is preceded
        // by a space where needed; `)` closes up).
        let next = bytes.get(self.pos).copied();

        if self.last == b'('
            || matches!(next, Some(b'(' | b')'))
            || (self.depth == 0 && next.is_none())
        {
            return;
        }

        // Outside lists, only bare tokens need separating (a comment gets a line of its own).
        if self.depth == 0 {
            if !self.at_line_start()
                && !self.out.ends_with(')')
                && !(self.comments && self.line_start && next == Some(b'#'))
            {
                self.out.push(' ');
                self.column += 1;
            }

            return;
        }

        // A token starting with `#` at the start of a line would read back as a comment.
        if self.after_xy || self.column < WRAP_COLUMN || next == Some(b'#') {
            self.out.push(' ');
            self.column += 1;
        } else if self.compact_at.is_some() || self.lib_row_at.is_some() {
            // KiCad does not count this space toward the column.
            self.out.push(' ');
        } else {
            self.line_break();
            self.wrapped = true;
        }
    }

    fn open(&mut self) {
        let keyword = leading_word(&self.src[self.pos + 1..]);
        let is_xy = self.src[self.pos + 1..].starts_with("xy ");
        let starts_compact =
            self.mode == FormatMode::CompactTextProperties && COMPACT_LISTS.contains(&keyword);
        let starts_lib_row = self.mode == FormatMode::LibraryTable && keyword == "lib";

        if self.at_line_start() {
            self.out.push('(');
            self.column += 1;
        } else if (self.after_xy && is_xy && self.column < XY_RUN_COLUMN)
            || self.compact_at.is_some()
            || self.lib_row_at.is_some()
        {
            self.out.push_str(" (");
            self.column += 2;
        } else {
            self.line_break();
            self.out.push('(');
            self.column += 1;
        }

        self.after_xy = is_xy;

        if starts_compact {
            self.compact_at = Some(self.depth);
        } else if starts_lib_row {
            self.lib_row_at = Some(self.depth);
        }

        self.depth += 1;
        self.last = b'(';
        self.pos += 1;
    }

    fn close(&mut self) {
        self.depth = self.depth.saturating_sub(1);

        if self.compact_at.is_some() {
            self.out.push(')');
            self.column += 1;
        } else if self.lib_row_at == Some(self.depth) {
            // KiCad does not count this parenthesis toward the column.
            self.out.push(')');
            self.lib_row_at = None;
        } else if self.last == b')' || self.wrapped {
            // The list spans lines, so its `)` goes on a line of its own.
            self.line_break();
            self.out.push(')');
            self.column += 1;
            self.wrapped = false;
        } else {
            self.out.push(')');
            self.column += 1;
        }

        if self.compact_at == Some(self.depth) {
            self.compact_at = None;
        }

        self.last = b')';
        self.pos += 1;
    }

    /// A quoted string, copied through its closing quote (or the end of input).
    fn quoted(&mut self) {
        let end = closing_quote(&self.src.as_bytes()[self.pos + 1..])
            .map_or(self.src.len(), |i| self.pos + 1 + i + 1);
        self.copy_to(end);
    }

    /// A bare token, copied up to the next whitespace or parenthesis, as the parser reads it (so a
    /// `"` inside it is part of it).
    fn token(&mut self) {
        let rest = &self.src.as_bytes()[self.pos..];
        let len = rest
            .iter()
            .position(|&b| (self.space)(b) || matches!(b, b'(' | b')'))
            .unwrap_or(rest.len());

        // `run` only calls this on a byte that is not a separator, so the token is never empty.
        self.copy_to(self.pos + len.max(1));
    }
}

/// The index of the `"` that closes a string whose contents start at `bytes[0]`: the first one
/// not escaped by an odd number of backslashes.
fn closing_quote(bytes: &[u8]) -> Option<usize> {
    let mut backslashes = 0;

    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' if backslashes % 2 == 0 => return Some(i),
            b'\\' => backslashes += 1,
            _ => backslashes = 0,
        }
    }

    None
}

/// The ASCII letters at the start of `s`.
fn leading_word(s: &str) -> &str {
    let len = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
    &s[..len]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normal(s: &str) -> String {
        prettify(s, FormatMode::Normal)
    }

    #[test]
    fn basic_layout() {
        assert_eq!(normal(""), "\n");
        assert_eq!(normal("(a)"), "(a)\n");
        assert_eq!(normal("(a   b\n\t c)"), "(a b c)\n");
        assert_eq!(normal("(a (b c) (d))"), "(a\n\t(b c)\n\t(d)\n)\n");
        assert_eq!(
            normal("(first (second (third list) (another list)) (fifth) (sixth thing (and sub)))"),
            "(first\n\t(second\n\t\t(third list)\n\t\t(another list)\n\t)\n\t(fifth)\n\t(sixth \
             thing\n\t\t(and sub)\n\t)\n)\n"
        );
    }

    #[test]
    fn quoted_whitespace_preserved() {
        assert_eq!(normal("(a \"x  (y)\\\"  z\"  b)"), "(a \"x  (y)\\\"  z\" b)\n");
        assert_eq!(normal("(a \"x\\\\\"  (b))"), "(a \"x\\\\\"\n\t(b)\n)\n");
        // A `"` inside a bare token is part of it, as the parser reads it.
        assert_eq!(normal("(a b\"c  d\"e)"), "(a b\"c d\"e)\n");
        assert_eq!(normal("(a\"b \"x  y\")"), "(a\"b \"x  y\")\n");
        assert_eq!(normal("(a b\\\"c  d)"), "(a b\\\"c d)\n");
        assert_eq!(normal("(a \"unterminated  (x"), "(a \"unterminated  (x\n");
        assert_eq!(normal("(a \"é  ü\")"), "(a \"é  ü\")\n");
    }

    #[test]
    fn xy_runs_share_lines() {
        let pts: String = (0..12).map(|n| format!(" (xy {n} {n})")).collect();
        let out = normal(&format!("(pts{pts})"));
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines[0], "(pts");
        assert!(lines[1].starts_with("\t(xy 0 0) (xy 1 1)"));
        assert!(lines.len() > 3, "{out}");
        assert!(lines.iter().all(|l| l.len() <= 99 + 10), "{out}");
    }

    #[test]
    fn long_token_runs_wrap() {
        let tokens: String = (0..40).map(|n| format!(" tok{n}")).collect();
        let out = normal(&format!("(group{tokens})"));
        assert!(out.lines().count() > 2, "{out}");
        assert!(out.ends_with("\n)\n"), "{out}");
    }

    #[test]
    fn comments_as_the_parser_reads_them() {
        // Inside a list, a comment is dropped, keeping the tokens around it apart.
        assert_eq!(normal("(a\n# ignored\nb)"), "(a b)\n");
        assert_eq!(normal("(a\n  # indented (x \"y\n  b)"), "(a b)\n");
        assert_eq!(normal("(a (b)\n\t# c\n)"), "(a\n\t(b)\n)\n");

        // Outside lists, it keeps a line of its own.
        assert_eq!(normal("(a)\n# top comment\n(b)"), "(a)\n# top comment\n(b)\n");
        assert_eq!(normal("x\n  # indented\n# next\ny"), "x\n# indented\n# next\ny\n");

        // A `#` that does not start a line is a token.
        assert_eq!(normal("(a #b)"), "(a #b)\n");
        assert_eq!(normal("(a) #b"), "(a)#b\n");
    }

    #[test]
    fn top_level_tokens_stay_apart() {
        assert_eq!(normal("a b"), "a b\n");
        assert_eq!(normal("a \"x\" (b) c"), "a \"x\"\n(b)c\n");
    }

    /// Laying out text never changes what the parser reads from it.
    #[test]
    fn preserves_what_parses() {
        // The values and comments `source` parses to, read as text laid out in `mode` is read.
        let items = |source: &str, mode: FormatMode| -> Option<Vec<String>> {
            let options = crate::ParseOptions::new().with_strings(Layout::syntax(mode));
            let document = crate::parse_document_with(source, &options).ok()?;
            let items = document.items.iter().map(|item| match item {
                crate::Item::Value(v) => v.to_string(),
                crate::Item::Comment(c) => format!("#{}", c.text()),
            });
            Some(items.collect())
        };

        let long = "s".repeat(72);
        let sources = [
            "(a\n# ignored\nb)".to_owned(),
            "(a\n  # indented (x\n  b)".to_owned(),
            "# header\r\n(rule a\n  # inner\n  (x))\n# between\n(rule b) #sym\n".to_owned(),
            "a b \"c  d\" e\"f g".to_owned(),
            format!("(a {long} #notcomment (b {long} #x #y))"),
            "(a\"b \"x  y\" b\"c  d\"e \"f\\\\\" \"g\\\"h\")".to_owned(),
            "(a\0b\t\r\n c)".to_owned(),
            // A library table's string may span lines.
            "(t\n  #(lib (name x))\n  (lib (name \"a\\b\nc\")))".to_owned(),
        ];

        let modes =
            [FormatMode::Normal, FormatMode::CompactTextProperties, FormatMode::LibraryTable];

        for source in &sources {
            let mut parsed = false;

            for mode in modes {
                let Some(before) = items(source, mode) else { continue };
                let out = prettify(source, mode);
                assert_eq!(
                    items(&out, mode),
                    Some(before),
                    "{source:?} became {out:?} in {mode:?}"
                );
                parsed = true;
            }

            assert!(parsed, "{source:?} parses in no mode");
        }
    }

    #[test]
    fn library_tables_have_no_comments() {
        let table = |s: &str| prettify(s, FormatMode::LibraryTable);
        assert_eq!(table("(t\n  #(lib x)\n  a)"), "(t #\n\t(lib x) a)\n");
        assert_eq!(table("(t a\0b)"), "(t a\0b)\n");
        // Outside lists too, `#` is a token to keep apart from the one before it.
        assert_eq!(table("a\n#b"), "a #b\n");
    }

    #[test]
    fn no_wrap_before_hash_tokens() {
        let long = "s".repeat(72);
        let out = normal(&format!("(a {long} #notcomment b)"));
        assert_eq!(out, format!("(a {long} #notcomment\n\tb\n)\n"));
    }

    #[test]
    fn nul_is_whitespace() {
        assert_eq!(normal("(a\0b)"), "(a b)\n");
    }

    #[test]
    fn short_form_mode() {
        let src = "(property \"R\" (at 0 0 0) (effects (font (size 1 1) (bold yes)) (hide yes)))";
        assert_eq!(
            prettify(src, FormatMode::CompactTextProperties),
            "(property \"R\"\n\t(at 0 0 0)\n\t(effects\n\t\t(font (size 1 1) (bold yes))\n\t\t(hide \
             yes)\n\t)\n)\n"
        );
        assert_eq!(
            prettify(src, FormatMode::Normal),
            "(property \"R\"\n\t(at 0 0 0)\n\t(effects\n\t\t(font\n\t\t\t(size 1 1)\n\t\t\t(bold \
             yes)\n\t\t)\n\t\t(hide yes)\n\t)\n)\n"
        );
    }

    #[test]
    fn library_table_mode() {
        let src = "(sym_lib_table (version 7) (lib (name \"a\") (type \"KiCad\") (uri \"x\")))";
        assert_eq!(
            prettify(src, FormatMode::LibraryTable),
            "(sym_lib_table\n\t(version 7)\n\t(lib (name \"a\") (type \"KiCad\") (uri \"x\"))\n)\n"
        );
    }

    #[test]
    fn leading_comments() {
        assert_eq!(normal("# a (comment)  \"\n(a (b))"), "# a (comment)  \"\n(a\n\t(b)\n)\n");
        assert_eq!(normal("# no newline"), "# no newline\n\n");
    }

    #[test]
    fn unbalanced_input_does_not_panic() {
        assert_eq!(normal(")))"), ")\n)\n)\n");
        assert_eq!(normal("((("), "(\n\t(\n\t\t(\n");
        // Trailing whitespace inside an unclosed list becomes a space, as in KiCad.
        assert_eq!(normal("(a\n"), "(a \n");
    }
}
