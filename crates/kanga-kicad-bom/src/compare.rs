//! Comparing component values as KiCad does (`ValueStringCompare`), so that `4K7` sorts after
//! `470` and `1uF` after `100nF`.

use {kanga_kicad_symbol::unescape, std::cmp::Ordering};

/// Compares two values as KiCad's `ValueStringCompare` does: by the text before the number
/// (ignoring case), then by the number with its SI multiplier (`4K7` is 4700), then by what
/// follows the number if that is not a multiplier or unit.
pub(crate) fn value_cmp(a: &str, b: &str) -> Ordering {
    let a = split_value(&unescape(a));
    let b = split_value(&unescape(b));

    match cmp_no_case(&a.beginning, &b.beginning) {
        Ordering::Equal => {}
        other => return other,
    }

    let mut first = parse_number(&convert_separators(&a.digits));
    let mut second = parse_number(&convert_separators(&b.digits));
    let first_is_modifier = apply_modifier(&mut first, &a.end);
    let second_is_modifier = apply_modifier(&mut second, &b.end);

    match first.partial_cmp(&second) {
        Some(Ordering::Greater) => Ordering::Greater,
        Some(Ordering::Less) => Ordering::Less,
        _ if !(first_is_modifier || second_is_modifier) => cmp_no_case(&a.end, &b.end),
        _ => Ordering::Equal,
    }
}

/// A value split as KiCad's `SplitString` splits it.
#[derive(Debug, Default, PartialEq)]
struct SplitValue {
    beginning: String,
    digits: String,
    end: String,
}

/// KiCad's `SplitString`: the text before the last number, the number (with an SI letter used
/// as a decimal point, as in `4K7`, turned into `.`), and the text after it (starting with that
/// letter).
fn split_value(text: &str) -> SplitValue {
    let chars: Vec<char> = text.chars().collect();
    let mut split = SplitValue::default();

    let Some(last_digit) = chars.iter().rposition(char::is_ascii_digit) else {
        split.beginning = text.to_owned();
        return split;
    };

    let mut end: String = chars[last_digit + 1..].iter().collect();
    let position = last_digit + 1;
    let mut infix: Option<char> = None;
    let mut start = None;

    for at in (0..=last_digit).rev() {
        let c = chars[at];

        if c.is_ascii_digit() {
            continue;
        }

        // One SI letter may stand for the decimal point (4K7), but not lead (K7X).
        if infix.is_none()
            && (at > 0 || end.is_empty())
            && let Some(mut scale) = decimal_letter_scale(c)
            && apply_modifier(&mut scale, &format!("{c}{end}"))
        {
            infix = Some(c);
            continue;
        }

        if c == '.' || c == ',' {
            continue;
        }

        start = Some(at);
        break;
    }

    match start {
        None => split.digits = chars[..position].iter().collect(),
        Some(at) => {
            split.digits = chars[at + 1..position].iter().collect();
            split.beginning = chars[..=at].iter().collect();
        }
    }

    if let Some(infix) = infix {
        split.digits = split.digits.replace(infix, ".");
        end.insert(0, infix);
    }

    split.end = end;
    split
}

/// The scale of a letter KiCad accepts in place of a decimal point
/// (`NUMERIC_EVALUATOR::IsOldSchoolDecimalSeparator`).
fn decimal_letter_scale(c: char) -> Option<f64> {
    Some(match c {
        'p' => 1.0e-12,
        'n' => 1.0e-9,
        'µ' | 'μ' | 'u' => 1.0e-6,
        'm' | 'L' => 1.0e-3,
        'R' | 'F' => 1.0,
        'k' | 'K' => 1.0e3,
        'M' => 1.0e6,
        'G' => 1.0e9,
        'T' => 1.0e12,
        _ => return None,
    })
}

/// KiCad's `ApplyModifier`: scales `value` by the SI multiplier `text` starts with, if what
/// follows is nothing or a known unit. Returns whether `text` was a multiplier or unit.
fn apply_modifier(value: &mut f64, text: &str) -> bool {
    const MODIFIERS: &str = "afpnuµμmLRFkKMGTPE";
    const UNITS: [&str; 9] = ["F", "hz", "Ω", "W", "V", "A", "H", "s", "m"];

    if text.is_empty() {
        return false;
    }

    match text.trim_end() {
        // A single m is meters, not milli-.
        "m" => return true,
        "mils" => {
            *value *= 0.0000254;
            return true;
        }
        "in" => {
            *value *= 0.0254;
            return true;
        }
        _ => {}
    }

    let mut chars = text.chars();
    let (modifier, units) = match chars.next() {
        Some(first) if MODIFIERS.contains(first) => (first, chars.as_str().trim_end()),
        _ => (' ', text.trim_end()),
    };

    if !units.is_empty() && !UNITS.iter().any(|unit| eq_no_case(units, unit)) {
        return false;
    }

    *value *= match modifier {
        'a' => 1.0e-18,
        'f' => 1.0e-15,
        'p' => 1.0e-12,
        'n' => 1.0e-9,
        'u' | 'µ' | 'μ' => 1.0e-6,
        'm' | 'L' => 1.0e-3,
        'k' | 'K' => 1.0e3,
        'M' => 1.0e6,
        'G' => 1.0e9,
        'T' => 1.0e12,
        'P' => 1.0e15,
        'E' => 1.0e18,
        _ => 1.0,
    };

    true
}

