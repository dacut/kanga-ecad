use {
    crate::{
        BuildError, FormatMode, Span,
        parse::{is_number, is_sep},
        prettify::prettify,
        write,
    },
    std::fmt,
};

/// A parsed file: a sequence of top-level values and comments.
///
/// Most KiCad files contain exactly one top-level list, but some (such as `.kicad_dru` design
/// rules) contain several, and may have `#` comment lines between them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Document {
    /// The top-level items, in source order.
    pub items: Vec<Item>,
}

impl Document {
    /// Creates an empty document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Iterates over the top-level values, skipping comments.
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.items.iter().filter_map(|item| match item {
            Item::Value(v) => Some(v),
            Item::Comment(_) => None,
        })
    }

    /// Formats the document the way KiCad writes files.
    ///
    /// Each top-level value is formatted with [`prettify`] and ends with a newline. Each comment
    /// is written on its own line.
    ///
    /// A top-level symbol starting with `#` (which can be parsed, as in `a #b`, but not built
    /// with [`Atom::symbol`]) would read back as a comment at the start of a line, so it is
    /// written on the line of the value before it. With no value before it on its line (it is
    /// first, or follows a comment), it cannot be written, and this returns
    /// [`BuildError::CommentLikeSymbol`].
    ///
    /// In [`FormatMode::LibraryTable`], text is read with
    /// [`StringSyntax::LibraryTable`](crate::StringSyntax::LibraryTable), which has no comments: a
    /// `#` symbol is written like any other, and a comment cannot be written
    /// ([`BuildError::CommentInLibraryTable`]).
    pub fn to_kicad_string(&self, mode: FormatMode) -> Result<String, BuildError> {
        let comments = mode != FormatMode::LibraryTable;
        let mut out = String::new();
        let mut after_value = false;

        for item in &self.items {
            match item {
                Item::Value(Value::Atom(atom))
                    if comments
                        && atom.kind() == AtomKind::Symbol
                        && atom.text().starts_with('#') =>
                {
                    if !after_value {
                        return Err(BuildError::CommentLikeSymbol(atom.text().to_owned()));
                    }

                    // Replace the previous value's line break.
                    out.pop();
                    out.push(' ');
                    out.push_str(atom.text());
                    out.push('\n');
                }
                Item::Value(v) => {
                    out.push_str(&v.to_kicad_string(mode));
                    after_value = true;
                }
                Item::Comment(c) if !comments => {
                    return Err(BuildError::CommentInLibraryTable(c.text().to_owned()));
                }
                Item::Comment(c) => {
                    out.push('#');
                    out.push_str(c.text());
                    out.push('\n');
                    after_value = false;
                }
            }
        }

        Ok(out)
    }
}

impl From<Value> for Document {
    fn from(value: Value) -> Self {
        Self { items: vec![Item::Value(value)] }
    }
}

/// A top-level item in a [`Document`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Item {
    /// An S-expression.
    Value(Value),

    /// A `#` comment line.
    Comment(Comment),
}

/// A `#` line comment.
///
/// KiCad treats a line whose first non-blank character is `#` as a comment. Only comments outside
/// of any list are kept; comments inside lists are discarded when parsing, just as KiCad does.
#[derive(Clone, Debug)]
pub struct Comment {
    text: String,
    span: Option<Span>,
}

impl Comment {
    /// Creates a comment. `text` is everything after the `#` and must not contain a line break.
    pub fn new(text: impl Into<String>) -> Result<Self, BuildError> {
        let text = text.into();

        if text.contains(['\n', '\r']) {
            return Err(BuildError::InvalidComment(text));
        }

        Ok(Self { text, span: None })
    }

    pub(crate) fn parsed(text: String, span: Span) -> Self {
        Self { text, span: Some(span) }
    }

    /// The text after the `#`.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where this comment was parsed from, if it was parsed.
    pub fn span(&self) -> Option<Span> {
        self.span
    }
}

