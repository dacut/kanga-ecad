//! KiCad's stroke font: glyphs, text layout, and measurements.
//!
//! KiCad draws text that names no other font with *Newstroke*, a font made of pen strokes rather
//! than filled outlines. This crate holds those glyphs and reproduces how KiCad places them, so
//! that text drawn here covers the same area as in KiCad:
//!
//! - [`draw_text`] turns text into strokes, with alignment, rotation, mirroring, several lines, and
//!   KiCad's markup for superscripts (`^{...}`), subscripts (`_{...}`), and overbars (`~{...}`).
//! - [`text_box`] measures text, and [`wrap_text`] breaks it into lines for a text box.
//! - [`scratch_bytes`] tells how much memory these take.
//! - [`stroke_width`] gives the width of the pen.
//! - [`glyph`] gives a single character's strokes.
//!
//! Lengths are integers in whatever unit the caller uses (KiCad's internal units, to get KiCad's
//! exact rounding), with *y* pointing down. Text must be ready to show: text variables resolved and
//! escapes such as `{slash}` replaced.
//!
//! ```
//! use {
//!     kanga_kicad_common::{SchCoord, TextEffects},
//!     kanga_stroke_font::{TextStyle, draw_text},
//! };
//!
//! let effects = TextEffects::<SchCoord>::default();
//! let style = TextStyle::from_effects(&effects, SchCoord::from_mils(6));
//! let mut strokes = Vec::new();
//! draw_text("~{RESET}", (0, 0), &style, |points| strokes.push(points.to_vec()));
//!
//! // The last stroke is the bar over the text.
//! let bar = strokes.last().unwrap();
//! assert_eq!(bar.len(), 2);
//! assert_eq!(bar[0][1], bar[1][1]);
//! ```
//!
//! # Characters without a glyph
//!
//! As in KiCad, a character that the font covers but has no glyph for is drawn as a box, and one
//! beyond the font's range as a question mark.
//!
//! Chinese ideographs (U+4E00 to U+9FEF) are drawn as boxes too, though KiCad has glyphs for them:
//! those come from a font under the SIL Open Font License, which is kept out of this crate. The
//! boxes are as wide as KiCad's glyphs, so the text around them is still placed correctly.
//!
//! Text in outline fonts, such as TrueType fonts, is not handled.

mod glyph;
mod layout;
mod markup;
mod pen;
mod wrap;

pub use {
    glyph::{Glyph, UNITS_PER_EM, glyph},
    layout::{TextBox, TextStyle, draw_text, interline, line_size, scratch_bytes, text_box},
    pen::{clamp_stroke_width, stroke_width},
    wrap::wrap_text,
};
