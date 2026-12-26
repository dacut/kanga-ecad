//! Conversion between [`Value`] trees and typed data models.
//!
//! Types implement [`FromSexpr`] and [`ToSexpr`]. Both take a [`Context`] carrying the file
//! format version, since KiCad's syntax and defaults change from version to version.
//!
//! KiCad lists are laid out as a head symbol, then positional values, then named child lists in
//! any order:
//!
//! ```text
//! (property "Reference" "R1" (at 0 0 0) (effects (font (size 1.27 1.27))))
//! ```
//!
//! [`ListDecoder`] walks lists of that shape:
//!
//! ```
//! use kanga_kicad_sexpr::{
//!     Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, parse,
//! };
//!
//! #[derive(Debug, PartialEq)]
//! struct Property {
//!     key: String,
//!     value: String,
//!     hidden: bool,
//! }
//!
//! impl FromSexpr for Property {
//!     fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
//!         let mut d = ListDecoder::new(value, "property")?;
//!         let key = d.next(ctx)?;
//!         let value = d.next(ctx)?;
//!         let mut hidden = false;
//!
//!         for child in d.children() {
//!             let child = child?;
//!
//!             match child.head() {
//!                 "hide" => hidden = child.single(ctx)?,
//!                 _ => return Err(child.unexpected()),
//!             }
//!         }
//!
//!         Ok(Self { key, value, hidden })
//!     }
//! }
//!
//! impl ToSexpr for Property {
//!     fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
//!         let mut list = List::named("property")?
//!             .with(self.key.to_sexpr(ctx)?)
//!             .with(self.value.to_sexpr(ctx)?);
//!
//!         if self.hidden {
//!             list.push(List::named("hide")?.with(true.to_sexpr(ctx)?));
//!         }
//!
//!         Ok(list.into())
//!     }
//! }
//!
//! let ctx = Context::new(20250114);
//! let value = parse(r#"(property "Reference" "R1" (hide yes))"#).unwrap();
//! let prop = Property::from_sexpr(&value, &ctx).unwrap();
//! assert_eq!(prop, Property { key: "Reference".into(), value: "R1".into(), hidden: true });
//! assert_eq!(prop.to_sexpr(&ctx).unwrap(), value);
//! ```

use {
    crate::{
        Atom, AtomKind, BuildError, List, Location, ParseError, ParseErrorKind, ParseOptions, Span,
        Value, parse_with,
    },
    std::{borrow::Cow, error::Error, fmt},
};

/// Information that affects how values are read and written.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub struct Context {
    /// The file format version, from the file's `(version ...)` list. KiCad versions are usually
    /// dates written as `YYYYMMDD` integers; library tables use small integers. `0` means the
    /// version is not known yet (for example, while reading the root list that declares it).
    pub version: u32,

    /// The kind of content being read or written. Some types are laid out differently depending
    /// on where they appear.
    pub format: FileFormat,
}

impl Context {
    /// Creates a context for format `version`, with an unspecified [`FileFormat`].
    pub const fn new(version: u32) -> Self {
        Self { version, format: FileFormat::Unspecified }
    }

    /// Creates a context for `format` at `version`.
    pub const fn for_format(format: FileFormat, version: u32) -> Self {
        Self { version, format }
    }

    /// Returns this context with `format` set.
    pub const fn with_format(mut self, format: FileFormat) -> Self {
        self.format = format;
        self
    }

    /// Returns this context with `version` set.
    pub const fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// Whether the content predates format `version`, for applying migrations.
    ///
    /// A version of 0 means "unknown" and is treated as current, so standalone snippets are read
    /// without legacy migrations.
    pub const fn is_before(&self, version: u32) -> bool {
        self.version != 0 && self.version < version
    }
}

/// Builds `(name value)`.
pub fn pair<T: ToSexpr + ?Sized>(
    name: &str,
    value: &T,
    ctx: &Context,
) -> Result<List, EncodeError> {
    Ok(List::named(name)?.with(value.to_sexpr(ctx)?))
}

