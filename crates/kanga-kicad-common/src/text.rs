//! Text effects: font, size, justification.

use {
    crate::{
        Color, Coord, SchCoord,
        util::{bool_pair, is_before, maybe_absent_bool, pair, symbol},
    },
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, Entry, FileFormat, FromSexpr, List, ListDecoder,
        ToSexpr, Value,
    },
};

/// Files before this version stored bold text's stroke width already multiplied for boldness.
const BOLD_BASE_WIDTH_VERSION: u32 = 20260826;

/// KiCad's `BOLD_STROKE_MULTIPLIER`.
const BOLD_STROKE_MULTIPLIER: f64 = 1.6;

/// Text sizes are clamped to 1 µm–250 mm when read (`TEXT_MIN_SIZE_MM`, `TEXT_MAX_SIZE_MM`).
const MIN_TEXT_SIZE_MM: f64 = 0.001;
const MAX_TEXT_SIZE_MM: f64 = 250.0;

/// Font names KiCad treats as its built-in stroke font.
const STROKE_FONT_NAMES: [&str; 2] = ["KiCad Font", "Default Font"];

/// Horizontal text alignment.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum HorizontalAlign {
    /// `left`.
    Left,

    /// Centered (the default; not written).
    #[default]
    Center,

    /// `right`.
    Right,
}

/// Vertical text alignment.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum VerticalAlign {
    /// `top`.
    Top,

    /// Centered (the default; not written).
    #[default]
    Center,

    /// `bottom`.
    Bottom,
}

/// Text justification: `(justify left bottom)`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Justify {
    /// Horizontal alignment.
    pub horizontal: HorizontalAlign,

    /// Vertical alignment.
    pub vertical: VerticalAlign,

    /// Whether the text is mirrored. KiCad ignores `mirror` in schematics and symbol libraries,
    /// so it is not read there.
    pub mirror: bool,
}

impl Justify {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A text size. Files write the height first: `(size 1.27 1.27)` is height, then width.
///
/// Sizes are in schematic units ([`SchCoord`]) unless another length type is given.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TextSize<C = SchCoord> {
    /// Character width.
    pub width: C,

    /// Character height.
    pub height: C,
}

impl<C: Coord> TextSize<C> {
    /// The size KiCad assumes when a file leaves it out: 50 mils (1.27 mm) square in schematics,
    /// 60 mils (1.524 mm) on boards ([`Coord::DEFAULT_TEXT_SIZE`]).
    pub const DEFAULT: Self = Self { width: C::DEFAULT_TEXT_SIZE, height: C::DEFAULT_TEXT_SIZE };
}

impl<C: Coord> Default for TextSize<C> {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The space between a text box's border and its text: `(margins left top right bottom)`.
///
/// Lengths are in schematic units ([`SchCoord`]) unless another length type is given.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Margins<C = SchCoord> {
    /// Left margin.
    pub left: C,

    /// Top margin.
    pub top: C,

    /// Right margin.
    pub right: C,

    /// Bottom margin.
    pub bottom: C,
}

impl<C: Coord> Margins<C> {
    /// The same margin on every side.
    pub const fn uniform(margin: C) -> Self {
        Self { left: margin, top: margin, right: margin, bottom: margin }
    }

    /// Reads the four positional values of `(margins ...)`.
    pub fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let margins = Self {
            left: d.next(ctx)?,
            top: d.next(ctx)?,
            right: d.next(ctx)?,
            bottom: d.next(ctx)?,
        };
        d.finish()?;
        Ok(margins)
    }

    /// Builds `(margins left top right bottom)`.
    pub fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        Ok(List::named("margins")?
            .with(self.left.to_sexpr(ctx)?)
            .with(self.top.to_sexpr(ctx)?)
            .with(self.right.to_sexpr(ctx)?)
            .with(self.bottom.to_sexpr(ctx)?))
    }
}

/// Font settings: `(font (face "Arial") (size 1.27 1.27) (thickness 0.254) (bold yes))`.
///
/// Lengths are in schematic units ([`SchCoord`]) unless another length type is given.
#[derive(Clone, Debug, PartialEq)]
pub struct Font<C = SchCoord> {
    /// The font name; `None` (or empty) for KiCad's built-in stroke font.
    pub face: Option<String>,

