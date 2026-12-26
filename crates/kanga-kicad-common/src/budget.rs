//! Limits on the use of memory.

use std::{
    error::Error,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

/// How much memory something can use.
///
/// Small files can ask for a lot: text variables that contain others many times over, or a large
/// symbol that is placed many times. What makes such things [spends](Self::spend) from a budget
/// first, and stops when that fails. From then on it always does, so that whoever is not told of it
/// can [check](Self::check) at the end whether all is there.
///
/// This counts what is made, whether or not it is still there later, and only roughly. What is only
/// there while something else is made, such as a copy of a text that is being read, is
/// [lent](Self::lend) instead, until the [`Loan`] is dropped.
#[derive(Debug)]
pub struct Budget {
    limit: u64,

    /// How much was spent, besides what was lent.
    spent: AtomicU64,

    /// How much is lent now.
    lent: AtomicU64,

    /// The most that was lent at a time, which counts as spent too.
    most_lent: AtomicU64,
}

/// Whoever spends or borrows something first adds it, and then looks at what all have added. With this,
/// all threads agree on the order of that, so the one that adds too much always sees it.
const ORDER: Ordering = Ordering::SeqCst;

/// What is [lent](Budget::lend) from a [`Budget`]. It is given back when this is dropped.
#[derive(Debug)]
#[must_use = "what is lent is given back at once if this is not kept"]
pub struct Loan<'a> {
    budget: &'a Budget,
    bytes: u64,
}

impl Drop for Loan<'_> {
    fn drop(&mut self) {
        let less = |lent: u64| lent.saturating_sub(self.bytes);
        self.budget.lent.update(ORDER, ORDER, less);
    }
}

/// More memory would be used than a [`Budget`] allows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverBudget {
    /// How many bytes it allows.
    pub limit: u64,
}

impl Budget {
    /// A budget of some number of bytes.
    pub const fn new(bytes: u64) -> Self {
        Self {
            limit: bytes,
            spent: AtomicU64::new(0),
            lent: AtomicU64::new(0),
            most_lent: AtomicU64::new(0),
        }
    }

    /// A budget that is never exceeded.
    pub const fn unlimited() -> Self {
        Self::new(u64::MAX)
    }

    /// Uses up some of the budget. If this fails, nothing that needs the bytes should be made.
    pub fn spend(&self, bytes: usize) -> Result<(), OverBudget> {
        self.spend_all([bytes])
    }

    /// Uses up what a number of things take that are the same size. Unlike their product, this cannot
    /// overflow.
    pub fn spend_each(&self, count: usize, bytes: usize) -> Result<(), OverBudget> {
        self.add((count as u64).saturating_mul(bytes as u64))
    }

    /// Uses up what several things take together. Unlike their sum, this cannot overflow.
    pub fn spend_all(&self, bytes: impl IntoIterator<Item = usize>) -> Result<(), OverBudget> {
        self.add(bytes.into_iter().fold(0, |sum: u64, bytes| sum.saturating_add(bytes as u64)))
    }

    /// Adds something to a list, if there is memory for it. Unlike [`Vec::push`], this makes room for
    /// one thing at first, and then for twice as many each time. All of the room is used up, whether
    /// or not something is in it, and lists for which there is more are copied. What is in `item`
    /// itself is not counted.
    pub fn push<T>(&self, list: &mut Vec<T>, item: T) -> Result<(), OverBudget> {
        self.check()?;

        if list.len() == list.capacity() {
            // The old room is there until everything is in the new.
            let _old = self.lend(size_of_val(list.as_slice()))?;
            let more = list.len().max(1);
            self.spend_each(more, size_of::<T>())?;
            list.reserve_exact(more);
        }

        list.push(item);
        Ok(())
    }

    /// Reserves what something takes for as long as the loan is kept. The same memory does for all
    /// that comes after another, so only the most that is lent at a time is used up, by all threads
    /// together. If this fails, nothing that needs the bytes should be made.
    pub fn lend(&self, bytes: usize) -> Result<Loan<'_>, OverBudget> {
        let loan = Loan { budget: self, bytes: bytes as u64 };
        let more = |lent: u64| lent.saturating_add(loan.bytes);
        let lent = more(self.lent.update(ORDER, ORDER, more));
        self.most_lent.fetch_max(lent, ORDER);
        self.check()?;
        Ok(loan)
    }

    /// [Lends](Self::lend) what it takes to read a text, such as to replace what is escaped in it:
    /// some copies, or a list of its characters.
    pub fn lend_for_text(&self, text: &str) -> Result<Loan<'_>, OverBudget> {
        self.lend(text.len().saturating_mul(8))
    }

    fn add(&self, bytes: u64) -> Result<(), OverBudget> {
        let add = |spent: u64| spent.saturating_add(bytes);
        self.spent.update(ORDER, ORDER, add);
        self.check()
    }

    /// How many bytes can be spent in all, or `u64::MAX` if there is no limit.
    pub const fn limit(&self) -> u64 {
        self.limit
    }

    /// Whether everything so far was within the budget.
    pub fn check(&self) -> Result<(), OverBudget> {
        let limit = self.limit;
        if self.spent() > limit { Err(OverBudget { limit }) } else { Ok(()) }
    }

    /// Whether something was not within the budget.
    pub fn is_exceeded(&self) -> bool {
        self.check().is_err()
    }

    /// How many bytes were spent, or would have been.
    pub fn spent(&self) -> u64 {
        self.spent.load(ORDER).saturating_add(self.most_lent.load(ORDER))
    }
}