/// The kind of KiCad content a value belongs to.
///
/// This describes the section being read or written, which is not always the kind of file: the
/// `(lib_symbols ...)` section of a schematic is written as symbol-library content.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum FileFormat {
    /// Not specified.
    #[default]
    Unspecified,

    /// Schematic content (`.kicad_sch`).
    Schematic,

    /// Symbol-library content (`.kicad_sym`, and symbol definitions embedded in schematics).
    SymbolLibrary,

    /// Board content (`.kicad_pcb`).
    Board,

    /// Footprint content (`.kicad_mod`, and footprints embedded in boards).
    Footprint,

    /// Library tables (`sym-lib-table`, `fp-lib-table`, `design-block-lib-table`).
    LibraryTable,
}

/// A type that can be read from a [`Value`].
pub trait FromSexpr: Sized {
    /// Reads `Self` from `value`.
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError>;
}

/// A type that can be written as a [`Value`].
pub trait ToSexpr {
    /// Writes `self` as a value.
    ///
    /// Implementations report problems (such as a non-finite number) as errors rather than
    /// panicking.
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError>;
}

/// Parses `source` and reads a `T` from its single top-level value.
pub fn from_str<T: FromSexpr>(
    source: &str,
    options: &ParseOptions,
    ctx: &Context,
) -> Result<T, ReadError> {
    let value = parse_with(source, options).map_err(ReadError::Parse)?;

    T::from_sexpr(&value, ctx).map_err(|error| {
        let location = error.span().map(|span| span.location(source));
        ReadError::Decode { error, location }
    })
}

/// An error reading a typed value from text: either the text is not valid S-expression syntax, or
/// it does not describe a valid value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ReadError {
    /// The text could not be parsed.
    Parse(ParseError),

    /// The text parsed, but did not decode.
    Decode {
        /// What went wrong.
        error: DecodeError,

        /// Where in the source text, if known.
        location: Option<Location>,
    },

    /// Reading the text takes more memory than is allowed.
    TooLarge,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => e.fmt(f),
            Self::Decode { error, location: Some(location) } => write!(f, "{location}: {error}"),
            Self::Decode { error, location: None } => error.fmt(f),
            Self::TooLarge => ParseErrorKind::TooLarge.fmt(f),
        }
    }
}

impl Error for ReadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Parse(e) => Some(e),
            Self::Decode { error, .. } => Some(error),
            Self::TooLarge => None,
        }
    }
}

/// An error converting a typed value to a [`Value`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EncodeError {
    /// An atom or list could not be built, for example from a non-finite number or a symbol
    /// containing whitespace.
    Build(BuildError),

    /// The value cannot be represented in the file format.
    Invalid(String),
}

impl From<BuildError> for EncodeError {
    fn from(error: BuildError) -> Self {
        Self::Build(error)
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(e) => e.fmt(f),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl Error for EncodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Build(e) => Some(e),
            Self::Invalid(_) => None,
        }
    }
}

/// An error converting a [`Value`] to a typed value.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodeError {
    kind: DecodeErrorKind,
    span: Option<Span>,
}

/// The kind of a [`DecodeError`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DecodeErrorKind {
    /// A value was not what was expected.
    Expected {
        /// What was expected, e.g. "a number" or "`(lib ...)`".
        expected: String,

        /// A description of what was found instead.
        found: String,
    },

    /// A list ended before a required positional value.
    MissingValue {
        /// The list's head.
        list: String,

        /// What was expected.
        expected: String,
    },

    /// A list contained a value it should not, such as an unknown child list or too many
    /// positional values.
    Unexpected {
        /// The enclosing list's head, if known.
        list: Option<String>,

        /// A description of the unexpected value.
        found: String,
    },

    /// A value had the right shape but an invalid content, such as an out-of-range number.
    Invalid(String),

    /// The file's format version is newer than this code understands.
    UnsupportedVersion {
        /// The version in the file.
        found: u32,

        /// The newest version supported.
        newest: u32,
    },
}

impl DecodeError {
    /// Creates an error of `kind` at `span`.
    pub fn new(kind: DecodeErrorKind, span: Option<Span>) -> Self {
        Self { kind, span }
    }

