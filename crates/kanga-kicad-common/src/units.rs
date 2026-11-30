//! Lengths and points.

use {
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
        number::{SCHEMATIC_UNITS_LIMIT, format_internal_units, to_internal_units},
    },
    std::ops::{Add, Neg, Sub},
};

/// A length or coordinate in schematic internal units of 100 nm, as KiCad stores schematic and
/// symbol-library geometry.
///
/// Files write these in millimeters. Reading converts as KiCad does (clamping to about ±152 m and
/// rounding half away from zero), and writing produces KiCad's text, so values round-trip
/// exactly.
///
/// Arithmetic saturates rather than overflowing. Products and squared distances can exceed
/// `i32`; widen with [`to_i64`](Self::to_i64) for those, as KiCad does.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SchCoord(pub i32);

impl SchCoord {
    /// Internal units per millimeter.
    pub const IU_PER_MM: f64 = 1e4;

    /// Internal units per mil (thousandth of an inch).
    pub const IU_PER_MIL: i32 = 254;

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

    /// Converts millimeters as KiCad's schematic parser does.
    pub fn from_mm(mm: f64) -> Self {
        Self(to_internal_units(mm, Self::IU_PER_MM, SCHEMATIC_UNITS_LIMIT))
    }

    /// Converts mils, saturating at the limits of `i32`.
    pub const fn from_mils(mils: i32) -> Self {
        Self(mils.saturating_mul(Self::IU_PER_MIL))
    }

    /// The length in millimeters.
    pub fn to_mm(self) -> f64 {
        f64::from(self.0) / Self::IU_PER_MM
    }
}

impl Add for SchCoord {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }
}

impl Sub for SchCoord {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }
}

impl Neg for SchCoord {
    type Output = Self;

    fn neg(self) -> Self {
        Self(self.0.saturating_neg())
    }
}

/// Reads a number of millimeters.
impl FromSexpr for SchCoord {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        f64::from_sexpr(value, ctx).map(Self::from_mm)
    }
}

/// Writes millimeters as KiCad's `FormatInternalUnits` does.
impl ToSexpr for SchCoord {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        let text = format_internal_units(self.0, Self::IU_PER_MM)?;
        Ok(kanga_kicad_sexpr::Atom::number(text)?.into())
    }
}

/// A position in schematic internal units.
///
/// In files, points are two positional numbers inside another list, as in `(at 1.27 2.54 90)` or
/// `(xy 1.27 2.54)`. Coordinates are kept as written in the file; in symbol libraries the Y axis
/// points up, and KiCad negates it when loading.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Point {
    /// The X coordinate.
    pub x: SchCoord,

    /// The Y coordinate.
    pub y: SchCoord,
}

impl Point {
    /// The origin.
    pub const ORIGIN: Self = Self { x: SchCoord::ZERO, y: SchCoord::ZERO };

    /// Creates a point.
    pub const fn new(x: SchCoord, y: SchCoord) -> Self {
        Self { x, y }
    }

    /// Creates a point from millimeters.
    pub fn from_mm(x: f64, y: f64) -> Self {
        Self { x: SchCoord::from_mm(x), y: SchCoord::from_mm(y) }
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
    fn sexpr() {
        let value = parse("1.2701").unwrap();
        let coord = SchCoord::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(coord, SchCoord(12_701));
        assert_eq!(coord.to_sexpr(&CTX).unwrap(), value);
        assert_eq!(SchCoord(-1).to_sexpr(&CTX).unwrap().to_string(), "-0.0001");
        assert!(SchCoord::from_sexpr(&parse("\"1\"").unwrap(), &CTX).is_err());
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
    }
}
