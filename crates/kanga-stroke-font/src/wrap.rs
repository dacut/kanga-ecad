//! Breaking text into lines.

use crate::{
    layout::{TextStyle, advance, lines},
    markup::{Mark, Piece, parse},
};

/// Breaks text into lines no wider than a column, where it has spaces to break at (KiCad's
/// `LinebreakText`).
///
/// The result is the text with line breaks added. Spaces at a break are dropped, as are empty marks
/// (such as `~{}`) and a line break at the end of the text.
///
/// Lines break exactly where KiCad breaks them, including where that is not ideal:
///
/// - Several spaces in a row can leave empty lines in a column too narrow for them.
/// - A space just after a mark counts twice.
/// - Each word is measured on its own, so tabs are only as wide as they would be at the start of a
///   line, and those at the end of a word do not count.
pub fn wrap_text(text: &str, column_width: i64, style: &TextStyle) -> String {
    let limit = column_width.saturating_sub(style.stroke_width.into());
    let space_width = advance(" ", style, false);
    let mut out = String::with_capacity(text.len());

    for (index, line) in lines(text).enumerate() {
        if index > 0 {
            out.push('\n');
        }

        let mut line_width = 0;
        let mut spaces = 0;

        // Set just after a break, to drop spaces up to the next word.
        let mut at_break = false;

        for Word { text, width } in words(line, style) {
            if spaces > 0 && line_width + spaces * space_width + width > limit {
                out.push('\n');
                line_width = 0;
                spaces = 0;
                at_break = true;
            }

            if text == " " {
                spaces += 1;
                continue;
            }

            if !at_break {
                out.extend((0..spaces).map(|_| ' '));
                line_width += spaces * space_width;
            }

            at_break = false;
            line_width += width;

            let word = text.strip_suffix(' ');
            spaces = i64::from(word.is_some());
            out.push_str(word.unwrap_or(&text));
        }
    }

    out
}

/// Text that is not broken, with the space after it, if any.
#[derive(Default)]
struct Word {
    text: String,

    /// The width without the space.
    width: i64,
}

/// Splits a line after each space outside marks.
fn words(line: &str, style: &TextStyle) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut open: Vec<Mark> = Vec::new();

    // How many of the open marks make text small.
    let mut small = 0;

    for piece in parse(line) {
        // The word that this piece adds to. A mark belongs to the word before it unless there is a
        // space in between, and everything inside a mark stays in one word.
        if words.last().is_none_or(|word| open.is_empty() && word.text.ends_with(' ')) {
            words.push(Word::default());
        }

        let word = words.last_mut().expect("just added");

        match piece {
            Piece::Open(mark) => {
                word.text.push(mark.symbol());
                word.text.push('{');
                open.push(mark);
                small += u32::from(mark != Mark::Overbar);
            }
            Piece::Close => {
                word.text.push('}');
                small -= u32::from(open.pop().is_some_and(|mark| mark != Mark::Overbar));
            }
            Piece::Text(text) if !open.is_empty() => {
                word.text.push_str(text);
                word.width += advance(text, style, small > 0);
            }
            Piece::Text(text) => {
                for (index, part) in text.split_inclusive(' ').enumerate() {
                    if index > 0 {
                        words.push(Word::default());
                    }

                    let word = words.last_mut().expect("never empty");
                    let trimmed = part.trim_end_matches(|c: char| c.is_ascii_whitespace());
                    let measured = if trimmed.is_empty() { part } else { trimmed };
                    word.text.push_str(part);
                    word.width += advance(measured, style, false);
                }
            }
        }
    }

    words
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At this size, every font unit is one length unit; a space is 16 and an `I` is 10.
    fn wrap(text: &str, column_width: i64) -> String {
        wrap_text(text, column_width, &TextStyle::new(21, 21, 0))
    }

    #[test]
    fn breaks_at_spaces() {
        assert_eq!(wrap("II II II", 56), "II II\nII");
        assert_eq!(wrap("II II II", 55), "II\nII\nII");
        assert_eq!(wrap("II II II", 1000), "II II II");
    }

    #[test]
    fn long_words_are_not_broken() {
        assert_eq!(wrap("IIIIII II", 20), "IIIIII\nII");
        assert_eq!(wrap("IIIIII", 20), "IIIIII");
        assert_eq!(wrap_text("I I", i64::MIN, &TextStyle::new(21, 21, 1)), "I\nI");
    }

    #[test]
    fn keeps_lines_and_inner_spaces() {
        assert_eq!(wrap("I\n\nI  I", 100), "I\n\nI  I");
        assert_eq!(wrap(" I", 100), " I");
        assert_eq!(wrap("I\n", 100), "I");
    }

    #[test]
    fn drops_spaces_at_breaks() {
        assert_eq!(wrap("II   II", 60), "II\nII");
    }

    #[test]
    fn marks_stay_whole() {
        assert_eq!(wrap("I ~{I I} I", 10), "I\n~{I I}\nI");
        assert_eq!(wrap("I_{I}^{~{I} } I~{}", 10), "I_{I}^{~{I} }\nI");
    }

    #[test]
    fn small_text_is_narrower() {
        assert_eq!(wrap("I_{~{I}}I I", 53), "I_{~{I}}I\nI");
        assert_eq!(wrap("I_{~{I}}I I", 54), "I_{~{I}}I I");
    }

    /// These follow from how KiCad measures words; see [`wrap_text`].
    #[test]
    fn breaks_where_kicad_does() {
        assert_eq!(wrap("II   II", 20), "II\n\n\nII");
        assert_eq!(wrap("I~{I} I", 61), "I~{I}\nI");
        assert_eq!(wrap("I~{I} I", 62), "I~{I} I");
        assert_eq!(wrap("I\t I", 100), "I\t I");
        assert_eq!(wrap("II II II \tI", 220), "II II II \tI");
    }

    /// Looking through all open marks for each text would take minutes here.
    #[test]
    fn hostile_nesting() {
        let text = format!("{}{}", "~{I".repeat(200_000), "}".repeat(200_000));
        assert_eq!(wrap(&text, 10), text);
    }

    #[test]
    fn stroke_width_narrows_the_column() {
        assert_eq!(wrap_text("II II", 56, &TextStyle::new(21, 21, 1)), "II\nII");
    }
}
