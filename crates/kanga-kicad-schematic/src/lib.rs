//! KiCad schematics (`.kicad_sch` files).
//!
//! ```
//! use kanga_kicad_schematic::{Item, Schematic};
//!
//! let source = r#"(kicad_sch (version 20250114) (generator "eeschema")
//!     (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!     (wire (pts (xy 10 10) (xy 20 10)) (stroke (width 0) (type default))
//!         (uuid "00000000-0000-0000-0000-000000000001"))
//!     (label "SDA" (at 10 10 0) (effects (font (size 1.27 1.27)) (justify left bottom))
//!         (uuid "00000000-0000-0000-0000-000000000002")))"#;
//!
//! let schematic = Schematic::parse(source).unwrap();
//! assert_eq!(schematic.items.len(), 2);
//! assert!(matches!(&schematic.items[1], Item::Label(label) if label.text == "SDA"));
//! ```
//!
//! Reading follows KiCad's `SCH_IO_KICAD_SEXPR_PARSER` and writing follows `SCH_IO_KICAD_SEXPR`,
//! so schematics saved by KiCad are reproduced byte for byte. Files from KiCad 7 onward can be
//! read. Symbol definitions in `lib_symbols` are [`kanga_kicad_symbol::Symbol`]s.
//!
//! # Scope
//!
//! This crate reads and writes one sheet file. Data that depends on the whole project is kept
//! as written rather than recomputed: KiCad, when saving a project, refreshes each symbol's
//! `Reference` from its instances, drops instances and group members that no longer exist, and
//! moves bus aliases to the project file.
//!
//! # Differences from KiCad
//!
//! - Order is kept as read; KiCad sorts items when it saves ([`Schematic::sort_like_kicad`]
//!   applies its order).
//! - Arcs and text angles are kept as written; KiCad normalizes some of them when loading older or
//!   hand-edited files.
//! - [`Schematic::parse_lenient`] keeps items it cannot read and writes them back unchanged.

mod connect;
mod instance;
mod item;
mod memory;
mod misc;
mod shape;
mod sheet;
mod symbol;
mod text;
mod unique;
mod util;

use {
    crate::memory::schematic_memory,
    kanga_kicad_common::{
        EmbeddedFiles, MIN_SCHEMATIC_VERSION, Paper, SCHEMATIC_VERSION, TitleBlock, Uuid,
    },
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FileFormat, FormatMode, FromSexpr, List, ListDecoder,
        Locator, ParseErrorKind, ParseOptions, ReadError, ToSexpr, Value, from_str, pair,
        parse_with,
    },
    kanga_kicad_symbol::{InvalidSymbol, SYMBOLS_UNCHANGED_SINCE, Symbol, encode_symbols},
};

pub use {
    connect::{BusEntry, Junction, Line, LineKind, NoConnect},
    instance::{InstancePath, PinMapMode, PinMapOverride, ProjectInstances, Variant, VariantBase},
    item::Item,
    kanga_kicad_common::InvalidItem,
    misc::{BusAlias, Group, LegacySymbolInstance, NetChain, PageInstance},
    shape::{Image, RuleArea, RuleAreaInstance, Shape, ShapeKind},
    sheet::{
        SHEET_FILE_FIELD, SHEET_NAME_FIELD, SHEET_REF_SUFFIX_FIELD, Sheet, SheetInstance, SheetPin,
        SheetSide,
    },
    symbol::{
        Mirror, Passthrough, PlacedPin, PlacedSymbol, SYMBOL_FIELDS, SymbolInstance, SymbolPin,
    },
    text::{
        INTERSHEET_REFS_FIELD, Label, LabelKind, LabelShape, NET_CLASS_FIELD, Table, TableCell,
        Text, TextBox,
    },
};

/// The generator name written for schematics created with [`Schematic::new`].
pub const GENERATOR: &str = "kanga-ecad";

