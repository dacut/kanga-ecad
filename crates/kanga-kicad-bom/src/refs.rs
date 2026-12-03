//! References: splitting them into prefix and number, and writing runs of them as ranges.

/// A reference split as KiCad's `SCH_REFERENCE::Split` splits it: the prefix and, if the
/// reference is annotated, the number's text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SplitReference {
    pub prefix: String,
    pub number: Option<String>,

    /// The trailing text taken off the prefix even where it is not a number (KiCad's
    /// `m_numRefStr`).
    pub number_text: String,
}

impl SplitReference {
    /// The reference as the symbol fields table identifies it (`GetRef() + GetRefNumber()`):
    /// the prefix and the number, or `?` if it has none.
    pub fn identifier(&self) -> String {
        format!("{}{}", self.prefix, self.number.as_deref().unwrap_or("?"))
    }

    /// Whether the reference has a number, so that sheet suffixes apply to it (KiCad's
    /// `SCH_REFERENCE::hasRef`). A reference made only of digits is never split, and counts.
    pub fn has_number(&self) -> bool {
        self.number.is_some()
            || (!self.prefix.is_empty() && self.prefix.ends_with(|c: char| c.is_ascii_digit()))
    }

    /// The reference as `SCH_REFERENCE::GetFullRef` starts it: the prefix and number text, or
    /// `-1` (KiCad's placeholder number) if there is none.
    pub fn full(&self) -> String {
        if self.prefix.ends_with(|c: char| c.is_ascii_digit() || c == '?') {
            self.prefix.clone()
        } else if self.number_text.is_empty() {
            format!("{}-1", self.prefix)
        } else {
            format!("{}{}", self.prefix, self.number_text)
        }
    }
}

/// Splits `reference`: a trailing `?` or a last character that is not a digit means it has no
/// number. Otherwise the prefix ends before the trailing run of digits, spaces, control
/// characters, and (as KiCad reads UTF-8 bytes as signed characters) non-ASCII characters; that
/// run is the number if it starts with a digit and something precedes it.
pub(crate) fn split_reference(reference: &str) -> SplitReference {
    let unsplit = |prefix: &str| SplitReference {
        prefix: prefix.to_owned(),
        number: None,
        number_text: String::new(),
    };

    if let Some(prefix) = reference.strip_suffix('?') {
        return unsplit(prefix);
    }

    if !reference.ends_with(|c: char| c.is_ascii_digit()) {
        return unsplit(reference);
    }

    let in_run = |c: char| c.is_ascii_digit() || c <= ' ' || !c.is_ascii();

    match reference.char_indices().rev().find(|(_, c)| !in_run(*c)) {
        Some((at, c)) => {
            let split = at + c.len_utf8();
            let number = &reference[split..];
            SplitReference {
                prefix: reference[..split].to_owned(),
                number: number.starts_with(|c: char| c.is_ascii_digit()).then(|| number.to_owned()),
                number_text: number.to_owned(),
            }
        }
        None => unsplit(reference),
    }
}

/// KiCad's `UTIL::GetRefDesPrefix`: the reference without its trailing digits and `?`s.
pub(crate) fn ref_des_prefix(reference: &str) -> &str {
    reference.trim_end_matches(|c: char| c == '?' || c.is_ascii_digit())
}

