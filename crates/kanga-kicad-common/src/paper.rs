//! Paper (page) sizes.

use {
    crate::util::symbol,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FileFormat, FromSexpr, List, ListDecoder, ToSexpr,
        Value, shorten,
    },
};

/// Custom page dimensions are clamped to this range when read, in millimeters
/// (`MIN_PAGE_SIZE_MM`, and `MAX_PAGE_SIZE_EESCHEMA_MM` or, for boards and footprints,
/// `MAX_PAGE_SIZE_PCBNEW_MM`).
const MIN_PAGE_SIZE_MM: f64 = 25.4;
const MAX_PAGE_SIZE_MM: f64 = 120_000.0 * 0.0254;
const MAX_BOARD_PAGE_SIZE_MM: f64 = 48_000.0 * 0.0254;

const MILS_PER_MM: f64 = 1000.0 / 25.4;

/// A standard paper size.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PaperSize {
    /// ISO A5.
    A5,

    /// ISO A4.
    #[default]
    A4,

    /// ISO A3.
    A3,

    /// ISO A2.
    A2,

    /// ISO A1.
    A1,

    /// ISO A0.
    A0,

    /// ANSI A.
    A,

    /// ANSI B.
    B,

    /// ANSI C.
    C,

    /// ANSI D.
    D,

    /// ANSI E.
    E,

    /// KiCad's Gerber page (32 × 32 inches).
    Gerber,

    /// US Letter.
    UsLetter,

    /// US Legal.
    UsLegal,

    /// US Ledger.
    UsLedger,
}

impl PaperSize {
    /// All standard sizes.
    pub const ALL: [Self; 15] = [
        Self::A5,
        Self::A4,
        Self::A3,
        Self::A2,
        Self::A1,
        Self::A0,
        Self::A,
        Self::B,
        Self::C,
        Self::D,
        Self::E,
        Self::Gerber,
        Self::UsLetter,
        Self::UsLegal,
        Self::UsLedger,
    ];

    /// The name KiCad writes.
    pub const fn name(self) -> &'static str {
        match self {
            Self::A5 => "A5",
            Self::A4 => "A4",
            Self::A3 => "A3",
            Self::A2 => "A2",
            Self::A1 => "A1",
            Self::A0 => "A0",
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::Gerber => "GERBER",
            Self::UsLetter => "USLetter",
            Self::UsLegal => "USLegal",
            Self::UsLedger => "USLedger",
        }
    }

    /// The width and height in millimeters, in landscape.
    pub const fn size_mm(self) -> [f64; 2] {
        const INCH: f64 = 25.4;
        match self {
            Self::A5 => [210.0, 148.0],
            Self::A4 => [297.0, 210.0],
            Self::A3 => [420.0, 297.0],
            Self::A2 => [594.0, 420.0],
            Self::A1 => [841.0, 594.0],
            Self::A0 => [1189.0, 841.0],
            Self::A | Self::UsLetter => [11.0 * INCH, 8.5 * INCH],
            Self::B | Self::UsLedger => [17.0 * INCH, 11.0 * INCH],
            Self::C => [22.0 * INCH, 17.0 * INCH],
            Self::D => [34.0 * INCH, 22.0 * INCH],
            Self::E => [44.0 * INCH, 34.0 * INCH],
            Self::Gerber => [32.0 * INCH, 32.0 * INCH],
            Self::UsLegal => [14.0 * INCH, 8.5 * INCH],
        }
    }

    /// The size with `name`, ignoring ASCII case, as KiCad does.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.name().eq_ignore_ascii_case(name))
    }
}

/// The page a schematic is drawn on: `(paper "A4")`, `(paper "USLetter" portrait)`, or
/// `(paper "User" 431.8 279.4)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paper {
    /// A standard size, in landscape unless `portrait`.
    Standard {
        /// The size.
        size: PaperSize,

        /// Whether the page is in portrait orientation.
        portrait: bool,
    },

    /// A custom size. KiCad stores these in mils and writes them in millimeters.
    User {
        /// The width in mils.
        width_mils: f64,

        /// The height in mils.
        height_mils: f64,
    },
}

impl Default for Paper {
    fn default() -> Self {
        Self::Standard { size: PaperSize::A4, portrait: false }
    }
}

impl Paper {
    /// A custom size from millimeters.
    pub fn user_mm(width: f64, height: f64) -> Self {
        Self::User { width_mils: width * MILS_PER_MM, height_mils: height * MILS_PER_MM }
    }

    /// The width and height in millimeters.
    pub fn size_mm(self) -> [f64; 2] {
        match self {
            Self::Standard { size, portrait } => {
                let [width, height] = size.size_mm();
                if portrait { [height, width] } else { [width, height] }
            }
            Self::User { width_mils, height_mils } => {
                [width_mils, height_mils].map(|mils| mils / MILS_PER_MM)
            }
        }
    }
}