/// A schematic sheet file: `(kicad_sch (version ...) (generator ...) (uuid ...) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Schematic {
    /// The format version read from the file. Schematics are always written in the current
    /// version, [`SCHEMATIC_VERSION`].
    pub version: u32,

    /// The program that wrote the file.
    pub generator: String,

    /// The version of that program, if recorded.
    pub generator_version: Option<String>,

    /// The sheet's UUID.
    pub uuid: Uuid,

    /// The page size.
    pub paper: Paper,

    /// The title block.
    pub title_block: TitleBlock,

    /// The definitions of the symbols used on the sheet, named with their library nickname (for
    /// example `Device:R`).
    pub lib_symbols: Vec<Symbol>,

    /// Symbol definitions [`parse_lenient`](Self::parse_lenient) could not read, kept as written.
    pub invalid_lib_symbols: Vec<InvalidSymbol>,

    /// Bus aliases (from older files; KiCad now keeps them in the project).
    pub bus_aliases: Vec<BusAlias>,

    /// The items on the sheet, in file order.
    pub items: Vec<Item>,

    /// Net chains (root sheet only).
    pub net_chains: Vec<NetChain>,

    /// Page numbers by sheet path (root sheet only); `None` if the file has no
    /// `(sheet_instances ...)`.
    pub sheet_instances: Option<Vec<PageInstance>>,

    /// Legacy per-symbol instance data, from files before format `20221002`.
    pub symbol_instances: Option<Vec<LegacySymbolInstance>>,

    /// Whether fonts are embedded (root sheet only); `None` if not recorded.
    pub embedded_fonts: Option<bool>,

    /// Embedded files (root sheet only): `(embedded_files ...)`, written when there are any.
    pub embedded_files: EmbeddedFiles,
}

impl Default for Schematic {
    fn default() -> Self {
        Self::new()
    }
}

impl Schematic {
    /// Creates an empty schematic on an A4 page.
    pub fn new() -> Self {
        Self {
            version: SCHEMATIC_VERSION,
            generator: GENERATOR.to_owned(),
            generator_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            uuid: Uuid::NIL,
            paper: Paper::default(),
            title_block: TitleBlock::default(),
            lib_symbols: Vec::new(),
            invalid_lib_symbols: Vec::new(),
            bus_aliases: Vec::new(),
            items: Vec::new(),
            net_chains: Vec::new(),
            sheet_instances: None,
            symbol_instances: None,
            embedded_fonts: None,
            embedded_files: EmbeddedFiles::default(),
        }
    }

    /// Parses the text of a `.kicad_sch` file. Fails if anything cannot be read; see
    /// [`parse_lenient`](Self::parse_lenient) to keep the rest.
    pub fn parse(source: &str) -> Result<Self, ReadError> {
        from_str(source, &ParseOptions::new(), &Context::default())
    }

    /// Parses the text of a `.kicad_sch` file, setting aside items and symbol definitions that
    /// cannot be read.
    ///
    /// Those are kept as [`Item::Invalid`] (in place among the items) and in
    /// [`invalid_lib_symbols`](Self::invalid_lib_symbols), with the reason and location, and are
    /// written back unchanged. Invalid syntax, a malformed header, or an unsupported version are
    /// still errors.
    pub fn parse_lenient(source: &str) -> Result<Self, ReadError> {
        let value = parse_with(source, &ParseOptions::new()).map_err(ReadError::Parse)?;
        Self::decode_text(&value, source, true)
    }

    /// Parses the text of a `.kicad_sch` file, as [`parse_lenient`](Self::parse_lenient) does or as
    /// [`parse`](Self::parse) does, unless it could take more than `max_memory` bytes of memory to
    /// do so. A small file can take hundreds of times its size. KiCad's own demos count
    /// as 20 to 40 times that.
    ///
    /// Also gives how many of the bytes the schematic takes, at most. The rest was only needed to
    /// read it. If there is not enough memory, this fails with [`ReadError::TooLarge`].
    pub fn parse_within(
        source: &str,
        lenient: bool,
        max_memory: u64,
    ) -> Result<(Self, u64), ReadError> {
        let options = ParseOptions::new().with_max_memory(max_memory);
        let value = parse_with(source, &options).map_err(|error| match error.kind() {
            ParseErrorKind::TooLarge => ReadError::TooLarge,
            _ => ReadError::Parse(error),
        })?;

        // Both are there while the one is made from the other.
        let memory = schematic_memory(&value);

        if memory.saturating_add(value.parsing_memory()) > max_memory {
            return Err(ReadError::TooLarge);
        }

        Ok((Self::decode_text(&value, source, lenient)?, memory))
    }

