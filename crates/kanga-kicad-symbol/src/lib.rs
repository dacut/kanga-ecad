//! KiCad symbol libraries (`.kicad_sym` files) and symbol definitions.
//!
//! ```
//! use kanga_kicad_symbol::SymbolLib;
//!
//! let source = r#"(kicad_symbol_lib (version 20241209) (generator "kicad_symbol_editor")
//!     (symbol "R" (property "Reference" "R" (at 2 0 90) (effects (font (size 1.27 1.27))))
//!         (symbol "R_0_1" (rectangle (start -1 -2.5) (end 1 2.5)
//!             (stroke (width 0.254) (type default)) (fill (type none))))))"#;
//!
//! let lib = SymbolLib::parse(source).unwrap();
//! let resistor = lib.symbol("R").unwrap();
//! assert_eq!(resistor.reference(), Some("R"));
//! assert_eq!(resistor.units.len(), 1);
//! ```
//!
//! Reading follows KiCad's `SCH_IO_KICAD_SEXPR_PARSER` and writing follows
//! `SCH_IO_KICAD_SEXPR_LIB_CACHE`, so libraries saved by KiCad are reproduced byte for byte.
//! Files from KiCad 7 (format `20220914`) onward can be read.
//!
//! # Differences from KiCad
//!
//! - Order is kept as read. KiCad sorts symbols, fields, and drawing items when it saves;
//!   [`SymbolLib::sort_like_kicad`] applies its symbol order.
//! - Arc points are kept as written, apart from KiCad's correction of arcs in files at version
//!   `20230121` or earlier, which is applied (see [`Arc`]). KiCad's other load-time arc
//!   normalizations are not.
//! - A symbol that cannot be read fails the whole file with [`SymbolLib::parse`]. KiCad instead
//!   skips it with a warning and then refuses to save the library, since saving would lose it.
//!   [`SymbolLib::parse_lenient`] does better: it keeps such symbols as written, reports them in
//!   [`SymbolLib::invalid`], and writes them back unchanged, so the library stays safe to save.
//!   (A library older than [`SYMBOLS_UNCHANGED_SINCE`] cannot be saved with such symbols, which
//!   could read differently in the current format.)
//! - Libraries stored as a directory of `.kicad_sym` files are not handled; read each file.

mod escape;
mod item;
mod pin;
mod placement;
mod shape;
mod stacked;
mod symbol;
mod text;

use {
    kanga_kicad_common::{MIN_SCHEMATIC_VERSION, SCHEMATIC_VERSION},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FileFormat, FormatMode, FromSexpr, List, ListDecoder,
        Location, Locator, ParseOptions, ReadError, ToSexpr, Value, from_str, pair, parse_with,
    },
    std::collections::HashMap,
};

pub use {
    escape::{find_unescaped_brace, unescape, unescape_within},
    item::DrawItem,
    kanga_kicad_common::LineEndingStyle,
    pin::{Pin, PinAlternate, PinNumberDisplay, PinOrientation, PinShape, PinType},
    placement::Placement,
    shape::{Arc, Bezier, Circle, Ellipse, Polyline, Rectangle, ShapeStyle},
    stacked::{StackedSummary, stacked_items},
    symbol::{AssociatedFootprint, BodyStyles, MANDATORY_FIELDS, PinMap, Power, Symbol, Unit},
    text::{Text, TextBox},
};

/// A decoration at one end of a line, in schematic units: [`kanga_kicad_common::LineEnding`]
/// for symbols.
pub type LineEnding = kanga_kicad_common::SchLineEnding;

/// The space between a text box's border and its text, in schematic units:
/// [`kanga_kicad_common::Margins`] for symbols.
pub type Margins = kanga_kicad_common::SchMargins;

/// The generator name written for libraries created with [`SymbolLib::new`].
pub const GENERATOR: &str = "kanga-ecad";

/// A symbol library file: `(kicad_symbol_lib (version ...) (generator ...) (symbol ...) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolLib {
    /// The format version read from the file. Libraries are always written in the current
    /// version, [`SCHEMATIC_VERSION`].
    pub version: u32,

    /// The program that wrote the file.
    pub generator: String,

    /// The version of that program, if recorded.
    pub generator_version: Option<String>,

    /// The symbols, in file order.
    pub symbols: Vec<Symbol>,

    /// Symbols that could not be read by [`parse_lenient`](Self::parse_lenient), kept as
    /// written. Always empty after [`parse`](Self::parse).
    pub invalid: Vec<InvalidSymbol>,
}

