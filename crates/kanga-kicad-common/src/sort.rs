//! Sorting with KiCad's comparisons.

use std::cmp::Ordering;

/// Sorts `items` stably with `compare`, which need not be a total order.
///
/// Several of KiCad's comparisons (such as how it orders component values) are not: two values
/// can each equal a third without equalling each other. The standard library's sorts may panic
/// on such a comparison; this merge sort never does, and orders consistent input as a stable
/// sort would.
///
/// ```
/// use kanga_kicad_common::sort_leniently;
///
/// // Not a total order: everything is "equal" to 0, which ties 1 with 2.
/// let mut values = [2, 0, 1, 0, 2];
/// sort_leniently(&mut values, |a, b| if *a == 0 || *b == 0 { std::cmp::Ordering::Equal } else { a.cmp(b) });
/// assert_eq!(values.len(), 5);
///
/// let mut words = ["b", "a", "c"];
/// sort_leniently(&mut words, |a, b| a.cmp(b));
/// assert_eq!(words, ["a", "b", "c"]);
/// ```
pub fn sort_leniently<T: Clone>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    if items.len() < 2 {
        return;
    }

    let mut buffer = items.to_vec();
    merge_sort(items, &mut buffer, &mut compare);
}

/// Sorts `items`, using `buffer` (a copy of the same length) as scratch space.
fn merge_sort<T: Clone>(
    items: &mut [T],
    buffer: &mut [T],
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    let len = items.len();

    if len < 2 {
        return;
    }

    let middle = len / 2;
    {
        let (left, right) = items.split_at_mut(middle);
        let (left_buffer, right_buffer) = buffer.split_at_mut(middle);
        merge_sort(left, left_buffer, compare);
        merge_sort(right, right_buffer, compare);
    }

    buffer[..len].clone_from_slice(items);
    let (left, right) = buffer[..len].split_at(middle);
    let (mut i, mut j) = (0, 0);

    for slot in items.iter_mut() {
        // Taking from the left on ties keeps the sort stable.
        let take_left =
            j >= right.len() || (i < left.len() && compare(&right[j], &left[i]) != Ordering::Less);

        if take_left {
            slot.clone_from(&left[i]);
            i += 1;
        } else {
            slot.clone_from(&right[j]);
            j += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_total() {
        let mut pairs = [(2, 'a'), (1, 'b'), (2, 'c'), (1, 'd'), (0, 'e')];
        sort_leniently(&mut pairs, |a, b| a.0.cmp(&b.0));
        assert_eq!(pairs, [(0, 'e'), (1, 'b'), (1, 'd'), (2, 'a'), (2, 'c')]);
    }

    #[test]
    fn inconsistent_comparisons_do_not_panic() {
        // An order that is not even antisymmetric.
        let mut values: Vec<u32> = (0..500).map(|n| (n * 7919) % 101).collect();
        sort_leniently(
            &mut values,
            |a, b| if (a + b) % 3 == 0 { Ordering::Less } else { b.cmp(a) },
        );
        assert_eq!(values.len(), 500);
    }
}