    /// The character size.
    pub size: TextSize<C>,

    /// The stroke width; zero means automatic.
    ///
    /// For bold text this is the base width, which KiCad multiplies when drawing. (Files before
    /// version `20260826` stored the multiplied width; it is converted when read.)
    pub thickness: C,

    /// Bold.
    pub bold: bool,

    /// Italic.
    pub italic: bool,

    /// The text color, or `None` for the default. Board text has no color of its own.
    pub color: Option<Color>,

    /// Line spacing, as a multiple of the normal spacing.
    pub line_spacing: f64,
}

impl<C: Coord> Default for Font<C> {
    fn default() -> Self {
        Self {
            face: None,
            size: TextSize::DEFAULT,
            thickness: C::ZERO,
            bold: false,
            italic: false,
            color: None,
            line_spacing: 1.0,
        }
    }
}

impl<C: Coord> Font<C> {
    /// Whether the font is KiCad's built-in stroke font (as opposed to an outline font such as a
    /// TrueType font).
    pub fn is_stroke_font(&self) -> bool {
        match self.face.as_deref() {
            None | Some("") => true,
            Some(face) => STROKE_FONT_NAMES.contains(&face),
        }
    }

    fn decode_into(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
        clamp_size: bool,
    ) -> Result<(), DecodeError> {
        for entry in d.entries() {
            let entry = entry?;

            match (entry.name(), entry) {
                ("bold", entry) => self.bold = maybe_absent_bool(entry, true, ctx)?,
                ("italic", entry) => self.italic = maybe_absent_bool(entry, true, ctx)?,
                ("face", Entry::List(child)) => self.face = Some(child.single(ctx)?),
                ("thickness", Entry::List(child)) => self.thickness = child.single(ctx)?,
                ("line_spacing", Entry::List(child)) => self.line_spacing = child.single(ctx)?,
                ("color", Entry::List(child)) if !is_board(ctx) => {
                    self.color = Color::decode_optional(&child, ctx)?
                }

                ("size", Entry::List(mut child)) => {
                    let (min, max) = (C::from_mm(MIN_TEXT_SIZE_MM), C::from_mm(MAX_TEXT_SIZE_MM));
                    let clamp = |size: C| if clamp_size { size.clamp(min, max) } else { size };
                    let height = clamp(child.next(ctx)?);
                    let width = clamp(child.next(ctx)?);
                    child.finish()?;
                    self.size = TextSize { width, height };
                }

                (_, entry) => return Err(entry.unexpected()),
            }
        }

        Ok(())
    }

    /// KiCad's `EDA_TEXT::MigrateLegacyBoldStrokeWidth`: older files stored bold text's
    /// multiplied stroke width.
    fn migrate_legacy_bold_width(&mut self) {
        if self.bold && self.thickness.iu() > 1 && self.is_stroke_font() {
            let base = (f64::from(self.thickness.iu()) / BOLD_STROKE_MULTIPLIER).round();
            self.thickness = C::from_iu((base as i32).max(2));
        }
    }

    fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let mut list = List::named("font")?;

        if let Some(face) = self.face.as_deref().filter(|face| !face.is_empty()) {
            list.push(pair("face", face, ctx)?);
        }

        list.push(
            List::named("size")?
                .with(self.size.height.to_sexpr(ctx)?)
                .with(self.size.width.to_sexpr(ctx)?),
        );

        if self.line_spacing != 1.0 {
            list.push(pair("line_spacing", &self.line_spacing, ctx)?);
        }

        if self.thickness != C::ZERO {
            list.push(pair("thickness", &self.thickness, ctx)?);
        }

        if self.bold {
            list.push(bool_pair("bold", true, ctx)?);
        }

        if self.italic {
            list.push(bool_pair("italic", true, ctx)?);
        }

        // Board text has no color of its own, and KiCad's board parser refuses one.
        if let Some(color) = self.color.as_ref().filter(|_| !is_board(ctx)) {
            list.push(color.to_sexpr(ctx)?);
        }

        Ok(list)
    }
}

