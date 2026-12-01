//! Lengths and points.

use {
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
        number::{
            BOARD_UNITS_LIMIT, SCHEMATIC_UNITS_LIMIT, format_internal_units, to_internal_units,
        },
    },
    std::{
        fmt::Debug,
        hash::Hash,
        ops::{Add, Neg, Sub},
    },
};

/// A length or coordinate stored as an integer count of a file format's internal units.
///
/// KiCad keeps schematic and symbol-library geometry in units of 100 nm ([`SchCoord`]) and board
/// and footprint geometry in units of 1 nm ([`PcbCoord`]). Both are written in files as
/// millimeters. Types shared by the formats, such as [`Point`] and
/// [`TextEffects`](crate::TextEffects), are generic over the length type and default to
/// [`SchCoord`].
///
/// Reading converts as KiCad does (clamping to the format's limit and rounding half away from
/// zero), and writing produces KiCad's text, so values round-trip exactly. Arithmetic saturates
/// rather than overflowing.
pub trait Coord:
    Copy
    + Debug
    + Default
    + Eq
    + Hash
    + Ord
    + Send
    + Sync
    + Add<Output = Self>
    + Sub<Output = Self>
    + Neg<Output = Self>
    + FromSexpr
    + ToSexpr
    + 'static
{
    /// Internal units per millimeter.
    const IU_PER_MM: f64;

    /// Internal units per mil (thousandth of an inch).
    const IU_PER_MIL: i32;

    /// The magnitude, in internal units, that lengths are clamped to when read.
    const READ_LIMIT: f64;

    /// The text size KiCad assumes when a file leaves it out: 50 mils in schematics, 60 mils on
    /// boards.
    const DEFAULT_TEXT_SIZE: Self;

    /// Zero.
    const ZERO: Self;

    /// Wraps a count of internal units.
    fn from_iu(iu: i32) -> Self;

    /// The length in internal units.
    fn iu(self) -> i32;

    /// The length in internal units, widened for arithmetic that could overflow `i32`.
    fn to_i64(self) -> i64 {
        i64::from(self.iu())
    }

    /// Converts millimeters as KiCad's parser for the format does.
    fn from_mm(mm: f64) -> Self {
        Self::from_iu(to_internal_units(mm, Self::IU_PER_MM, Self::READ_LIMIT))
    }

    /// Converts mils, saturating at the limits of `i32`.
    fn from_mils(mils: i32) -> Self {
        Self::from_iu(mils.saturating_mul(Self::IU_PER_MIL))
    }

    /// The length in millimeters.
    fn to_mm(self) -> f64 {
        f64::from(self.iu()) / Self::IU_PER_MM
    }
}

/// Defines a length type and its [`Coord`] implementation.
macro_rules! coord_type {
    (
        $(#[$meta:meta])*
        $name:ident, iu_per_mm: $per_mm:expr, iu_per_mil: $per_mil:expr, limit: $limit:expr,
        default_text_mils: $text:expr
    ) => {
        $(#[$meta])*
        ///
        /// Arithmetic saturates rather than overflowing. Products and squared distances can exceed
        /// `i32`; widen with [`to_i64`](Self::to_i64) for those, as KiCad does.
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(pub i32);

        impl $name {
            /// Internal units per millimeter.
            pub const IU_PER_MM: f64 = $per_mm;

            /// Internal units per mil (thousandth of an inch).
            pub const IU_PER_MIL: i32 = $per_mil;

            /// Zero.
            pub const ZERO: Self = Self(0);

            /// The length in internal units.
            pub const fn iu(self) -> i32 {
                self.0
            }

            /// The length in internal units, widened for arithmetic that could overflow `i32`.
            pub const fn to_i64(self) -> i64 {
                self.0 as i64
            }

            /// Converts millimeters as KiCad's parser for the format does.
            pub fn from_mm(mm: f64) -> Self {
                <Self as Coord>::from_mm(mm)
            }

            /// Converts mils, saturating at the limits of `i32`.
            pub const fn from_mils(mils: i32) -> Self {
                Self(mils.saturating_mul(Self::IU_PER_MIL))
            }

            /// The length in millimeters.
            pub fn to_mm(self) -> f64 {
                <Self as Coord>::to_mm(self)
            }
        }

        impl Coord for $name {
            const IU_PER_MM: f64 = $per_mm;
            const IU_PER_MIL: i32 = $per_mil;
            const READ_LIMIT: f64 = $limit;
            const DEFAULT_TEXT_SIZE: Self = Self::from_mils($text);
            const ZERO: Self = Self(0);

            fn from_iu(iu: i32) -> Self {
                Self(iu)
            }

            fn iu(self) -> i32 {
                self.0
            }
        }

        impl Add for $name {
            type Output = Self;

            fn add(self, rhs: Self) -> Self {
                Self(self.0.saturating_add(rhs.0))
            }
        }

        impl Sub for $name {
            type Output = Self;

            fn sub(self, rhs: Self) -> Self {
                Self(self.0.saturating_sub(rhs.0))
            }
        }

        impl Neg for $name {
            type Output = Self;

            fn neg(self) -> Self {
                Self(self.0.saturating_neg())
            }
        }

        /// Reads a number of millimeters.
        impl FromSexpr for $name {
            fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
                f64::from_sexpr(value, ctx).map(<Self as Coord>::from_mm)
            }
        }

        /// Writes millimeters as KiCad's `FormatInternalUnits` does.
        impl ToSexpr for $name {
            fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
                let text = format_internal_units(self.0, Self::IU_PER_MM)?;
                Ok(kanga_kicad_sexpr::Atom::number(text)?.into())
            }
        }
    };
}

