//! Root budget vector (`docs/ade-spec.md` v2.2 §3 Domain 6 B11, T6.3).

use serde::{Deserialize, Serialize};

/// Budget of one root work item, shared by its whole attempt tree. Arithmetic is component-wise
/// and checked: an operation that would leave the `u64` range fails as a whole.
///
/// `tokens` has no serde default, so a budget without a token limit does not decode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootBudget {
    #[serde(default)]
    pub turns: u64,
    pub tokens: u64,
    #[serde(default)]
    pub active_wall_ms: u64,
    #[serde(default)]
    pub spawns: u64,
    #[serde(default)]
    pub teammate_calls: u64,
}

impl RootBudget {
    pub const ZERO: Self = Self {
        turns: 0,
        tokens: 0,
        active_wall_ms: 0,
        spawns: 0,
        teammate_calls: 0,
    };

    fn zip(self, other: Self, f: impl Fn(u64, u64) -> Option<u64>) -> Option<Self> {
        Some(Self {
            turns: f(self.turns, other.turns)?,
            tokens: f(self.tokens, other.tokens)?,
            active_wall_ms: f(self.active_wall_ms, other.active_wall_ms)?,
            spawns: f(self.spawns, other.spawns)?,
            teammate_calls: f(self.teammate_calls, other.teammate_calls)?,
        })
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.zip(other, u64::checked_add)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.zip(other, u64::checked_sub)
    }

    pub fn saturating_add(self, other: Self) -> Self {
        self.zip(other, |a, b| Some(a.saturating_add(b)))
            .unwrap_or(self)
    }

    pub fn saturating_sub(self, other: Self) -> Self {
        self.zip(other, |a, b| Some(a.saturating_sub(b)))
            .unwrap_or(Self::ZERO)
    }

    /// Component-wise `<=`.
    pub fn fits_within(self, limit: Self) -> bool {
        limit.checked_sub(self).is_some()
    }

    /// Component-wise floor division; `parts == 0` yields an empty budget.
    pub fn split(self, parts: u64) -> Self {
        let parts = Self {
            turns: parts,
            tokens: parts,
            active_wall_ms: parts,
            spawns: parts,
            teammate_calls: parts,
        };
        self.zip(parts, u64::checked_div).unwrap_or(Self::ZERO)
    }

    /// Name of the first component in which `self` exceeds `limit`.
    pub fn first_excess(self, limit: Self) -> Option<&'static str> {
        [
            ("turns", self.turns, limit.turns),
            ("tokens", self.tokens, limit.tokens),
            ("active_wall_ms", self.active_wall_ms, limit.active_wall_ms),
            ("spawns", self.spawns, limit.spawns),
            ("teammate_calls", self.teammate_calls, limit.teammate_calls),
        ]
        .into_iter()
        .find(|(_, need, have)| need > have)
        .map(|(name, _, _)| name)
    }
}

/// What a budget reservation pays for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BudgetTurnKind {
    /// Turn of a root attempt.
    Coding,
    /// Turn of a delegated child attempt.
    Worker,
    /// Read-only cross-review of an attempt.
    Review,
    /// Read-only teammate consultation (v2.2 B19).
    Teammate,
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: RootBudget = RootBudget {
        turns: 2,
        tokens: 10,
        active_wall_ms: 7,
        spawns: 3,
        teammate_calls: 1,
    };

    #[test]
    fn arithmetic_fails_closed_in_every_component() {
        for i in 0..5 {
            let mut one = RootBudget::ZERO;
            *[
                &mut one.turns,
                &mut one.tokens,
                &mut one.active_wall_ms,
                &mut one.spawns,
                &mut one.teammate_calls,
            ][i] = 1;
            assert_eq!(RootBudget::ZERO.checked_sub(one), None);
            assert_eq!(RootBudget::ZERO.saturating_sub(one), RootBudget::ZERO);
            let mut max = RootBudget::ZERO;
            *[
                &mut max.turns,
                &mut max.tokens,
                &mut max.active_wall_ms,
                &mut max.spawns,
                &mut max.teammate_calls,
            ][i] = u64::MAX;
            assert_eq!(max.checked_add(one), None);
            assert!(!one.fits_within(RootBudget::ZERO));
            assert!(one.first_excess(RootBudget::ZERO).is_some());
        }
        assert_eq!(B.checked_sub(B), Some(RootBudget::ZERO));
        assert!(B.fits_within(B));
    }

    #[test]
    fn split_never_exceeds_the_whole() {
        for parts in 1..5u64 {
            let sum = (0..parts).fold(RootBudget::ZERO, |acc, _| {
                acc.checked_add(B.split(parts)).unwrap()
            });
            assert!(sum.fits_within(B));
        }
        assert_eq!(B.split(0), RootBudget::ZERO);
    }

    #[test]
    fn token_limit_is_mandatory_on_the_wire() {
        assert!(serde_json::from_str::<RootBudget>(r#"{"turns":1}"#).is_err());
        assert_eq!(serde_json::from_str::<RootBudget>(r#"{"tokens":1}"#).unwrap().tokens, 1);
    }
}