/// Equality ignores spans.
impl PartialEq for Comment {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for Comment {}

/// An S-expression: either a list or an atom.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    /// A parenthesized list.
    List(List),

    /// A symbol, number, or quoted string.
    Atom(Atom),
}

impl Value {
    /// Returns the list if this is a list.
    pub fn as_list(&self) -> Option<&List> {
        match self {
            Self::List(l) => Some(l),
            Self::Atom(_) => None,
        }
    }

    /// Returns the list mutably if this is a list.
    pub fn as_list_mut(&mut self) -> Option<&mut List> {
        match self {
            Self::List(l) => Some(l),
            Self::Atom(_) => None,
        }
    }

    /// Returns the atom if this is an atom.
    pub fn as_atom(&self) -> Option<&Atom> {
        match self {
            Self::Atom(a) => Some(a),
            Self::List(_) => None,
        }
    }

    /// Returns the symbol's text if this is a bare symbol.
    pub fn as_symbol(&self) -> Option<&str> {
        self.as_atom().and_then(Atom::as_symbol)
    }

    /// Returns the string's contents if this is a quoted string.
    pub fn as_string(&self) -> Option<&str> {
        self.as_atom().and_then(Atom::as_string)
    }

    /// Returns the value as an `f64` if this is a number in range (see [`Atom::as_f64`]).
    pub fn as_f64(&self) -> Option<f64> {
        self.as_atom().and_then(Atom::as_f64)
    }

    /// Returns the value as an `i64` if this is a number written as an integer.
    pub fn as_i64(&self) -> Option<i64> {
        self.as_atom().and_then(Atom::as_i64)
    }

    /// Where this value was parsed from, if it was parsed.
    pub fn span(&self) -> Option<Span> {
        match self {
            Self::List(l) => l.span,
            Self::Atom(a) => a.span,
        }
    }

    /// Formats the value the way KiCad writes files: [`prettify`]d, ending with a newline.
    ///
    /// What is written reads back as the same value, except for a bare symbol starting with `#`
    /// on its own, which reads back as a comment (see [`Document::to_kicad_string`]).
    pub fn to_kicad_string(&self, mode: FormatMode) -> String {
        prettify(&self.to_string(), mode)
    }
}

/// Formats the value compactly on a single line, with one space between items.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        write::compact(self, &mut out);
        f.write_str(&out)
    }
}

impl From<List> for Value {
    fn from(list: List) -> Self {
        Self::List(list)
    }
}

impl From<Atom> for Value {
    fn from(atom: Atom) -> Self {
        Self::Atom(atom)
    }
}

/// A parenthesized list of values.
///
/// By convention, KiCad lists start with a symbol naming what the list is (its "head"), followed
/// by positional values and then named child lists, e.g. `(at 1.27 2.54 90)` or
/// `(property "Reference" "R1" (at 0 0 0))`.
#[derive(Clone, Debug, Default)]
pub struct List {
    /// The items in the list, in order.
    pub items: Vec<Value>,

    /// Where this list was parsed from (from its `(` through its `)`), if it was parsed.
    pub span: Option<Span>,
}

impl List {
    /// Creates an empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a list whose first item is the symbol `head`, such as `"at"` or `"property"`.
    ///
    /// Fails if `head` is not a valid symbol (see [`Atom::symbol`]).
    pub fn named(head: &str) -> Result<Self, BuildError> {
        Ok(Self { items: vec![Value::Atom(Atom::symbol(head)?)], span: None })
    }

    /// Appends a value, returning `self` for chaining.
    pub fn with(mut self, value: impl Into<Value>) -> Self {
        self.items.push(value.into());
        self
    }

    /// Appends a value.
    pub fn push(&mut self, value: impl Into<Value>) {
        self.items.push(value.into());
    }

    /// The first item, if it is a bare symbol.
    pub fn head(&self) -> Option<&str> {
        self.items.first().and_then(Value::as_symbol)
    }