/// KiCad's `convertSeparators`: removes spaces and thousands separators and makes the decimal
/// separator `.`, working out which of `.` and `,` is which from the text (and taking `.` as
/// the decimal separator where it cannot tell).
fn convert_separators(text: &str) -> String {
    let text: String = text.chars().filter(|c| *c != ' ').collect();
    let chars: Vec<char> = text.chars().collect();
    let mut ambiguous: Option<char> = None;
    let mut thousands: Option<char> = None;
    let mut thousands_found = false;
    let mut decimal: Option<char> = None;
    let mut decimal_found = false;
    let mut digits = 0;
    let other = |c: char| if c == '.' { ',' } else { '.' };

    for (at, &c) in chars.iter().enumerate().rev() {
        if c.is_ascii_digit() {
            digits += 1;
            continue;
        }

        if c == '.' || c == ',' {
            if decimal.is_some() || thousands.is_some() {
                if Some(c) == decimal {
                    // A decimal separator before a thousands one, or two of them: give up.
                    if thousands_found || decimal_found {
                        return text;
                    }

                    decimal_found = true;
                } else if Some(c) == thousands {
                    if digits != 3 {
                        return text;
                    }

                    thousands_found = true;
                }
            } else if let Some(first) = ambiguous {
                if c == first {
                    thousands = Some(first);
                    thousands_found = true;
                    decimal = Some(other(c));
                } else {
                    decimal = Some(first);
                    decimal_found = true;
                    thousands = Some(c);
                    thousands_found = true;
                }
            } else if (at == 1 && chars[0] == '0') || digits != 3 {
                decimal = Some(c);
                decimal_found = true;
                thousands = Some(other(c));
            } else {
                ambiguous = Some(c);
            }
        }

        digits = 0;
    }

    // Undecided: the C locale's.
    let decimal = decimal.unwrap_or('.');
    let thousands = thousands.unwrap_or(other(decimal));

    text.chars().filter(|c| *c != thousands).map(|c| if c == decimal { '.' } else { c }).collect()
}

/// The number in `text`, or 0 if it is not one.
fn parse_number(text: &str) -> f64 {
    text.parse().unwrap_or(0.0)
}

/// Compares ignoring case, as `wxString::CmpNoCase` does.
fn cmp_no_case(a: &str, b: &str) -> Ordering {
    a.chars().map(lower).cmp(b.chars().map(lower))
}

fn eq_no_case(a: &str, b: &str) -> bool {
    cmp_no_case(a, b) == Ordering::Equal
}

fn lower(c: char) -> char {
    let mut lower = c.to_lowercase();

    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> (String, String, String) {
        let s = split_value(text);
        (s.beginning, s.digits, s.end)
    }

    #[test]
    fn splitting() {
        let s = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
        assert_eq!(split("4K7"), s("", "4.7", "K"));
        assert_eq!(split("10uF"), s("", "10", "uF"));
        // As in KiCad, a leading SI letter followed only by digits is read as the decimal point.
        assert_eq!(split("R12"), s("", ".12", "R"));
        assert_eq!(split("TL072"), s("T", ".072", "L"));
        assert_eq!(split("XY12"), s("XY", "12", ""));
        assert_eq!(split("abc"), s("abc", "", ""));
        assert_eq!(split("1,000.5V"), s("", "1,000.5", "V"));
    }

    #[test]
    fn separators() {
        assert_eq!(convert_separators("1,000.5"), "1000.5");
        assert_eq!(convert_separators("1.000,5"), "1000.5");
        assert_eq!(convert_separators("0,5"), "0.5");
        assert_eq!(convert_separators("1,5"), "1.5");
        assert_eq!(convert_separators("1,000"), "1000");
    }

    #[test]
    fn values() {
        assert_eq!(value_cmp("470", "4K7"), Ordering::Less);
        assert_eq!(value_cmp("100nF", "1uF"), Ordering::Less);
        assert_eq!(value_cmp("10k", "10K"), Ordering::Equal);
        assert_eq!(value_cmp("C", "R"), Ordering::Less);
        assert_eq!(value_cmp("2x", "2y"), Ordering::Less);
        assert_eq!(value_cmp("1mils", "1in"), Ordering::Less);
    }
}
