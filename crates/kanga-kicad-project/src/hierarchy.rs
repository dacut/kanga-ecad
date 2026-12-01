//! The sheet hierarchy and its ordering.

use {kanga_kicad_schematic::InstancePath, std::cmp::Ordering};

/// One use of a schematic file in the hierarchy (KiCad's `SCH_SHEET_PATH`).
///
/// A file used by several sheets appears once per use, each with its own path, so its symbols
/// can have different references in each.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetPath {
    /// The UUIDs of the sheets from the top: the top-level schematic's UUID, then each sheet's.
    /// Instance data of items in this use is keyed by this path.
    pub path: InstancePath,

    /// The schematic file, relative to the project directory.
    pub file: String,

    /// The sheet's name.
    pub name: String,

    /// The page number.
    pub page: String,

    /// The position in depth-first order through the whole project, starting at 1, used to
    /// order pages with equal numbers.
    pub virtual_page: usize,
}

/// Removes a leading nil UUID, which stands for KiCad's virtual root above the top-level sheets
/// (KiCad's `SCHEMATIC::NormalizeInstancePath`).
pub(crate) fn strip_virtual_root(path: &InstancePath) -> InstancePath {
    match path.0.split_first() {
        Some((first, rest)) if first.is_nil() => InstancePath(rest.to_vec()),
        _ => path.clone(),
    }
}

/// Orders sheet paths as KiCad's `SCH_SHEET_LIST::SortByPageNumbers` does: by page number, then
/// by depth-first position. (KiCad finally breaks ties by an internal hash; the path's UUIDs are
/// used here instead.)
pub(crate) fn compare_sheet_paths(a: &SheetPath, b: &SheetPath) -> Ordering {
    compare_page_numbers(&a.page, &b.page)
        .then(a.virtual_page.cmp(&b.virtual_page))
        .then_with(|| a.path.cmp(&b.path))
}

/// Compares page numbers as KiCad's `SCH_SHEET::ComparePageNum` does: integers numerically and
/// before anything else, then other text in natural order.
///
/// Different text for the same number (`1` and `01`) compares as equal, so that their position in
/// the hierarchy decides. KiCad's version calls each greater than the other, which is not an
/// ordering (and would make sorting fail).
pub fn compare_page_numbers(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }

    match (a.parse::<i64>(), b.parse::<i64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => natural_compare(a, b),
    }
}

/// KiCad's `StrNumCmp` (case-sensitive): runs of digits compare as numbers.
///
/// This follows KiCad's quirk of also skipping the character after a run of digits once the
/// numbers are equal and that character has been compared.
fn natural_compare(a: &str, b: &str) -> Ordering {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_numbers() {
        assert_eq!(compare_page_numbers("2", "10"), Ordering::Less);
        assert_eq!(compare_page_numbers("10", "A"), Ordering::Less);
        assert_eq!(compare_page_numbers("B", "3"), Ordering::Greater);
        assert_eq!(compare_page_numbers("A2", "A10"), Ordering::Less);
        assert_eq!(compare_page_numbers("A", "A1"), Ordering::Less);
        assert_eq!(compare_page_numbers("x", "x"), Ordering::Equal);
        assert_eq!(compare_page_numbers("01", "1"), Ordering::Equal);
        assert_eq!(compare_page_numbers("1", "01"), Ordering::Equal);

        // A total order, so sorting with it works.
        let mut pages = ["01", "1", "A", "001", "2", "B1", "1", "02"];
        pages.sort_by(|a, b| compare_page_numbers(a, b));
        assert_eq!(pages, ["01", "1", "001", "1", "2", "02", "A", "B1"]);
    }
}
