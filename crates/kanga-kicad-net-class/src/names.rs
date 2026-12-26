//! Sets of the names of net classes.

use {
    kanga_kicad_common::Budget,
    std::{
        collections::{BTreeSet, HashMap},
        sync::Arc,
    },
};

/// The names of the classes that something is in. Copies share the names, since all members of a bus
/// and everything in a rule area can have the same.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClassNames(Option<Arc<BTreeSet<Arc<str>>>>);

impl ClassNames {
    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The names, in order.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().flat_map(|names| names.iter()).map(|name| &**name)
    }

    /// Adds the names in `other`, if `budget` is enough for that. The result is shared with one of
    /// the two if it has the same names.
    pub fn merge(&mut self, other: &Self, budget: &Budget) {
        match (&mut self.0, &other.0) {
            (_, None) => {}
            (None, Some(_)) => self.clone_from(other),
            (Some(names), Some(others)) => {
                if Arc::ptr_eq(names, others) || others.is_subset(names) {
                    return;
                }
                if names.is_subset(others) {
                    names.clone_from(others);
                } else if budget
                    .spend_each(names.len() + others.len(), 2 * size_of::<Arc<str>>())
                    .is_ok()
                {
                    Arc::make_mut(names).extend(others.iter().cloned());
                }
            }
        }
    }

    /// What tells whether two sets are shared, as long as both exist.
    pub(crate) fn address(&self) -> Option<usize> {
        self.0.as_ref().map(|names| Arc::as_ptr(names) as usize)
    }
}

impl<T: Into<Arc<str>>> FromIterator<T> for ClassNames {
    fn from_iter<I: IntoIterator<Item = T>>(names: I) -> Self {
        let names: BTreeSet<Arc<str>> = names.into_iter().map(Into::into).collect();
        Self((!names.is_empty()).then(|| Arc::new(names)))
    }
}

/// Merges sets of names, and shares the result between those that merge the same.
#[derive(Clone, Debug, Default)]
pub struct ClassNamesMerger {
    /// The results, by the addresses of the two sets. Both are kept, so that nothing else gets their
    /// addresses.
    merged: HashMap<(Option<usize>, Option<usize>), [ClassNames; 3]>,
}

impl ClassNamesMerger {
    /// Adds the names in `other` to `names`, like [`ClassNames::merge`].
    pub fn merge(&mut self, names: &mut ClassNames, other: &ClassNames, budget: &Budget) {
        if names.is_empty() || other.is_empty() {
            names.merge(other, budget);
            return;
        }
        let merged = self.merged.entry((names.address(), other.address())).or_insert_with(|| {
            let mut merged = names.clone();
            merged.merge(other, budget);
            [names.clone(), other.clone(), merged]
        });
        names.clone_from(&merged[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> ClassNames {
        names.iter().copied().collect()
    }

    #[test]
    fn merging() {
        let (a, b, ab) = (names(&["A"]), names(&["B"]), names(&["B", "A", "B"]));
        assert_eq!(ab.iter().collect::<Vec<_>>(), ["A", "B"]);
        assert!(names(&[]).is_empty() && !a.is_empty());
        assert_eq!(names(&[]), ClassNames::default());

        let merge = |first: &ClassNames, second: &ClassNames| {
            let mut merged = first.clone();
            merged.merge(second, &Budget::unlimited());
            merged
        };
        assert_eq!(merge(&a, &b), ab);
        for (first, second) in [(&a, &ab), (&ab, &a), (&ab, &names(&[])), (&names(&[]), &ab)] {
            assert_eq!(merge(first, second).address(), ab.address());
        }

        let mut merger = ClassNamesMerger::default();
        let (mut first, mut second) = (a.clone(), a.clone());
        merger.merge(&mut first, &b, &Budget::unlimited());
        merger.merge(&mut second, &b, &Budget::unlimited());
        assert_eq!((&first, first.address()), (&ab, second.address()));
    }
}
