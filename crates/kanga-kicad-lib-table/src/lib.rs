//! KiCad library tables: the `sym-lib-table`, `fp-lib-table`, and `design-block-lib-table` files
//! that map library nicknames to locations.
//!
//! ```text
//! (sym_lib_table
//!     (version 7)
//!     (lib (name "Device") (type "KiCad") (uri "${KICAD9_SYMBOL_DIR}/Device.kicad_sym") (options "") (descr "Generic symbols"))
//! )
//! ```
//!
//! Reading follows KiCad's library table grammar (`include/libraries/library_table_grammar.h`)
//! and writing follows `LIBRARY_TABLE::Format` (`common/libraries/library_table.cpp`), so a table
//! saved by KiCad is written back byte for byte.
//!
//! ```
//! use kanga_kicad_lib_table::{LibTable, LibTableKind};
//!
//! let table = LibTable::parse(
//!     r#"(fp_lib_table (version 7) (lib (name "Mine") (type "KiCad") (uri "${KIPRJMOD}/Mine.pretty") (options "") (descr "")))"#,
//! )
//! .unwrap();
//!
//! assert_eq!(table.kind, LibTableKind::Footprint);
//! assert_eq!(table.row("Mine").unwrap().uri, "${KIPRJMOD}/Mine.pretty");
//! ```

mod options;

use kanga_kicad_sexpr::{
    Context, DecodeError, EncodeError, FormatMode, FromSexpr, List, ListDecoder, ParseOptions,
    ReadError, StringSyntax, ToSexpr, Value, from_str, shorten,
};

pub use options::{OPTION_SEPARATOR, UnwritableOptions, format_options, parse_options};

/// The table format version KiCad writes. KiCad writes this regardless of the version it read.
pub const CURRENT_VERSION: u32 = 7;

/// Which kind of library a table lists.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LibTableKind {
    /// Symbol libraries: `sym-lib-table`, `(sym_lib_table ...)`.
    Symbol,

    /// Footprint libraries: `fp-lib-table`, `(fp_lib_table ...)`.
    Footprint,

    /// Design block libraries: `design-block-lib-table`, `(design_block_lib_table ...)`.
    DesignBlock,
}

impl LibTableKind {
    /// All kinds.
    pub const ALL: [Self; 3] = [Self::Symbol, Self::Footprint, Self::DesignBlock];

    /// The head symbol of the table's root list.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Symbol => "sym_lib_table",
            Self::Footprint => "fp_lib_table",
            Self::DesignBlock => "design_block_lib_table",
        }
    }

    /// The kind whose root list head is `keyword`.
    pub fn from_keyword(keyword: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.keyword() == keyword)
    }

    /// The conventional file name for this kind of table.
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Symbol => "sym-lib-table",
            Self::Footprint => "fp-lib-table",
            Self::DesignBlock => "design-block-lib-table",
        }
    }
}

/// A library table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibTable {
    /// Which kind of library the table lists.
    pub kind: LibTableKind,

    /// The `(version ...)` read from the file, if any. This is informational: tables are always
    /// written with [`CURRENT_VERSION`], as KiCad does.
    pub version: Option<u32>,

    /// The libraries, in file order.
    pub rows: Vec<LibTableRow>,
}

impl LibTable {
    /// Creates an empty table.
    pub fn new(kind: LibTableKind) -> Self {
        Self { kind, version: None, rows: Vec::new() }
    }

    /// Parses a table from the text of a library table file.
    pub fn parse(source: &str) -> Result<Self, ReadError> {
        let options = ParseOptions::new().with_strings(StringSyntax::LibraryTable);
        from_str(source, &options, &Context::default())
    }

    /// Formats the table as KiCad writes library table files.
    pub fn to_kicad_string(&self) -> Result<String, EncodeError> {
        let value = self.to_sexpr(&Context::new(CURRENT_VERSION))?;
        Ok(value.to_kicad_string(FormatMode::LibraryTable))
    }

    /// The first row whose nickname is `name`.
    pub fn row(&self, name: &str) -> Option<&LibTableRow> {
        self.rows.iter().find(|row| row.name == name)
    }

