//! String comparison as KiCad does it.

use std::cmp::Ordering;

/// Compares strings as KiCad's `StrNumCmp` does: runs of ASCII digits compare as numbers, so
/// `R2` comes before `R10`. With `ignore_case`, letters compare by their upper-case forms.
///
/// This follows KiCad's quirk of also skipping the character after a run of digits once the
/// numbers are equal and that character has been compared, and its wrapping arithmetic on very
/// long numbers.
///
/// ```
/// use {kanga_kicad_common::str_num_cmp, std::cmp::Ordering};
///
/// assert_eq!(str_num_cmp("R2", "R10", false), Ordering::Less);
/// assert_eq!(str_num_cmp("u1", "U1", true), Ordering::Equal);
/// assert_eq!(str_num_cmp("u1", "U1", false), Ordering::Greater);
/// ```
pub fn str_num_cmp(a: &str, b: &str, ignore_case: bool) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (mut i, mut j) = (0, 0);

    while i < a.len() && j < b.len() {
        let (mut c1, mut c2) = (a[i], b[j]);

        if c1.is_ascii_digit() && c2.is_ascii_digit() {
            let read_number = |chars: &[char], pos: &mut usize| {
                let mut n: i32 = 0;

                while *pos < chars.len() && chars[*pos].is_ascii_digit() {
                    n = n.wrapping_mul(10).wrapping_add(chars[*pos] as i32 - '0' as i32);
                    *pos += 1;
                }

                n
            };

            let n1 = read_number(&a, &mut i);
            let n2 = read_number(&b, &mut j);

            match n1.cmp(&n2) {
                Ordering::Equal => {}
                other => return other,
            }

            c1 = a.get(i).copied().unwrap_or('\0');
            c2 = b.get(j).copied().unwrap_or('\0');
        }

        if ignore_case {
            c1 = upper(c1);
            c2 = upper(c2);
        }

        match c1.cmp(&c2) {
            Ordering::Equal => {}
            other => return other,
        }

        if i < a.len() {
            i += 1;
        }

        if j < b.len() {
            j += 1;
        }
    }

    match (i < a.len(), j < b.len()) {
        (false, true) => Ordering::Less,
        (true, false) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// The upper-case form of `c` when it is a single character (as `towupper` gives), else `c`.
fn upper(c: char) -> char {
    let mut upper = c.to_uppercase();

    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_case() {
        assert_eq!(str_num_cmp("A2", "A10", false), Ordering::Less);
        assert_eq!(str_num_cmp("A", "A1", false), Ordering::Less);
        assert_eq!(str_num_cmp("x", "x", false), Ordering::Equal);
        assert_eq!(str_num_cmp("01", "1", false), Ordering::Equal);
        assert_eq!(str_num_cmp("b", "A", false), Ordering::Greater);
        assert_eq!(str_num_cmp("a", "B", true), Ordering::Less);
        assert_eq!(str_num_cmp("a", "B", false), Ordering::Greater);
        assert_eq!(str_num_cmp("ß", "SS", true), Ordering::Greater);
    }
}