/// The copy has a budget of its own, of which as much is spent, but nothing is lent.
impl Clone for Budget {
    fn clone(&self) -> Self {
        Self {
            limit: self.limit,
            spent: self.spent.load(ORDER).into(),
            lent: AtomicU64::new(0),
            most_lent: self.most_lent.load(ORDER).into(),
        }
    }
}

/// Budgets are equal if they allow the same, whatever was spent.
impl PartialEq for Budget {
    fn eq(&self, other: &Self) -> bool {
        self.limit == other.limit
    }
}

impl Eq for Budget {}

impl fmt::Display for OverBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "this takes more than the {} bytes of memory that are allowed", self.limit)
    }
}

impl Error for OverBudget {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spending() {
        let budget = Budget::new(10);
        assert_eq!((budget.spend(4), budget.spend(6), budget.check()), (Ok(()), Ok(()), Ok(())));

        let copy = budget.clone();
        let over = Err(OverBudget { limit: 10 });
        assert_eq!((budget.spend(1), budget.spend(0), budget.check()), (over, over, over));
        assert!(budget.is_exceeded() && !copy.is_exceeded());
        assert_eq!((budget.spent(), copy.spent()), (11, 10));

        // Too much does not start again from zero.
        assert!(budget.spend(usize::MAX).is_err() && budget.spend(usize::MAX).is_err());
        let unlimited = Budget::unlimited();
        assert!(unlimited.spend(usize::MAX).is_ok() && unlimited.spend(usize::MAX).is_ok());

        let budget = Budget::new(20);
        assert_eq!((budget.spend_each(2, 5), budget.spend_all([4, 6])), (Ok(()), Ok(())));
        assert_eq!(budget.spent(), 20);
        for spend in [
            |budget: &Budget| budget.spend_each(usize::MAX, usize::MAX),
            |budget: &Budget| budget.spend_all([usize::MAX, 2]),
        ] {
            assert!(spend(&Budget::new(20)).is_err());
        }
    }

    #[test]
    fn pushing() {
        let budget = Budget::new(100);
        let mut list: Vec<u64> = Vec::new();
        let mut spent = Vec::new();
        for item in 0..5 {
            budget.push(&mut list, item).unwrap();
            assert_eq!(list.capacity(), (item as usize + 1).next_power_of_two());
            spent.push(budget.spent());
        }
        // The room for all of them, and the most that was copied.
        assert_eq!(spent, [8, 16 + 8, 32 + 16, 32 + 16, 64 + 32]);

        for item in 5..8 {
            budget.push(&mut list, item).unwrap();
        }
        assert!(budget.push(&mut list, 8).is_err() && budget.is_exceeded());
        assert_eq!((list, budget.spent() > 100), ((0..8).collect(), true));
    }

    #[test]
    fn lending() {
        // One after the other: only the largest counts.
        let budget = Budget::new(20);
        for bytes in [5, 8, 6] {
            assert!(budget.lend(bytes).is_ok());
        }
        assert_eq!((budget.spend(12), budget.spent()), (Ok(()), 20));

        let copy = budget.clone();
        assert!(copy.lend(8).is_ok() && copy.lend_for_text("a").is_ok());
        assert!(copy.lend(9).is_err() && !budget.is_exceeded());
        assert!(budget.lend(usize::MAX).is_err() && budget.lend(0).is_err());

        // At the same time: they add up.
        let budget = Budget::new(20);
        let first = budget.lend(6).unwrap();
        let second = budget.lend(5).unwrap();
        assert_eq!(budget.spent(), 11);
        drop(first);
        let third = budget.lend(6).unwrap();
        assert_eq!((budget.spent(), budget.clone().lend(11).is_ok()), (11, true));
        assert!(budget.lend(10).is_err());
        drop((second, third));

        // What did not fit is not lent.
        assert_eq!(budget.lent.load(ORDER), 0);
    }

    #[test]
    fn lending_to_threads() {
        let budget = Budget::unlimited();
        let all_have_one = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let loan = budget.lend(10);
                    all_have_one.wait();
                    drop(loan);
                });
            }
        });
        assert_eq!((budget.spent(), budget.lent.load(ORDER)), (40, 0));

        // Of loans and spending that are too much together, not all succeed.
        for _ in 0..1_000 {
            let budget = Budget::new(39);
            let all_tried = std::sync::Barrier::new(4);
            let succeeded = std::thread::scope(|scope| {
                let tries = [0, 1, 2, 3].map(|index| {
                    let (budget, all_tried) = (&budget, &all_tried);
                    scope.spawn(move || {
                        let loan = (index > 0).then(|| budget.lend(10));
                        let is_ok = loan
                            .as_ref()
                            .map_or_else(|| budget.spend(10).is_ok(), |loan| loan.is_ok());
                        all_tried.wait();
                        is_ok
                    })
                });
                tries.map(|thread| thread.join().unwrap()).iter().filter(|is_ok| **is_ok).count()
            });
            assert!(succeeded < 4 && budget.is_exceeded());
        }
    }
}
