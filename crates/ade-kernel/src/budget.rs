//! Root budget accounting (`docs/ade-spec.md` v2.2 §3 Domain 6 B11~B14, T6.3).
//!
//! [`BudgetBook`] is a pure fold over persisted events. The live kernel and both recovery readers
//! advance it with the same [`BudgetBook::apply`], so a restart cannot restore spent budget.
//! Nothing here mutates a balance without an event.

use std::collections::BTreeMap;

use ade_proto::{AttemptId, BudgetTurnKind, EventEnvelope, KernelDomainEvent, RootBudget, WorkItemId};

/// Per-turn ceilings. A turn reserves them in full before it starts. The wall clock is only a
/// backstop: `server/turn_watch.rs` ends a turn that is stuck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnCaps {
    pub tokens: u64,
    pub coding_wall_ms: u64,
    /// Delegated workers and reviews.
    pub assist_wall_ms: u64,
}

const HOUR_MS: u64 = 3_600_000;

/// Active wall clock one attempt may use over all of its turns.
pub const ATTEMPT_WALL_MS: u64 = 30 * 24 * HOUR_MS;

/// Turns one attempt may use.
pub const ATTEMPT_MAX_TURNS: u32 = 500;

impl Default for TurnCaps {
    fn default() -> Self {
        Self {
            tokens: 200_000,
            coding_wall_ms: 24 * HOUR_MS,
            assist_wall_ms: 24 * HOUR_MS,
        }
    }
}

/// Default budget of a root work item, and total of one dispatch plan (B13). It is a runaway
/// guard, not a plan: subscriptions already meter normal use.
pub const ROOT_BUDGET_DEFAULT: RootBudget = RootBudget {
    turns: 10_000,
    tokens: 2_000_000_000,
    active_wall_ms: 90 * 24 * HOUR_MS,
    spawns: 400,
    teammate_calls: 1_000,
};

/// B14: autonomous turns without progress before the attempt stops and waits for a human.
/// Research and coordination turns change no file, so this only catches a real loop.
pub const MAX_CONSECUTIVE_FAILURES: u32 = 50;

/// A turn the kernel has admitted and paid for. The driver must stop at `wall_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmittedTurn {
    pub reservation_id: u64,
    pub wall_ms: u64,
}

/// Measured result of one turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnUsage {
    /// `None` when the driver reported no usage; the whole reservation is charged then.
    pub tokens: Option<u64>,
    pub active_wall_ms: u64,
    pub tree_oid: Option<String>,
}

/// B14 progress tracker of one attempt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoProgress {
    last_autonomous_tree: Option<String>,
    failures: u32,
}

impl NoProgress {
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Folds the end of one autonomous turn. A turn whose tree is unknown proves nothing either
    /// way and leaves the tracker unchanged. Alternating trees never count as failures; the
    /// `turns` budget still ends such a run.
    fn autonomous_turn_ended(&mut self, tree_oid: Option<&str>, new_deliverable: bool) {
        let Some(tree) = tree_oid else {
            if new_deliverable {
                self.failures = 0;
            }
            return;
        };
        let stalled = !new_deliverable && self.last_autonomous_tree.as_deref() == Some(tree);
        self.failures = if stalled {
            self.failures.saturating_add(1)
        } else {
            0
        };
        self.last_autonomous_tree = Some(tree.to_string());
    }