    /// The first row whose nickname is `name`, mutably.
    pub fn row_mut(&mut self, name: &str) -> Option<&mut LibTableRow> {
        self.rows.iter_mut().find(|row| row.name == name)
    }
}

impl FromSexpr for LibTable {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::any(value)?;

        let Some(kind) = LibTableKind::from_keyword(d.head()) else {
            return Err(DecodeError::expected(
                "`(sym_lib_table ...)`, `(fp_lib_table ...)`, or `(design_block_lib_table ...)`",
                value,
            ));
        };

        let mut table = Self::new(kind);
        let mut ctx = Context::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                // KiCad's grammar only allows the version before the first row.
                "version" if table.version.is_none() && table.rows.is_empty() => {
                    let version = parse_version(child, &ctx)?;
                    table.version = Some(version);
                    ctx = Context::new(version);
                }

                "lib" => table.rows.push(child.decode(&ctx)?),
                _ => return Err(child.unexpected()),
            }
        }

        Ok(table)
    }
}

/// KiCad reads the version as text (quoted or not) and converts it to an integer.
fn parse_version(child: ListDecoder<'_>, ctx: &Context) -> Result<u32, DecodeError> {
    let value = child.value();
    let text: String = child.single(ctx)?;
    text.parse().map_err(|_| {
        DecodeError::invalid(format!("invalid table version `{}`", shorten(&text)), value)
    })
}

impl ToSexpr for LibTable {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named(self.kind.keyword())?
            .with(List::named("version")?.with(CURRENT_VERSION.to_sexpr(ctx)?));

        for row in &self.rows {
            list.push(row.to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

/// One library in a [`LibTable`].
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct LibTableRow {
    /// The library's nickname, used to refer to it (e.g. in `Device:R`). `(name ...)`.
    pub name: String,

    /// The library format plugin, such as `KiCad`, `Legacy`, `Eagle`, or `Table` for a nested
    /// table. `(type ...)`.
    pub library_type: String,

    /// Where the library lives; may contain `${VARIABLE}` references. `(uri ...)`.
    ///
    /// When written, backslashes are converted to forward slashes, as KiCad does.
    pub uri: String,

    /// Plugin options, encoded as `name=value` pairs separated by `|` (see [`parse_options`]).
    /// `(options ...)`.
    pub options: String,

    /// A human-readable description. `(descr ...)`.
    pub description: String,

    /// Whether the library is disabled. `(disabled)`.
    pub disabled: bool,

    /// Whether the library is hidden from library browsers. `(hidden)`.
    pub hidden: bool,
}

impl FromSexpr for LibTableRow {
    /// Reads a `(lib ...)` row. As in KiCad, missing properties are empty and a repeated property
    /// takes its last value.
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "lib")?;
        let mut row = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "name" => row.name = child.single(ctx)?,
                "type" => row.library_type = child.single(ctx)?,
                "uri" => row.uri = child.single(ctx)?,
                "options" => row.options = child.single(ctx)?,
                "descr" => row.description = child.single(ctx)?,

                "disabled" => {
                    child.finish()?;
                    row.disabled = true;
                }

                "hidden" => {
                    child.finish()?;
                    row.hidden = true;
                }

                _ => return Err(child.unexpected()),
            }
        }

        Ok(row)
    }
}

impl ToSexpr for LibTableRow {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let property = |name: &str, value: &str| -> Result<List, EncodeError> {
            Ok(List::named(name)?.with(value.to_sexpr(ctx)?))
        };

        let mut list = List::named("lib")?
            .with(property("name", &self.name)?)
            .with(property("type", &self.library_type)?)
            .with(property("uri", &self.uri.replace('\\', "/"))?)
            .with(property("options", &self.options)?)
            .with(property("descr", &self.description)?);

        if self.disabled {
            list.push(List::named("disabled")?);
        }