    /// Reads `value`, which was parsed from `source`. See [`decode`](Self::decode).
    fn decode_text(value: &Value, source: &str, lenient: bool) -> Result<Self, ReadError> {
        let mut schematic = Self::decode(value, lenient).map_err(|error| {
            let location = error.span().map(|span| span.location(source));
            ReadError::Decode { error, location }
        })?;

        let mut locator = Locator::new(source);

        for symbol in &mut schematic.invalid_lib_symbols {
            symbol.location = symbol.error.span().map(|span| locator.locate(span.start));
        }

        for item in &mut schematic.items {
            if let Item::Invalid(invalid) = item {
                invalid.locate(&mut locator);
            }
        }

        Ok(schematic)
    }

    /// Formats the schematic as KiCad writes `.kicad_sch` files.
    pub fn to_kicad_string(&self) -> Result<String, EncodeError> {
        let ctx = Context::for_format(FileFormat::Schematic, SCHEMATIC_VERSION);
        Ok(self.to_sexpr(&ctx)?.to_kicad_string(FormatMode::Normal))
    }

    /// Whether the schematic can be written: it cannot if it is older than
    /// [`SYMBOLS_UNCHANGED_SINCE`](kanga_kicad_symbol::SYMBOLS_UNCHANGED_SINCE) and still has
    /// items or symbol definitions that could not be read (by [`parse_lenient`](Self::parse_lenient)).
    /// Those are kept as written, without the migrations the rest gets, so in a current-format file
    /// they could read differently (a `~` field or pin name, a variant's `in_bom`, or bold text).
    /// Remove or repair them to save.
    pub fn check_writable(&self) -> Result<(), EncodeError> {
        let unreadable = self.invalid_items().count() + self.invalid_lib_symbols.len();

        if unreadable > 0 && self.version != 0 && self.version < SYMBOLS_UNCHANGED_SINCE {
            return Err(EncodeError::Invalid(format!(
                "{unreadable} unreadable items or symbols of a version {} schematic are kept as \
                 written, and could read differently in the current format; remove or repair them \
                 to save",
                self.version
            )));
        }

        Ok(())
    }

    /// The items that could not be read, from [`parse_lenient`](Self::parse_lenient).
    pub fn invalid_items(&self) -> impl Iterator<Item = &InvalidItem> {
        self.items.iter().filter_map(|item| match item {
            Item::Invalid(invalid) => Some(invalid),
            _ => None,
        })
    }

    /// The symbol definition named `name` in `lib_symbols`.
    pub fn lib_symbol(&self, name: &str) -> Option<&Symbol> {
        self.lib_symbols.iter().find(|symbol| symbol.name == name)
    }

    /// The placed symbols.
    pub fn symbols(&self) -> impl Iterator<Item = &PlacedSymbol> {
        self.items.iter().filter_map(|item| match item {
            Item::Symbol(symbol) => Some(symbol),
            _ => None,
        })
    }

    /// The subsheets.
    pub fn sheets(&self) -> impl Iterator<Item = &Sheet> {
        self.items.iter().filter_map(|item| match item {
            Item::Sheet(sheet) => Some(sheet),
            _ => None,
        })
    }

    /// Sorts as KiCad does when saving: symbol definitions by name, and items by type, then
    /// UUID. Invalid items go last.
    pub fn sort_like_kicad(&mut self) {
        self.lib_symbols.sort_by(|a, b| a.name.cmp(&b.name));
        self.items.sort_by(|a, b| {
            a.type_rank().cmp(&b.type_rank()).then_with(|| a.uuid().cmp(&b.uuid()))
        });
    }