coord_type! {
    /// A length or coordinate in schematic internal units of 100 nm, as KiCad stores schematic
    /// and symbol-library geometry.
    ///
    /// Files write these in millimeters. Reading clamps to about ±152 m, as KiCad's schematic
    /// parser does.
    SchCoord, iu_per_mm: 1e4, iu_per_mil: 254, limit: SCHEMATIC_UNITS_LIMIT,
    default_text_mils: 50
}

coord_type! {
    /// A length or coordinate in board internal units of 1 nm, as KiCad stores board and
    /// footprint geometry.
    ///
    /// Files write these in millimeters. Reading clamps to about ±2.1 m, as KiCad's board parser
    /// does.
    PcbCoord, iu_per_mm: 1e6, iu_per_mil: 25_400, limit: BOARD_UNITS_LIMIT,
    default_text_mils: 60
}

/// A position, in schematic units ([`SchCoord`]) unless another length type is given.
///
/// In files, points are two positional numbers inside another list, as in `(at 1.27 2.54 90)` or
/// `(xy 1.27 2.54)`. Coordinates are kept as written in the file; in symbol libraries the Y axis
/// points up, and KiCad negates it when loading.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Point<C = SchCoord> {
    /// The X coordinate.
    pub x: C,

    /// The Y coordinate.
    pub y: C,
}

impl<C: Coord> Point<C> {
    /// The origin.
    pub const ORIGIN: Self = Self { x: C::ZERO, y: C::ZERO };

    /// Creates a point.
    pub const fn new(x: C, y: C) -> Self {
        Self { x, y }
    }

    /// Creates a point from millimeters.
    pub fn from_mm(x: f64, y: f64) -> Self {
        Self { x: C::from_mm(x), y: C::from_mm(y) }
    }

    /// Reads the next two positional values of `d` as a point.
    pub fn decode_from(d: &mut ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        Ok(Self { x: d.next(ctx)?, y: d.next(ctx)? })
    }

    /// Appends the point to `list` as two positional values.
    pub fn encode_into(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        list.push(self.x.to_sexpr(ctx)?);
        list.push(self.y.to_sexpr(ctx)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    #[test]
    fn conversions() {
        assert_eq!(SchCoord::from_mm(1.27), SchCoord(12_700));
        assert_eq!(SchCoord::from_mm(-0.00005), SchCoord(-1));
        assert_eq!(SchCoord::from_mils(50), SchCoord(12_700));
        assert_eq!(SchCoord::from_mm(1e300), SchCoord(1_518_485_687));
        assert_eq!(SchCoord(25_400).to_mm(), 2.54);
        assert_eq!(SchCoord(i32::MAX) + SchCoord(1), SchCoord(i32::MAX));
        assert_eq!(-SchCoord(i32::MIN), SchCoord(i32::MAX));
    }

    #[test]
    fn board_conversions() {
        assert_eq!(PcbCoord::from_mm(1.27), PcbCoord(1_270_000));
        assert_eq!(PcbCoord::from_mm(-0.0000005), PcbCoord(-1));
        assert_eq!(PcbCoord::from_mils(60), PcbCoord(1_524_000));
        assert_eq!(PcbCoord::from_mm(1e300), PcbCoord(i32::MAX - 10));
        assert_eq!(PcbCoord::from_mm(-1e300), PcbCoord(-(i32::MAX - 10)));
        assert_eq!(PcbCoord(2_540_000).to_mm(), 2.54);
        assert_eq!(PcbCoord(i32::MIN) - PcbCoord(1), PcbCoord(i32::MIN));
        assert_eq!(<PcbCoord as Coord>::DEFAULT_TEXT_SIZE, PcbCoord(1_524_000));
        assert_eq!(<SchCoord as Coord>::DEFAULT_TEXT_SIZE, SchCoord(12_700));
    }

    #[test]
    fn sexpr() {
        let value = parse("1.2701").unwrap();
        let coord = SchCoord::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(coord, SchCoord(12_701));
        assert_eq!(coord.to_sexpr(&CTX).unwrap(), value);
        assert_eq!(SchCoord(-1).to_sexpr(&CTX).unwrap().to_string(), "-0.0001");
        assert!(SchCoord::from_sexpr(&parse("\"1\"").unwrap(), &CTX).is_err());

        // Board lengths keep six decimal places.
        let value = parse("0.000001").unwrap();
        assert_eq!(PcbCoord::from_sexpr(&value, &CTX).unwrap(), PcbCoord(1));
        assert_eq!(PcbCoord(1).to_sexpr(&CTX).unwrap(), value);
        assert_eq!(PcbCoord(-1_234_567).to_sexpr(&CTX).unwrap().to_string(), "-1.234567");
    }

    #[test]
    fn points() {
        let value = parse("(xy 1.27 -2.54)").unwrap();
        let mut d = ListDecoder::new(&value, "xy").unwrap();
        let point = Point::decode_from(&mut d, &CTX).unwrap();
        assert_eq!(point, Point::new(SchCoord(12_700), SchCoord(-25_400)));

        let mut list = List::named("xy").unwrap();
        point.encode_into(&mut list, &CTX).unwrap();
        assert_eq!(Value::from(list), value);

        let mut d = ListDecoder::new(&value, "xy").unwrap();
        let board: Point<PcbCoord> = Point::decode_from(&mut d, &CTX).unwrap();
        assert_eq!(board, Point::from_mm(1.27, -2.54));
        assert_eq!(board.y, PcbCoord(-2_540_000));
    }
}