        if self.hidden {
            list.push(List::named("hidden")?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::DecodeErrorKind};

    const SAMPLE: &str = "(sym_lib_table\n\
        \t(version 7)\n\
        \t(lib (name \"Device\") (type \"KiCad\") (uri \"${KICAD9_SYMBOL_DIR}/Device.kicad_sym\") \
        (options \"\") (descr \"Generic symbols\"))\n\
        \t(lib (name \"Old\") (type \"Legacy\") (uri \"C:/libs/old.lib\") (options \"\") (descr \
        \"\") (disabled) (hidden))\n\
        )\n";

    #[test]
    fn round_trip() {
        let table = LibTable::parse(SAMPLE).unwrap();
        assert_eq!(table.kind, LibTableKind::Symbol);
        assert_eq!(table.version, Some(7));
        assert_eq!(table.rows.len(), 2);

        let device = table.row("Device").unwrap();
        assert_eq!(device.library_type, "KiCad");
        assert_eq!(device.description, "Generic symbols");
        assert!(!device.disabled && !device.hidden);

        let old = table.row("Old").unwrap();
        assert!(old.disabled && old.hidden);

        assert_eq!(table.to_kicad_string().unwrap(), SAMPLE);
    }

    #[test]
    fn legacy_and_lenient_input() {
        // Unquoted values, missing properties, no version, repeated property (last wins), and a
        // Windows path whose backslashes are not escapes.
        let src = r#"(fp_lib_table
            (lib (name 74xx)(type Legacy)(uri "C:\libs\74xx.lib")(name Renamed))
        )"#;
        let mut table = LibTable::parse(src).unwrap();
        assert_eq!(table.version, None);

        let row = &table.rows[0];
        assert_eq!(row.name, "Renamed");
        assert_eq!(row.library_type, "Legacy");
        assert_eq!(row.uri, r"C:\libs\74xx.lib");
        assert_eq!(row.options, "");

        table.row_mut("Renamed").unwrap().description = "Logic".into();
        assert_eq!(
            table.to_kicad_string().unwrap(),
            "(fp_lib_table\n\t(version 7)\n\t(lib (name \"Renamed\") (type \"Legacy\") (uri \
             \"C:/libs/74xx.lib\") (options \"\") (descr \"Logic\"))\n)\n"
        );
    }

    #[test]
    fn empty_table() {
        let table = LibTable::new(LibTableKind::DesignBlock);
        let text = table.to_kicad_string().unwrap();
        assert_eq!(text, "(design_block_lib_table\n\t(version 7)\n)\n");
        assert_eq!(LibTable::parse(&text).unwrap(), LibTable { version: Some(7), ..table });
    }

    #[test]
    fn quoted_version() {
        assert_eq!(LibTable::parse("(sym_lib_table (version \"6\"))").unwrap().version, Some(6));
    }

    #[test]
    fn errors() {
        let err = |src: &str| match LibTable::parse(src).unwrap_err() {
            ReadError::Decode { error, location } => (error, location.unwrap()),
            other => panic!("expected a decode error, got {other}"),
        };

        let (e, _) = err("(foo_lib_table)");
        assert!(matches!(e.kind(), DecodeErrorKind::Expected { .. }), "{e}");

        let (e, loc) = err("(sym_lib_table\n  (lib (name a) (bogus b)))");
        assert_eq!(e.to_string(), "unexpected `(bogus ...)` in `(lib ...)`");
        assert_eq!((loc.line, loc.column), (2, 17));

        let (e, _) = err("(sym_lib_table (lib (name a b)))");
        assert_eq!(e.to_string(), "unexpected symbol `b` in `(name ...)`");

        let (e, _) = err("(sym_lib_table (lib (hidden yes)))");
        assert_eq!(e.to_string(), "unexpected symbol `yes` in `(hidden ...)`");

        let (e, _) = err("(sym_lib_table (version x))");
        assert_eq!(e.to_string(), "invalid table version `x`");

        let (e, _) = err("(sym_lib_table (lib (name a)) (version 7))");
        assert_eq!(e.to_string(), "unexpected `(version ...)` in `(sym_lib_table ...)`");

        assert!(matches!(LibTable::parse("(sym_lib_table"), Err(ReadError::Parse(_))));
    }
}
