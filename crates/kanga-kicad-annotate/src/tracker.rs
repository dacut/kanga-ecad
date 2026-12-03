//! The references annotation has handed out (KiCad's `REFDES_TRACKER`), kept in the project
//! file as `schematic.used_designators` so that a deleted part's reference is not reused.

use std::collections::BTreeMap;

/// The references annotation has handed out.
///
/// Numbers are kept as ranges, so a list such as `R1-2147483647` takes little memory.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UsedDesignators {
    /// By prefix: the numbers handed out, as inclusive ranges by first number.
    used: BTreeMap<String, Prefix>,
}

/// What has been handed out for one prefix.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Prefix {
    /// Whether the prefix itself (a reference without a number) has been.
    bare: bool,

    /// Numbers, as inclusive ranges by first number, neither overlapping nor adjacent.
    ranges: BTreeMap<u32, u32>,
}

impl Prefix {
    fn contains(&self, number: u32) -> bool {
        self.ranges.range(..=number).next_back().is_some_and(|(_, last)| number <= *last)
    }

    /// Adds `first..=last`, merging it with ranges it overlaps or touches.
    fn insert(&mut self, mut first: u32, mut last: u32) {
        if first > last {
            return;
        }

        let touching: Vec<u32> = self
            .ranges
            .range(..=last.saturating_add(1))
            .rev()
            .take_while(|(_, end)| end.saturating_add(1) >= first)
            .map(|(start, _)| *start)
            .collect();

        for start in touching {
            if let Some(end) = self.ranges.remove(&start) {
                first = first.min(start);
                last = last.max(end);
            }
        }

        self.ranges.insert(first, last);
    }
}

impl UsedDesignators {
    /// Reads KiCad's list (`R1-5,R7,C1`): references and ranges of them, separated by commas,
    /// with `\` escaping a `\`, `,`, or `-` in a prefix. Returns `None` if a range or number is
    /// not valid, as KiCad then forgets the whole list.
    ///
    /// Escaped hyphens belong to the prefix: `R1\-2` is the reference `R1-2`. (KiCad removes
    /// escapes before looking for ranges, so it reads that as `R1` and `R2`.)
    pub fn parse(text: &str) -> Option<Self> {
        let mut used = Self::default();

        for part in split_escaped(text) {
            if let Some((prefix, first, last)) = parse_range(&part) {
                let (first, last) = (positive(&first)?, positive(&last)?);
                used.entry(&prefix).insert(first, last);
            } else if let Some((prefix, number)) = parse_numbered(&part) {
                let number = positive(&number)?;
                used.entry(&prefix).insert(number, number);
            } else if !part.is_empty() {
                used.insert(&unescape(&part));
            } else {
                return None;
            }
        }

        Some(used)
    }

    /// The list as KiCad writes it: prefixes in order, each with its numbers as ranges.
    pub fn to_kicad_string(&self) -> String {
        let mut parts: Vec<String> = Vec::new();

        for (prefix, data) in &self.used {
            let escaped = escape(prefix);

            for (first, last) in &data.ranges {
                parts.push(if first == last {
                    format!("{escaped}{first}")
                } else {
                    format!("{escaped}{first}-{last}")
                });
            }

            if data.bare {
                parts.push(escaped);
            }
        }

        parts.join(",")
    }

    /// Whether `reference` has been handed out. References are compared by prefix and number,
    /// so `R07` counts as `R7`.
    pub fn contains(&self, reference: &str) -> bool {
        let (prefix, number) = split_number(reference);

        self.used.get(prefix).is_some_and(|data| match number {
            Some(number) => data.contains(number),
            None => data.bare,
        })
    }

    /// Whether nothing has been handed out.
    pub fn is_empty(&self) -> bool {
        self.used.values().all(|data| !data.bare && data.ranges.is_empty())
    }

    /// Records `reference` (KiCad's `REFDES_TRACKER::Insert`).
    pub fn insert(&mut self, reference: &str) {
        match split_number(reference) {
            (prefix, Some(number)) => self.entry(prefix).insert(number, number),
            (prefix, None) => self.entry(prefix).bare = true,
        }
    }

    /// If number `number` of `prefix` has been handed out, the last number of the run of handed
    /// out numbers it is in.
    pub(crate) fn used_through(&self, prefix: &str, number: u32) -> Option<u32> {
        let data = self.used.get(prefix)?;

        if number == 0 {
            return data.bare.then_some(0);
        }

        data.ranges
            .range(..=number)
            .next_back()
            .filter(|(_, last)| number <= **last)
            .map(|(_, last)| *last)
    }

    /// Records number `number` of `prefix`, as annotation does when it hands it out.
    pub(crate) fn insert_number(&mut self, prefix: &str, number: u32) {
        if number == 0 {
            self.entry(prefix).bare = true;
        } else {
            self.entry(prefix).insert(number, number);
        }
    }

    fn entry(&mut self, prefix: &str) -> &mut Prefix {
        self.used.entry(prefix.to_owned()).or_default()
    }
}