/// A symbol [`SymbolLib::parse_lenient`] could not read.
///
/// It is written back exactly as it was read, at its original position among the library's
/// symbols, so saving the library does not lose it.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidSymbol {
    /// The symbol's name, if the list starts with one.
    pub name: Option<String>,

    /// Why it could not be read.
    pub error: DecodeError,

    /// Where in the source the problem is, if known.
    pub location: Option<Location>,

    /// The symbol's position among all of the library's symbols (valid and invalid) in file
    /// order. When writing, it is put back at this position; if the library now has fewer
    /// symbols, it goes at the end.
    pub position: usize,

    /// The symbol's S-expression, as read.
    pub value: Value,
}

impl InvalidSymbol {
    /// Records `value`, a `(symbol ...)` list that failed to decode with `error`, at `position`
    /// among its library's symbols. The location is left for the caller, which has the source.
    pub fn new(value: &Value, error: DecodeError, position: usize) -> Self {
        let name = value
            .as_list()
            .and_then(|list| list.args().first())
            .and_then(|name| name.as_atom())
            .map(|atom| atom.text().to_owned());

        Self { name, error, location: None, position, value: value.clone() }
    }
}

/// Encodes `symbols` with the `invalid` ones put back at their positions (see
/// [`InvalidSymbol::position`]), for writing a library or a schematic's `lib_symbols`.
pub fn encode_symbols(
    symbols: &[Symbol],
    invalid: &[InvalidSymbol],
    ctx: &Context,
) -> Result<Vec<Value>, EncodeError> {
    let mut sorted: Vec<&InvalidSymbol> = invalid.iter().collect();
    sorted.sort_by_key(|symbol| symbol.position);
    let mut invalid = sorted.into_iter().peekable();
    let mut symbols = symbols.iter();
    let mut values = Vec::new();

    for position in 0.. {
        if let Some(symbol) = invalid.next_if(|symbol| symbol.position <= position) {
            values.push(symbol.value.clone());
        } else if let Some(symbol) = symbols.next() {
            values.push(symbol.to_sexpr(ctx)?);
        } else if let Some(symbol) = invalid.next() {
            values.push(symbol.value.clone());
        } else {
            break;
        }
    }

    Ok(values)
}

impl Default for SymbolLib {
    fn default() -> Self {
        Self::new()
    }
}

impl SymbolLib {
    /// Creates an empty library.
    pub fn new() -> Self {
        Self {
            version: SCHEMATIC_VERSION,
            generator: GENERATOR.to_owned(),
            generator_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            symbols: Vec::new(),
            invalid: Vec::new(),
        }
    }

    /// Parses the text of a `.kicad_sym` file. Fails if any symbol cannot be read; see
    /// [`parse_lenient`](Self::parse_lenient) to keep the rest.
    pub fn parse(source: &str) -> Result<Self, ReadError> {
        from_str(source, &ParseOptions::new(), &Context::default())
    }

    /// Parses the text of a `.kicad_sym` file, setting aside symbols that cannot be read.
    ///
    /// Those symbols are listed in [`invalid`](Self::invalid), with the reason and location, and
    /// are written back unchanged. Problems outside individual symbols are still errors: invalid
    /// syntax (such as unbalanced parentheses), a malformed header, or an unsupported version.
    pub fn parse_lenient(source: &str) -> Result<Self, ReadError> {
        let value = parse_with(source, &ParseOptions::new()).map_err(ReadError::Parse)?;

        let mut lib = Self::decode(&value, true).map_err(|error| {
            let location = error.span().map(|span| span.location(source));
            ReadError::Decode { error, location }
        })?;

        let mut locator = Locator::new(source);

        for invalid in &mut lib.invalid {
            invalid.location = invalid.error.span().map(|span| locator.locate(span.start));
        }

        Ok(lib)
    }

