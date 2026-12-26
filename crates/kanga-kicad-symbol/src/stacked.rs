//! Stacked pin numbers: one pin that stands for several pads, as in `[1,3,A5-A8]`.

use {kanga_kicad_common::str_num_cmp, std::cmp::Ordering};

/// The pads a [stacked pin number](stacked_items) stands for, in short.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackedSummary {
    /// The smallest pad number, by [`str_num_cmp`].
    pub first: String,

    /// How many pads there are.
    pub count: u32,
}

impl StackedSummary {
    /// Summarizes a stacked pin number (KiCad's `SummarizeStackedPinNotation`), or returns `None`
    /// if `number` is not one or if it has an invalid range.
    ///
    /// ```
    /// use kanga_kicad_symbol::StackedSummary;
    ///
    /// let summary = StackedSummary::of("[12,A5-A8,3]").unwrap();
    /// assert_eq!((summary.first.as_str(), summary.count), ("3", 6));
    /// assert_eq!(StackedSummary::of("12"), None);
    /// assert_eq!(StackedSummary::of("[8-5]"), None);
    /// ```
    pub fn of(number: &str) -> Option<Self> {
        let mut summary: Option<Self> = None;

        for item in split(inner(number)?).iter().map(|item| item.trim()) {
            if item.is_empty() {
                continue;
            }

            let (first, count) = parse_item(item)?;
            summary = Some(match summary {
                None => Self { first, count },
                Some(all) => Self {
                    count: all.count.checked_add(count).filter(|&count| count < MAX_COUNT)?,
                    first: match str_num_cmp(&first, &all.first, false) {
                        Ordering::Less => first,
                        _ => all.first,
                    },
                },
            });
        }

        summary
    }
}

/// KiCad counts pads in a signed integer, and takes more for an error.
const MAX_COUNT: u32 = i32::MAX as u32;

/// The items of a stacked pin number, ready to show: ranges are kept as they are, and escapes
/// (`\,` for a comma that is part of a pad number) are replaced. `None` if `number` is not in
/// brackets.
///
/// ```
/// use kanga_kicad_symbol::stacked_items;
///
/// assert_eq!(stacked_items(r"[1, 3-5,A\,B]").unwrap(), ["1", "3-5", "A,B"]);
/// assert_eq!(stacked_items("12"), None);
/// ```
pub fn stacked_items(number: &str) -> Option<Vec<String>> {
    Some(split(inner(number)?).into_iter().map(|item| unescape(item).trim().to_owned()).collect())
}

fn inner(number: &str) -> Option<&str> {
    number.strip_prefix('[')?.strip_suffix(']')
}

/// Finds the first of a character that is not escaped. A backslash only escapes the characters
/// that have a meaning here, and is itself otherwise.
fn find(text: &str, wanted: char) -> Option<usize> {
    let mut chars = text.char_indices().peekable();

    while let Some((index, c)) = chars.next() {
        if c == '\\' && chars.next_if(|&(_, next)| is_special(next)).is_some() {
            continue;
        }
        if c == wanted {
            return Some(index);
        }
    }
    None
}

fn is_special(c: char) -> bool {
    matches!(c, '[' | ']' | ',' | '-' | '\\')
}

fn split(mut inner: &str) -> Vec<&str> {
    let mut items = Vec::new();

    while let Some(comma) = find(inner, ',') {
        items.push(&inner[..comma]);
        inner = &inner[comma + 1..];
    }

    items.push(inner);
    items
}

fn unescape(item: &str) -> String {
    let mut out = String::with_capacity(item.len());
    let mut chars = item.chars().peekable();

    while let Some(c) = chars.next() {
        let escaped = if c == '\\' { chars.next_if(|&next| is_special(next)) } else { None };
        out.push(escaped.unwrap_or(c));
    }
    out
}

/// The first pad number of an item, and how many it stands for.
fn parse_item(item: &str) -> Option<(String, u32)> {
    let Some(dash) = find(item, '-') else {
        return Some((unescape(item), 1));
    };

    let (first, last) = (unescape(&item[..dash]), unescape(&item[dash + 1..]));
    let (prefix, start) = parse_pad(first.trim())?;
    let (last_prefix, end) = parse_pad(last.trim())?;

    if prefix != last_prefix {
        return None;
    }

    let count = u32::try_from(end.checked_sub(start)?).ok()?.checked_add(1)?;
    (count < MAX_COUNT).then(|| (format!("{prefix}{start}"), count))
}

/// Splits a pad number such as `A12` into its prefix and number.
fn parse_pad(pad: &str) -> Option<(&str, u64)> {
    let prefix = pad.trim_end_matches(|c: char| c.is_ascii_digit());
    Some((prefix, pad[prefix.len()..].parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(number: &str) -> Option<(String, u32)> {
        StackedSummary::of(number).map(|summary| (summary.first, summary.count))
    }

    #[test]
    fn summaries() {
        assert_eq!(summary("[1]"), Some(("1".to_owned(), 1)));
        assert_eq!(summary("[10, 9,,A1-A3]"), Some(("9".to_owned(), 5)));

        // Written as KiCad would write each pad.
        assert_eq!(summary("[A01-A03]"), Some(("A1".to_owned(), 3)));

        // A dash that is part of the pad's number.
        assert_eq!(summary(r"[X\-1,X\-2]"), Some(("X-1".to_owned(), 2)));
    }

    #[test]
    fn invalid() {
        for number in ["", "[", "[]", "[,]", "1", "[1", "1]", "[A1-B3]", "[3-1]", "[A-C]", "[1-]"] {
            assert_eq!(summary(number), None, "{number}");
        }

        // More pads than KiCad can count.
        assert_eq!(summary("[1-99999999999]"), None);
        assert_eq!(summary("[1-2000000000,1-2000000000]"), None);
        assert_eq!(summary("[1-99999999999999999999999]"), None);
    }

    #[test]
    fn items() {
        assert_eq!(stacked_items("[]").unwrap(), [""]);
        assert_eq!(stacked_items(r"[A\B,\\,\[1\]]").unwrap(), [r"A\B", r"\", "[1]"]);
        assert_eq!(stacked_items("[é\\,é,ü]").unwrap(), ["é,é", "ü"]);
    }
}
