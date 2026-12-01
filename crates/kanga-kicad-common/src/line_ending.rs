//! Decorations at the ends of lines.

use {
    crate::{Coord, SchCoord, Stroke},
    kanga_kicad_sexpr::{Atom, Context, DecodeError, EncodeError, List, ListDecoder, pair},
};

/// The decorations a line can end with.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LineEndingStyle {
    /// A plain end (not written).
    #[default]
    None,

    /// A filled arrowhead. `arrow`.
    Arrow,

    /// A circle. `circle`.
    Circle,

    /// A square. `square`.
    Square,

    /// An open arrowhead. `arrow_open`.
    ArrowOpen,
}

impl LineEndingStyle {
    /// All styles.
    pub const ALL: [Self; 5] =
        [Self::None, Self::Arrow, Self::Circle, Self::Square, Self::ArrowOpen];

    /// The style's keyword.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Arrow => "arrow",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::ArrowOpen => "arrow_open",
        }
    }
}

/// A decoration at one end of an arc, bezier, or polyline:
/// `(start_shape arrow (length 1.27) (width 0.635))`.
///
/// Lengths are in schematic units ([`SchCoord`]) unless another length type is given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineEnding<C = SchCoord> {
    /// The decoration.
    pub style: LineEndingStyle,

    /// Its length; zero for the default.
    pub length: C,

    /// Its width; zero for the default.
    pub width: C,

    /// Its outline. Only the width and style are written, and only when the width is set.
    pub stroke: Stroke<C>,
}

impl<C: Coord> LineEnding<C> {
    /// Reads `(start_shape ...)` or `(end_shape ...)` as KiCad's `parseLineEnding` does.
    pub fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let style_value = d.peek().unwrap_or(d.value());
        let style = style_value
            .as_symbol()
            .and_then(|s| LineEndingStyle::ALL.into_iter().find(|style| style.keyword() == s))
            .ok_or_else(|| {
                DecodeError::expected("arrow, circle, square, arrow_open, or none", style_value)
            })?;
        d.next_value();

        let mut ending = Self { style, ..Self::default() };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "length" => ending.length = child.single(ctx)?,
                "width" => ending.width = child.single(ctx)?,
                "stroke" => ending.stroke = child.decode(ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(ending)
    }

    /// Appends `(name ...)` (`start_shape` or `end_shape`) to `list` unless the style is
    /// [`LineEndingStyle::None`], as KiCad's `LINE_ENDING::Format` does.
    pub fn encode_into(
        &self,
        name: &str,
        list: &mut List,
        ctx: &Context,
    ) -> Result<(), EncodeError> {
        if self.style == LineEndingStyle::None {
            return Ok(());
        }

        let mut ending = List::named(name)?.with(Atom::symbol(self.style.keyword())?);

        if self.length > C::ZERO {
            ending.push(pair("length", &self.length, ctx)?);
        }

        if self.width > C::ZERO {
            ending.push(pair("width", &self.width, ctx)?);
        }

        if self.stroke.width > C::ZERO {
            ending.push(
                List::named("stroke")?.with(pair("width", &self.stroke.width, ctx)?).with(pair(
                    "type",
                    &self.stroke.style,
                    ctx,
                )?),
            );
        }

        list.push(ending);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::PcbCoord,
        kanga_kicad_sexpr::{Value, parse},
    };

    const CTX: Context = Context::new(0);

    fn round_trip<C: Coord>(src: &str) -> String {
        let value = parse(src).unwrap();
        let ending =
            LineEnding::<C>::decode(ListDecoder::new(&value, "end_shape").unwrap(), &CTX).unwrap();
        let mut list = List::named("x").unwrap();
        ending.encode_into("end_shape", &mut list, &CTX).unwrap();
        list.items.get(1).map(Value::to_string).unwrap_or_default()
    }

    #[test]
    fn round_trips() {
        let full = "(end_shape arrow (length 1.27) (width 0.635) (stroke (width 0.1) (type dash)))";
        assert_eq!(round_trip::<SchCoord>(full), full);
        assert_eq!(round_trip::<PcbCoord>(full), full);
        assert_eq!(round_trip::<PcbCoord>("(end_shape circle)"), "(end_shape circle)");

        // `none`, zero sizes, and a stroke's color are not written.
        assert_eq!(round_trip::<PcbCoord>("(end_shape none (length 1))"), "");
        assert_eq!(
            round_trip::<PcbCoord>(
                "(end_shape square (length 0) (stroke (width 0.2) (color 1 2 3 1)))"
            ),
            "(end_shape square (stroke (width 0.2) (type default)))"
        );
    }

    #[test]
    fn errors() {
        let bad = |src: &str| {
            let value = parse(src).unwrap();
            LineEnding::<PcbCoord>::decode(ListDecoder::new(&value, "start_shape").unwrap(), &CTX)
                .is_err()
        };
        assert!(bad("(start_shape)"));
        assert!(bad("(start_shape diamond)"));
        assert!(bad("(start_shape arrow (depth 1))"));
    }
}
