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
/// This counts what is made, whether or not it is still there later, and only roughly.
#[derive(Debug)]
pub struct Budget {
    limit: u64,
    spent: AtomicU64,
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
        Self { limit: bytes, spent: AtomicU64::new(0) }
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

    fn add(&self, bytes: u64) -> Result<(), OverBudget> {
        let add = |spent: u64| spent.saturating_add(bytes);
        self.spent.update(Ordering::Relaxed, Ordering::Relaxed, add);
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
        self.spent.load(Ordering::Relaxed)
    }
}

/// The copy has a budget of its own, of which as much is spent.
impl Clone for Budget {
    fn clone(&self) -> Self {
        Self { limit: self.limit, spent: self.spent().into() }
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
}