    /// Formats the library as KiCad writes `.kicad_sym` files.
    pub fn to_kicad_string(&self) -> Result<String, EncodeError> {
        let ctx = Context::for_format(FileFormat::SymbolLibrary, SCHEMATIC_VERSION);
        Ok(self.to_sexpr(&ctx)?.to_kicad_string(FormatMode::Normal))
    }

    /// The first symbol named `name`.
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.name == name)
    }

    /// The first symbol named `name`, mutably.
    pub fn symbol_mut(&mut self, name: &str) -> Option<&mut Symbol> {
        self.symbols.iter_mut().find(|s| s.name == name)
    }

    /// The symbol whose drawings `symbol` has: the end of its line of parents, or `symbol` itself if
    /// it is not derived. `None` if a parent is missing from the library or is its own ancestor.
    pub fn root<'a>(&'a self, symbol: &'a Symbol) -> Option<&'a Symbol> {
        let mut root = symbol;

        for _ in 0..=self.symbols.len() {
            match &root.extends {
                None => return Some(root),
                Some(parent) => root = self.symbol(parent)?,
            }
        }

        None
    }

    /// Sorts the symbols as KiCad does when saving: parents before the symbols derived from
    /// them (by inheritance depth), then by name.
    pub fn sort_like_kicad(&mut self) {
        let parents: HashMap<&str, &str> = self
            .symbols
            .iter()
            .filter_map(|s| Some((s.name.as_str(), s.extends.as_deref()?)))
            .collect();

        let depth = |name: &str| {
            let mut depth = 0usize;
            let mut current = name;

            // Bounded, in case of a cycle.
            while let Some(parent) = parents.get(current) {
                depth += 1;
                current = parent;

                if depth > parents.len() {
                    break;
                }
            }

            depth
        };

        let depths: Vec<usize> = self.symbols.iter().map(|s| depth(&s.name)).collect();
        let mut keyed: Vec<_> = depths.into_iter().zip(self.symbols.drain(..)).collect();
        keyed.sort_by(|(da, a), (db, b)| da.cmp(db).then_with(|| a.name.cmp(&b.name)));
        self.symbols = keyed.into_iter().map(|(_, s)| s).collect();
    }
}

/// Reads `(kicad_symbol_lib ...)` as KiCad's `ParseLib` does, failing if any symbol cannot be
/// read.
impl FromSexpr for SymbolLib {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, false)
    }
}

impl SymbolLib {
    /// Reads `(kicad_symbol_lib ...)`. When `lenient`, symbols that fail to decode are set aside
    /// in [`invalid`](Self::invalid) instead of failing the library.
    fn decode(value: &Value, lenient: bool) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "kicad_symbol_lib")?;
        let mut lib = Self {
            version: SCHEMATIC_VERSION,
            generator: String::new(),
            generator_version: None,
            symbols: Vec::new(),
            invalid: Vec::new(),
        };

        // Without a version, KiCad assumes the current one.
        let mut ctx = Context::for_format(FileFormat::SymbolLibrary, SCHEMATIC_VERSION);

        // The version decides how everything else is read, so it is read first, wherever it is.
        if let Some(version) = value.as_list().and_then(|list| {
            list.items.iter().find(|item| item.as_list().is_some_and(|l| l.is("version")))
        }) {
            let child = ListDecoder::new(version, "version")?;
            let version_value = child.value();
            lib.version = child.single(&ctx)?;

            if lib.version < MIN_SCHEMATIC_VERSION {
                return Err(DecodeError::invalid(
                    format!(
                        "symbol library version {} is older than the oldest supported \
                                 version {MIN_SCHEMATIC_VERSION} (KiCad 7)",
                        lib.version
                    ),
                    version_value,
                ));
            }

            if lib.version > SCHEMATIC_VERSION {
                return Err(DecodeError::unsupported_version(
                    lib.version,
                    SCHEMATIC_VERSION,
                    version_value,
                ));
            }

            ctx = ctx.with_version(lib.version);
        }

        for child in d.children() {
            let child = child?;

            match child.head() {
                // Read first, above.
                "version" => {}

                "generator" => lib.generator = child.single(&ctx)?,
                "generator_version" => lib.generator_version = Some(child.single(&ctx)?),
                "symbol" => match child.decode(&ctx) {
                    Ok(symbol) => lib.symbols.push(symbol),
                    Err(error) if lenient => {
                        let position = lib.symbols.len() + lib.invalid.len();
                        lib.invalid.push(InvalidSymbol::new(child.value(), error, position));
                    }
                    Err(error) => return Err(error),
                },

                _ => return Err(child.unexpected()),
            }
        }

        Ok(lib)
    }
}

