//! Files embedded in a schematic, symbol, board, or footprint: `(embedded_files (file ...) ...)`.

use {
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::{BTreeMap, btree_map::Entry},
};

/// KiCad writes file data in lines of this many base64 characters.
const BASE64_LINE_LENGTH: usize = 76;

/// What an embedded file is for.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum EmbeddedFileType {
    /// A datasheet. `datasheet`.
    Datasheet,

    /// A font. `font`.
    Font,

    /// A 3D model. `model`.
    Model,

    /// A drawing sheet (worksheet). `worksheet`.
    Worksheet,

    /// Anything else. `other`.
    #[default]
    Other,
}

impl EmbeddedFileType {
    /// The keyword written for this type.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Datasheet => "datasheet",
            Self::Font => "font",
            Self::Model => "model",
            Self::Worksheet => "worksheet",
            Self::Other => "other",
        }
    }

    fn from_keyword(keyword: &str) -> Option<Self> {
        Some(match keyword {
            "datasheet" => Self::Datasheet,
            "font" => Self::Font,
            "model" => Self::Model,
            "worksheet" => Self::Worksheet,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

/// One embedded file, named by its key in [`EmbeddedFiles::files`]:
/// `(file (name "...") (type ...) (data |...|) (checksum "..."))`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EmbeddedFile {
    /// What the file is for.
    pub file_type: EmbeddedFileType,

    /// The file's contents, compressed with Zstandard and base64-encoded, as KiCad stores them;
    /// empty if not written.
    ///
    /// Footprints in a board, and symbols in some libraries, list their files without data: the
    /// data is written once, with the board's (or library's) own files.
    pub data: String,

    /// KiCad's hash of the uncompressed contents (MurmurHash3, or SHA-256 in older files), as
    /// written. KiCad checks it when loading data; it is not checked here.
    pub checksum: String,
}

/// The files embedded in a schematic, symbol, board, or footprint: `(embedded_files ...)`.
///
/// Files are kept by name and written sorted by name, as KiCad does. A name that appears more
/// than once keeps its first file, as in KiCad.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EmbeddedFiles {
    /// The files, by name.
    pub files: BTreeMap<String, EmbeddedFile>,
}

impl EmbeddedFiles {
    /// Whether there are no files. KiCad does not write an empty `(embedded_files)`.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Adds a file unless one of the same name is already present, as KiCad does. Returns
    /// whether it was added.
    pub fn add(&mut self, name: impl Into<String>, file: EmbeddedFile) -> bool {
        match self.files.entry(name.into()) {
            Entry::Vacant(entry) => {
                entry.insert(file);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Adds `other`'s files, keeping this collection's file wherever both have a name.
    pub fn merge(&mut self, other: &Self) {
        // Only files that are added are copied; their data can be large.
        for (name, file) in &other.files {
            if !self.files.contains_key(name) {
                self.files.insert(name.clone(), file.clone());
            }
        }
    }
}

/// Reads `(data |...|)`: base64 text between bars, split into lines. An empty `(data)` (written
/// by KiCad 9.0.0) has no data.
fn decode_data(mut d: ListDecoder<'_>) -> Result<String, DecodeError> {
    let list = d.value();
    let mut text = String::new();

    while let Some(chunk) = d.next_value() {
        // KiCad's reader takes the data as symbols, not numbers.
        let atom = chunk
            .as_atom()
            .filter(|atom| atom.kind() != AtomKind::Number)
            .ok_or_else(|| DecodeError::expected("base64 file data", chunk))?;
        text.push_str(atom.text());
    }

    if text.is_empty() {
        return Ok(text);
    }

    text.strip_prefix('|')
        .and_then(|rest| rest.strip_suffix('|'))
        .filter(|data| !data.contains('|'))
        .map(str::to_owned)
        .ok_or_else(|| DecodeError::expected("file data between bars (`|...|`)", list))
}

/// Reads one `(file ...)`, returning its name and file.
///
/// As in KiCad, the name comes first, and a second name starts the file over.
fn decode_file(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Option<(String, EmbeddedFile)>, DecodeError> {
    let mut file: Option<(String, EmbeddedFile)> = None;

    for child in d.children() {
        let child = child?;
        let head = child.head();

        if head == "name" {
            file = Some((child.single(ctx)?, EmbeddedFile::default()));
            continue;
        }

        let Some((_, file)) = file.as_mut() else {
            return Err(child.missing("`(name ...)` first"));
        };

        match head {
            "type" => {
                let value: Value = child.single(ctx)?;
                file.file_type = value
                    .as_symbol()
                    .and_then(EmbeddedFileType::from_keyword)
                    .ok_or_else(|| {
                        DecodeError::expected("datasheet, font, model, worksheet, or other", &value)
                    })?;
            }
            "data" => file.data = decode_data(child)?,
            "checksum" => {
                let value: Value = child.single(ctx)?;
                file.checksum = value
                    .as_atom()
                    .filter(|atom| atom.kind() != AtomKind::Number)
                    .map(|atom| atom.text().to_owned())
                    .ok_or_else(|| DecodeError::expected("checksum", &value))?;
            }
            _ => return Err(child.unexpected()),
        }
    }

    Ok(file)
}

/// Reads `(embedded_files ...)` as KiCad's `EMBEDDED_FILES_PARSER::ParseEmbedded` does, without
/// decompressing the data or checking its checksum.
impl FromSexpr for EmbeddedFiles {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "embedded_files")?;
        let mut files = Self::default();

        for child in d.children() {
            let child = child?;

            if child.head() != "file" {
                return Err(child.unexpected());
            }

            if let Some((name, file)) = decode_file(child, ctx)? {
                files.add(name, file);
            }
        }

        Ok(files)
    }
}

/// Writes `(embedded_files ...)` as KiCad's `WriteEmbeddedFiles` does. Files without data are
/// written without `(data ...)`.
impl ToSexpr for EmbeddedFiles {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("embedded_files")?;

        for (name, file) in &self.files {
            let mut entry = List::named("file")?
                .with(pair("name", name, ctx)?)
                .with(List::named("type")?.with(Atom::symbol(file.file_type.keyword())?));

            if !file.data.is_empty() {
                entry.push(encode_data(&file.data)?);
            }

            entry.push(pair("checksum", &file.checksum, ctx)?);
            list.push(entry);
        }

        Ok(list.into())
    }
}

/// Writes `(data |...|)` in lines of [`BASE64_LINE_LENGTH`] characters, the bars joined to the
/// first and last.
///
/// A line that cannot be a bare symbol (such as one of only digits, which KiCad's writer leaves
/// bare and its reader then refuses as a number) is quoted, with its bars written separately;
/// KiCad reads quoted data too.
fn encode_data(data: &str) -> Result<List, EncodeError> {
    if data.contains('|') {
        return Err(EncodeError::Invalid("embedded file data contains `|`".to_owned()));
    }

    let mut list = List::named("data")?;
    let mut rest = data;
    let mut first = true;

    while !rest.is_empty() {
        let split = rest.char_indices().nth(BASE64_LINE_LENGTH).map_or(rest.len(), |(i, _)| i);
        let (line, tail) = rest.split_at(split);
        let last = tail.is_empty();
        let mut text = String::with_capacity(line.len() + 2);

        if first {
            text.push('|');
        }

        text.push_str(line);

        if last {
            text.push('|');
        }

        match Atom::symbol(text) {
            Ok(atom) => list.push(atom),
            Err(_) => {
                if first {
                    list.push(Atom::symbol("|")?);
                }

                list.push(Atom::string(line));

                if last {
                    list.push(Atom::symbol("|")?);
                }
            }
        }

        rest = tail;
        first = false;
    }

    Ok(list)
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::SCHEMATIC_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const SCH: Context = Context::for_format(FileFormat::Schematic, SCHEMATIC_VERSION);

    fn decode(src: &str) -> Result<EmbeddedFiles, DecodeError> {
        EmbeddedFiles::from_sexpr(&parse(src).unwrap(), &SCH)
    }

    #[test]
    fn round_trips() {
        let long = "A".repeat(160);
        let src = format!(
            "(embedded_files (file (name \"a.kicad_wks\") (type worksheet) (data |{} {} {}|) \
             (checksum \"0123ABCD\")) (file (name \"b.png\") (type other) (data |QUJD|) (checksum \
             \"FF\")) (file (name \"c.step\") (type model) (checksum \"EE\")))",
            &long[..76],
            &long[76..152],
            &long[152..]
        );
        let files = decode(&src).unwrap();
        assert_eq!(files.files["a.kicad_wks"].data, long);
        assert_eq!(files.files["a.kicad_wks"].file_type, EmbeddedFileType::Worksheet);
        assert_eq!(files.files["b.png"].data, "QUJD");
        assert!(files.files["c.step"].data.is_empty());
        assert_eq!(files.to_sexpr(&SCH).unwrap().to_string(), src);
    }

    #[test]
    fn lines_that_are_not_symbols_are_quoted() {
        let file = |data: String| {
            let mut files = EmbeddedFiles::default();
            files.add("x", EmbeddedFile { data, ..EmbeddedFile::default() });
            files
        };

        // A line of digits would read as a number.
        let digits = file(format!("{}{}{}", "A".repeat(76), "1".repeat(76), "A".repeat(8)));
        let written = digits.to_sexpr(&SCH).unwrap();
        assert_eq!(
            written.to_string(),
            format!(
                "(embedded_files (file (name \"x\") (type other) (data |{} \"{}\" {}|) (checksum \
                 \"\")))",
                "A".repeat(76),
                "1".repeat(76),
                "A".repeat(8)
            )
        );
        assert_eq!(EmbeddedFiles::from_sexpr(&written, &SCH).unwrap(), digits);

        // A quoted first or last line has its bars apart.
        let spaced = file("A B".to_owned());
        let written = spaced.to_sexpr(&SCH).unwrap();
        assert!(written.to_string().contains("(data | \"A B\" |)"), "{written}");
        assert_eq!(EmbeddedFiles::from_sexpr(&written, &SCH).unwrap(), spaced);
    }

    #[test]
    fn normalization() {
        // Sorted by name, the first of a name winning; a missing checksum is written empty.
        let files = decode(
            "(embedded_files (file (name \"z\") (type font)) (file (name \"a\") (type model)) \
             (file (name \"z\") (type datasheet)))",
        )
        .unwrap();
        assert_eq!(files.files["z"].file_type, EmbeddedFileType::Font);
        assert_eq!(
            files.to_sexpr(&SCH).unwrap().to_string(),
            "(embedded_files (file (name \"a\") (type model) (checksum \"\")) (file (name \"z\") \
             (type font) (checksum \"\")))"
        );

        // KiCad 9.0.0 wrote `(data)`; spaces around the bars are allowed; a second name starts
        // the file over; the type defaults to other.
        let files = decode(
            "(embedded_files (file (name \"x\") (data)) (file (name \"y\") (data | QUJD |)) \
             (file (name \"old\") (type font) (name \"w\")))",
        )
        .unwrap();
        assert!(files.files["x"].data.is_empty());
        assert_eq!(files.files["y"].data, "QUJD");
        assert_eq!(files.files["w"].file_type, EmbeddedFileType::Other);
        assert!(!files.files.contains_key("old"));

        let mut merged = EmbeddedFiles::default();
        assert!(merged.add("w", EmbeddedFile::default()));
        merged.merge(&files);
        assert_eq!(merged.files["w"], EmbeddedFile::default());
        assert_eq!(merged.files.len(), 3);
    }

    #[test]
    fn errors() {
        for src in [
            "(embedded_files (font))",
            "(embedded_files (file (type font)))",
            "(embedded_files (file (name \"x\") (type pdf)))",
            "(embedded_files (file (name \"x\") (data QUJD)))",
            "(embedded_files (file (name \"x\") (data |QU|JD|)))",
            "(embedded_files (file (name \"x\") (data |QUJD)))",
            "(embedded_files (file (name \"x\") (data | 1234 |)))",
            "(embedded_files (file (name \"x\") (checksum 1234)))",
            "(embedded_files (file (name \"x\") (size 1)))",
        ] {
            assert!(decode(src).is_err(), "{src}");
        }

        let mut files = EmbeddedFiles::default();
        files.add("x", EmbeddedFile { data: "a|b".to_owned(), ..EmbeddedFile::default() });
        assert!(files.to_sexpr(&SCH).is_err());
    }
}
