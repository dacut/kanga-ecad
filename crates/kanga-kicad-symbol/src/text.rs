//! Free text and text boxes in symbol units.

use {
    crate::shape::{decode_point, decode_stroke, point_list, private_flag},
    kanga_kicad_common::{
        Angle, CustomProperties, Fill, HorizontalAlign, Justify, Point, SchCoord, Stroke,
        TextEffects, VerticalAlign,
    },
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, pair,
    },
};

/// Free text: `(text "Hello" (at 0 0 900) (effects ...))`.
///
/// In symbol libraries, the angle is written in whole tenths of a degree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    /// Whether the text is private to the symbol definition.
    pub private: bool,

    /// The text.
    pub text: String,

    /// Where the text is anchored.
    pub position: Point,

    /// The rotation.
    pub angle: Angle,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// Whether the text is hidden. KiCad turns hidden library text into a field when loading;
    /// here it is kept as text and written with `hide` inside its effects, which KiCad reads the
    /// same way.
    pub hidden: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for Text {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "text")?;
        let mut text = Self { private: d.next_flag("private"), ..Self::default() };
        text.text = d.next(ctx)?;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "at" => {
                    text.position = Point::decode_from(&mut child, ctx)?;
                    let tenths: f64 = child.next(ctx)?;
                    text.angle = Angle(tenths / 10.0);
                    child.finish()?;
                }

                "effects" => {
                    let (effects, hidden) =
                        TextEffects::decode_with_visibility(child.value(), ctx)?;
                    text.effects = effects;
                    text.hidden = hidden.unwrap_or(text.hidden);
                }

                "custom_property" => text.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(text)
    }
}

impl ToSexpr for Text {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("text")?;
        private_flag(&mut list, self.private)?;
        list.push(self.text.to_sexpr(ctx)?);

        let tenths = (self.angle.degrees() * 10.0).round();

        if !tenths.is_finite() {
            return Err(EncodeError::Invalid(format!(
                "invalid text angle {}",
                self.angle.degrees()
            )));
        }

        // Written from the rounded value's own digits (with `-0` as `0`), as narrowing to an
        // integer type would change angles too large for it.
        let mut at = point_list("at", &self.position, ctx)?;
        at.push(Atom::number(format!("{:.0}", tenths + 0.0))?);
        list.push(at);

        let mut effects = self.effects.to_sexpr(ctx)?;

        if self.hidden
            && let Some(effects) = effects.as_list_mut()
        {
            effects.push(pair("hide", &true, ctx)?);
        }

        list.push(effects);
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// The space between a text box's border and its text.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Margins {
    /// Left margin.
    pub left: SchCoord,

    /// Top margin.
    pub top: SchCoord,

    /// Right margin.
    pub right: SchCoord,

    /// Bottom margin.
    pub bottom: SchCoord,
}

impl Margins {
    /// The same margin on every side.
    pub const fn uniform(margin: SchCoord) -> Self {
        Self { left: margin, top: margin, right: margin, bottom: margin }
    }
}

/// Text in a box: `(text_box "Hello" (at 0 0 0) (size 10 5) (margins ...) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// Whether the text box is private to the symbol definition.
    pub private: bool,

    /// The text.
    pub text: String,

    /// One corner of the box.
    pub position: Point,

    /// The rotation.
    pub angle: Angle,

    /// The extent of the box from `position`, as written in the file.
    pub size: Point,

    /// The space between border and text.
    pub margins: Margins,

    /// The border.
    pub stroke: Stroke,

    /// The background.
    pub fill: Fill,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Default for TextBox {
    fn default() -> Self {
        Self {
            private: false,
            text: String::new(),
            position: Point::ORIGIN,
            angle: Angle::ZERO,
            size: Point::ORIGIN,
            margins: Margins::default(),
            stroke: Stroke::default(),
            fill: Fill::default(),
            effects: TextEffects {
                justify: Justify {
                    horizontal: HorizontalAlign::Left,
                    vertical: VerticalAlign::Top,
                    mirror: false,
                },
                ..TextEffects::default()
            },
            custom_properties: CustomProperties::default(),
        }
    }
}

