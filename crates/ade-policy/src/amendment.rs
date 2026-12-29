//! Proof obligation of a policy change (`docs/ade-spec.md` v2.2 §3 Domain 5 B33, T4 third form).
//!
//! The kernel builds the policy after the change and derives every fact from the two policies. A
//! request cannot state any of them.

use std::collections::BTreeSet;

use ade_proto::{AuthMethod, AutoMergeMode, RuleBots, RuleId, SectionKey, StandingRule};

use crate::capset::{CapSet, PolicyError};
use crate::envelope::PolicyEnvelope;

/// `Auto(P') \ Auto(P)`: what the new policy allows without a human that the old one did not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoDelta {
    pub rules: Vec<RuleId>,
    pub auto_continue: bool,
    pub auto_complete_noncode: bool,
    pub auto_merge: bool,
}

/// Facts about one change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmendmentReview {
    pub delta_cap: CapSet,
    pub delta_auto: AutoDelta,
    pub presence_required: bool,
    pub changed_sections: Vec<SectionKey>,
}

/// Scalar part of the obligation: revision, host ceiling and presence. Returns `ΔCap`.
pub fn check_cap_change(
    old_revision: u64,
    current_revision: u64,
    cap_before: CapSet,
    cap_after: CapSet,
    host_max: CapSet,
    auth: AuthMethod,
) -> Result<CapSet, PolicyError> {
    if old_revision != current_revision {
        return Err(PolicyError::PolicyRevisionMismatch {
            expected: current_revision,
            actual: old_revision,
        });
    }
    if !cap_after.le(host_max) {
        return Err(PolicyError::AmendmentRejected("cap_after exceeds host_max"));
    }
    let delta = cap_after.diff(cap_before);
    if delta != CapSet::BOTTOM && auth < AuthMethod::Presence {
        return Err(PolicyError::PresenceRequired);
    }
    Ok(delta)
}

/// `true` if `new` allows something `old` did not. Only a revoked, identical or per-Bot narrowed
/// version is certain not to.
fn relaxes(old: &StandingRule, new: &StandingRule) -> bool {
    if new.revoked_at_ms.is_some() {
        return false;
    }
    old.revoked_at_ms.is_some()
        || old.action_predicate != new.action_predicate
        || (old.scope != new.scope && old.scope.bots != RuleBots::AllBots)
}

fn auto_merge_widens(before: &AutoMergeMode, after: &AutoMergeMode) -> bool {
    match (before, after) {
        (_, AutoMergeMode::Off) => false,
        (AutoMergeMode::Off, AutoMergeMode::On { .. }) => true,
        (
            AutoMergeMode::On {
                target_patterns: old_pats,
            },
            AutoMergeMode::On {
                target_patterns: new_pats,
            },
        ) => {
            let old_set: BTreeSet<String> = old_pats
                .iter()
                .map(|p| p.trim().to_ascii_lowercase())
                .collect();
            new_pats
                .iter()
                .any(|p| !old_set.contains(&p.trim().to_ascii_lowercase()))
        }
    }
}

/// `PresenceRequired(P, Δ, P')` with `ΔCap` and `ΔAuto`. `presence_free` names the one new rule
/// that satisfies T4.8 (c) without presence.
pub fn review_amendment(
    before: &PolicyEnvelope,
    after: &PolicyEnvelope,
    presence_free: Option<RuleId>,
) -> AmendmentReview {
    let delta_cap = after.host_cap().diff(before.host_cap());
    let delta_auto = AutoDelta {
        rules: after
            .rules()
            .filter(|new| match before.rule(new.rule_id) {
                Some(old) => relaxes(old, new),
                None => new.revoked_at_ms.is_none(),
            })
            .map(|r| r.rule_id)
            .collect(),
        auto_continue: after.auto_continue() && !before.auto_continue(),
        auto_complete_noncode: after.auto_complete_noncode() && !before.auto_complete_noncode(),
        auto_merge: auto_merge_widens(before.auto_merge(), after.auto_merge()),
    };
    let presence_required = delta_cap != CapSet::BOTTOM
        || delta_auto.auto_continue
        || delta_auto.auto_complete_noncode
        || delta_auto.auto_merge
        || delta_auto.rules.iter().any(|r| Some(*r) != presence_free || before.rule(*r).is_some())
        || !before.protection_is_kept_by(after)
        || before.recipes_differ(after);
    AmendmentReview {
        delta_cap,
        delta_auto,
        presence_required,
        changed_sections: before.changed_sections(after),
    }
}

/// The whole obligation for a change by a human who authenticated with `auth`.
pub fn check_amendment(
    before: &PolicyEnvelope,
    after: &PolicyEnvelope,
    old_revision: u64,
    presence_free: Option<RuleId>,
    auth: AuthMethod,
) -> Result<AmendmentReview, PolicyError> {
    check_cap_change(
        old_revision,
        before.revision(),
        before.host_cap(),
        after.host_cap(),
        CapSet::HOST_CEILING,
        auth,
    )?;
    if Some(after.revision()) != before.revision().checked_add(1) {
        return Err(PolicyError::AmendmentRejected("one amendment advances one revision"));
    }
    let review = review_amendment(before, after, presence_free);
    if review.presence_required && auth < AuthMethod::Presence {
        return Err(PolicyError::PresenceRequired);
    }
    Ok(review)
}