    /// An error for `found` not being `expected` (e.g. "a number").
    pub fn expected(expected: impl Into<String>, found: &Value) -> Self {
        let kind = DecodeErrorKind::Expected { expected: expected.into(), found: describe(found) };
        Self::new(kind, found.span())
    }

    /// An error for `value` being invalid, with an explanation.
    pub fn invalid(message: impl Into<String>, value: &Value) -> Self {
        Self::new(DecodeErrorKind::Invalid(message.into()), value.span())
    }

    /// An error for a file whose format version is newer than `newest`, reported at `value`
    /// (typically the `(version ...)` list).
    pub fn unsupported_version(found: u32, newest: u32, value: &Value) -> Self {
        Self::new(DecodeErrorKind::UnsupportedVersion { found, newest }, value.span())
    }

    /// What went wrong.
    pub fn kind(&self) -> &DecodeErrorKind {
        &self.kind
    }

    /// Where in the source the problem is, if the value was parsed.
    pub fn span(&self) -> Option<Span> {
        self.span
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            DecodeErrorKind::Expected { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            DecodeErrorKind::MissingValue { list, expected } => {
                write!(f, "`({list} ...)` is missing {expected}")
            }
            DecodeErrorKind::Unexpected { list: Some(list), found } => {
                write!(f, "unexpected {found} in `({list} ...)`")
            }
            DecodeErrorKind::Unexpected { list: None, found } => write!(f, "unexpected {found}"),
            DecodeErrorKind::Invalid(message) => f.write_str(message),
            DecodeErrorKind::UnsupportedVersion { found, newest } => write!(
                f,
                "file format version {found} is newer than the newest supported version {newest}"
            ),
        }
    }
}

impl Error for DecodeError {}

/// The start of a text from a file, for error messages, which should not become as long as the text
/// can be.
pub fn shorten(text: &str) -> Cow<'_, str> {
    const MAX: usize = 40;

    match text.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}...", &text[..end]).into(),
        None => text.into(),
    }
}

/// A short description of a value for error messages.
fn describe(value: &Value) -> String {
    match value {
        Value::List(list) => match list.head() {
            Some(head) => format!("`({} ...)`", shorten(head)),
            None => "a list".into(),
        },
        Value::Atom(atom) => match atom.kind() {
            AtomKind::Symbol => format!("symbol `{}`", shorten(atom.text())),
            AtomKind::Number => format!("number `{}`", shorten(atom.text())),
            AtomKind::String => format!("string {:?}", shorten(atom.text())),
        },
    }
}

/// A cursor over a list of the form `(head positional... (child ...)...)`.
///
/// Create one with [`new`](Self::new), read positional values with [`next`](Self::next) and
/// friends, then iterate the named children with [`children`](Self::children).
#[derive(Clone, Debug)]
pub struct ListDecoder<'a> {
    value: &'a Value,
    list: &'a List,
    head: &'a str,
    parent: Option<&'a str>,
    pos: usize,
}

impl<'a> ListDecoder<'a> {
    /// Starts decoding `value`, which must be a list whose head is the symbol `head`.
    pub fn new(value: &'a Value, head: &str) -> Result<Self, DecodeError> {
        let decoder = Self::any(value)
            .map_err(|_| DecodeError::expected(format!("`({head} ...)`"), value))?;

        if decoder.head != head {
            return Err(DecodeError::expected(format!("`({head} ...)`"), value));
        }

        Ok(decoder)
    }

    /// Starts decoding `value`, which must be a list whose first item is a symbol.
    pub fn any(value: &'a Value) -> Result<Self, DecodeError> {
        let list = value.as_list().ok_or_else(|| DecodeError::expected("a list", value))?;
        let head = list
            .head()
            .ok_or_else(|| DecodeError::expected("a list starting with a symbol", value))?;
        Ok(Self { value, list, head, parent: None, pos: 1 })
    }

    fn child(value: &'a Value, parent: &'a str) -> Option<Self> {
        let list = value.as_list()?;
        Some(Self { value, list, head: list.head()?, parent: Some(parent), pos: 1 })
    }