/// The last version whose symbols read differently in the current format: before it, a `~` pin
/// name meant empty (20250318), body styles were implied (20250827), and bold text was wider
/// (20260826), and arcs up to 20230121 were corrected on reading. The readable symbols of an older
/// library are migrated when they are read, but symbols kept as written by
/// [`SymbolLib::parse_lenient`] are not.
pub const SYMBOLS_UNCHANGED_SINCE: u32 = 20260826;

/// Writes `(kicad_symbol_lib ...)` in the current format version.
///
/// Fails for a library older than [`SYMBOLS_UNCHANGED_SINCE`] that still has symbols that could
/// not be read: written unchanged into a current-format file, they could read back differently.
/// Remove or repair them (from [`SymbolLib::invalid`]) to save such a library.
impl ToSexpr for SymbolLib {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        if !self.invalid.is_empty() && self.version != 0 && self.version < SYMBOLS_UNCHANGED_SINCE {
            return Err(EncodeError::Invalid(format!(
                "{} unreadable symbols of a version {} library are kept as written, and could \
                 read differently in the current format; remove or repair them to save",
                self.invalid.len(),
                self.version
            )));
        }

        let ctx = &ctx.with_format(FileFormat::SymbolLibrary);
        let mut list = List::named("kicad_symbol_lib")?
            .with(pair("version", &SCHEMATIC_VERSION, ctx)?)
            .with(pair("generator", &self.generator, ctx)?);

        if let Some(version) = &self.generator_version {
            list.push(pair("generator_version", version, ctx)?);
        }

        for value in encode_symbols(&self.symbols, &self.invalid, ctx)? {
            list.push(value);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::{Property, SchCoord},
    };

    const LIB: &str = r#"(kicad_symbol_lib
	(version 20261123)
	(generator "kicad_symbol_editor")
	(generator_version "10.99")
	(symbol "R"
		(pin_numbers
			(hide yes)
		)
		(pin_names
			(offset 0)
		)
		(exclude_from_sim no)
		(in_bom yes)
		(on_board yes)
		(in_pos_files yes)
		(duplicate_pin_numbers_are_jumpers no)
		(property "Reference" "R"
			(at 2.032 0 90)
			(show_name no)
			(do_not_autoplace no)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Value" "R"
			(at 0 0 90)
			(show_name no)
			(do_not_autoplace no)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Footprint" ""
			(at -1.778 0 90)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Datasheet" "~"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Description" "Resistor"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "ki_keywords" "R res resistor"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "ki_fp_filters" "R_*"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(symbol "R_0_1"
			(rectangle
				(start -1.016 -2.54)
				(end 1.016 2.54)
				(stroke
					(width 0.254)
					(type default)
				)
				(fill
					(type none)
				)
			)
		)
		(symbol "R_1_1"
			(pin passive line
				(at 0 3.81 270)
				(length 1.27)
				(name "~"
					(effects
						(font
							(size 1.27 1.27)
						)
					)
				)
				(number "1"
					(effects
						(font
							(size 1.27 1.27)
						)
					)
				)
			)
		)
		(embedded_fonts no)
	)
	(symbol "R_Small"
		(extends "R")
		(property "Reference" "R"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Value" "R_Small"
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Footprint" ""
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Datasheet" ""
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(property "Description" ""
			(at 0 0 0)
			(show_name no)
			(do_not_autoplace no)
			(hide yes)
			(effects
				(font
					(size 1.27 1.27)
				)
			)
		)
		(embedded_fonts no)
	)
)
"#;

    #[test]
    fn round_trip() {
        let lib = SymbolLib::parse(LIB).unwrap();
        assert_eq!(lib.symbols.len(), 2);

        let r = lib.symbol("R").unwrap();
        assert_eq!(r.keywords, "R res resistor");
        assert_eq!(r.footprint_filters, ["R_*"]);
        assert!(!r.show_pin_numbers);
        assert_eq!(r.pin_name_offset, kanga_kicad_common::SchCoord::ZERO);
        assert_eq!(r.units.len(), 2);
        assert_eq!(r.pins().count(), 1);
        assert_eq!(r.description(), Some("Resistor"));

        assert_eq!(lib.symbol("R_Small").unwrap().extends.as_deref(), Some("R"));
        assert_eq!(lib.to_kicad_string().unwrap(), LIB);
    }

    #[test]
    fn shared_types_infer_schematic_units() {
        // These names were this crate's own types, in schematic units, before they moved to the
        // common crate; they still need no annotation.
        let ending = LineEnding::default();
        assert_eq!(ending.style, LineEndingStyle::None);
        let margins = Margins::default();
        assert_eq!(margins.left, SchCoord::ZERO);
    }

    #[test]
    fn version_limits() {
        let old = "(kicad_symbol_lib (version 20211014) (generator kicad_symbol_editor))";
        assert!(SymbolLib::parse(old).unwrap_err().to_string().contains("older than"));

        let new = "(kicad_symbol_lib (version 29990101) (generator kicad_symbol_editor))";
        assert!(SymbolLib::parse(new).unwrap_err().to_string().contains("newer than"));
    }

    #[test]
    fn sorts_like_kicad() {
        let mut lib = SymbolLib::new();

        for (name, parent) in [("Z", None), ("B", Some("C")), ("C", Some("Z")), ("A", None)] {
            let mut symbol = Symbol::new(name);
            symbol.extends = parent.map(str::to_owned);
            lib.symbols.push(symbol);
        }

        lib.sort_like_kicad();
        let names: Vec<_> = lib.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["A", "Z", "C", "B"]);
    }

