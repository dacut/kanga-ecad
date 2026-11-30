//! Pins.

use {
    crate::shape::point_list,
    kanga_kicad_common::{CustomProperties, Point, SchCoord, TextEffects},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder,
        ToSexpr, Value, pair,
    },
    std::collections::BTreeMap,
};

/// The leading integer of a number's text, as C's `strtol` (which KiCad's `parseInt` uses) reads
/// it: an optional sign and the digits after it, ignoring anything that follows (so `90.5` and
/// `90e1` are 90, and `9e1` is 9). Text with no leading digits is 0; overflow saturates.
fn leading_integer(text: &str) -> i64 {
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };

    let digits = rest
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| n.saturating_mul(10).saturating_add(i64::from(d - b'0')));

    if negative { -digits } else { digits }
}

/// Before this version, a pin name or number of `~` meant empty.
const TILDE_NOT_EMPTY_VERSION: u32 = 20250318;

macro_rules! keyword_enum {
    (
        $(#[$meta:meta])*
        $name:ident, $expected:literal {
            $($(#[$vmeta:meta])* $variant:ident = $keyword:literal),* $(,)?
        }
        $(aliases { $($alias:literal => $alias_variant:ident),* $(,)? })?
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $name {
            $($(#[$vmeta])* $variant),*
        }

        impl $name {
            /// All values.
            pub const ALL: &'static [Self] = &[$(Self::$variant),*];

            /// The keyword KiCad writes.
            pub const fn keyword(self) -> &'static str {
                match self {
                    $(Self::$variant => $keyword),*
                }
            }

            /// The value for `keyword`, including legacy aliases.
            pub fn from_keyword(keyword: &str) -> Option<Self> {
                match keyword {
                    $($keyword => Some(Self::$variant),)*
                    $($($alias => Some(Self::$alias_variant),)*)?
                    _ => None,
                }
            }
        }

        impl FromSexpr for $name {
            fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
                value
                    .as_symbol()
                    .and_then(Self::from_keyword)
                    .ok_or_else(|| DecodeError::expected($expected, value))
            }
        }

        impl ToSexpr for $name {
            fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
                Ok(Atom::symbol(self.keyword())?.into())
            }
        }
    };
}

keyword_enum! {
    /// A pin's electrical type, used by the electrical rules check.
    PinType, "a pin electrical type" {
        /// `input`.
        Input = "input",
        /// `output`.
        Output = "output",
        /// `bidirectional`.
        Bidirectional = "bidirectional",
        /// `tri_state`.
        TriState = "tri_state",
        /// `passive`.
        Passive = "passive",
        /// `free` (not internally connected).
        Free = "free",
        /// `unspecified`.
        Unspecified = "unspecified",
        /// `power_in`.
        PowerIn = "power_in",
        /// `power_out`.
        PowerOut = "power_out",
        /// `open_collector`.
        OpenCollector = "open_collector",
        /// `open_emitter`.
        OpenEmitter = "open_emitter",
        /// `no_connect` (also read as the legacy `unconnected`).
        NoConnect = "no_connect",
    }
    aliases { "unconnected" => NoConnect }
}

keyword_enum! {
    /// How a pin is drawn.
    PinShape, "a pin shape" {
        /// `line`.
        Line = "line",
        /// `inverted`.
        Inverted = "inverted",
        /// `clock`.
        Clock = "clock",
        /// `inverted_clock`.
        InvertedClock = "inverted_clock",
        /// `input_low`.
        InputLow = "input_low",
        /// `clock_low`.
        ClockLow = "clock_low",
        /// `output_low`.
        OutputLow = "output_low",
        /// `edge_clock_high` (a falling-edge clock).
        FallingEdgeClock = "edge_clock_high",
        /// `non_logic`.
        NonLogic = "non_logic",
    }
}

keyword_enum! {
    /// How the numbers of a pin with stacked numbers (such as `[1-4]`) are shown.
    PinNumberDisplay, "all, first, first_and_icon, first_and_count or icon_only" {
        /// Every number (the default; not written). `all`.
        All = "all",
        /// Only the first number. `first`.
        First = "first",
        /// The first number and a stack icon. `first_and_icon`.
        FirstAndIcon = "first_and_icon",
        /// The first number and a count. `first_and_count`.
        FirstAndCount = "first_and_count",
        /// Only a stack icon. `icon_only`.
        IconOnly = "icon_only",
    }
}

/// The direction a pin points, from its connection point toward the symbol body.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PinOrientation {
    /// Toward +X (written as 0°).
    #[default]
    Right,

    /// Toward +Y in file coordinates (90°).
    Up,

    /// Toward -X (180°).
    Left,

    /// Toward -Y in file coordinates (270°).
    Down,
}

impl PinOrientation {
    /// The angle KiCad writes.
    pub const fn degrees(self) -> i32 {
        match self {
            Self::Right => 0,
            Self::Up => 90,
            Self::Left => 180,
            Self::Down => 270,
        }
    }
}

/// An alternate function a pin can be switched to in a schematic.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PinAlternate {
    /// The electrical type in this function.
    pub electrical_type: PinType,

    /// The drawn shape in this function.
    pub shape: PinShape,
}