    /// Decodes the whole list (not just the unread part) as a `T`. Use this to hand a child to
    /// its type's [`FromSexpr`] implementation: `"lib" => rows.push(child.decode(ctx)?)`.
    pub fn decode<T: FromSexpr>(&self, ctx: &Context) -> Result<T, DecodeError> {
        T::from_sexpr(self.value, ctx)
    }

    /// The list being decoded, as a value.
    pub fn value(&self) -> &'a Value {
        self.value
    }

    /// The list's head symbol.
    pub fn head(&self) -> &'a str {
        self.head
    }

    /// The whole list being decoded.
    pub fn list(&self) -> &'a List {
        self.list
    }

    /// Where the list was parsed from, if it was parsed.
    pub fn span(&self) -> Option<Span> {
        self.list.span
    }

    /// The next unread item, without consuming it.
    pub fn peek(&self) -> Option<&'a Value> {
        self.list.items.get(self.pos)
    }

    /// Consumes and returns the next unread item.
    pub fn next_value(&mut self) -> Option<&'a Value> {
        let value = self.peek()?;
        self.pos += 1;
        Some(value)
    }

    /// Consumes the next item and decodes it as a `T`. Fails if the list has no more items.
    pub fn next<T: FromSexpr>(&mut self, ctx: &Context) -> Result<T, DecodeError> {
        match self.next_value() {
            Some(value) => T::from_sexpr(value, ctx),
            None => Err(self.missing("a value")),
        }
    }

    /// Decodes the next item as a `T` if it is an atom; returns `None`, consuming nothing, if the
    /// list has ended or the next item is a list.
    ///
    /// This is for trailing optional positional values, such as the angle in `(at x y angle)`.
    pub fn next_atom<T: FromSexpr>(&mut self, ctx: &Context) -> Result<Option<T>, DecodeError> {
        match self.peek() {
            Some(Value::Atom(_)) => self.next(ctx).map(Some),
            _ => Ok(None),
        }
    }

    /// Consumes the next item if it is the bare symbol `flag`, returning whether it was.
    ///
    /// This is for legacy flags written as bare symbols, such as `hide` in older files where
    /// newer ones have `(hide yes)`.
    pub fn next_flag(&mut self, flag: &str) -> bool {
        let found = self.peek().and_then(Value::as_symbol) == Some(flag);

        if found {
            self.pos += 1;
        }

        found
    }

    /// Consumes all remaining items, each of which must be either a list starting with a symbol
    /// or a bare symbol, and returns them in order.
    ///
    /// KiCad accepts some flags in either form, such as `hide` and `(hide yes)` in older
    /// `(effects ...)` lists.
    pub fn entries(&mut self) -> impl Iterator<Item = Result<Entry<'a>, DecodeError>> + 'a {
        let rest = &self.list.items[self.pos.min(self.list.items.len())..];
        let parent = self.head;
        self.pos = self.list.items.len();

        rest.iter().map(move |value| {
            if let Some(child) = Self::child(value, parent) {
                Ok(Entry::List(child))
            } else if let Some(name) = value.as_symbol() {
                Ok(Entry::Flag(Flag { name, value, parent }))
            } else {
                Err(unexpected(parent, value))
            }
        })
    }

    /// Consumes all remaining items, which must each be a list starting with a symbol, and
    /// returns decoders for them in order.
    pub fn children(&mut self) -> impl Iterator<Item = Result<ListDecoder<'a>, DecodeError>> + 'a {
        let rest = &self.list.items[self.pos.min(self.list.items.len())..];
        let head = self.head;
        self.pos = self.list.items.len();

        rest.iter()
            .map(move |value| Self::child(value, head).ok_or_else(|| unexpected(head, value)))
    }

    /// Decodes the single remaining item as a `T`, for lists like `(name "value")`. Fails if
    /// there are no items left or more than one.
    pub fn single<T: FromSexpr>(mut self, ctx: &Context) -> Result<T, DecodeError> {
        let value = self.next(ctx)?;
        self.finish()?;
        Ok(value)
    }

    /// Fails if any items remain unread.
    pub fn finish(mut self) -> Result<(), DecodeError> {
        match self.next_value() {
            Some(value) => Err(unexpected(self.head, value)),
            None => Ok(()),
        }
    }

    /// An error saying that this list is not expected where it appears. Use this for unknown
    /// children: `Err(child.unexpected())`.
    pub fn unexpected(&self) -> DecodeError {
        let kind = DecodeErrorKind::Unexpected {
            list: self.parent.map(|parent| shorten(parent).into_owned()),
            found: format!("`({} ...)`", shorten(self.head)),
        };
        DecodeError::new(kind, self.span())
    }

    /// An error saying that this list is missing a required positional value or child.
    pub fn missing(&self, expected: impl Into<String>) -> DecodeError {
        let list = shorten(self.head).into_owned();
        let kind = DecodeErrorKind::MissingValue { list, expected: expected.into() };
        DecodeError::new(kind, self.span())
    }
}

