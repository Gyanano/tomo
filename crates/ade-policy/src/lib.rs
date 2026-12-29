pub mod amendment;
pub mod autonomy;
pub mod capset;
pub mod envelope;
pub mod evaluator;
pub mod evidence;
pub mod grants;
pub mod interruption;
pub mod presence;
pub mod protected_paths;
pub mod rules;
pub mod tiers;
pub mod token;

#[cfg(kani)]
mod kani_proofs;

pub use amendment::{
    check_amendment, check_cap_change, review_amendment, AmendmentReview, AutoDelta,
};
pub use autonomy::{
    prove_complete_noncode, prove_continue_turn, prove_enqueue_auto_merge, AutoMergeFacts,
    ContinueFacts, NonCodeFacts,
};
pub use capset::{CapSet, CapabilityTree, PolicyError};
pub use envelope::{dep_keys, DepObject, PolicyChange, PolicyEnvelope};
pub use evaluator::{
    classify_risk, deny_reason, evaluate_action, required_capability, AuthorizationDecision,
    PolicyEvalContext,
};
pub use grants::{
    check_grant_limits, trust_permits, ScopedGrant, MAX_GRANTS_PER_WORK_ITEM,
};
pub use interruption::{
    authorize_owner, authorize_self_triage, check_resume_pace, owns, resume_backoff_ms,
    resume_not_before, CallerAttempt, DispatchOriginFacts, InterruptionBinding, OwnerFacts,
    TargetFacts, MAX_RESUMES,
};
pub use presence::{
    PresenceAttestation, PresenceBinding, PresenceChallenge, PresenceEvidence, PresenceProvider,
    PresenceRejection, PRESENCE_TTL_MS,
};
pub use rules::{
    check_new_rule, check_rule, check_rule_source, entry_paths, generalize, known_digest,
    matching_rule, presence_free, prove_rule, EntryBlobs, RuleSource, MAX_ACTIVE_RULES,
    MAX_ALL_BOTS_RULES, MAX_PENDING_RULE_PROPOSALS,
};
pub use tiers::{manifest_tiers, offered_tiers, session_proves_human, ShellIdentity};
pub use protected_paths::{
    canonical_branch, find_protected_paths, is_protected_branch, is_protected_branch_alias,
    is_protected_path, matches_target_pattern, normalize_branch_name, normalize_repo_path,
    pattern_may_hit_protected_branch, DEFAULT_PROTECTED_BRANCHES, PROTECTED_BRANCH_FLOOR,
};
pub use token::{arbiter, ApprovalToken, ConsumedTokenReceipt};