    /// Returns `true` if the first item is the symbol `name`.
    pub fn is(&self, name: &str) -> bool {
        self.head() == Some(name)
    }

    /// The items after the first one.
    pub fn args(&self) -> &[Value] {
        self.items.get(1..).unwrap_or_default()
    }

    /// The child lists whose head is `name`, in order.
    pub fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a List> + 'a {
        self.items.iter().filter_map(Value::as_list).filter(move |l| l.is(name))
    }

    /// The first child list whose head is `name`.
    pub fn child(&self, name: &str) -> Option<&List> {
        self.items.iter().filter_map(Value::as_list).find(|l| l.is(name))
    }
}

/// Equality ignores spans.
impl PartialEq for List {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}

impl Eq for List {}

/// Formats the list compactly on a single line, with one space between items.
impl fmt::Display for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        write::compact_list(self, &mut out);
        f.write_str(&out)
    }
}

/// The kind of an [`Atom`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AtomKind {
    /// A bare (unquoted) token that is not a number, e.g. `at`, `F.Cu`, `yes`, `0.254mm`.
    Symbol,

    /// A bare token matching KiCad's number syntax: `[-+]?[0-9]*\.?[0-9]*([eE][-+]?[0-9]+)?` with
    /// at least one digit in the mantissa.
    Number,

    /// A double-quoted string.
    String,
}

/// A single token: a symbol, number, or quoted string.
#[derive(Clone, Debug)]
pub struct Atom {
    kind: AtomKind,
    text: String,
    span: Option<Span>,
}

impl Atom {
    /// Creates a bare symbol.
    ///
    /// Fails unless `text` reads back as the same symbol: it must be non-empty, contain no
    /// whitespace, NUL, or parentheses, not start with `"` or `#`, and not look like a number.
    pub fn symbol(text: impl Into<String>) -> Result<Self, BuildError> {
        let text = text.into();
        let bytes = text.as_bytes();

        let valid = !bytes.is_empty()
            && bytes[0] != b'"'
            && bytes[0] != b'#'
            && !bytes.iter().any(|&b| is_sep(b))
            && !is_number(bytes);

        if !valid {
            return Err(BuildError::InvalidSymbol(text));
        }

        Ok(Self { kind: AtomKind::Symbol, text, span: None })
    }

    /// Creates a number from its textual form, which is written out exactly as given.
    pub fn number(text: impl Into<String>) -> Result<Self, BuildError> {
        let text = text.into();

        if !is_number(text.as_bytes()) || crate::number::parse_in_range(&text).is_none() {
            return Err(BuildError::InvalidNumber(text));
        }

        Ok(Self { kind: AtomKind::Number, text, span: None })
    }

    /// Creates a number from a floating-point value, formatted as KiCad does (see
    /// [`format_double`](crate::number::format_double)). Fails for NaN and infinities, and for
    /// values within about 5e298 of `f64::MAX`, whose ten-digit form is too large to read back.
    pub fn from_f64(value: f64) -> Result<Self, BuildError> {
        Self::number(crate::number::format_double(value)?)
    }

    /// Creates a quoted string. Any text is allowed; it is escaped when written.
    pub fn string(text: impl Into<String>) -> Self {
        Self { kind: AtomKind::String, text: text.into(), span: None }
    }

    pub(crate) fn parsed(kind: AtomKind, text: String, span: Span) -> Self {
        Self { kind, text, span: Some(span) }
    }

    /// The kind of token.
    pub fn kind(&self) -> AtomKind {
        self.kind
    }

    /// The token's text. For symbols and numbers this is the text as written; for strings it is
    /// the contents with quotes removed and escapes decoded.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where this atom was parsed from, if it was parsed.
    pub fn span(&self) -> Option<Span> {
        self.span
    }

    /// The text if this is a bare symbol.
    pub fn as_symbol(&self) -> Option<&str> {
        (self.kind == AtomKind::Symbol).then_some(self.text.as_str())
    }