/// A connection point of a symbol:
///
/// ```text
/// (pin passive line (at 0 3.81 270) (length 1.27)
///     (name "~" (effects (font (size 1.27 1.27))))
///     (number "1" (effects (font (size 1.27 1.27)))))
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// The electrical type.
    pub electrical_type: PinType,

    /// How the pin is drawn.
    pub shape: PinShape,

    /// The connection point.
    pub position: Point,

    /// The direction from the connection point toward the body.
    pub orientation: PinOrientation,

    /// The pin's length.
    pub length: SchCoord,

    /// Whether the pin is hidden.
    pub hidden: bool,

    /// The pin's name.
    pub name: String,

    /// The height of the name text. (Only the size of a pin's text is stored.)
    pub name_size: SchCoord,

    /// The pin's number (pad name), possibly stacked, as in `[1-4]`.
    pub number: String,

    /// The height of the number text.
    pub number_size: SchCoord,

    /// How stacked numbers are shown.
    pub number_display: PinNumberDisplay,

    /// Whether the stack icon is drawn by the name rather than the number.
    pub stack_icon_on_name: bool,

    /// Alternate functions, by name.
    pub alternates: BTreeMap<String, PinAlternate>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Pin {
    /// KiCad's default pin length, 100 mils.
    pub const DEFAULT_LENGTH: SchCoord = SchCoord::from_mils(100);

    /// KiCad's default pin name and number size, 50 mils.
    pub const DEFAULT_TEXT_SIZE: SchCoord = SchCoord::from_mils(50);

    /// Creates a pin with KiCad's defaults: unspecified, a plain line, pointing right, 100 mils
    /// long.
    pub fn new(name: impl Into<String>, number: impl Into<String>) -> Self {
        Self {
            electrical_type: PinType::Unspecified,
            shape: PinShape::Line,
            position: Point::ORIGIN,
            orientation: PinOrientation::Right,
            length: Self::DEFAULT_LENGTH,
            hidden: false,
            name: name.into(),
            name_size: Self::DEFAULT_TEXT_SIZE,
            number: number.into(),
            number_size: Self::DEFAULT_TEXT_SIZE,
            number_display: PinNumberDisplay::All,
            stack_icon_on_name: false,
            alternates: BTreeMap::new(),
            custom_properties: CustomProperties::default(),
        }
    }
}

/// Reads `(name "x" (effects ...))` or `(number "x" (effects ...))`: the text and its height.
fn decode_label(
    mut d: ListDecoder<'_>,
    ctx: &Context,
    default_size: SchCoord,
) -> Result<(String, SchCoord), DecodeError> {
    let mut text: String = d.next(ctx)?;

    if ctx.is_before(TILDE_NOT_EMPTY_VERSION) && text == "~" {
        text.clear();
    }

    let mut size = default_size;

    if let Some(effects) = d.next_value() {
        // KiCad reads pin text without clamping its size.
        let (effects, _) = TextEffects::decode_unclamped(effects, ctx)?;
        size = effects.font.size.height;
    }

    d.finish()?;
    Ok((text, size))
}

fn encode_label(
    name: &str,
    text: &str,
    size: SchCoord,
    ctx: &Context,
) -> Result<List, EncodeError> {
    let font_size = List::named("size")?.with(size.to_sexpr(ctx)?).with(size.to_sexpr(ctx)?);
    let effects = List::named("effects")?.with(List::named("font")?.with(font_size));
    Ok(List::named(name)?.with(text.to_sexpr(ctx)?).with(effects))
}

/// Reads `(pin ...)` as KiCad's `parseSymbolPin` does.
impl FromSexpr for Pin {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "pin")?;
        let mut pin = Self::new("", "");
        pin.electrical_type = d.next(ctx)?;
        pin.shape = d.next(ctx)?;

        for entry in d.entries() {
            let mut child = match entry? {
                // A bare `hide` predates version 20241004.
                Entry::Flag(flag) if flag.name() == "hide" => {
                    pin.hidden = true;
                    continue;
                }
                Entry::List(child) => child,
                flag => return Err(flag.unexpected()),
            };

            match child.head() {
                "at" => {
                    pin.position = Point::decode_from(&mut child, ctx)?;
                    let angle_value = child.peek().unwrap_or(child.value());
                    let angle = child
                        .next_value()
                        .and_then(Value::as_atom)
                        .filter(|atom| atom.kind() == AtomKind::Number)
                        .ok_or_else(|| DecodeError::expected("a pin orientation", angle_value))?;

                    pin.orientation = match leading_integer(angle.text()) {
                        0 => PinOrientation::Right,
                        90 => PinOrientation::Up,
                        180 => PinOrientation::Left,
                        270 => PinOrientation::Down,
                        _ => return Err(DecodeError::expected("0, 90, 180, or 270", angle_value)),
                    };

                    child.finish()?;
                }

                "length" => pin.length = child.single(ctx)?,
                "hide" => pin.hidden = child.single(ctx)?,
                "number_display" => pin.number_display = child.single(ctx)?,
                "stack_icon_on_name" => pin.stack_icon_on_name = child.single(ctx)?,
                "name" => (pin.name, pin.name_size) = decode_label(child, ctx, pin.name_size)?,
                "number" => {
                    (pin.number, pin.number_size) = decode_label(child, ctx, pin.number_size)?
                }

                "alternate" => {
                    let name = child.next(ctx)?;
                    let electrical_type = child.next(ctx)?;
                    let shape = child.next(ctx)?;
                    child.finish()?;
                    pin.alternates.insert(name, PinAlternate { electrical_type, shape });
                }

                "custom_property" => pin.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(pin)
    }
}

