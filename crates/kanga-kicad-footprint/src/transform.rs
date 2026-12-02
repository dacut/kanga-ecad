//! Angle normalization and the footprint transform, as KiCad computes them.

use {
    kanga_kicad_common::{Angle, PcbCoord, PcbPoint},
    kanga_kicad_sexpr::number::format_general,
};

/// Brings an angle in degrees within two periods of zero, as KiCad's `foldToTwoPeriods` does;
/// angles that are not finite become zero.
fn fold(degrees: f64, period: f64) -> f64 {
    if !degrees.is_finite() {
        0.0
    } else if degrees.abs() < 2.0 * period {
        degrees
    } else {
        degrees % period + period.copysign(degrees)
    }
}

/// The degrees in `[0, 360)`, as KiCad's `EDA_ANGLE::Normalize` gives them.
fn to_360(degrees: f64) -> f64 {
    let mut degrees = fold(degrees, 360.0);

    while degrees < 0.0 {
        degrees += 360.0;
    }

    while degrees >= 360.0 {
        degrees -= 360.0;
    }

    degrees
}

/// The degrees in `(-180, 180]`, as KiCad's `EDA_ANGLE::Normalize180` gives them.
fn to_180(degrees: f64) -> f64 {
    let mut degrees = fold(degrees, 360.0);

    while degrees <= -180.0 {
        degrees += 360.0;
    }

    while degrees > 180.0 {
        degrees -= 360.0;
    }

    degrees
}

/// The degrees as an angle is written, with ten significant digits.
fn as_written(degrees: f64) -> f64 {
    format_general(degrees, 10).ok().and_then(|text| text.parse().ok()).unwrap_or(degrees)
}

/// The angle in `[0, 360)`, as KiCad's `EDA_ANGLE::Normalize` gives it, as it is written.
///
/// Normalizing can leave digits that are not written (`-359.9` becomes
/// `0.10000000000002274`), so the result is rounded as it is written, and normalized again in
/// case that rounding reached 360°. What is written then reads back the same.
pub(crate) fn normalize_360(angle: Angle) -> Angle {
    Angle(to_360(as_written(to_360(angle.0))))
}

/// The angle in `(-180, 180]`, as KiCad's `EDA_ANGLE::Normalize180` gives it, as it is written;
/// see [`normalize_360`].
pub(crate) fn normalize_180(angle: Angle) -> Angle {
    Angle(to_180(as_written(to_180(angle.0))))
}

/// Rotates a point about the origin as KiCad's `RotatePoint` does for floating-point values,
/// exactly for multiples of 90°.
fn rotate(x: f64, y: f64, angle: Angle) -> (f64, f64) {
    let degrees = to_360(angle.0);

    if degrees == 0.0 {
        (x, y)
    } else if degrees == 90.0 {
        (y, -x)
    } else if degrees == 180.0 {
        (-x, -y)
    } else if degrees == 270.0 {
        (-y, x)
    } else {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (y * sin + x * cos, y * cos - x * sin)
    }
}

/// Rounds as KiCad's `KiROUND` does: half away from zero, limited to the range of board units.
fn round(value: f64) -> PcbCoord {
    // `as` saturates at the limits of `i32`.
    PcbCoord(value.round() as i32)
}

/// A footprint's placement on the board: KiCad's `TRANSFORM_TRS`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub(crate) position: PcbPoint,
    pub(crate) orientation: Angle,
    pub(crate) scale: [f64; 2],
}

impl Placement {
    /// Converts a point on the board to the footprint's own frame, as `InverseApply` does.
    pub(crate) fn to_footprint(self, point: PcbPoint) -> PcbPoint {
        let x = f64::from(point.x.iu()) - f64::from(self.position.x.iu());
        let y = f64::from(point.y.iu()) - f64::from(self.position.y.iu());
        let (x, y) = rotate(x, y, Angle(-self.orientation.0));
        PcbPoint::new(round(x / self.scale[0]), round(y / self.scale[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(normalize_360(Angle(-90.0)), Angle(270.0));
        assert_eq!(normalize_360(Angle(360.0)), Angle(0.0));
        assert_eq!(normalize_360(Angle(1080.0 + 45.0)), Angle(45.0));
        assert_eq!(normalize_360(Angle(f64::NAN)), Angle(0.0));
        assert_eq!(normalize_180(Angle(270.0)), Angle(-90.0));
        assert_eq!(normalize_180(Angle(-180.0)), Angle(180.0));
        assert_eq!(normalize_180(Angle(180.0)), Angle(180.0));

        // Rounded as written, staying in range.
        assert_eq!(normalize_360(Angle(-359.9)), Angle(0.1));
        assert_eq!(normalize_360(Angle(-1e-11)), Angle(0.0));
        assert_eq!(normalize_180(Angle(270.1)), Angle(-89.9));
        assert_eq!(normalize_180(Angle(-179.99999999999)), Angle(180.0));
    }

    #[test]
    fn to_footprint() {
        let mm = |x, y| PcbPoint::from_mm(x, y);
        let placement =
            Placement { position: mm(10.0, 20.0), orientation: Angle(90.0), scale: [1.0, 1.0] };

        // A footprint turned 90° counterclockwise (KiCad's y axis points down).
        assert_eq!(placement.to_footprint(mm(10.0, 19.0)), mm(1.0, 0.0));
        assert_eq!(placement.to_footprint(mm(10.0, 20.0)), mm(0.0, 0.0));

        let turned =
            Placement { position: mm(0.0, 0.0), orientation: Angle(45.0), scale: [2.0, 1.0] };
        let half = std::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(turned.to_footprint(mm(half, -half)), mm(0.5, 0.0));
    }
}