    /// The contents if this is a quoted string.
    pub fn as_string(&self) -> Option<&str> {
        (self.kind == AtomKind::String).then_some(self.text.as_str())
    }

    /// The value as an `f64` if this is a number that KiCad reads as a double: `None` for a number
    /// too large for an `f64`, too small to be told from zero, or written with a leading `+`, all
    /// of which KiCad refuses.
    pub fn as_f64(&self) -> Option<f64> {
        (self.kind == AtomKind::Number).then(|| crate::number::parse_double(&self.text)).flatten()
    }

    /// The value as an `i64` if this is a number written as an integer that fits.
    pub fn as_i64(&self) -> Option<i64> {
        (self.kind == AtomKind::Number).then(|| self.text.parse().ok()).flatten()
    }
}

/// Equality ignores spans.
impl PartialEq for Atom {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.text == other.text
    }
}

impl Eq for Atom {}

/// Formats the atom as it would appear in a file (strings quoted and escaped).
impl fmt::Display for Atom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        write::atom(self, &mut out);
        f.write_str(&out)
    }
}

macro_rules! impl_from_int {
    ($($t:ty),*) => {
        $(
            impl From<$t> for Atom {
                fn from(n: $t) -> Self {
                    Self { kind: AtomKind::Number, text: n.to_string(), span: None }
                }
            }

            impl From<$t> for Value {
                fn from(n: $t) -> Self {
                    Self::Atom(n.into())
                }
            }
        )*
    };
}

impl_from_int!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

#[cfg(test)]
mod tests {
    use {super::*, crate::parse_document};

    /// Parses `source`, writes it, and checks that it reads back as the same values (compared
    /// without their spans).
    fn round_trip(source: &str) -> String {
        let document = parse_document(source).unwrap();
        let written = document.to_kicad_string(FormatMode::Normal).unwrap();
        let reread = parse_document(&written).unwrap();

        let values = |d: &Document| d.values().map(Value::to_string).collect::<Vec<_>>();
        assert_eq!(values(&reread), values(&document), "{source:?} was written as {written:?}");
        written
    }

    #[test]
    fn writing_preserves_values() {
        // A long line does not wrap just before a token that would then read as a comment.
        let long = "s".repeat(72);
        round_trip(&format!("(a {long} #notcomment)"));
        round_trip(&format!("(a (b {long} {long} #x #y))"));

        // A `"` inside a bare token does not start a string.
        assert_eq!(round_trip("(a\"b \"x  y\")"), "(a\"b \"x  y\")\n");
        round_trip("(a b\"c  d\"e \"f  g\")");

        // Top-level symbols starting with `#` stay on the line of the value before them.
        assert_eq!(round_trip("a #b"), "a #b\n");
        assert_eq!(
            round_trip("(rule x) #b #c\n# comment\n(rule y)"),
            "(rule x) #b #c\n# comment\n(rule y)\n"
        );

        // Other awkward input.
        round_trip("(a\0b) (c\"\" \"\\\\\" \"\\\"\")");
    }

    #[test]
    fn built_values_preserve_strings() {
        let mut list = List::named("x").unwrap();
        list.push(Atom::symbol("a\"b").unwrap());
        list.push(Atom::string("p  q"));
        let written = Value::List(list).to_kicad_string(FormatMode::Normal);

        let reread = crate::parse(&written).unwrap();
        assert_eq!(reread.as_list().unwrap().items[2].as_string(), Some("p  q"));
    }

    #[test]
    fn library_tables_have_no_comments() {
        let table = crate::ParseOptions::new().with_strings(crate::StringSyntax::LibraryTable);

        // `#` is an ordinary token, wherever it is.
        let document = crate::parse_document_with("# not a comment\n(t #x)", &table).unwrap();
        let written = document.to_kicad_string(FormatMode::LibraryTable).unwrap();
        let reread = crate::parse_document_with(&written, &table).unwrap();
        let values = |d: &Document| d.values().map(Value::to_string).collect::<Vec<_>>();
        assert_eq!(values(&reread), values(&document));
        assert_eq!(values(&reread), ["#", "not", "a", "comment", "(t #x)"]);

        // A comment would read back as values, so it cannot be written there.
        let document = parse_document("# comment\n(t)").unwrap();
        assert_eq!(
            document.to_kicad_string(FormatMode::LibraryTable),
            Err(BuildError::CommentInLibraryTable(" comment".into()))
        );
        assert!(document.to_kicad_string(FormatMode::Normal).is_ok());
    }