/// Reads `(paper ...)` as KiCad's `parsePAGE_INFO` does: names are case-insensitive, and custom
/// dimensions are clamped to 25.4–3048 mm, or 25.4–1219.2 mm in boards and footprints.
impl FromSexpr for Paper {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "paper")?;
        let name_value = d.peek().unwrap_or(value);
        let name: String = d.next(ctx)?;

        let mut paper = if name.eq_ignore_ascii_case("User") {
            let max = match ctx.format {
                FileFormat::Board | FileFormat::Footprint => MAX_BOARD_PAGE_SIZE_MM,
                _ => MAX_PAGE_SIZE_MM,
            };
            let clamp = |mm: f64| mm.clamp(MIN_PAGE_SIZE_MM, max);

            let width = clamp(d.next(ctx)?);
            let height = clamp(d.next(ctx)?);
            Self::user_mm(width, height)
        } else {
            let size = PaperSize::from_name(&name).ok_or_else(|| {
                DecodeError::invalid(format!("invalid page type `{}`", shorten(&name)), name_value)
            })?;
            Self::Standard { size, portrait: false }
        };

        if d.next_flag("portrait") {
            match &mut paper {
                Self::Standard { portrait, .. } => *portrait = true,

                // KiCad swaps a custom page's sides to make it portrait if it is not already.
                Self::User { width_mils, height_mils } => {
                    if height_mils <= width_mils {
                        std::mem::swap(width_mils, height_mils);
                    }
                }
            }
        }

        d.finish()?;
        Ok(paper)
    }
}

/// Writes `(paper ...)` as KiCad's `PAGE_INFO::Format` does.
impl ToSexpr for Paper {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("paper")?;

        match *self {
            Self::Standard { size, portrait } => {
                list.push(Atom::string(size.name()));

                if portrait {
                    list.push(symbol("portrait")?);
                }
            }

            Self::User { width_mils, height_mils } => {
                list.push(Atom::string("User"));
                list.push((width_mils * 25.4 / 1000.0).to_sexpr(ctx)?);
                list.push((height_mils * 25.4 / 1000.0).to_sexpr(ctx)?);
            }
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<Paper, DecodeError> {
        Paper::from_sexpr(&parse(src).unwrap(), &CTX)
    }

    fn encode(paper: Paper) -> String {
        paper.to_sexpr(&CTX).unwrap().to_string()
    }

    #[test]
    fn round_trip() {
        for src in
            ["(paper \"A4\")", "(paper \"USLetter\" portrait)", "(paper \"User\" 431.8 279.4)"]
        {
            assert_eq!(encode(decode(src).unwrap()), src);
        }
    }

    #[test]
    fn lenient_names_and_clamping() {
        assert_eq!(
            decode("(paper a3)").unwrap(),
            Paper::Standard { size: PaperSize::A3, portrait: false }
        );
        assert_eq!(encode(decode("(paper \"gerber\")").unwrap()), "(paper \"GERBER\")");
        assert_eq!(
            encode(decode("(paper \"User\" 1 99999)").unwrap()),
            "(paper \"User\" 25.4 3048)"
        );

        let board = Context::for_format(FileFormat::Board, 0);
        let paper = Paper::from_sexpr(&parse("(paper \"User\" 1 99999)").unwrap(), &board);
        assert_eq!(encode(paper.unwrap()), "(paper \"User\" 25.4 1219.2)");
    }

    #[test]
    fn custom_portrait_swaps_sides() {
        assert_eq!(
            encode(decode("(paper \"User\" 300 200 portrait)").unwrap()),
            "(paper \"User\" 200 300)"
        );
        assert_eq!(
            encode(decode("(paper \"User\" 200 300 portrait)").unwrap()),
            "(paper \"User\" 200 300)"
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(decode("(paper \"A4\")").unwrap().size_mm(), [297.0, 210.0]);
        assert_eq!(decode("(paper \"A4\" portrait)").unwrap().size_mm(), [210.0, 297.0]);
        let [width, height] = decode("(paper \"User\" 431.8 279.4)").unwrap().size_mm();
        assert!((width - 431.8).abs() < 1e-9 && (height - 279.4).abs() < 1e-9);
        for size in PaperSize::ALL {
            let [width, height] = size.size_mm();
            assert!(width >= height, "{size:?}");
        }
    }

    #[test]
    fn errors() {
        assert!(decode("(paper \"A7\")").is_err());
        assert!(decode("(paper \"User\" 100)").is_err());
        assert!(decode("(paper \"A4\" landscape)").is_err());
    }
}
