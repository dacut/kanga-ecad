//! Text boxes: `gr_text_box`, `fp_text_box`, and table cells (KiCad's `PCB_TEXTBOX`).

use {
    crate::{
        geometry::{OutlinePoint, decode_outline, encode_outline},
        text::RenderCache,
        util::{
            Pt, decode_point, decode_uuid, in_footprint, maybe_absent_bool, point_list, push_uuid,
        },
    },
    kanga_kicad_common::{
        Angle, CustomProperties, HorizontalAlign, Justify, LineStyle, Margins, PcbCoord, Stroke,
        TextEffects, Uuid, VerticalAlign,
    },
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr, Value,
        pair,
    },
};

/// Before this version, a text box's border was on when its stroke had a width (even zero).
const BORDER_FLAG_VERSION: u32 = 20230825;

/// The shape of a text box.
#[derive(Clone, Debug, PartialEq)]
pub enum TextBoxShape {
    /// A rectangle given by opposite corners: `(start x y) (end x y)`.
    Rect {
        /// One corner.
        start: Pt,
        /// The opposite corner.
        end: Pt,
    },

    /// A polygon, as KiCad writes text boxes rotated by other than a multiple of 90°:
    /// `(pts ...)`.
    Poly(Vec<OutlinePoint>),
}

/// Text in a box on a board (`gr_text_box`) or in a footprint (`fp_text_box`) (KiCad's
/// `PCB_TEXTBOX`).
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// The text.
    pub text: String,

    /// Whether the box is locked. `(locked yes)`.
    pub locked: bool,

    /// The box.
    pub shape: TextBoxShape,

    /// The space between the box and the text.
    pub margins: Margins<PcbCoord>,

    /// The text's rotation. (The box's own rotation is in its shape.)
    pub angle: Angle,

    /// The layer.
    pub layer: Layer,

    /// The box's UUID. KiCad gives a box without one (or with one it cannot read) a random UUID
    /// when loading it.
    pub uuid: Option<Uuid>,

    /// How the text is drawn.
    pub effects: TextEffects<PcbCoord>,

    /// Whether the border is drawn. `(border yes)`. Table cells have no border of their own.
    pub border: bool,

    /// The border. A width of -1 nm is how KiCad reads a box with no stroke, and is kept.
    pub stroke: Stroke<PcbCoord>,

    /// Whether the text is knocked out of a filled box. `(knockout yes)`.
    pub knockout: bool,

    /// The glyphs KiCad rendered for text in an outline font.
    pub render_cache: Option<RenderCache>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl TextBox {
    /// An empty box from `start` to `end` on `layer`, as KiCad creates one: left-aligned text,
    /// a solid border of default width, and margins derived from them.
    pub fn new(start: Pt, end: Pt, layer: Layer) -> Self {
        let effects = TextEffects {
            justify: Justify {
                horizontal: HorizontalAlign::Left,
                vertical: VerticalAlign::Center,
                mirror: false,
            },
            ..TextEffects::default()
        };
        let stroke =
            Stroke { width: crate::DEFAULT_LINE_WIDTH, style: LineStyle::Solid, color: None };

        let mut text_box = Self {
            text: String::new(),
            locked: false,
            shape: TextBoxShape::Rect { start, end },
            margins: Margins::default(),
            angle: Angle::ZERO,
            layer,
            uuid: None,
            effects,
            border: true,
            stroke,
            knockout: false,
            render_cache: None,
            custom_properties: CustomProperties::default(),
        };
        text_box.margins = Margins::uniform(text_box.legacy_margin());
        text_box
    }

    /// The margin KiCad gives every side of a box that does not set its margins
    /// (`PCB_TEXTBOX::GetLegacyTextMargin`): half the border width plus three quarters of the
    /// text height.
    pub fn legacy_margin(&self) -> PcbCoord {
        let half_width = (f64::from(self.stroke.width.iu()) / 2.0).round();
        let text = (f64::from(self.effects.font.size.height.iu()) * 0.75).round();
        PcbCoord((half_width as i32).saturating_add(text as i32))
    }

    /// Reads the content of a text box or table cell, as KiCad's `parseTextBoxContent` does,
    /// returning the cell span (`(span cols rows)`) if `cell`.
    pub(crate) fn decode_content(
        value: &Value,
        cell: bool,
        ctx: &Context,
    ) -> Result<(Self, Option<(i32, i32)>), DecodeError> {
        let mut d = ListDecoder::any(value)?;
        let mut text_box = Self::new(Pt::ORIGIN, Pt::ORIGIN, Layer::F_CU);
        text_box.stroke.width = PcbCoord(-1);
        text_box.locked = d.next_flag("locked");

        let text_value = d.next_value().ok_or_else(|| d.missing("the text"))?;
        text_box.text = match text_value.as_atom() {
            Some(atom) => atom.text().to_owned(),
            None => return Err(DecodeError::expected("text", text_value)),
        };

        let mut margins = None;
        let mut span = None;
        let children: Vec<_> = d.children().collect::<Result<_, _>>()?;
        let mut children = children.into_iter();

        while let Some(mut child) = children.next() {
            match child.head() {
                "locked" => text_box.locked = maybe_absent_bool(Entry::List(child), true, ctx)?,
                // `(end ...)` must come right after `(start ...)`.
                "start" => {
                    let missing = child.missing("`(end ...)` after it");
                    let start = decode_point(child, ctx)?;
                    let end = children.next().ok_or(missing)?;

                    if end.head() != "end" {
                        return Err(end.unexpected());
                    }

                    text_box.shape = TextBoxShape::Rect { start, end: decode_point(end, ctx)? };
                }
                "pts" => text_box.shape = TextBoxShape::Poly(decode_outline(child, ctx)?),
                "angle" => text_box.angle = child.single(ctx)?,
                "stroke" => text_box.stroke.update_from(child.value(), ctx)?,
                "border" => text_box.border = child.single(ctx)?,
                "margins" => margins = Some(Margins::decode(child, ctx)?),
                "layer" => text_box.layer = child.single(ctx)?,
                "knockout" => text_box.knockout = child.single(ctx)?,
                "span" if cell => {
                    span = Some((child.next(ctx)?, child.next(ctx)?));
                    child.finish()?;
                }
                "uuid" | "tstamp" => text_box.uuid = decode_uuid(child, ctx)?,
                "effects" => text_box.effects = TextEffects::from_sexpr(child.value(), ctx)?,
                "render_cache" => text_box.render_cache = Some(RenderCache::decode(child, ctx)?),
                "custom_property" => text_box.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        if ctx.is_before(BORDER_FLAG_VERSION) {
            text_box.border = text_box.stroke.width >= PcbCoord::ZERO;
        }

        text_box.margins = margins.unwrap_or_else(|| Margins::uniform(text_box.legacy_margin()));
        Ok((text_box, span))
    }

    /// Writes the content of a text box or table cell under `head`, as KiCad's writer does.
    pub(crate) fn encode_content(
        &self,
        head: &str,
        span: Option<(i32, i32)>,
        ctx: &Context,
    ) -> Result<Value, EncodeError> {
        let mut list = List::named(head)?.with(self.text.to_sexpr(ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        match &self.shape {
            TextBoxShape::Rect { start, end } => {
                list.push(point_list("start", start, ctx)?);
                list.push(point_list("end", end, ctx)?);
            }
            TextBoxShape::Poly(points) => list.push(encode_outline(points, ctx)?),
        }

        list.push(self.margins.encode(ctx)?);

        if let Some((cols, rows)) = span {
            list.push(List::named("span")?.with(cols.to_sexpr(ctx)?).with(rows.to_sexpr(ctx)?));
        }

        if self.angle != Angle::ZERO {
            list.push(pair("angle", &self.angle, ctx)?);
        }

        list.push(pair("layer", &self.layer, ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        list.push(self.effects.to_sexpr(ctx)?);

        if span.is_none() {
            list.push(pair("border", &self.border, ctx)?);
            list.push(self.stroke.to_sexpr(ctx)?);
        }

        list.push(pair("knockout", &self.knockout, ctx)?);

        if let Some(cache) =
            self.render_cache.as_ref().filter(|_| !self.effects.font.is_stroke_font())
        {
            list.push(cache.encode(ctx)?);
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Reads `(gr_text_box ...)` or `(fp_text_box ...)` as KiCad's `parsePCB_TEXTBOX` does.
impl FromSexpr for TextBox {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        match ListDecoder::any(value)?.head() {
            "gr_text_box" | "fp_text_box" => Ok(Self::decode_content(value, false, ctx)?.0),
            _ => Err(DecodeError::expected("`(gr_text_box ...)` or `(fp_text_box ...)`", value)),
        }
    }
}

/// Writes `(gr_text_box ...)`, or `(fp_text_box ...)` in a footprint.
impl ToSexpr for TextBox {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let head = if in_footprint(ctx) { "fp_text_box" } else { "gr_text_box" };
        self.encode_content(head, None, ctx)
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

    fn decode(src: &str, ctx: &Context) -> TextBox {
        TextBox::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    #[test]
    fn round_trips() {
        for (src, ctx) in [
            (
                "(gr_text_box \"Notes\" (locked yes) (start 0 0) (end 10 5) (margins 1 2 3 4) (angle 90) \
                 (layer \"Cmts.User\") (uuid \"11111111-1111-1111-1111-111111111111\") (effects (font \
                 (size 1 1)) (justify left top)) (border yes) (stroke (width 0.1) (type solid)) (knockout \
                 no))",
                &BOARD,
            ),
            (
                "(fp_text_box \"x\" (pts (xy 0 0) (xy 1 0) (xy 1 1) (xy 0 1)) (margins 0 0 0 0) (layer \
                 \"F.Fab\") (effects (font (size 1 1))) (border no) (stroke (width -0.000001) (type \
                 solid)) (knockout yes))",
                &FOOTPRINT,
            ),
        ] {
            assert_eq!(decode(src, ctx).to_sexpr(ctx).unwrap().to_string(), src);
        }
    }

    #[test]
    fn legacy_border_and_margins() {
        // Before 20230825, the border was on when the stroke had a width; without margins, they
        // come from the stroke and text size.
        let old = Context::for_format(FileFormat::Board, 20230620);
        let src = "(gr_text_box \"x\" (start 0 0) (end 1 1) (layer \"F.Cu\") (effects (font (size 2 2))) \
                   (stroke (width 0.2) (type solid)))";
        let text_box = decode(src, &old);
        assert!(text_box.border);
        assert_eq!(text_box.margins, Margins::uniform(PcbCoord(1_600_000)));

        let unstroked = decode("(gr_text_box \"x\" (start 0 0) (end 1 1))", &old);
        assert!(!unstroked.border);
        assert_eq!(unstroked.stroke.width, PcbCoord(-1));
        assert_eq!(unstroked.margins, Margins::uniform(PcbCoord(1_142_999)));

        // Newer files say so explicitly.
        let new = decode("(gr_text_box \"x\" (start 0 0) (end 1 1))", &BOARD);
        assert!(new.border);
    }

    #[test]
    fn color_and_hyperlink_are_not_written() {
        let src = "(gr_text_box \"x\" (start 0 0) (end 1 1) (layer \"F.Cu\"))";
        let mut text_box = decode(src, &BOARD);
        text_box.effects.font.color = Some(kanga_kicad_common::Color::rgba(1, 2, 3, 1.0));
        text_box.effects.hyperlink = Some("https://kicad.org".to_owned());
        let written = text_box.to_sexpr(&BOARD).unwrap();
        assert!(TextBox::from_sexpr(&written, &BOARD).is_ok(), "{written}");
    }

    #[test]
    fn errors() {
        let bad = |src: &str| TextBox::from_sexpr(&parse(src).unwrap(), &BOARD).is_err();
        assert!(bad("(gr_text_box \"x\" (start 0 0))"));
        assert!(bad("(gr_text_box \"x\" (start 0 0) (layer \"F.Cu\") (end 1 1))"));
        assert!(bad("(gr_text_box \"x\" (end 1 1))"));
        assert!(bad("(gr_text_box \"x\" (span 1 1))"));
        assert!(bad("(gr_text_box (start 0 0) (end 1 1))"));
        assert!(bad("(table_cell \"x\")"));
    }
}