    /// Reads `(kicad_sch ...)` as KiCad's `ParseSchematic` does. When `lenient`, items and
    /// symbol definitions that fail to decode are kept as written instead of failing.
    fn decode(value: &Value, lenient: bool) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "kicad_sch")?;
        let mut schematic =
            Self { generator: String::new(), generator_version: None, ..Self::new() };

        // Without a version, KiCad assumes the current one.
        let mut ctx = Context::for_format(FileFormat::Schematic, SCHEMATIC_VERSION);

        // The version decides how everything else is read, so it is read first, wherever it is.
        if let Some(version) = value.as_list().and_then(|list| {
            list.items.iter().find(|item| item.as_list().is_some_and(|l| l.is("version")))
        }) {
            let child = ListDecoder::new(version, "version")?;
            let version_value = child.value();
            schematic.version = child.single(&ctx)?;

            if schematic.version < MIN_SCHEMATIC_VERSION {
                return Err(DecodeError::invalid(
                    format!(
                        "schematic version {} is older than the oldest supported version \
                         {MIN_SCHEMATIC_VERSION} (KiCad 7)",
                        schematic.version
                    ),
                    version_value,
                ));
            }

            if schematic.version > SCHEMATIC_VERSION {
                return Err(DecodeError::unsupported_version(
                    schematic.version,
                    SCHEMATIC_VERSION,
                    version_value,
                ));
            }

            ctx = ctx.with_version(schematic.version);
        }

        for child in d.children() {
            let child = child?;

            match child.head() {
                // Read first, above.
                "version" => {}

                "generator" => schematic.generator = child.single(&ctx)?,
                "generator_version" => schematic.generator_version = Some(child.single(&ctx)?),
                "uuid" => schematic.uuid = child.single(&ctx)?,
                "paper" => schematic.paper = child.decode(&ctx)?,
                "title_block" => schematic.title_block = child.decode(&ctx)?,

                "lib_symbols" => {
                    let mut symbols = child;

                    for symbol in symbols.children() {
                        let symbol = symbol?;

                        if symbol.head() != "symbol" {
                            return Err(symbol.unexpected());
                        }

                        match symbol.decode(&ctx) {
                            Ok(decoded) => schematic.lib_symbols.push(decoded),
                            Err(error) if lenient => {
                                let position = schematic.lib_symbols.len()
                                    + schematic.invalid_lib_symbols.len();
                                schematic.invalid_lib_symbols.push(InvalidSymbol::new(
                                    symbol.value(),
                                    error,
                                    position,
                                ));
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }

                "bus_alias" => schematic.bus_aliases.push(child.decode(&ctx)?),
                "net_chain" => schematic.net_chains.push(child.decode(&ctx)?),

                "sheet_instances" => {
                    let mut instances = child;
                    let list = schematic.sheet_instances.get_or_insert_with(Vec::new);

                    for path in instances.children() {
                        list.push(path?.decode(&ctx)?);
                    }
                }

                "symbol_instances" => {
                    let mut instances = child;
                    let list = schematic.symbol_instances.get_or_insert_with(Vec::new);

                    for path in instances.children() {
                        list.push(path?.decode(&ctx)?);
                    }
                }

                "embedded_fonts" => schematic.embedded_fonts = Some(child.single(&ctx)?),
                "embedded_files" => {
                    schematic.embedded_files = EmbeddedFiles::from_sexpr(child.value(), &ctx)?
                }

                // Legacy generator token.
                "host" => {}

                head if Item::is_item_head(head) || lenient => match child.decode(&ctx) {
                    Ok(item) => schematic.items.push(item),
                    Err(error) if lenient => {
                        schematic.items.push(Item::Invalid(InvalidItem::new(child.value(), error)));
                    }
                    Err(error) => return Err(error),
                },

                _ => return Err(child.unexpected()),
            }
        }

        Ok(schematic)
    }
}

/// Reads `(kicad_sch ...)`, failing if anything cannot be read.
impl FromSexpr for Schematic {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, false)
    }
}

/// Writes `(kicad_sch ...)` in the current format version, as KiCad's `Format` does. Fails if
/// [`Schematic::check_writable`] does.
impl ToSexpr for Schematic {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.check_writable()?;

        let ctx = &ctx.with_format(FileFormat::Schematic);
        let mut list = List::named("kicad_sch")?
            .with(pair("version", &SCHEMATIC_VERSION, ctx)?)
            .with(pair("generator", &self.generator, ctx)?);

        if let Some(version) = &self.generator_version {
            list.push(pair("generator_version", version, ctx)?);
        }

        list.push(pair("uuid", &self.uuid, ctx)?);
        list.push(self.paper.to_sexpr(ctx)?);

        if !self.title_block.is_empty() {
            list.push(self.title_block.to_sexpr(ctx)?);
        }

        let mut lib_symbols = List::named("lib_symbols")?;

