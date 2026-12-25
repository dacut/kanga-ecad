//! The font's glyphs.

use std::sync::LazyLock;

/// The number of font units in the text size: a glyph drawn at size 21 has one length unit per
/// font unit.
pub const UNITS_PER_EM: i32 = 21;

/// The glyphs, one per line: the code point in hexadecimal, a space, and the shape. See
/// `data/README.md`.
const DATA: &str = include_str!("../data/newstroke.txt");

/// Coordinates are stored as the character this many places after zero.
const BIAS: i32 = b'R' as i32;

/// The stored vertical position that KiCad places at a line's position. Letters stand one unit
/// below it.
const ORIGIN: i32 = 8;

/// The code point after the last one KiCad's font covers.
const END: u32 = 0xffef;

/// KiCad's box for a character without a glyph.
const BOX: &str = "F^K[KFYFY[K[";

/// A box as wide as KiCad's ideographs.
const WIDE_BOX: &str = "PoTZTDmDmZTZ";

/// A shape with no strokes and no width.
const NOTHING: &str = "RR";

static GLYPHS: LazyLock<Vec<(u32, &'static str)>> = LazyLock::new(|| {
    DATA.lines()
        .map(|line| {
            let (code, shape) = line.split_once(' ').expect("glyph lines have two fields");
            (u32::from_str_radix(code, 16).expect("code points are hexadecimal"), shape)
        })
        .collect()
});

/// A character's shape: strokes of a pen, in font units ([`UNITS_PER_EM`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Glyph {
    left: i32,
    right: i32,

    /// Pairs of characters, each a point's coordinates or a space and `R` to lift the pen.
    strokes: &'static [u8],
}

impl Glyph {
    fn parse(shape: &'static str) -> Self {
        let bytes = shape.as_bytes();
        Self {
            left: i32::from(bytes[0]) - BIAS,
            right: i32::from(bytes[1]) - BIAS,
            strokes: &bytes[2..],
        }
    }

    /// The distance from this glyph's start to the next one's.
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    /// The strokes, each a series of points to join with lines.
    ///
    /// *x* is measured from the glyph's start. *y* points down, and is measured from where KiCad
    /// places the glyph, which is one unit above the line that letters stand on.
    pub fn strokes(
        &self,
    ) -> impl Iterator<Item = impl Iterator<Item = (i32, i32)> + use<>> + use<> {
        let left = self.left;
        self.raw_strokes().map(move |stroke| stroke.map(move |(x, y)| (x - left, y)))
    }

    /// The left edge, from which [`strokes`](Self::strokes) measures.
    pub(crate) const fn left(&self) -> i32 {
        self.left
    }

    /// The right edge, on the same scale as [`left`](Self::left).
    pub(crate) const fn right(&self) -> i32 {
        self.right
    }

    /// The strokes with *x* on the same scale as [`left`](Self::left).
    pub(crate) fn raw_strokes(
        &self,
    ) -> impl Iterator<Item = impl Iterator<Item = (i32, i32)> + use<>> + use<> {
        let (pairs, _) = self.strokes.as_chunks::<2>();
        pairs.split(|pair| pair == b" R").filter(|stroke| !stroke.is_empty()).map(|stroke| {
            stroke.iter().map(|&[x, y]| (i32::from(x) - BIAS, i32::from(y) - BIAS - ORIGIN))
        })
    }
}

/// The glyph KiCad draws for a character.
///
/// Every character has one; see the [crate documentation](crate#characters-without-a-glyph) for
/// those the font has no shape for.
pub fn glyph(c: char) -> Glyph {
    let code = match u32::from(c) {
        code @ 0x20..END => code,
        _ => u32::from('?'),
    };

    let shape = match GLYPHS.binary_search_by_key(&code, |&(code, _)| code) {
        Ok(index) => GLYPHS[index].1,
        Err(_) => match code {
            0x4e00..=0x9fef => WIDE_BOX,
            // KiCad's font fills the gaps after this point with an empty glyph.
            0x9ff0.. => NOTHING,
            _ => BOX,
        },
    };

    Glyph::parse(shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strokes(c: char) -> Vec<Vec<(i32, i32)>> {
        glyph(c).strokes().map(Iterator::collect).collect()
    }

    #[test]
    fn letters_stand_one_unit_low() {
        assert_eq!(strokes('I'), [[(5, 1), (5, -20)]]);
        assert_eq!(glyph('I').width(), 10);
    }

    #[test]
    fn space_has_width_but_no_strokes() {
        assert_eq!(glyph(' ').width(), 16);
        assert_eq!(strokes(' ').len(), 0);
    }

    #[test]
    fn characters_without_glyphs() {
        // Outside the font.
        assert_eq!(glyph('\u{1f600}'), glyph('?'));
        assert_eq!(glyph('\n'), glyph('?'));
        assert_eq!(glyph('\u{ffef}'), glyph('?'));

        // Inside it, but without a shape.
        assert_eq!(strokes('\u{2800}').len(), 1);
        assert_eq!(glyph('\u{2800}').width(), 24);
        assert_eq!(glyph('\u{a000}').width(), 0);

        // An ideograph.
        assert_eq!(glyph('\u{4e00}').width(), 31);
        assert_eq!(strokes('\u{4e00}').len(), 1);
        assert_eq!(glyph('\u{9ff0}').width(), 0);
    }

    #[test]
    fn data_is_sorted_and_well_formed() {
        assert!(GLYPHS.is_sorted_by(|a, b| a.0 < b.0));

        for &(code, shape) in GLYPHS.iter() {
            assert!(shape.len() >= 2 && shape.len() % 2 == 0, "U+{code:04X}");
            assert!(shape.is_ascii(), "U+{code:04X}");
            assert!(Glyph::parse(shape).width() >= 0, "U+{code:04X}");
        }
    }
}