/// KiCad's `UTIL::FormatRefDesRanges`: references (each with its sheet suffix) joined by
/// `delimiter`, with runs of three or more consecutive numbers written `first`, `range`,
/// `last`. References with the same suffix are kept together, in the order the suffixes first
/// appear, and a run never spans suffixes. With an empty `range`, every reference is listed.
pub(crate) fn format_ranges(
    references: &[(String, String)],
    delimiter: &str,
    range: &str,
) -> String {
    let mut suffixes: Vec<&str> = Vec::new();

    for (_, suffix) in references {
        if !suffixes.contains(&suffix.as_str()) {
            suffixes.push(suffix);
        }
    }

    let mut sorted: Vec<&(String, String)> = references.iter().collect();
    sorted.sort_by_key(|(_, suffix)| suffixes.iter().position(|s| s == suffix));

    let number = |reference: &str| {
        let prefix = ref_des_prefix(reference);
        (prefix.to_owned(), reference[prefix.len()..].parse::<i64>().ok())
    };

    let mut out = String::new();
    let mut i = 0;

    while i < sorted.len() {
        let (reference, suffix) = sorted[i];
        let (prefix, first) = number(reference);
        let mut length = 1;

        while let Some(first) = first
            && let Some((next, next_suffix)) = sorted.get(i + length)
        {
            let (next_prefix, next_number) = number(next);
            let expected = i64::try_from(length).ok().and_then(|n| first.checked_add(n));

            if next_prefix != prefix || next_suffix != suffix || next_number != expected {
                break;
            }

            length += 1;

            if length == 2 && range.is_empty() {
                break;
            }
        }

        if !out.is_empty() {
            out.push_str(delimiter);
        }

        let composed = |at: usize| format!("{}{}", sorted[at].0, sorted[at].1);

        match length {
            1 => out.push_str(&composed(i)),
            2 => {
                out.push_str(&composed(i));
                out.push_str(delimiter);
                out.push_str(&composed(i + 1));
            }
            _ if range.is_empty() => {
                out.push_str(&composed(i));
                out.push_str(delimiter);
                out.push_str(&composed(i + 1));
            }
            _ => {
                out.push_str(&composed(i));
                out.push_str(range);
                out.push_str(&composed(i + length - 1));
            }
        }

        i += length;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(list: &[&str]) -> Vec<(String, String)> {
        list.iter()
            .map(|r| match r.split_once('_') {
                Some((base, suffix)) => (base.to_owned(), format!("_{suffix}")),
                None => ((*r).to_owned(), String::new()),
            })
            .collect()
    }

    #[test]
    fn splitting() {
        let split = |r: &str| {
            let s = split_reference(r);
            (s.prefix, s.number)
        };

        assert_eq!(split("R12"), ("R".to_owned(), Some("12".to_owned())));
        assert_eq!(split("R?"), ("R".to_owned(), None));
        assert_eq!(split("R"), ("R".to_owned(), None));
        assert_eq!(split("12"), ("12".to_owned(), None));
        assert_eq!(split("U 3"), ("U".to_owned(), None));
        assert_eq!(split("R007"), ("R".to_owned(), Some("007".to_owned())));
        assert_eq!(split_reference("C7").identifier(), "C7");
        assert_eq!(split_reference("C?").identifier(), "C?");
        assert_eq!(split_reference("C?").full(), "C-1");
        assert_eq!(split_reference("U 3").full(), "U 3");
        assert_eq!(split_reference("U3").full(), "U3");
        assert!(split_reference("12").has_number() && !split_reference("R?").has_number());
    }

    #[test]
    fn ranges() {
        assert_eq!(format_ranges(&refs(&["R1", "R2", "R3", "R5"]), ",", "-"), "R1-R3,R5");
        assert_eq!(format_ranges(&refs(&["R1", "R2", "R4"]), ", ", "-"), "R1, R2, R4");
        assert_eq!(format_ranges(&refs(&["R1", "R2", "R3"]), ",", ""), "R1,R2,R3");
        assert_eq!(format_ranges(&refs(&["C1", "R2", "R3", "R4"]), ",", "-"), "C1,R2-R4");
        assert_eq!(
            format_ranges(&refs(&["R1_A", "R1_B", "R2_A", "R3_A"]), ",", "-"),
            "R1_A-R3_A,R1_B"
        );
        assert_eq!(format_ranges(&refs(&["R?", "R?"]), ",", "-"), "R?,R?");
        assert_eq!(ref_des_prefix("U12?"), "U");
    }
}