/// An item from [`ListDecoder::entries`]: a child list or a bare symbol.
#[derive(Clone, Debug)]
pub enum Entry<'a> {
    /// A child list.
    List(ListDecoder<'a>),

    /// A bare symbol.
    Flag(Flag<'a>),
}

impl<'a> Entry<'a> {
    /// The child list's head, or the flag's name.
    pub fn name(&self) -> &'a str {
        match self {
            Self::List(d) => d.head(),
            Self::Flag(f) => f.name,
        }
    }

    /// An error saying that this entry is not expected where it appears.
    pub fn unexpected(&self) -> DecodeError {
        match self {
            Self::List(d) => d.unexpected(),
            Self::Flag(f) => f.unexpected(),
        }
    }

    /// Reads one of KiCad's "maybe absent" booleans (`parseMaybeAbsentBool`): a bare `flag` or an
    /// empty `(flag)` means `default`; `(flag yes)` and `(flag no)` are explicit.
    pub fn bool_or(self, default: bool, ctx: &Context) -> Result<bool, DecodeError> {
        match self {
            Self::Flag(_) => Ok(default),
            Self::List(d) if d.peek().is_none() => Ok(default),
            Self::List(d) => d.single(ctx),
        }
    }
}

/// A bare symbol among a list's children.
#[derive(Clone, Copy, Debug)]
pub struct Flag<'a> {
    name: &'a str,
    value: &'a Value,
    parent: &'a str,
}

impl<'a> Flag<'a> {
    /// The symbol.
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// The symbol, as a value.
    pub fn value(&self) -> &'a Value {
        self.value
    }

    /// An error saying that this flag is not expected where it appears.
    pub fn unexpected(&self) -> DecodeError {
        unexpected(self.parent, self.value)
    }
}

fn unexpected(list_head: &str, value: &Value) -> DecodeError {
    let list = Some(shorten(list_head).into_owned());
    let kind = DecodeErrorKind::Unexpected { list, found: describe(value) };
    DecodeError::new(kind, value.span())
}

impl FromSexpr for Value {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        Ok(value.clone())
    }
}

impl ToSexpr for Value {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(self.clone())
    }
}

impl<T: ToSexpr + ?Sized> ToSexpr for &T {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        (**self).to_sexpr(ctx)
    }
}

/// Reads any atom's text: quoted strings, and also bare symbols and numbers, as KiCad's
/// `NeedSYMBOLorNUMBER` does.
impl FromSexpr for String {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        match value {
            Value::Atom(atom) => Ok(atom.text().to_owned()),
            Value::List(_) => Err(DecodeError::expected("a string", value)),
        }
    }
}

/// Writes a quoted string.
impl ToSexpr for String {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.as_str().to_sexpr(ctx)
    }
}

/// Writes a quoted string.
impl ToSexpr for str {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::string(self).into())
    }
}

/// Reads the symbols `yes` and `no`, as KiCad's `parseBool` does.
impl FromSexpr for bool {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        match value.as_symbol() {
            Some("yes") => Ok(true),
            Some("no") => Ok(false),
            _ => Err(DecodeError::expected("`yes` or `no`", value)),
        }
    }
}