/// How text is drawn: `(effects (font (size 1.27 1.27)) (justify left))`.
///
/// Lengths are in schematic units ([`SchCoord`]) unless another length type is given. The
/// format being read ([`Context::format`]) decides the syntax: board and footprint text has no
/// color or hyperlink, and reads `mirror`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEffects<C = SchCoord> {
    /// Font settings.
    pub font: Font<C>,

    /// Justification.
    pub justify: Justify,

    /// A hyperlink the text opens, if any. `(href "...")`. Board text has no hyperlinks.
    pub hyperlink: Option<String>,
}

impl<C: Coord> Default for TextEffects<C> {
    fn default() -> Self {
        Self { font: Font::default(), justify: Justify::default(), hyperlink: None }
    }
}

impl<C: Coord> TextEffects<C> {
    /// Reads `(effects ...)`, also returning the visibility flag that older files put inside it
    /// (`hide`, `(hide)`, or `(hide yes)`) if present: `Some(true)` means hidden.
    ///
    /// KiCad moves that flag to the text's owner, which writes it outside `effects`; owners
    /// should do the same. Reading with [`FromSexpr`] discards it.
    ///
    /// Text sizes are clamped to 1 µm–250 mm. A missing size is [`TextSize::DEFAULT`].
    pub fn decode_with_visibility(
        value: &Value,
        ctx: &Context,
    ) -> Result<(Self, Option<bool>), DecodeError> {
        Self::decode(value, ctx, true)
    }

    /// Like [`decode_with_visibility`](Self::decode_with_visibility), but without clamping text
    /// sizes. KiCad reads pin names and numbers this way, so a zero size is kept.
    pub fn decode_unclamped(
        value: &Value,
        ctx: &Context,
    ) -> Result<(Self, Option<bool>), DecodeError> {
        Self::decode(value, ctx, false)
    }

    fn decode(
        value: &Value,
        ctx: &Context,
        clamp_size: bool,
    ) -> Result<(Self, Option<bool>), DecodeError> {
        let mut d = ListDecoder::new(value, "effects")?;
        let mut effects = Self::default();
        let mut hidden = None;

        for entry in d.entries() {
            let entry = entry?;

            match (entry.name(), entry) {
                ("hide", entry) => hidden = Some(maybe_absent_bool(entry, true, ctx)?),
                ("font", Entry::List(child)) => effects.font.decode_into(child, ctx, clamp_size)?,
                ("justify", Entry::List(child)) => {
                    decode_justify(&mut effects.justify, child, ctx)?
                }
                ("href", Entry::List(child)) if !is_board(ctx) => {
                    effects.hyperlink = Some(child.single(ctx)?)
                }
                (_, entry) => return Err(entry.unexpected()),
            }
        }

        if is_before(ctx, BOLD_BASE_WIDTH_VERSION) {
            effects.font.migrate_legacy_bold_width();
        }

        Ok((effects, hidden))
    }
}

/// Whether `ctx` is for board or footprint content, whose text KiCad reads with its board parser.
fn is_board(ctx: &Context) -> bool {
    matches!(ctx.format, FileFormat::Board | FileFormat::Footprint)
}

fn decode_justify(
    justify: &mut Justify,
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<(), DecodeError> {
    let ignore_mirror = matches!(ctx.format, FileFormat::Schematic | FileFormat::SymbolLibrary);

    for entry in d.entries() {
        let flag = match entry? {
            Entry::Flag(flag) => flag,
            list @ Entry::List(_) => return Err(list.unexpected()),
        };

        match flag.name() {
            "left" => justify.horizontal = HorizontalAlign::Left,
            "right" => justify.horizontal = HorizontalAlign::Right,
            "top" => justify.vertical = VerticalAlign::Top,
            "bottom" => justify.vertical = VerticalAlign::Bottom,
            "mirror" => justify.mirror |= !ignore_mirror,
            _ => return Err(flag.unexpected()),
        }
    }

    Ok(())
}

/// Reads `(effects ...)` as KiCad's schematic or board `parseEDA_TEXT` does, discarding any
/// legacy visibility flag (see [`TextEffects::decode_with_visibility`]).
impl<C: Coord> FromSexpr for TextEffects<C> {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode_with_visibility(value, ctx).map(|(effects, _)| effects)
    }
}