    /// Value after a turn with this outcome, without changing `self`.
    pub(crate) fn after_turn(
        &self,
        autonomous: bool,
        tree_oid: Option<&str>,
        new_deliverable: bool,
    ) -> Self {
        let mut next = self.clone();
        if autonomous {
            next.autonomous_turn_ended(tree_oid, new_deliverable);
        } else {
            next = Self::default();
        }
        next
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reservation {
    pub id: u64,
    pub attempt_id: AttemptId,
    pub kind: BudgetTurnKind,
    pub autonomous: bool,
    pub amount: RootBudget,
    /// Process-local: a driver took the turn. Replayed reservations count as started.
    started: bool,
}

#[derive(Clone, Debug, Default)]
struct RootAccount {
    issued: RootBudget,
    /// Settled balance (`μ` in T6.3). Open reservations are not subtracted here.
    balance: RootBudget,
    open: BTreeMap<u64, Reservation>,
}

/// Part of a reservation that settlement may hand back. `turns` is spent at admission.
fn refundable(amount: RootBudget) -> RootBudget {
    RootBudget { turns: 0, ..amount }
}

impl RootAccount {
    fn held(&self) -> RootBudget {
        self.open.values().fold(RootBudget::ZERO, |acc, r| {
            acc.saturating_add(refundable(r.amount))
        })
    }

    fn available(&self) -> RootBudget {
        self.balance.saturating_sub(self.held())
    }
}

#[derive(Clone, Debug)]
struct PlanAccount {
    digest: [u8; 32],
    budget: RootBudget,
    allocated: RootBudget,
}

#[derive(Clone, Debug, Default)]
pub struct BudgetBook {
    roots: BTreeMap<WorkItemId, RootAccount>,
    plans: BTreeMap<u64, PlanAccount>,
    last_reservation_id: u64,
}

impl BudgetBook {
    pub fn available(&self, root: WorkItemId) -> RootBudget {
        self.roots
            .get(&root)
            .map_or(RootBudget::ZERO, RootAccount::available)
    }

    /// Initial budget plus all authenticated top-ups. `issued.spawns` is `IssuedSpawnBudget` (T3).
    pub fn issued(&self, root: WorkItemId) -> RootBudget {
        self.roots.get(&root).map_or(RootBudget::ZERO, |a| a.issued)
    }

    pub fn available_by_root(&self) -> BTreeMap<WorkItemId, RootBudget> {
        self.roots.iter().map(|(w, a)| (*w, a.available())).collect()
    }

    pub fn next_reservation_id(&self) -> u64 {
        self.last_reservation_id.saturating_add(1)
    }

    pub fn next_plan_id(&self) -> u64 {
        self.plans
            .last_key_value()
            .map_or(1, |(id, _)| id.saturating_add(1))
    }

    /// Part of the plan total not yet given to a root work item.
    pub fn plan_remaining(&self, plan_id: u64) -> Option<RootBudget> {
        self.plans
            .get(&plan_id)
            .map(|p| p.budget.saturating_sub(p.allocated))
    }

    pub fn plan_digest(&self, plan_id: u64) -> Option<[u8; 32]> {
        self.plans.get(&plan_id).map(|p| p.digest)
    }

    pub(crate) fn reservation(&self, root: WorkItemId, id: u64) -> Option<&Reservation> {
        self.roots.get(&root)?.open.get(&id)
    }

    pub(crate) fn open_reservations(&self, attempt_id: AttemptId) -> Vec<Reservation> {
        self.roots
            .values()
            .flat_map(|a| a.open.values())
            .filter(|r| r.attempt_id == attempt_id)
            .cloned()
            .collect()
    }

    /// Marks the newest admitted turn of the attempt as taken by a driver. Each turn can be
    /// taken once.
    pub(crate) fn take_admitted(&mut self, root: WorkItemId, attempt: AttemptId) -> Option<AdmittedTurn> {
        let r = self
            .roots
            .get_mut(&root)?
            .open
            .values_mut()
            .rev()
            .find(|r| r.attempt_id == attempt && r.kind != BudgetTurnKind::Review)?;
        if std::mem::replace(&mut r.started, true) {
            return None;
        }
        Some(AdmittedTurn {
            reservation_id: r.id,
            wall_ms: r.amount.active_wall_ms,
        })
    }

    pub(crate) fn mark_started(&mut self, root: WorkItemId, id: u64) {
        if let Some(r) = self.roots.get_mut(&root).and_then(|a| a.open.get_mut(&id)) {
            r.started = true;
        }
    }

    /// Amount to charge for one open reservation. Reported overuse is charged as far as budget
    /// that no other reservation holds can cover it, so concurrent turns stay fully paid.
    pub(crate) fn charge_for(
        &self,
        root: WorkItemId,
        id: u64,
        tokens: Option<u64>,
        active_wall_ms: u64,
    ) -> Option<RootBudget> {
        let account = self.roots.get(&root)?;
        let reserved = account.open.get(&id)?.amount;
        let free = account.available();
        Some(RootBudget {
            tokens: tokens
                .unwrap_or(reserved.tokens)
                .min(reserved.tokens.saturating_add(free.tokens)),
            active_wall_ms: active_wall_ms
                .min(reserved.active_wall_ms.saturating_add(free.active_wall_ms)),
            ..RootBudget::ZERO
        })
    }

    /// Folds one persisted event. Returns the reservation a `BudgetSettled` event closed.
    pub fn apply(&mut self, env: &EventEnvelope) -> Option<Reservation> {
        if let KernelDomainEvent::DispatchPlanAccepted {
            plan_id,
            plan_digest,
            plan_budget,
            ..
        } = &env.payload
        {
            // The first acceptance is final: accepting an ID again must not refill it.
            self.plans.entry(*plan_id).or_insert(PlanAccount {
                digest: *plan_digest,
                budget: *plan_budget,
                allocated: RootBudget::ZERO,
            });
            return None;
        }
        let root = env.work_item_id?;
        match &env.payload {
            KernelDomainEvent::WorkItemCreated {
                root_budget,
                plan_id,
                ..
            } => {
                let budget = root_budget.unwrap_or(RootBudget::ZERO);
                self.roots.entry(root).or_insert(RootAccount {
                    issued: budget,
                    balance: budget,
                    open: BTreeMap::new(),
                });
                if let Some(plan) = plan_id.and_then(|id| self.plans.get_mut(&id)) {
                    plan.allocated = plan.allocated.saturating_add(budget);
                }
            }
            KernelDomainEvent::AttemptCreated { .. } => {
                if let Some(a) = self.roots.get_mut(&root) {
                    a.balance.spawns = a.balance.spawns.saturating_sub(1);
                }
            }
            KernelDomainEvent::BudgetReserved {
                reservation_id,
                kind,
                autonomous,
                amount,
                ..
            } => {
                self.last_reservation_id = self.last_reservation_id.max(*reservation_id);
                let (Some(a), Some(attempt_id)) = (self.roots.get_mut(&root), env.attempt_id)
                else {
                    return None;
                };
                a.balance.turns = a.balance.turns.saturating_sub(amount.turns);
                a.open.insert(
                    *reservation_id,
                    Reservation {
                        id: *reservation_id,
                        attempt_id,
                        kind: *kind,
                        autonomous: *autonomous,
                        amount: *amount,
                        started: false,
                    },
                );
            }
            KernelDomainEvent::BudgetSettled {
                reservation_id,
                charged,
                ..
            } => {
                let a = self.roots.get_mut(&root)?;
                let closed = a.open.remove(reservation_id)?;
                a.balance = a.balance.saturating_sub(*charged);
                return Some(closed);
            }
            KernelDomainEvent::BudgetToppedUp { amounts, .. } => {
                if let Some(a) = self.roots.get_mut(&root) {
                    a.issued = a.issued.saturating_add(*amounts);
                    a.balance = a.balance.saturating_add(*amounts);
                }
            }
            _ => {}
        }
        None
    }

    /// Ends a replay: no turn survives a restart, and what an interrupted turn really used is
    /// unknown, so every open reservation is spent in full (T6.3 e).
    pub fn forfeit_open(&mut self) -> Vec<Reservation> {
        let mut out = Vec::new();
        for a in self.roots.values_mut() {
            a.balance = a.available();
            out.extend(std::mem::take(&mut a.open).into_values());
        }
        out
    }

    /// Deferred launches of pre-budget history kept their spawn allowance in a side table.
    pub(crate) fn restore_legacy_spawns(&mut self, root: WorkItemId, spawns: u64) {
        if let Some(a) = self.roots.get_mut(&root) {
            if a.issued == RootBudget::ZERO {
                a.issued.spawns = spawns;
                a.balance.spawns = spawns;
            }
        }
    }
}

impl Reservation {
    pub(crate) fn is_started(&self) -> bool {
        self.started
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_progress_counts_only_repeated_autonomous_trees() {
        let end = |p: &NoProgress, tree: &str, new| p.after_turn(true, Some(tree), new);
        let a1 = end(&NoProgress::default(), "a", false);
        assert_eq!(a1.failures(), 0);
        let a2 = end(&a1, "a", false);
        assert_eq!(a2.failures(), 1);
        assert_eq!(end(&a2, "a", false).failures(), 2);
        assert_eq!(end(&a2, "a", true).failures(), 0);
        assert_eq!(end(&a2, "b", false).failures(), 0);
        assert_eq!(a2.after_turn(true, None, false), a2);
        assert_eq!(a2.after_turn(false, Some("a"), false), NoProgress::default());
    }
}