        for symbol in encode_symbols(&self.lib_symbols, &self.invalid_lib_symbols, ctx)? {
            lib_symbols.push(symbol);
        }

        list.push(lib_symbols);

        for alias in &self.bus_aliases {
            list.push(alias.to_sexpr(ctx)?);
        }

        for item in &self.items {
            // KiCad does not write empty groups.
            if matches!(item, Item::Group(group) if group.members.is_empty()) {
                continue;
            }

            list.push(item.to_sexpr(ctx)?);
        }

        for chain in self.net_chains.iter().filter(|chain| chain.is_complete()) {
            list.push(chain.to_sexpr(ctx)?);
        }

        if let Some(instances) = self.sheet_instances.as_ref().filter(|i| !i.is_empty()) {
            let mut sheet_instances = List::named("sheet_instances")?;

            for instance in instances {
                sheet_instances.push(instance.to_sexpr(ctx)?);
            }

            list.push(sheet_instances);
        }

        if let Some(instances) = self.symbol_instances.as_ref().filter(|i| !i.is_empty()) {
            let mut symbol_instances = List::named("symbol_instances")?;

            for instance in instances {
                symbol_instances.push(instance.to_sexpr(ctx)?);
            }

            list.push(symbol_instances);
        }

        if let Some(embedded) = self.embedded_fonts {
            list.push(pair("embedded_fonts", &embedded, ctx)?);
        }

        if !self.embedded_files.is_empty() {
            list.push(self.embedded_files.to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "\"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\"";

    fn wrap(body: &str) -> String {
        format!(
            "(kicad_sch (version 20261123) (generator \"eeschema\") (uuid {UUID}) (paper \"A4\") (lib_symbols) {body})"
        )
    }

    /// The size of a picture of 10 by 5 pixels, at 3780 pixels per meter.
    #[test]
    fn images_from_older_versions_keep_their_size() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x0a\0\0\0\x05\x08\x02\0\0\0\0\0\0\0\
            \0\0\0\x09pHYs\0\0\x0e\xc4\0\0\x0e\xc4\x01\0\0\0\0";
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png);
        let source = wrap(&format!("(image (at 0 0) (scale 2) (uuid {UUID}) (data \"{data}\"))"));

        for (version, resolution) in [("20261123", 96.0), ("20260101", 94.0), ("20230121", 300.0)] {
            let schematic = Schematic::parse(&source.replace("20261123", version)).unwrap();
            let Item::Image(image) = &schematic.items[0] else { panic!("not an image") };
            assert_eq!(image.file().unwrap(), png);
            let header = kanga_image_header::Header::read(png).unwrap();
            let [width, height] = image.size(&header);
            assert!((width - 2.0 * 10.0 * 254_000.0 / resolution).abs() < 1e-6, "{version}");
            assert!((width - 2.0 * height).abs() < 1e-6);
        }
    }

    #[test]
    fn older_schematics_with_unreadable_parts_are_not_saved() {
        let damaged = wrap("(wire (pts (xy 0 0) (xy 1 1)) (bogus))");
        let current = Schematic::parse_lenient(&damaged).unwrap();
        assert_eq!(current.invalid_items().count(), 1);
        assert!(current.to_kicad_string().is_ok());

        let mut older = Schematic::parse_lenient(&damaged.replace("20261123", "20250101")).unwrap();
        let error = older.to_kicad_string().unwrap_err().to_string();
        assert!(error.contains("version 20250101"), "{error}");

        // Once the unreadable item is dealt with, the rest is written in the current format.
        older.items.retain(|item| !matches!(item, Item::Invalid(_)));
        assert!(older.to_kicad_string().unwrap().contains("(version 20261123)"));
    }