/// Writes `(effects ...)` as KiCad's `EDA_TEXT::Format` does, omitting default values. In board
/// and footprint content, the color and hyperlink are not written: KiCad's board parser refuses
/// them, and its board writer omits them.
impl<C: Coord> ToSexpr for TextEffects<C> {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("effects")?.with(self.font.encode(ctx)?);

        if !self.justify.is_default() {
            let mut justify = List::named("justify")?;

            match self.justify.horizontal {
                HorizontalAlign::Left => justify.push(symbol("left")?),
                HorizontalAlign::Right => justify.push(symbol("right")?),
                HorizontalAlign::Center => {}
            }

            match self.justify.vertical {
                VerticalAlign::Top => justify.push(symbol("top")?),
                VerticalAlign::Bottom => justify.push(symbol("bottom")?),
                VerticalAlign::Center => {}
            }

            if self.justify.mirror {
                justify.push(symbol("mirror")?);
            }

            list.push(justify);
        }

        // Nor hyperlinks.
        if let Some(link) =
            self.hyperlink.as_deref().filter(|link| !link.is_empty() && !is_board(ctx))
        {
            list.push(pair("href", link, ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, crate::PcbCoord, kanga_kicad_sexpr::parse};

    const SCH: Context = Context::for_format(FileFormat::Schematic, crate::SCHEMATIC_VERSION);

    fn decode(src: &str, ctx: &Context) -> (TextEffects, Option<bool>) {
        TextEffects::decode_with_visibility(&parse(src).unwrap(), ctx).unwrap()
    }

    fn encode(effects: &TextEffects) -> String {
        effects.to_sexpr(&SCH).unwrap().to_string()
    }

    #[test]
    fn round_trip() {
        for src in [
            "(effects (font (size 1.27 1.27)))",
            "(effects (font (size 1.524 1.27) (thickness 0.254) (bold yes) (italic yes)) (justify \
             left bottom))",
            "(effects (font (face \"Arial\") (size 2 1) (line_spacing 1.5) (color 255 0 0 1)) \
             (justify right top) (href \"https://kicad.org\"))",
        ] {
            let (effects, hidden) = decode(src, &SCH);
            assert_eq!(hidden, None);
            assert_eq!(encode(&effects), src);
        }
    }

    #[test]
    fn size_is_height_then_width() {
        let (effects, _) = decode("(effects (font (size 2 1)))", &SCH);
        assert_eq!(
            effects.font.size,
            TextSize { width: SchCoord(10_000), height: SchCoord(20_000) }
        );
    }

    #[test]
    fn flags_in_every_form() {
        for (src, bold) in [
            ("(effects (font bold))", true),
            ("(effects (font (bold)))", true),
            ("(effects (font (bold yes)))", true),
            ("(effects (font (bold no)))", false),
        ] {
            assert_eq!(decode(src, &SCH).0.font.bold, bold, "{src}");
        }

        for (src, hidden) in [
            ("(effects (font (size 1 1)) hide)", Some(true)),
            ("(effects (font (size 1 1)) (hide))", Some(true)),
            ("(effects (font (size 1 1)) (hide yes))", Some(true)),
            ("(effects (font (size 1 1)) (hide no))", Some(false)),
        ] {
            assert_eq!(decode(src, &SCH).1, hidden, "{src}");
        }
    }

    #[test]
    fn mirror_ignored_in_schematics() {
        let src = "(effects (font (size 1 1)) (justify left mirror))";
        assert!(!decode(src, &SCH).0.justify.mirror);
        assert!(decode(src, &Context::new(0)).0.justify.mirror);
    }

    #[test]
    fn sizes_are_clamped() {
        let src = "(effects (font (size 0 1000)))";
        let (effects, _) = decode(src, &SCH);
        assert_eq!(
            effects.font.size,
            TextSize { width: SchCoord(2_500_000), height: SchCoord(10) }
        );

        let (unclamped, _) = TextEffects::decode_unclamped(&parse(src).unwrap(), &SCH).unwrap();
        assert_eq!(
            unclamped.font.size,
            TextSize { width: SchCoord(10_000_000), height: SchCoord::ZERO }
        );
    }

    #[test]
    fn legacy_bold_width_migrates() {
        let src = "(effects (font (size 1.27 1.27) (thickness 0.254) bold))";
        let old = Context::for_format(FileFormat::Schematic, 20231120);
        assert_eq!(decode(src, &old).0.font.thickness, SchCoord(1588));
        assert_eq!(decode(src, &SCH).0.font.thickness, SchCoord(2540));

        // Outline fonts and non-bold text are not migrated.
        let outline = "(effects (font (face \"Arial\") (thickness 0.254) bold))";
        assert_eq!(decode(outline, &old).0.font.thickness, SchCoord(2540));
        let plain = "(effects (font (thickness 0.254)))";
        assert_eq!(decode(plain, &old).0.font.thickness, SchCoord(2540));
    }

    const PCB: Context = Context::for_format(FileFormat::Board, 20261031);

    fn decode_board(src: &str) -> Result<(TextEffects<PcbCoord>, Option<bool>), DecodeError> {
        TextEffects::decode_with_visibility(&parse(src).unwrap(), &PCB)
    }

    #[test]
    fn board_text() {
        let src = "(effects (font (size 1 1.5) (thickness 0.15)) (justify left bottom mirror))";
        let (effects, hidden) = decode_board(src).unwrap();
        assert_eq!(hidden, None);
        assert_eq!(
            effects.font.size,
            TextSize { width: PcbCoord(1_500_000), height: PcbCoord(1_000_000) }
        );
        assert_eq!(effects.font.thickness, PcbCoord(150_000));
        assert!(effects.justify.mirror);
        assert_eq!(effects.to_sexpr(&PCB).unwrap().to_string(), src);

        // A missing size is KiCad's legacy board default of 60 mils.
        let (effects, hidden) = decode_board("(effects (font bold) hide)").unwrap();
        assert_eq!(hidden, Some(true));
        assert_eq!(effects.font.size, TextSize::DEFAULT);
        assert_eq!(effects.font.size.height, PcbCoord(1_524_000));

        // Sizes are clamped to 1 µm–250 mm in board units.
        let (effects, _) = decode_board("(effects (font (size 0 1000)))").unwrap();
        assert_eq!(
            effects.font.size,
            TextSize { width: PcbCoord(250_000_000), height: PcbCoord(1000) }
        );

        // Legacy bold widths migrate in board units too.
        let old = Context::for_format(FileFormat::Footprint, 20241229);
        let src = parse("(effects (font (size 1 1) (thickness 0.24) bold))").unwrap();
        let (effects, _) = TextEffects::<PcbCoord>::decode_with_visibility(&src, &old).unwrap();
        assert_eq!(effects.font.thickness, PcbCoord(150_000));

        // Board text has no color or hyperlink, and none is written.
        assert!(decode_board("(effects (font (size 1 1) (color 1 2 3 1)))").is_err());
        let mut colored: TextEffects<PcbCoord> = TextEffects::default();
        colored.font.color = Some(Color::rgba(1, 2, 3, 1.0));
        colored.hyperlink = Some("https://kicad.org".to_owned());
        let written = colored.to_sexpr(&PCB).unwrap();
        assert_eq!(written.to_string(), "(effects (font (size 1.524 1.524)))");
        assert!(TextEffects::<PcbCoord>::decode_with_visibility(&written, &PCB).is_ok());
        assert!(colored.to_sexpr(&SCH).unwrap().to_string().contains("(href"));
        assert!(decode_board("(effects (font (size 1 1)) (href \"x\"))").is_err());
    }

    #[test]
    fn errors() {
        let bad =
            |src: &str| TextEffects::<SchCoord>::from_sexpr(&parse(src).unwrap(), &SCH).is_err();
        assert!(bad("(effects (font (size 1)))"));
        assert!(bad("(effects (font (size 1 1 1)))"));
        assert!(bad("(effects (font (weight 1)))"));
        assert!(bad("(effects (justify middle))"));
        assert!(bad("(effects (justify (left)))"));
        assert!(bad("(effects (font (bold maybe)))"));
        assert!(bad("(effects shadow)"));
    }
}