/// Writes the symbol `yes` or `no`.
impl ToSexpr for bool {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::symbol(if *self { "yes" } else { "no" })?.into())
    }
}

/// Reads a number. Fails, as KiCad does, for a number written with a leading `+`, too large for
/// an `f64`, or too small to be told from zero.
impl FromSexpr for f64 {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        match value.as_atom() {
            Some(atom) if atom.kind() == AtomKind::Number => atom.as_f64().ok_or_else(|| {
                let problem = if atom.text().starts_with('+') {
                    "a number with a leading `+`, which KiCad does not accept"
                } else {
                    "a number out of range for a double"
                };
                DecodeError::invalid(problem, value)
            }),
            _ => Err(DecodeError::expected("a number", value)),
        }
    }
}

/// Writes a number formatted with [`format_double`](crate::number::format_double). Fails if the
/// value is NaN or infinite.
impl ToSexpr for f64 {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::from_f64(*self)?.into())
    }
}

macro_rules! impl_int {
    ($($t:ty),*) => {
        $(
            /// Reads a number written as an integer that fits in the type. (This is stricter than
            /// KiCad's `strtol`-based `parseInt`, which reads `1.5` as 1; KiCad never writes such
            /// text where it expects an integer.)
            impl FromSexpr for $t {
                fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
                    let Some(atom) = value.as_atom().filter(|a| a.kind() == AtomKind::Number) else {
                        return Err(DecodeError::expected("an integer", value));
                    };

                    atom.text().parse().map_err(|_| {
                        DecodeError::invalid(
                            format!(
                                "`{}` is not an integer in the range of {}",
                                shorten(atom.text()),
                                stringify!($t),
                            ),
                            value,
                        )
                    })
                }
            }

            /// Writes an integer.
            impl ToSexpr for $t {
                fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
                    Ok(Atom::from(*self).into())
                }
            }
        )*
    };
}

impl_int!(i8, i16, i32, i64, u8, u16, u32, u64);

#[cfg(test)]
mod tests {
    use {super::*, crate::parse};

    const CTX: Context = Context::new(1);

    fn decode<T: FromSexpr>(src: &str) -> Result<T, DecodeError> {
        T::from_sexpr(&parse(src).unwrap(), &CTX)
    }

    #[test]
    fn primitives() {
        assert_eq!(decode::<String>("\"a b\"").unwrap(), "a b");
        assert_eq!(decode::<String>("sym").unwrap(), "sym");
        assert_eq!(decode::<String>("12").unwrap(), "12");
        assert!(decode::<String>("(a)").is_err());

        assert!(decode::<bool>("yes").unwrap());
        assert!(!decode::<bool>("no").unwrap());
        assert!(decode::<bool>("\"yes\"").is_err());
        assert!(decode::<bool>("true").is_err());

        assert_eq!(decode::<f64>("-1.5e2").unwrap(), -150.0);
        assert!(decode::<f64>("\"1\"").is_err());

        // Out of range, as KiCad's lexer refuses them.
        for out_of_range in ["1e999", "-1e999", "1e-999"] {
            let error = decode::<f64>(out_of_range).unwrap_err();
            assert!(error.to_string().contains("out of range"), "{error}");
        }

        // A leading `+`, which KiCad's lexer also refuses, is reported as such, even when the
        // number is also out of range.
        for plus in ["+1.5", "+1e999"] {
            let error = decode::<f64>(plus).unwrap_err().to_string();
            assert!(error.contains("leading `+`") && !error.contains("out of range"), "{error}");
        }

        assert_eq!(decode::<i32>("-42").unwrap(), -42);
        assert_eq!(decode::<u8>("255").unwrap(), 255);
        assert!(decode::<u8>("256").is_err());
        assert!(decode::<u8>("-1").is_err());
        assert!(decode::<i32>("1.5").is_err());

        let encode = |v: &dyn ToSexpr| v.to_sexpr(&CTX).map(|v| v.to_string());
        assert_eq!(encode(&true).unwrap(), "yes");
        assert_eq!(encode(&1.27f64).unwrap(), "1.27");
        assert_eq!(encode(&-7i64).unwrap(), "-7");
        assert_eq!(encode(&"a\"b").unwrap(), "\"a\\\"b\"");
    }