impl FromSexpr for TextBox {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "text_box")?;
        let mut text_box = Self { private: d.next_flag("private"), ..Self::default() };
        text_box.text = d.next(ctx)?;

        let mut end = None;
        let mut size = None;
        let mut margins = None;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // `start` and `end` are a legacy form from KiCad 6.99 development.
                "start" => text_box.position = decode_point(child, ctx)?,
                "end" => end = Some(decode_point(child, ctx)?),
                "size" => size = Some(decode_point(child, ctx)?),

                "at" => {
                    text_box.position = Point::decode_from(&mut child, ctx)?;
                    text_box.angle = child.next(ctx)?;
                    child.finish()?;
                }

                "margins" => {
                    margins = Some(Margins {
                        left: child.next(ctx)?,
                        top: child.next(ctx)?,
                        right: child.next(ctx)?,
                        bottom: child.next(ctx)?,
                    });
                    child.finish()?;
                }

                "stroke" => text_box.stroke = decode_stroke(&child, ctx)?,
                "fill" => text_box.fill = child.decode(ctx)?,
                "effects" => text_box.effects = child.decode(ctx)?,
                "custom_property" => text_box.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        text_box.size = match (end, size) {
            (Some(end), _) => Point::new(end.x - text_box.position.x, end.y - text_box.position.y),
            (None, Some(size)) => size,
            (None, None) => return Err(d.missing("a `(size ...)`")),
        };

        // Without margins, KiCad uses 0.8 times the text height.
        text_box.margins = margins.unwrap_or_else(|| {
            let height = f64::from(text_box.effects.font.size.height.iu());
            Margins::uniform(SchCoord((height * 0.8).round() as i32))
        });

        Ok(text_box)
    }
}

impl ToSexpr for TextBox {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("text_box")?;
        private_flag(&mut list, self.private)?;
        list.push(self.text.to_sexpr(ctx)?);

        let mut at = point_list("at", &self.position, ctx)?;
        at.push(self.angle.to_sexpr(ctx)?);
        list.push(at);
        list.push(point_list("size", &self.size, ctx)?);

        let margins = &self.margins;
        list.push(
            List::named("margins")?
                .with(margins.left.to_sexpr(ctx)?)
                .with(margins.top.to_sexpr(ctx)?)
                .with(margins.right.to_sexpr(ctx)?)
                .with(margins.bottom.to_sexpr(ctx)?),
        );

        list.push(self.stroke.to_sexpr(ctx)?);
        list.push(self.fill.to_sexpr(ctx)?);
        list.push(self.effects.to_sexpr(ctx)?);
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    #[test]
    fn text_round_trip() {
        let src = "(text \"Hi\" (at 1.27 -2.54 900) (effects (font (size 1.27 1.27))))";
        let text = Text::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(text.angle, Angle(90.0));
        assert_eq!(text.to_sexpr(&CTX).unwrap(), parse(src).unwrap());
    }

    #[test]
    fn large_angles_are_kept() {
        for (written, tenths) in [("1e20", "100000000000000000000"), ("-0", "0"), ("900.4", "900")]
        {
            let src = format!("(text \"Hi\" (at 0 0 {written}) (effects (font (size 1.27 1.27))))");
            let text = Text::from_sexpr(&parse(&src).unwrap(), &CTX).unwrap();
            let out = text.to_sexpr(&CTX).unwrap().to_string();
            assert!(out.contains(&format!("(at 0 0 {tenths})")), "{out}");
        }
    }

    #[test]
    fn hidden_text_keeps_hide_in_effects() {
        let src = "(text private \"Hi\" (at 0 0 0) (effects (font (size 1.27 1.27)) hide))";
        let text = Text::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert!(text.hidden && text.private);
        assert_eq!(
            text.to_sexpr(&CTX).unwrap().to_string(),
            "(text private \"Hi\" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))"
        );
    }

    #[test]
    fn text_box_round_trip() {
        let src = "(text_box \"Note\" (at -2.54 2.54 0) (size 5.08 -2.54) (margins 0.9525 0.9525 \
                   0.9525 0.9525) (stroke (width 0) (type default)) (fill (type none)) (effects \
                   (font (size 1.27 1.27)) (justify left top)))";
        let text_box = TextBox::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(text_box.to_sexpr(&CTX).unwrap(), parse(src).unwrap());
    }

    #[test]
    fn legacy_text_box() {
        let src = "(text_box \"Note\" (start 1 2) (end 4 -2) (effects (font (size 1.27 1.27))))";
        let text_box = TextBox::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(text_box.size, Point::from_mm(3.0, -4.0));
        assert_eq!(text_box.margins, Margins::uniform(SchCoord(10_160)));

        let no_effects =
            TextBox::from_sexpr(&parse("(text_box \"\" (size 1 1))").unwrap(), &CTX).unwrap();
        assert_eq!(no_effects.effects.justify.horizontal, HorizontalAlign::Left);
        assert!(TextBox::from_sexpr(&parse("(text_box \"x\" (at 0 0 0))").unwrap(), &CTX).is_err());
    }
}
