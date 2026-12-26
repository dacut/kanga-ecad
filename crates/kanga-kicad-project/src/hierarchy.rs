//! The sheet hierarchy and its ordering.

use {
    kanga_kicad_common::{Uuid, str_num_cmp},
    kanga_kicad_schematic::InstancePath,
    std::cmp::Ordering,
};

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

impl SheetPath {
    /// About how much memory this takes, with the lists and sets that it is in, and copies of it
    /// that are there while others are looked at.
    pub(crate) fn memory(&self) -> usize {
        let texts = [&self.file, &self.name, &self.page].map(String::len);
        1_000 + 4 * (path_memory(&self.path) + texts.iter().sum::<usize>())
    }
}

/// How much memory the steps of a path take.
pub(crate) fn path_memory(path: &InstancePath) -> usize {
    size_of_val(path.0.as_slice())
}

/// Removes a leading nil UUID, which stands for KiCad's virtual root above the top-level sheets
/// (KiCad's `SCHEMATIC::NormalizeInstancePath`).
pub fn strip_virtual_root(path: &InstancePath) -> &[Uuid] {
    match path.0.split_first() {
        Some((first, rest)) if first.is_nil() => rest,
        _ => &path.0,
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
        (Err(_), Err(_)) => str_num_cmp(a, b, false),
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