    #[test]
    fn version_applies_wherever_it_is() {
        // A `~` field meant empty before 20250318, even with the version after the symbol.
        let src = format!(
            "(kicad_sch (generator \"eeschema\") (uuid {UUID}) (paper \"A4\") (lib_symbols)
                (symbol (lib_id \"Device:R\") (at 0 0 0) (unit 1) (uuid \"00000000-0000-0000-0000-000000000009\")
                    (property \"Reference\" \"R1\" (at 0 0 0) (effects (font (size 1.27 1.27))))
                    (property \"Value\" \"~\" (at 0 0 0) (effects (font (size 1.27 1.27)))))
                (version 20230121))"
        );
        let schematic = Schematic::parse(&src).unwrap();
        assert_eq!(schematic.version, 20230121);
        assert_eq!(schematic.symbols().next().unwrap().value(), Some(""));
    }

    #[test]
    fn minimal_round_trip() {
        let src = "(kicad_sch\n\t(version 20261123)\n\t(generator \"eeschema\")\n\t(generator_version \"10.99\")\n\t(uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\")\n\t(paper \"A4\")\n\t(lib_symbols)\n\t(sheet_instances\n\t\t(path \"/\"\n\t\t\t(page \"1\")\n\t\t)\n\t)\n\t(embedded_fonts no)\n)\n";
        let schematic = Schematic::parse(src).unwrap();
        assert_eq!(schematic.sheet_instances.as_ref().unwrap()[0].page, "1");
        assert_eq!(schematic.to_kicad_string().unwrap(), src);
    }

    #[test]
    fn version_limits() {
        assert!(
            Schematic::parse("(kicad_sch (version 20211123))")
                .unwrap_err()
                .to_string()
                .contains("older than")
        );
        assert!(
            Schematic::parse("(kicad_sch (version 29990101))")
                .unwrap_err()
                .to_string()
                .contains("newer than")
        );
    }

    #[test]
    fn polylines_split_by_point_count() {
        let schematic = Schematic::parse(&wrap(
            "(polyline (pts (xy 0 0) (xy 1 0)) (stroke (width 0) (type dash)) (uuid \"00000000-0000-0000-0000-000000000001\"))
             (polyline (pts (xy 0 0) (xy 1 0) (xy 1 1)) (stroke (width 0) (type dash)) (fill (type none)) (uuid \"00000000-0000-0000-0000-000000000002\"))",
        ))
        .unwrap();
        assert!(matches!(&schematic.items[0], Item::Line(line) if line.kind == LineKind::Graphic));
        assert!(matches!(&schematic.items[1], Item::Shape(_)));

        let text = schematic.to_kicad_string().unwrap();
        let reread = Schematic::parse(&text).unwrap();
        assert_eq!(reread.items, schematic.items);
    }

    #[test]
    fn lenient_keeps_bad_items() {
        let src = wrap(
            "(junction (at 1 1) (diameter 0) (color 0 0 0 0) (uuid \"00000000-0000-0000-0000-000000000001\"))
             (wire (pts (xy 0 0)) (uuid \"00000000-0000-0000-0000-000000000002\"))
             (invalid_content 1 2 3)
             (no_connect (at 2 2) (uuid \"00000000-0000-0000-0000-000000000003\"))",
        );
        assert!(Schematic::parse(&src).is_err());

        let schematic = Schematic::parse_lenient(&src).unwrap();
        assert_eq!(schematic.items.len(), 4);
        let invalid: Vec<_> = schematic.invalid_items().collect();
        assert_eq!(invalid.len(), 2);
        assert!(invalid.iter().all(|i| i.location.is_some()));

        let text = schematic.to_kicad_string().unwrap();
        assert!(text.contains("(invalid_content 1 2 3)"));
        let reread = Schematic::parse_lenient(&text).unwrap();
        assert_eq!(reread.items.len(), 4);
    }

    #[test]
    fn sorts_like_kicad() {
        let mut schematic = Schematic::parse(&wrap(
            "(no_connect (at 2 2) (uuid \"00000000-0000-0000-0000-000000000009\"))
             (junction (at 1 1) (diameter 0) (color 0 0 0 0) (uuid \"00000000-0000-0000-0000-000000000005\"))
             (junction (at 1 1) (diameter 0) (color 0 0 0 0) (uuid \"00000000-0000-0000-0000-000000000003\"))",
        ))
        .unwrap();
        schematic.sort_like_kicad();
        let uuids: Vec<_> = schematic.items.iter().map(|i| i.uuid().unwrap().to_string()).collect();
        assert_eq!(
            uuids,
            [
                "00000000-0000-0000-0000-000000000003",
                "00000000-0000-0000-0000-000000000005",
                "00000000-0000-0000-0000-000000000009"
            ]
        );
    }
}