/// KiCad's `parseRefDes`: the text before the trailing digits and their number, or the whole
/// text and no number if it has no trailing digits (or is only digits, or the number overflows
/// or is 0).
fn split_number(reference: &str) -> (&str, Option<u32>) {
    let prefix = reference.trim_end_matches(|c: char| c.is_ascii_digit());

    if prefix.is_empty() || prefix.len() == reference.len() {
        return (reference, None);
    }

    match reference[prefix.len()..].parse::<i32>() {
        Ok(number) if number > 0 => (prefix, Some(number.unsigned_abs())),
        _ => (reference, None),
    }
}

/// A part of the list, still escaped, split into its characters and whether each was escaped.
fn characters(part: &str) -> Vec<(char, bool)> {
    let mut out = Vec::new();
    let mut escaped = false;

    for c in part.chars() {
        if escaped {
            out.push((c, true));
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else {
            out.push((c, false));
        }
    }

    out
}

/// The prefix (unescaped) and the trailing unescaped digits of `chars`, if both are there.
fn split_digits(chars: &[(char, bool)]) -> Option<(String, String)> {
    let digits =
        chars.iter().rev().take_while(|(c, escaped)| !escaped && c.is_ascii_digit()).count();
    let split = chars.len() - digits;

    (digits > 0 && split > 0).then(|| {
        (
            chars[..split].iter().map(|(c, _)| c).collect(),
            chars[split..].iter().map(|(c, _)| c).collect(),
        )
    })
}

/// `PREFIX FIRST-LAST`, with the `-` not escaped.
fn parse_range(part: &str) -> Option<(String, String, String)> {
    let chars = characters(part);
    let dash = chars.iter().rposition(|&(c, escaped)| c == '-' && !escaped)?;
    let last: String = chars[dash + 1..].iter().map(|(c, _)| c).collect();
    let all_digits = chars[dash + 1..].iter().all(|(c, escaped)| !escaped && c.is_ascii_digit());

    if last.is_empty() || !all_digits {
        return None;
    }

    let (prefix, first) = split_digits(&chars[..dash])?;
    Some((prefix, first, last))
}

/// `PREFIX NUMBER`.
fn parse_numbered(part: &str) -> Option<(String, String)> {
    split_digits(&characters(part))
}

/// A number greater than 0 that fits in an `int`, as KiCad requires.
fn positive(text: &str) -> Option<u32> {
    text.parse::<i32>().ok().filter(|n| *n > 0).map(i32::unsigned_abs)
}

/// Splits on commas not escaped by `\`, keeping the escapes.
fn split_escaped(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;

    for c in text.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
            current.push(c);
        } else if c == ',' {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }

    if !current.is_empty() {
        parts.push(current);
    }

    parts
}

fn unescape(text: &str) -> String {
    characters(text).into_iter().map(|(c, _)| c).collect()
}

fn escape(text: &str) -> String {
    let mut out = String::new();

    for c in text.chars() {
        if matches!(c, '\\' | ',' | '-') {
            out.push('\\');
        }

        out.push(c);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let used = UsedDesignators::parse("R1-3,R5,C2,U\\-A1,TP").unwrap();
        assert!(used.contains("R2") && used.contains("U-A1") && used.contains("TP"));
        assert!(!used.contains("R4") && !used.contains("R"));
        assert_eq!(used.to_kicad_string(), "C2,R1-3,R5,TP,U\\-A1");
        assert_eq!(UsedDesignators::parse(&used.to_kicad_string()), Some(used));
        assert_eq!(UsedDesignators::parse(""), Some(UsedDesignators::default()));
        assert_eq!(UsedDesignators::parse("R0"), None);
        assert_eq!(UsedDesignators::parse("R,,C1"), None);
    }

    #[test]
    fn escaped_hyphens() {
        let mut used = UsedDesignators::default();
        used.insert("R1-2");
        assert_eq!(used.to_kicad_string(), "R1\\-2");

        let read = UsedDesignators::parse("R1\\-2").unwrap();
        assert!(read.contains("R1-2") && !read.contains("R1") && !read.contains("R2"));
        assert_eq!(read, used);
    }

    #[test]
    fn ranges_stay_compact() {
        let mut used = UsedDesignators::parse("R1-2147483647").unwrap();
        assert!(used.contains("R2000000000"));
        assert_eq!(used.to_kicad_string(), "R1-2147483647");

        // Adjacent and overlapping numbers merge.
        let mut used2 = UsedDesignators::default();
        for n in [5, 3, 4, 9, 1, 8] {
            used2.insert_number("C", n);
        }
        assert_eq!(used2.to_kicad_string(), "C1,C3-5,C8-9");
        used2.insert_number("C", 2);
        used2.insert_number("C", 6);
        used2.insert_number("C", 7);
        assert_eq!(used2.to_kicad_string(), "C1-9");

        used.insert_number("R", 0);
        assert!(used.contains("R"));
    }
}
