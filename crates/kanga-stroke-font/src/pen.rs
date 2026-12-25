//! The width of the pen that text is drawn with.

use kanga_kicad_common::{Coord, Font, TextSize};

/// How much wider the pen is for bold text that gives its own stroke width (KiCad's
/// `BOLD_STROKE_MULTIPLIER`).
const BOLD_MULTIPLIER: f64 = 1.6;

/// The width of the pen KiCad draws text with, given the width it falls back to for text that
/// gives none (KiCad's `GetEffectiveTextPenWidth`).
///
/// Where there is no fallback, use zero: the width then follows from the text's size.
pub fn stroke_width<C: Coord>(font: &Font<C>, default: C) -> C {
    let fraction = |divisor: f64| round(f64::from(font.size.width.iu()) / divisor);

    // KiCad treats widths of zero and one unit alike, as automatic.
    let width = match font.thickness.iu() {
        2.. if font.bold && font.is_stroke_font() => {
            round(f64::from(font.thickness.iu()) * BOLD_MULTIPLIER)
        }
        width @ 2.. => width,
        _ if font.bold => fraction(5.0),
        _ if default.iu() > 1 => default.iu(),
        _ => fraction(8.0),
    };

    clamp_stroke_width(C::from_iu(width), font.size)
}

/// Limits a pen's width to a quarter of the text size, so that small text stays legible.
pub fn clamp_stroke_width<C: Coord>(width: C, size: TextSize<C>) -> C {
    let smaller = size.width.iu().unsigned_abs().min(size.height.iu().unsigned_abs());
    width.min(C::from_iu(round(f64::from(smaller) * 0.25)))
}

fn round(value: f64) -> i32 {
    value.round() as i32
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_common::SchCoord};

    fn font(size: i32, thickness: i32, bold: bool) -> Font {
        Font {
            size: TextSize { width: SchCoord(size), height: SchCoord(size) },
            thickness: SchCoord(thickness),
            bold,
            ..Font::default()
        }
    }

    #[test]
    fn widths() {
        let default = SchCoord(1524);

        // Automatic.
        assert_eq!(stroke_width(&font(12700, 0, false), default), default);
        assert_eq!(stroke_width(&font(12700, 0, false), SchCoord::ZERO), SchCoord(1588));
        assert_eq!(stroke_width(&font(12700, 0, true), default), SchCoord(2540));

        // Given by the text.
        assert_eq!(stroke_width(&font(12700, 1000, false), default), SchCoord(1000));
        assert_eq!(stroke_width(&font(12700, 1000, true), default), SchCoord(1600));

        // Too wide for the size.
        assert_eq!(stroke_width(&font(4000, 0, false), default), SchCoord(1000));
    }
}
