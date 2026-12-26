pub mod capset;
pub mod evaluator;
pub mod grants;
pub mod protected_paths;
pub mod token;

#[cfg(kani)]
mod kani_proofs;

pub use capset::{CapSet, CapabilityTree, PolicyError};
pub use evaluator::{
    classify_risk, evaluate_action, required_capability, AuthorizationDecision, PolicyEvalContext,
};
pub use grants::{PolicyAmendmentProof, ScopedGrant};
pub use protected_paths::{
    find_protected_paths, is_protected_branch, is_protected_path, matches_target_pattern,
    normalize_branch_name, normalize_repo_path, DEFAULT_PROTECTED_BRANCHES,
};
pub use token::{arbiter, ApprovalToken, ConsumedTokenReceipt};
