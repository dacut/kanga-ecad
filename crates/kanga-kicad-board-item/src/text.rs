//! Text: `gr_text`, `fp_text`, and the body of footprint fields (KiCad's `PCB_TEXT`).

use {
    crate::{
        geometry::{OutlinePoint, decode_outline, encode_outline},
        util::{Pt, decode_uuid, in_footprint, maybe_absent_bool, push_flag, push_uuid},
    },
    kanga_kicad_common::{Angle, CustomProperties, PcbCoord, TextEffects, TextSize, Uuid},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder,
        ToSexpr, Value, pair,
    },
};

/// The glyph outlines KiCad saves with text in an outline font, so that the file can be shown
/// without the font: `(render_cache "text" angle (polygon (pts ...) ...) ...)`.
///
/// This is a cache that only KiCad's font renderer can produce. It is kept as read and written
/// back with its text while the text still uses an outline font; after changing the text or its
/// font, clear it (KiCad renders the text again when it next saves the file).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderCache {
    /// The text as it was rendered (with variables resolved).
    pub text: String,

    /// The angle it was rendered at.
    pub angle: Angle,

    /// The glyphs: for each polygon, its outline followed by any holes.
    pub polygons: Vec<Vec<Vec<OutlinePoint>>>,
}

impl RenderCache {
    /// Reads `(render_cache ...)` as KiCad's `parseRenderCache` does.
    pub fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let text = d.next(ctx)?;
        let angle = d.next(ctx)?;
        let mut polygons = Vec::new();

        for polygon in d.children() {
            let mut polygon = polygon?;

            if polygon.head() != "polygon" {
                return Err(polygon.unexpected());
            }

            let outlines = polygon
                .children()
                .map(|pts| {
                    let pts = pts?;
                    if pts.head() == "pts" {
                        decode_outline(pts, ctx)
                    } else {
                        Err(pts.unexpected())
                    }
                })
                .collect::<Result<_, _>>()?;
            polygons.push(outlines);
        }

        Ok(Self { text, angle, polygons })
    }

    /// Builds `(render_cache ...)`.
    pub fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let mut list = List::named("render_cache")?
            .with(self.text.to_sexpr(ctx)?)
            .with(self.angle.to_sexpr(ctx)?);

        for polygon in &self.polygons {
            let mut outlines = List::named("polygon")?;

            for pts in polygon {
                outlines.push(encode_outline(pts, ctx)?);
            }

            list.push(outlines);
        }

        Ok(list)
    }
}

/// What a footprint's `fp_text` was written as: `fp_text reference`, `fp_text value`, or
/// `fp_text user`.
///
/// Before KiCad 8, a footprint's reference and value were `fp_text`. KiCad now reads them as the
/// footprint's `Reference` and `Value` fields, written as `(property ...)`, and writes all other
/// footprint text as `fp_text user`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FootprintTextKind {
    /// `fp_text reference`.
    Reference,

    /// `fp_text value`.
    Value,

    /// `fp_text user`.
    #[default]
    User,
}