    #[test]
    fn field_normalization() {
        let src = r#"(kicad_symbol_lib (version 20220914) (generator kicad_symbol_editor)
            (symbol "X"
                (property "reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Note" "a" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Note" "b" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "ki_description" "Old style" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "ki_fp_filters" "SOIC{space}8* DIP*" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "ki_locked" "" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (symbol "X_1_1") (symbol "X_1_2" (text "alt" (at 0 0 0) (effects (font (size 1 1)))))))"#;
        let lib = SymbolLib::parse(src).unwrap();
        let x = &lib.symbols[0];

        let names: Vec<_> = x.properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["Reference", "Value", "Footprint", "Datasheet", "Description", "Note", "Note_1"]
        );
        assert_eq!(x.reference(), Some("U"));
        assert_eq!(x.description(), Some("Old style"));
        assert!(x.property("Footprint").unwrap().hidden);
        assert_eq!(x.footprint_filters, ["SOIC 8*", "DIP*"]);
        assert!(x.locked_units);

        // Older files infer De Morgan from drawings in body style 2.
        assert_eq!(x.body_styles, BodyStyles::DeMorgan);

        let text = lib.to_kicad_string().unwrap();
        assert!(text.contains("(body_styles demorgan)"));
        assert!(text.contains("(property \"ki_fp_filters\" \"SOIC{space}8* DIP*\""));
        assert!(text.contains("(property \"ki_locked\" \"\""));
    }

    /// Later entries and maps replace earlier ones, in their places.
    #[test]
    fn repeated_pin_maps() {
        let text = r#"(kicad_symbol_lib (version 20261123) (generator "x") (symbol "R" (pin_maps
            (pin_map "a" (entry "1" "x"))
            (pin_map "b" (entry "1" "p") (entry "2" "q") (entry "1" "r"))
            (pin_map "a" (entry "3" "y")))))"#;
        let library = SymbolLib::parse(text).unwrap();
        let maps = &library.symbols[0].pin_maps;
        let entries = |map: &PinMap| -> Vec<String> {
            map.entries.iter().map(|(pin, pad)| format!("{pin}{pad}")).collect()
        };
        assert_eq!((maps[0].name.as_str(), entries(&maps[0])), ("a", vec!["3y".to_owned()]));
        let second = vec!["1r".to_owned(), "2q".to_owned()];
        assert_eq!((maps[1].name.as_str(), entries(&maps[1]), maps.len()), ("b", second, 2));
    }

    #[test]
    fn units_and_root_items() {
        let src = r#"(kicad_symbol_lib (version 20261123) (generator x)
            (symbol "Lib:U"
                (body_styles "Normal" "Alt")
                (symbol "U_2_1" (unit_name "B"))
                (symbol "U_1_3" (text "pruned" (at 0 0 0) (effects (font (size 1 1)))))
                (circle (center 0 0) (radius 1))))"#;
        let lib = SymbolLib::parse(src).unwrap();
        let u = &lib.symbols[0];
        assert_eq!(u.item_name(), "U");
        assert_eq!(u.unit(2, 1).unwrap().display_name.as_deref(), Some("B"));
        assert!(u.unit(1, 3).is_none(), "body style beyond the declared count is dropped");
        assert_eq!(u.unit(1, 1).unwrap().items.len(), 1, "root items go to unit 1");
        assert_eq!(u.unit_count(), 2);

        let text = lib.to_kicad_string().unwrap();
        assert!(text.contains("(symbol \"U_2_1\""));
        assert!(text.contains("(body_styles \"Normal\" \"Alt\")"));
    }

    #[test]
    fn decode_errors() {
        let bad = |symbol: &str| {
            let src = format!("(kicad_symbol_lib (version 20261123) (generator x) {symbol})");
            SymbolLib::parse(&src).unwrap_err().to_string()
        };

        assert!(bad(r#"(symbol "R" (symbol "Q_1_1"))"#).contains("prefix"));
        assert!(bad(r#"(symbol "R" (symbol "R_1"))"#).contains("suffix"));
        assert!(bad(r#"(symbol "R" (symbol "R_a_1"))"#).contains("number"));
        assert!(bad(r#"(symbol "R" (power maybe))"#).contains("global or local"));
        assert!(bad(r#"(symbol "R" (jumper_pin_groups (a b)))"#).contains("quoted"));
        assert!(bad(r#"(symbol "R" (wire))"#).contains("unexpected"));
    }

    const DAMAGED: &str = r#"(kicad_symbol_lib (version 20261123) (generator x)
        (symbol "A" (embedded_fonts no))
        (symbol "B" (pin wavy line))
        (symbol "C" (embedded_fonts no))
        (symbol "D" CORRUPT_DATA_HERE (embedded_fonts no)))"#;

    #[test]
    fn strict_parse_rejects_damaged_symbols() {
        let error = SymbolLib::parse(DAMAGED).unwrap_err().to_string();
        assert!(error.starts_with("3:"), "{error}");
    }

    #[test]
    fn lenient_parse_keeps_damaged_symbols() {
        let lib = SymbolLib::parse_lenient(DAMAGED).unwrap();
        let names: Vec<_> = lib.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["A", "C"]);

        let invalid: Vec<_> = lib
            .invalid
            .iter()
            .map(|s| (s.name.as_deref(), s.position, s.location.map(|l| l.line)))
            .collect();
        assert_eq!(invalid, [(Some("B"), 1, Some(3)), (Some("D"), 3, Some(5))]);
        assert!(lib.invalid[0].error.to_string().contains("pin electrical type"));

        // Damaged symbols are written back unchanged and in place.
        let text = lib.to_kicad_string().unwrap();
        let reread = SymbolLib::parse_lenient(&text).unwrap();
        assert_eq!(reread.symbols, lib.symbols);
        let order: Vec<_> = text
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("(symbol \"")?.split('"').next())
            .collect();
        assert_eq!(order, ["A", "B", "C", "D"]);
        assert!(text.contains("(symbol \"D\" CORRUPT_DATA_HERE"));
        assert_eq!(reread.invalid.len(), 2);
    }

    #[test]
    fn version_applies_wherever_it_is() {
        // A `~` pin name meant empty before 20250318, even with the version after the symbol.
        let src = r#"(kicad_symbol_lib
            (symbol "A" (symbol "A_1_1" (pin input line (at 0 0 0) (length 2.54)
                (name "~" (effects (font (size 1 1)))) (number "1" (effects (font (size 1 1)))))))
            (version 20250101) (generator x))"#;
        let lib = SymbolLib::parse(src).unwrap();
        assert_eq!(lib.version, 20250101);
        let pin = lib.symbols[0].units[0].items.iter().find_map(|item| match item {
            DrawItem::Pin(pin) => Some(pin),
            _ => None,
        });
        assert_eq!(pin.unwrap().name, "");
    }

    #[test]
    fn older_libraries_with_invalid_symbols_are_not_saved() {
        let mut lib = SymbolLib::parse_lenient(&DAMAGED.replace("20261123", "20250101")).unwrap();
        let error = lib.to_kicad_string().unwrap_err().to_string();
        assert!(error.contains("version 20250101"), "{error}");

        // Once the unreadable symbols are dealt with, the rest is migrated and written.
        lib.invalid.clear();
        assert!(lib.to_kicad_string().unwrap().contains("(version 20261123)"));
    }

    #[test]
    fn out_of_range_numbers_make_a_symbol_unreadable() {
        let src = r#"(kicad_symbol_lib (version 20261123) (generator x)
            (symbol "A" (embedded_fonts no))
            (symbol "B" (symbol "B_0_1" (text "x" (at 0 0 1e999) (effects (font (size 1 1)))))))"#;
        assert!(SymbolLib::parse(src).is_err());

        let lib = SymbolLib::parse_lenient(src).unwrap();
        assert_eq!(lib.invalid.len(), 1);
        assert!(lib.to_kicad_string().unwrap().contains("1e999"));
    }

    #[test]
    fn invalid_symbols_survive_edits() {
        let mut lib = SymbolLib::parse_lenient(DAMAGED).unwrap();
        lib.symbols.clear();
        let text = lib.to_kicad_string().unwrap();
        let reread = SymbolLib::parse_lenient(&text).unwrap();
        let names: Vec<_> = reread.invalid.iter().map(|s| s.name.as_deref()).collect();
        assert_eq!(names, [Some("B"), Some("D")]);
    }

    #[test]
    fn lenient_parse_still_rejects_file_level_problems() {
        assert!(SymbolLib::parse_lenient("(kicad_symbol_lib (symbol \"A\"").is_err());
        assert!(SymbolLib::parse_lenient("(kicad_symbol_lib (version 20211014))").is_err());
        assert!(SymbolLib::parse_lenient("(kicad_symbol_lib (bogus))").is_err());
        assert!(SymbolLib::parse_lenient("(kicad_sch (version 20261123))").is_err());
    }

    #[test]
    fn new_symbol_has_mandatory_fields() {
        let symbol = Symbol::new("New");
        let names: Vec<_> = symbol.properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, MANDATORY_FIELDS);
        assert!(!symbol.properties[0].hidden && symbol.properties[2].hidden);
        assert_eq!(symbol.properties[0], {
            let mut p = Property::new("Reference", "");
            p.hidden = false;
            p
        });
    }

    #[test]
    fn unit_names() {
        let source = r#"(kicad_symbol_lib (version 20251024) (generator "test")
            (symbol "S" (body_styles "One" "Two") (symbol "S_1_1") (symbol "S_2_1" (unit_name "first"))
                (symbol "S_2_2" (unit_name "second"))))"#;
        let lib = SymbolLib::parse(source).unwrap();
        let symbol = lib.symbol("S").unwrap();
        let names = [1, 2, 26, 27, 52, 53, 702, 703].map(|unit| symbol.unit_name(unit));
        assert_eq!(names, ["A", "second", "Z", "AA", "AZ", "BA", "ZZ", "AAA"]);
    }

    #[test]
    fn roots() {
        let source = r#"(kicad_symbol_lib (version 20251024) (generator "test")
            (symbol "A") (symbol "B" (extends "A")) (symbol "C" (extends "B"))
            (symbol "Lost" (extends "Nothing"))
            (symbol "X" (extends "Y")) (symbol "Y" (extends "X")))"#;
        let lib = SymbolLib::parse(source).unwrap();
        let root = |name: &str| lib.root(lib.symbol(name).unwrap()).map(|root| &root.name[..]);
        assert_eq!(["A", "B", "C"].map(root), [Some("A"); 3]);
        assert_eq!(["Lost", "X", "Y"].map(root), [None; 3]);
    }
}