/// Writes `(pin ...)` as KiCad's `savePin` does.
impl ToSexpr for Pin {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut at = point_list("at", &self.position, ctx)?;
        at.push(Atom::from(self.orientation.degrees()));

        let mut list = List::named("pin")?
            .with(self.electrical_type.to_sexpr(ctx)?)
            .with(self.shape.to_sexpr(ctx)?)
            .with(at)
            .with(pair("length", &self.length, ctx)?);

        if self.hidden {
            list.push(pair("hide", &true, ctx)?);
        }

        list.push(encode_label("name", &self.name, self.name_size, ctx)?);
        list.push(encode_label("number", &self.number, self.number_size, ctx)?);

        if self.number_display != PinNumberDisplay::All {
            list.push(pair("number_display", &self.number_display, ctx)?);
        }

        if self.stack_icon_on_name {
            list.push(pair("stack_icon_on_name", &true, ctx)?);
        }

        // KiCad drops alternates with no name.
        for (name, alternate) in self.alternates.iter().filter(|(name, _)| !name.is_empty()) {
            list.push(
                List::named("alternate")?
                    .with(name.to_sexpr(ctx)?)
                    .with(alternate.electrical_type.to_sexpr(ctx)?)
                    .with(alternate.shape.to_sexpr(ctx)?),
            );
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str, ctx: &Context) -> Result<Pin, DecodeError> {
        Pin::from_sexpr(&parse(src).unwrap(), ctx)
    }

    #[test]
    fn orientation_read_as_strtol_reads_it() {
        let orientation = |angle: &str| {
            let src = format!("(pin input line (at 0 0 {angle}) (length 2.54))");
            decode(&src, &CTX).map(|pin| pin.orientation)
        };

        assert_eq!(orientation("90"), Ok(PinOrientation::Up));
        assert_eq!(orientation("90.7"), Ok(PinOrientation::Up));
        assert_eq!(orientation("90e1"), Ok(PinOrientation::Up));
        assert_eq!(orientation("+180"), Ok(PinOrientation::Left));
        assert_eq!(orientation(".5"), Ok(PinOrientation::Right));
        assert!(orientation("9e1").is_err());
        assert!(orientation("-90").is_err());
        assert!(orientation("99999999999999999999999").is_err());
        assert!(orientation("\"90\"").is_err());
        assert_eq!(leading_integer("-12x"), -12);
    }

    #[test]
    fn round_trip() {
        let src = "(pin bidirectional inverted_clock (at -7.62 2.54 0) (length 2.54) (hide yes) \
                   (name \"SDA\" (effects (font (size 1.016 1.016)))) (number \"[1-4]\" (effects \
                   (font (size 1.27 1.27)))) (number_display first_and_icon) (stack_icon_on_name \
                   yes) (alternate \"GPIO\" bidirectional line) (alternate \"TX\" output clock) \
                   (custom_property \"k\" \"v\"))";
        let pin = decode(src, &CTX).unwrap();
        assert_eq!(pin.electrical_type, PinType::Bidirectional);
        assert_eq!(pin.name_size, SchCoord(10_160));
        assert_eq!(pin.alternates.len(), 2);
        assert_eq!(pin.to_sexpr(&CTX).unwrap(), parse(src).unwrap());
    }

    #[test]
    fn legacy_forms() {
        let old = Context::new(20231120);
        let pin = decode(
            "(pin unconnected line (at 0 0 90.0) hide (name \"~\") (number \"~\" (effects (font \
             (size 0 0)))))",
            &old,
        )
        .unwrap();
        assert_eq!(pin.electrical_type, PinType::NoConnect);
        assert_eq!(pin.orientation, PinOrientation::Up);
        assert!(pin.hidden);
        assert_eq!((pin.name.as_str(), pin.number.as_str()), ("", ""));
        assert_eq!(pin.name_size, Pin::DEFAULT_TEXT_SIZE);
        assert_eq!(pin.number_size, SchCoord::ZERO);
        assert_eq!(pin.length, Pin::DEFAULT_LENGTH);
    }

    #[test]
    fn errors() {
        assert!(decode("(pin passive line (at 0 0 45))", &CTX).is_err());
        assert!(decode("(pin passive wavy)", &CTX).is_err());
        assert!(decode("(pin passive line visible)", &CTX).is_err());
        assert!(decode("(pin passive line (name \"a\" (font)))", &CTX).is_err());
        assert!(decode("(pin passive line (alternate \"x\" input))", &CTX).is_err());
    }
}