/// Text on a board (`gr_text`) or in a footprint (`fp_text`), or the body of a footprint field
/// (KiCad's `PCB_TEXT` and `PCB_FIELD`).
///
/// In footprints, the position and angle are relative to the footprint. (Files before version
/// `20260616` stored the angle of footprint text on boards relative to the board instead; the
/// footprint, which knows its orientation, converts them.)
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// The text. KiCad's legacy `%R` and `%V` are read as `${REFERENCE}` and `${VALUE}`.
    pub text: String,

    /// Whether the text is locked. `(locked yes)`.
    pub locked: bool,

    /// Where the text is drawn.
    pub position: Pt,

    /// The text's rotation.
    pub angle: Angle,

    /// Whether footprint text is kept readable (rotated by at most 90° either way) as its
    /// footprint rotates. Written as `(unlocked yes)` when off. KiCad ignores this for board
    /// text.
    pub keep_upright: bool,

    /// The layer.
    pub layer: Layer,

    /// Whether the text is knocked out of a filled box. `(layer "F.SilkS" knockout)`.
    pub knockout: bool,

    /// Whether footprint text is hidden. `(hide yes)`. Board text cannot be hidden; KiCad shows
    /// board text that older files hid.
    pub hidden: bool,

    /// The text's UUID. KiCad gives text without one (or with one it cannot read) a random UUID
    /// when loading it.
    pub uuid: Option<Uuid>,

    /// How the text is drawn. Board text has no color or hyperlink.
    pub effects: TextEffects<PcbCoord>,

    /// The glyphs KiCad rendered for text in an outline font.
    pub render_cache: Option<RenderCache>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Text {
    /// Visible text at the origin on `layer`, with default effects, as KiCad creates it: 50 mils
    /// (1.27 mm) high. (Text read with effects that leave out the size is 60 mils high.)
    pub fn new(text: impl Into<String>, layer: Layer) -> Self {
        let mut effects = TextEffects::default();
        let size = PcbCoord::from_mils(50);
        effects.font.size = TextSize { width: size, height: size };

        Self {
            text: text.into(),
            locked: false,
            position: Pt::ORIGIN,
            angle: Angle::ZERO,
            keep_upright: true,
            layer,
            knockout: false,
            hidden: false,
            uuid: None,
            effects,
            render_cache: None,
            custom_properties: CustomProperties::default(),
        }
    }

    /// Reads `(gr_text ...)` or `(fp_text ...)`, also returning what an `fp_text` was written as
    /// (always [`FootprintTextKind::User`] for `gr_text`).
    pub fn decode_with_kind(
        value: &Value,
        ctx: &Context,
    ) -> Result<(FootprintTextKind, Self), DecodeError> {
        Self::decode_onto(Self::new(String::new(), Layer::F_CU), value, ctx)
    }

    /// Reads `(gr_text ...)` or `(fp_text ...)` onto `text`, keeping what the list does not set.
    pub(crate) fn decode_onto(
        mut text: Self,
        value: &Value,
        ctx: &Context,
    ) -> Result<(FootprintTextKind, Self), DecodeError> {
        let mut d = ListDecoder::any(value)?;

        let kind = match d.head() {
            "gr_text" => FootprintTextKind::User,
            "fp_text" => {
                let kind_value = d.next_value().ok_or_else(|| d.missing("a text type"))?;

                match kind_value.as_symbol() {
                    Some("reference") => FootprintTextKind::Reference,
                    Some("value") => FootprintTextKind::Value,
                    Some("user") => FootprintTextKind::User,
                    _ => {
                        return Err(DecodeError::expected("reference, value, or user", kind_value));
                    }
                }
            }
            _ => return Err(DecodeError::expected("`(gr_text ...)` or `(fp_text ...)`", value)),
        };

        if d.next_flag("locked") {
            text.locked = true;
        }

        let value_atom = d.next_value().ok_or_else(|| d.missing("the text"))?;
        text.text = match value_atom.as_atom() {
            Some(atom) => atom.text().to_owned(),
            None => return Err(DecodeError::expected("text", value_atom)),
        };
        text.decode_attributes(d, ctx)?;
        Ok((kind, text))
    }

    /// Reads the attributes that follow the text, as KiCad's `parsePCB_TEXT_effects` does, and
    /// returns whether there was an `(effects ...)` list. Footprints use this for the body of a
    /// `(property "name" "value" ...)` field, after setting [`text`](Self::text).
    pub fn decode_attributes(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<bool, DecodeError> {
        let footprint = in_footprint(ctx);
        let mut saw_effects = false;
        self.text = self.text.replace("%V", "${VALUE}").replace("%R", "${REFERENCE}");
        self.keep_upright = true;
        self.angle = Angle::ZERO;

        for entry in d.entries() {
            let mut child = match entry? {
                // KiCad 7 wrote a bare `hide` flag.
                entry @ Entry::Flag(_) if footprint && entry.name() == "hide" => {
                    self.hidden = maybe_absent_bool(entry, true, ctx)?;
                    continue;
                }
                Entry::List(child) => child,
                entry => return Err(entry.unexpected()),
            };

            match child.head() {
                "at" => {
                    self.position = Pt::decode_from(&mut child, ctx)?;

                    if child
                        .peek()
                        .and_then(Value::as_atom)
                        .is_some_and(|a| a.kind() == AtomKind::Number)
                    {
                        self.angle = child.next(ctx)?;
                    }

                    // The legacy place for the keep-upright flag.
                    if footprint && child.next_flag("unlocked") {
                        self.keep_upright = false;
                    }

                    child.finish()?;
                }
                "layer" => {
                    self.layer = child.next(ctx)?;
                    self.knockout = child.next_flag("knockout");
                    child.finish()?;
                }
                "uuid" | "tstamp" => self.uuid = decode_uuid(child, ctx)?,
                "hide" if footprint => {
                    self.hidden = maybe_absent_bool(Entry::List(child), true, ctx)?
                }
                "locked" => self.locked = child.single(ctx)?,
                "unlocked" if footprint => self.keep_upright = !child.single::<bool>(ctx)?,
                "effects" => {
                    saw_effects = true;
                    let (effects, hidden) =
                        TextEffects::decode_with_visibility(child.value(), ctx)?;
                    self.effects = effects;

                    if let Some(hidden) = hidden {
                        self.hidden = hidden;
                    }
                }
                "render_cache" => self.render_cache = Some(RenderCache::decode(child, ctx)?),
                "custom_property" => self.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // Hidden board text is no longer supported.
        if !footprint {
            self.hidden = false;
        }

        Ok(saw_effects)
    }

    /// Appends the attributes that follow the text, as KiCad's writer does. Footprints use this
    /// for the body of a field. Footprint text writes `(hide yes)` when hidden (KiCad turns hidden
    /// footprint text into a field when reading it).
    pub fn encode_attributes(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        let footprint = in_footprint(ctx);
        push_flag(list, "locked", self.locked, ctx)?;

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        list.push(at.with(self.angle.to_sexpr(ctx)?));

        if footprint && !self.keep_upright {
            list.push(pair("unlocked", &true, ctx)?);
        }

        let mut layer = List::named("layer")?.with(self.layer.to_sexpr(ctx)?);

        if self.knockout {
            layer.push(Atom::symbol("knockout")?);
        }

        list.push(layer);

        if footprint {
            push_flag(list, "hide", self.hidden, ctx)?;
        }

        push_uuid(list, self.uuid, ctx)?;

        list.push(self.effects.to_sexpr(ctx)?);

        if let Some(cache) =
            self.render_cache.as_ref().filter(|_| !self.effects.font.is_stroke_font())
        {
            list.push(cache.encode(ctx)?);
        }

        self.custom_properties.encode_into(list, ctx)
    }
}

/// Reads `(gr_text ...)` or `(fp_text ...)` as KiCad's `parsePCB_TEXT` does. What an `fp_text`
/// was written as is discarded; see [`Text::decode_with_kind`].
impl FromSexpr for Text {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode_with_kind(value, ctx).map(|(_, text)| text)
    }
}

/// Writes `(gr_text ...)`, or `(fp_text user ...)` in a footprint.
impl ToSexpr for Text {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = if in_footprint(ctx) {
            List::named("fp_text")?.with(Atom::symbol("user")?)
        } else {
            List::named("gr_text")?
        };

        list.push(self.text.to_sexpr(ctx)?);
        self.encode_attributes(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);
    const FOOTPRINT: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    fn decode(src: &str, ctx: &Context) -> Text {
        Text::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    fn encode(text: &Text, ctx: &Context) -> String {
        text.to_sexpr(ctx).unwrap().to_string()
    }

    #[test]
    fn round_trips() {
        for (src, ctx) in [
            (
                "(gr_text \"Hello\" (at 10 20 90) (layer \"F.SilkS\") (uuid \
                 \"11111111-1111-1111-1111-111111111111\") (effects (font (size 1 1) (thickness 0.15)) \
                 (justify left)))",
                &BOARD,
            ),
            (
                "(fp_text user \"${REFERENCE}\" (locked yes) (at 0 2.5 0) (unlocked yes) (layer \"F.Fab\" \
                 knockout) (hide yes) (effects (font (size 1 1) (thickness 0.15))) (custom_property \"k\" \
                 \"v\"))",
                &FOOTPRINT,
            ),
            (
                "(gr_text \"A\" (at 0 0 0) (layer \"F.Cu\") (effects (font (face \"Arial\") (size 1 1))) \
                 (render_cache \"A\" 0 (polygon (pts (xy 0 0) (xy 1 0) (xy 0.5 1)) (pts (xy 0.4 0.2) (xy \
                 0.6 0.2) (xy 0.5 0.4)))))",
                &BOARD,
            ),
        ] {
            assert_eq!(encode(&decode(src, ctx), ctx), src);
        }
    }

    #[test]
    fn kinds_and_legacy_forms() {
        let src = "(fp_text reference \"R1\" (at 0 -1.5 90 unlocked) (layer \"F.SilkS\") hide (effects (font \
                   (size 1 1))))";
        let (kind, text) = Text::decode_with_kind(&parse(src).unwrap(), &FOOTPRINT).unwrap();
        assert_eq!(kind, FootprintTextKind::Reference);
        assert!(!text.keep_upright);
        assert_eq!(text.angle, Angle(90.0));
        assert!(
            encode(&text, &FOOTPRINT)
                .starts_with("(fp_text user \"R1\" (at 0 -1.5 90) (unlocked yes)")
        );

        // Legacy hide inside the effects; `%R` and `%V` become variables.
        let text = decode(
            "(fp_text user \"%R-%V\" (at 0 0) (layer \"F.Fab\") (effects (font (size 1 1)) hide))",
            &FOOTPRINT,
        );
        assert!(text.hidden);
        assert_eq!(text.text, "${REFERENCE}-${VALUE}");
        assert_eq!(text.angle, Angle::ZERO);

        // Board text cannot be hidden, and `gr_text locked` is the legacy form of `(locked yes)`.
        let text = decode(
            "(gr_text locked \"x\" (at 0 0) (layer \"F.Cu\") (effects (font (size 1 1)) hide))",
            &BOARD,
        );
        assert!(text.locked && !text.hidden);
    }

    #[test]
    fn render_cache_needs_an_outline_font() {
        let src = "(gr_text \"A\" (at 0 0 0) (layer \"F.Cu\") (effects (font (size 1 1))) (render_cache \"A\" 0))";
        let text = decode(src, &BOARD);
        assert!(text.render_cache.is_some());
        assert!(!encode(&text, &BOARD).contains("render_cache"));
    }

    #[test]
    fn errors() {
        let bad = |src: &str, ctx: &Context| Text::from_sexpr(&parse(src).unwrap(), ctx).is_err();
        assert!(bad("(fp_text label \"x\")", &FOOTPRINT));
        assert!(bad("(gr_text (at 0 0))", &BOARD));
        assert!(bad("(gr_text \"x\" (hide yes))", &BOARD));
        assert!(bad("(gr_text \"x\" (unlocked yes))", &BOARD));
        assert!(bad("(gr_text \"x\" (at 0 0 0 unlocked))", &BOARD));
        assert!(bad("(gr_text \"x\" (locked))", &BOARD));
        assert!(bad("(gr_text \"x\" (layer \"F.Cu\" mirrored))", &BOARD));
        assert!(bad("(gr_text \"x\" (effects (font (size 1 1) (color 1 2 3 1))))", &BOARD));
        assert!(bad("(gr_text \"x\" bold)", &BOARD));
    }
}
