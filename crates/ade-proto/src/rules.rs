//! Approval tiers and standing rules (`docs/ade-spec.md` v2.2 §3 Domain 5 B26, B28, B32).
//!
//! These are plain records. Whether one may be created or may allow an action is decided in
//! `ade-policy`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ids::{AuthMethod, RepoInstanceId, RequestId, RuleId, UserId};
use crate::manifest::{ControlClass, EntryBlob, ToolId};
use crate::policy::BotId;

/// Protocol sizes of a predicate. A larger one is refused while decoding, never truncated.
pub const MAX_PREDICATE_ARGV: usize = 8;
pub const MAX_PREDICATE_ARG_BYTES: usize = 128;
pub const MAX_PREDICATE_PATHS: usize = 8;
pub const MAX_ENTRY_CLOSURE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ApprovalTier {
    /// This request only (`OneShotApproval`).
    Once,
    /// The current work item, for a bounded number of uses (`ScopedGrant`).
    Session,
    /// A `StandingRule`.
    Always,
}

pub type TierSet = BTreeSet<ApprovalTier>;

/// Classes a standing rule can name. K6~K9 have no variant, so no rule can express them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleActionClass {
    K1a,
    K1b,
    K1c,
    K2,
    K3,
    K4,
    K5,
}

impl RuleActionClass {
    pub const fn from_control(class: ControlClass) -> Option<Self> {
        match class {
            ControlClass::K1a => Some(Self::K1a),
            ControlClass::K1b => Some(Self::K1b),
            ControlClass::K1c => Some(Self::K1c),
            ControlClass::K2 => Some(Self::K2),
            ControlClass::K3 => Some(Self::K3),
            ControlClass::K4 => Some(Self::K4),
            ControlClass::K5 => Some(Self::K5),
            ControlClass::K6 | ControlClass::K7 | ControlClass::K8 | ControlClass::K9 => None,
        }
    }

    /// The action runs a program that the Bot chose. K5 counts, because egress and dependency
    /// installation are commands too.
    pub const fn is_shell(self) -> bool {
        matches!(self, Self::K1b | Self::K2 | Self::K5)
    }