    #[test]
    fn unwritable_hash_symbols() {
        let mut document = parse_document("a #b").unwrap();
        document.items.remove(0);
        assert_eq!(
            document.to_kicad_string(FormatMode::Normal),
            Err(BuildError::CommentLikeSymbol("#b".into()))
        );

        let mut document = parse_document("# comment\na #b").unwrap();
        document.items.remove(1);
        assert!(document.to_kicad_string(FormatMode::Normal).is_err());
    }

    #[test]
    fn symbol_validation() {
        assert!(Atom::symbol("F.Cu").is_ok());
        assert!(Atom::symbol("0.254mm").is_ok());
        assert!(Atom::symbol("a\"b").is_ok());
        assert!(Atom::symbol("").is_err());
        assert!(Atom::symbol("a b").is_err());
        assert!(Atom::symbol("a(").is_err());
        assert!(Atom::symbol("\"a").is_err());
        assert!(Atom::symbol("#a").is_err());
        assert!(Atom::symbol("12").is_err());
        assert!(Atom::symbol("-1e5").is_err());
    }

    #[test]
    fn number_validation() {
        for ok in ["0", "-1", "+1", "1.", ".5", "1.5e-3", "1E5"] {
            assert!(Atom::number(ok).is_ok(), "{ok}");
        }

        for bad in ["", "-", ".", "e5", "1e", "1e+", "1.2.3", "0x10", "1mm"] {
            assert!(Atom::number(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn numeric_accessors() {
        assert_eq!(Atom::number("1.270").unwrap().as_f64(), Some(1.27));
        assert_eq!(Atom::number("+1.5").unwrap().as_f64(), None);
        assert_eq!(
            Atom::from_f64(1.7976931345e308),
            Err(BuildError::InvalidNumber("1.797693135e+308".into()))
        );
        assert!(Atom::number("1e999").is_err() && Atom::number("1e-999").is_err());
        assert!(Atom::number("0e999").is_ok());
        assert_eq!(Atom::number("+42").unwrap().as_i64(), Some(42));
        assert_eq!(Atom::number("1.5").unwrap().as_i64(), None);
        assert_eq!(Atom::string("42").as_i64(), None);
        assert_eq!(Atom::from(-7i32).text(), "-7");
    }

    #[test]
    fn list_helpers() {
        let named = |head| List::named(head).unwrap();
        let list = named("symbol")
            .with(Atom::string("R"))
            .with(named("pin").with(1))
            .with(named("pin").with(2))
            .with(named("in_bom").with(Atom::symbol("yes").unwrap()));

        assert!(list.is("symbol"));
        assert_eq!(list.args().len(), 4);
        assert_eq!(list.args()[0].as_string(), Some("R"));
        assert_eq!(list.children("pin").count(), 2);
        assert_eq!(list.child("in_bom").unwrap().args()[0].as_symbol(), Some("yes"));
        assert!(list.child("missing").is_none());
        assert_eq!(List::new().args(), &[]);
        assert_eq!(list.to_string(), r#"(symbol "R" (pin 1) (pin 2) (in_bom yes))"#);
    }

    #[test]
    fn named_rejects_bad_symbol() {
        assert!(matches!(List::named("not a symbol"), Err(BuildError::InvalidSymbol(_))));
    }

    #[test]
    fn from_f64() {
        assert_eq!(Atom::from_f64(1.27).unwrap().text(), "1.27");
        assert!(Atom::from_f64(f64::NAN).is_err());
    }
}