    #[test]
    fn encode_errors_instead_of_panicking() {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let err = v.to_sexpr(&CTX).unwrap_err();
            assert!(matches!(err, EncodeError::Build(BuildError::InvalidNumber(_))), "{err}");
        }
    }

    #[test]
    fn list_decoder() {
        let value = parse("(at 1 2 (layer F.Cu) (uuid \"x\"))").unwrap();
        let mut d = ListDecoder::new(&value, "at").unwrap();
        assert_eq!(d.head(), "at");
        assert_eq!(d.next::<f64>(&CTX).unwrap(), 1.0);
        assert_eq!(d.next::<f64>(&CTX).unwrap(), 2.0);
        assert_eq!(d.next_atom::<f64>(&CTX).unwrap(), None);

        let children: Vec<_> = d.children().map(Result::unwrap).collect();
        let heads: Vec<_> = children.iter().map(ListDecoder::head).collect();
        assert_eq!(heads, ["layer", "uuid"]);
        assert_eq!(children[0].unexpected().to_string(), "unexpected `(layer ...)` in `(at ...)`");
        assert!(d.finish().is_ok());

        assert!(ListDecoder::new(&value, "xy").is_err());
        assert!(ListDecoder::any(&parse("x").unwrap()).is_err());
        assert!(ListDecoder::any(&parse("(\"x\")").unwrap()).is_err());
    }

    #[test]
    fn flags_and_finish() {
        let value = parse("(pin hide extra)").unwrap();
        let mut d = ListDecoder::new(&value, "pin").unwrap();
        assert!(!d.next_flag("locked"));
        assert!(d.next_flag("hide"));

        let err = d.finish().unwrap_err();
        assert_eq!(err.to_string(), "unexpected symbol `extra` in `(pin ...)`");
        assert_eq!(err.span(), Some(Span::new(10, 15)));
    }

    #[test]
    fn single_and_missing() {
        let value = parse("(name)").unwrap();
        let err = ListDecoder::new(&value, "name").unwrap().single::<String>(&CTX).unwrap_err();
        assert_eq!(err.to_string(), "`(name ...)` is missing a value");

        let value = parse("(name a b)").unwrap();
        assert!(ListDecoder::new(&value, "name").unwrap().single::<String>(&CTX).is_err());
    }

    #[test]
    fn entries_mix_lists_and_flags() {
        let value = parse("(effects (font (size 1 1)) hide \"str\")").unwrap();
        let mut d = ListDecoder::new(&value, "effects").unwrap();
        let entries: Vec<_> = d.entries().collect();

        assert!(matches!(&entries[0], Ok(Entry::List(l)) if l.head() == "font"));
        assert!(matches!(&entries[1], Ok(Entry::Flag(f)) if f.name() == "hide"));
        assert_eq!(entries[1].as_ref().unwrap().name(), "hide");
        assert_eq!(
            entries[1].as_ref().unwrap().unexpected().to_string(),
            "unexpected symbol `hide` in `(effects ...)`"
        );
        assert_eq!(
            entries[2].as_ref().unwrap_err().to_string(),
            "unexpected string \"str\" in `(effects ...)`"
        );
    }

    #[test]
    fn children_must_be_lists() {
        let value = parse("(lib (name a) stray)").unwrap();
        let mut d = ListDecoder::new(&value, "lib").unwrap();
        let results: Vec<_> = d.children().collect();
        assert!(results[0].is_ok());
        assert_eq!(
            results[1].as_ref().unwrap_err().to_string(),
            "unexpected symbol `stray` in `(lib ...)`"
        );
    }

    #[test]
    fn read_error_location() {
        let err = from_str::<bool>("\n  maybe", &ParseOptions::new(), &CTX).unwrap_err();
        assert_eq!(err.to_string(), "2:3: expected `yes` or `no`, found symbol `maybe`");

        let err = from_str::<bool>("(", &ParseOptions::new(), &CTX).unwrap_err();
        assert!(matches!(err, ReadError::Parse(_)));
    }
}