    /// The class claims confinement, so it only holds under an enforcing sandbox.
    pub const fn needs_isolation(self) -> bool {
        matches!(self, Self::K1b | Self::K2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArgvTail {
    /// `argv` equals `argv_prefix`.
    Exact,
    /// Everything after `argv_prefix` is a relative path inside the workspace.
    WorkspacePaths,
}

/// Which actions a rule covers. Every comparison is literal; there are no regular expressions.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "PredicateWire")]
pub struct ActionPredicate {
    pub action_class: BTreeSet<RuleActionClass>,
    pub exe_digest: Option<[u8; 32]>,
    pub argv_prefix: Vec<String>,
    pub argv_tail: ArgvTail,
    pub cwd_rel: String,
    pub env_policy_digest: [u8; 32],
    /// Workspace-relative paths. A pattern ending in `/**` covers everything below that directory.
    pub path_scope: Vec<String>,
    pub tool_id: Option<ToolId>,
    /// Connector resource, branch or host. A trailing `*` makes it a prefix.
    pub target_pattern: Option<String>,
    pub entry_closure: Vec<EntryBlob>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PredicateWire {
    action_class: BTreeSet<RuleActionClass>,
    exe_digest: Option<[u8; 32]>,
    argv_prefix: Vec<String>,
    argv_tail: ArgvTail,
    cwd_rel: String,
    env_policy_digest: [u8; 32],
    path_scope: Vec<String>,
    tool_id: Option<ToolId>,
    target_pattern: Option<String>,
    entry_closure: Vec<EntryBlob>,
}

impl TryFrom<PredicateWire> for ActionPredicate {
    type Error = &'static str;

    fn try_from(w: PredicateWire) -> Result<Self, Self::Error> {
        let predicate = Self {
            action_class: w.action_class,
            exe_digest: w.exe_digest,
            argv_prefix: w.argv_prefix,
            argv_tail: w.argv_tail,
            cwd_rel: w.cwd_rel,
            env_policy_digest: w.env_policy_digest,
            path_scope: w.path_scope,
            tool_id: w.tool_id,
            target_pattern: w.target_pattern,
            entry_closure: w.entry_closure,
        };
        predicate.validate()?;
        Ok(predicate)
    }
}

/// `true` for a plain relative path that stays inside the workspace and has one spelling only.
pub fn is_plain_workspace_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with(['~', '-'])
        && !path.contains(['\\', ':', '\0', '*'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

impl ActionPredicate {
    pub fn is_shell(&self) -> bool {
        self.action_class.iter().any(|c| c.is_shell())
    }

    /// Checks everything the record can answer by itself.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.action_class.is_empty() {
            return Err("a rule needs at least one action class");
        }
        if self.argv_prefix.len() > MAX_PREDICATE_ARGV
            || self.argv_prefix.iter().any(|a| a.len() > MAX_PREDICATE_ARG_BYTES)
        {
            return Err("argv_prefix exceeds 8 elements or 128 bytes per element");
        }
        if self.path_scope.len() > MAX_PREDICATE_PATHS {
            return Err("path_scope exceeds 8 patterns");
        }
        if self.entry_closure.len() > MAX_ENTRY_CLOSURE {
            return Err("entry_closure exceeds 64 files");
        }
        if self.cwd_rel != "." && !is_plain_workspace_path(&self.cwd_rel) {
            return Err("cwd_rel must be a relative directory inside the workspace");
        }
        let plain = |p: &String| is_plain_workspace_path(p.strip_suffix("/**").unwrap_or(p));
        if !self.path_scope.iter().all(plain) {
            return Err("path_scope must hold relative paths inside the workspace");
        }
        let plain = |e: &EntryBlob| {
            is_plain_workspace_path(&e.path)
                && matches!(e.blob_oid.len(), 40 | 64)
                && e.blob_oid.bytes().all(|b| b.is_ascii_hexdigit())
        };
        if !self.entry_closure.iter().all(plain) {
            return Err("entry_closure must hold workspace files with their blob IDs");
        }
        if self.is_shell()
            && (self.exe_digest.is_none()
                || self.argv_prefix.is_empty()
                || self.entry_closure.is_empty())
        {
            return Err("a command rule needs exe_digest, argv_prefix and entry_closure");
        }
        if self.action_class.contains(&RuleActionClass::K1a) && self.path_scope.is_empty() {
            return Err("a file rule needs path_scope");
        }
        if self.action_class.contains(&RuleActionClass::K1c) && self.tool_id.is_none() {
            return Err("an MCP rule needs tool_id");
        }
        let external = [RuleActionClass::K4, RuleActionClass::K5];
        if external.iter().any(|c| self.action_class.contains(c)) && self.target_pattern.is_none() {
            return Err("a rule for an external target needs target_pattern");
        }
        if let Some(target) = &self.target_pattern {
            let prefix = target.strip_suffix('*').unwrap_or(target);
            if prefix.trim().is_empty() || prefix.contains('*') || prefix == "refs/heads/" {
                return Err("target_pattern must name a target or a non-empty prefix");
            }
        }
        Ok(())
    }

    pub fn digest(&self) -> [u8; 32] {
        let body = serde_json::to_vec(self).expect("a predicate has only string keys");
        let mut h = Sha256::new();
        h.update(b"ADE-ACTION-PREDICATE-V1\0");
        h.update((body.len() as u64).to_be_bytes());
        h.update(&body);
        h.finalize().into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleBots {
    One(BotId),
    AllBots,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RuleScope {
    pub repo_instance_id: RepoInstanceId,
    pub bots: RuleBots,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RuleOrigin {
    Card {
        request_id: RequestId,
        manifest_digest: [u8; 32],
    },
    RulesPage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingRule {
    pub rule_id: RuleId,
    pub action_predicate: ActionPredicate,
    pub predicate_digest: [u8; 32],
    pub scope: RuleScope,
    pub issued_by: UserId,
    pub auth_method: AuthMethod,
    pub command_id: u64,
    pub origin: RuleOrigin,
    /// History only. Validity never compares it.
    pub policy_rev_at_issue: u64,
    pub created_at_ms: u64,
    pub revoked_at_ms: Option<u64>,
    pub revoked_by: Option<UserId>,
    pub last_matched_at_ms: Option<u64>,
    pub match_count: u64,
}

/// Why the kernel did not accept a Bot's rule proposal (B32).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleProposalRefusal {
    NotOwnRequest,
    NotApproved,
    UntrustedContent,
    AlwaysNotOffered,
    TooManyPending,
    RejectedBefore,
    AlreadyCovered,
}

impl std::fmt::Display for RuleProposalRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotOwnRequest => "request_id is not a request of this attempt",
            Self::NotApproved => "a human has not approved this request for once or this session",
            Self::UntrustedContent => "this attempt has read, or had read, external content",
            Self::AlwaysNotOffered => "this action cannot become a standing rule from a card",
            Self::TooManyPending => "3 rule proposals of this Bot already wait for the human",
            Self::RejectedBefore => "the human already rejected this rule",
            Self::AlreadyCovered => "this rule already exists or is already proposed",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> ActionPredicate {
        ActionPredicate {
            action_class: BTreeSet::from([RuleActionClass::K1b]),
            exe_digest: Some([1; 32]),
            argv_prefix: vec!["npm".into(), "test".into()],
            argv_tail: ArgvTail::Exact,
            cwd_rel: ".".into(),
            env_policy_digest: [2; 32],
            path_scope: vec![],
            tool_id: None,
            target_pattern: None,
            entry_closure: vec![EntryBlob { path: "package.json".into(), blob_oid: "a".repeat(40) }],
        }
    }

    #[test]
    fn decoding_enforces_protocol_sizes_and_shell_identity() {
        let decode = |p: &ActionPredicate| {
            serde_json::from_str::<ActionPredicate>(&serde_json::to_string(p).unwrap())
        };
        assert_eq!(decode(&shell()).unwrap(), shell());
        type Mutate = fn(&mut ActionPredicate);
        let cases: [Mutate; 12] = [
            |p| p.action_class.clear(),
            |p| p.argv_prefix = vec!["x".into(); 9],
            |p| p.argv_prefix[1] = "x".repeat(129),
            |p| p.argv_prefix.clear(),
            |p| p.path_scope = vec!["src/a".into(); 9],
            |p| p.path_scope = vec!["../a".into()],
            |p| p.exe_digest = None,
            |p| p.entry_closure.clear(),
            |p| p.entry_closure[0].path = "/etc/passwd".into(),
            |p| p.cwd_rel = "a/../..".into(),
            |p| p.action_class = BTreeSet::from([RuleActionClass::K4]),
            |p| p.target_pattern = Some("*".into()),
        ];
        for (i, mutate) in cases.into_iter().enumerate() {
            let mut p = shell();
            mutate(&mut p);
            assert!(decode(&p).is_err(), "case {i}");
        }
        // K6~K9 are not part of the wire vocabulary, and neither are unknown fields.
        for class in ["K6", "K7", "K8", "K9"] {
            let json = serde_json::to_string(&shell()).unwrap().replace("K1b", class);
            assert!(serde_json::from_str::<ActionPredicate>(&json).is_err(), "{class}");
        }
        let json = serde_json::to_string(&shell()).unwrap().replacen('{', r#"{"regex":".*","#, 1);
        assert!(serde_json::from_str::<ActionPredicate>(&json).is_err());
    }
}
