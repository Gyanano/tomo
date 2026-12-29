//! Sectioned policy and dependency digests (`docs/ade-spec.md` v2.2 §3 Domain 5 B25, Domain 7 B20).
//!
//! Objects in flight depend on the sections listed for them in [`dep_keys`], not on the policy as a
//! whole. Changing any other section leaves them valid.

use std::collections::{BTreeMap, BTreeSet};

use ade_proto::{
    AutoMergeMode, BotId, CapScope, PolicyDeps, RuleBots, RuleId, SectionKey, StandingRule,
    TargetRef, UserId,
};
use sha2::{Digest, Sha256};

use crate::capset::{CapSet, PolicyError};
use crate::protected_paths::{
    canonical_branch, normalize_branch_name, normalize_repo_path, pattern_may_hit_protected_branch,
    DEFAULT_PROTECTED_BRANCHES, PROTECTED_BRANCH_FLOOR,
};

/// Kinds of objects that carry `PolicyDeps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DepObject {
    /// `ActionManifest`, `ApprovalToken`, a pending approval card, and `ScopedGrant`.
    Action,
    VerifiedCandidate(TargetRef),
    ExecuteStandingRule(RuleId),
    ContinueTurn,
    CompleteNonCode,
    ResumeInterrupted,
    EnqueueAutoMerge(TargetRef),
}

/// Closed dependency table. No wildcard arm: a new object kind does not compile without a row.
/// `cap_chain` holds every Bot whose configured permissions bound the attempt. An empty chain means
/// the chain is unknown, and yields `None`.
pub fn dep_keys(object: &DepObject, cap_chain: &BTreeSet<BotId>) -> Option<BTreeSet<SectionKey>> {
    let action = || {
        if cap_chain.is_empty() {
            return None;
        }
        let mut keys: BTreeSet<_> = cap_chain
            .iter()
            .map(|b| SectionKey::Cap(CapScope::Bot(b.clone())))
            .collect();
        keys.insert(SectionKey::Cap(CapScope::Host));
        keys.insert(SectionKey::Protected);
        Some(keys)
    };
    match object {
        DepObject::Action => action(),
        DepObject::VerifiedCandidate(target) => Some(BTreeSet::from([
            SectionKey::Protected,
            SectionKey::Recipe(recipe_key(target)),
        ])),
        DepObject::ExecuteStandingRule(rule) => {
            let mut keys = action()?;
            keys.insert(SectionKey::Rule(*rule));
            Some(keys)
        }
        DepObject::ContinueTurn
        | DepObject::CompleteNonCode
        | DepObject::ResumeInterrupted => Some(BTreeSet::from([SectionKey::Autonomy])),
        DepObject::EnqueueAutoMerge(target) => Some(BTreeSet::from([
            SectionKey::Protected,
            SectionKey::Recipe(recipe_key(target)),
            SectionKey::Autonomy,
        ])),
    }
}

fn recipe_key(target: &TargetRef) -> TargetRef {
    TargetRef(normalize_branch_name(&target.0))
}

/// One amendment. Fields left empty stay as they are.
#[derive(Clone, Debug, Default)]
pub struct PolicyChange {
    pub host_cap: Option<CapSet>,
    /// Whole new sets.
    pub protected_paths: Option<Vec<String>>,
    pub protected_branches: Option<Vec<String>>,
    pub auto_continue: Option<bool>,
    pub auto_complete_noncode: Option<bool>,
    pub auto_merge: Option<AutoMergeMode>,
    pub recipe: Option<(TargetRef, [u8; 32])>,
    pub revoke_rule: Option<(RuleId, UserId, u64)>,
    pub create_rule: Option<StandingRule>,
}

/// Current policy, split into independently digested sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEnvelope {
    revision: u64,
    host_cap: CapSet,
    bots: BTreeMap<BotId, [u8; 32]>,
    protected_paths: Vec<String>,
    protected_branches: Vec<String>,
    default_branches: BTreeSet<String>,
    recipes: BTreeMap<TargetRef, Option<[u8; 32]>>,
    /// Revoked rules stay, so that no ID is used twice.
    rules: BTreeMap<RuleId, StandingRule>,
    auto_continue: bool,
    auto_complete_noncode: bool,
    auto_merge: AutoMergeMode,
}

struct SectionHasher(Sha256);

impl SectionHasher {
    fn new(tag: &str) -> Self {
        let mut h = Self(Sha256::new());
        h.0.update(b"ADE-POLICY-SECTION-V4\0");
        h.put(tag.as_bytes());
        h
    }

    fn put(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_be_bytes());
        self.0.update(bytes);
    }

    fn put_all<'a>(&mut self, items: impl ExactSizeIterator<Item = &'a String>) {
        self.0.update((items.len() as u64).to_be_bytes());
        for item in items {
            self.put(item.as_bytes());
        }
    }

    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

impl PolicyEnvelope {
    pub fn new(host_cap: CapSet, default_branch: &TargetRef) -> Self {
        let mut policy = Self {
            revision: 1,
            host_cap,
            bots: BTreeMap::new(),
            protected_paths: Vec::new(),
            protected_branches: DEFAULT_PROTECTED_BRANCHES
                .iter()
                .map(|b| b.to_string())
                .collect(),
            default_branches: BTreeSet::new(),
            recipes: BTreeMap::new(),
            rules: BTreeMap::new(),
            auto_continue: false,
            auto_complete_noncode: false,
            auto_merge: AutoMergeMode::Off,
        };
        policy.set_bot(BotId::unassigned(), [0; 32]);
        policy.protect_default_branch(default_branch);
        policy
    }

    /// Total order of policy history. In-flight objects never compare it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn host_cap(&self) -> CapSet {
        self.host_cap
    }

    pub fn protected_paths(&self) -> &[String] {
        &self.protected_paths
    }

    /// Always contains `main`, `master` and every default branch seen since the mount.
    pub fn protected_branches(&self) -> &[String] {
        &self.protected_branches
    }

    /// Records the configured permissions of a Bot. Other Bots' sections do not change.
    pub fn set_bot(&mut self, bot: BotId, permission_digest: [u8; 32]) {
        self.bots.insert(bot, permission_digest);
    }

    /// Objects that depend on a removed Bot become invalid.
    pub fn remove_bot(&mut self, bot: &BotId) {
        self.bots.remove(bot);
    }

    pub fn has_bot(&self, bot: &BotId) -> bool {
        self.bots.contains_key(bot)
    }

    /// Adds the repository's default branch to the protected set. Earlier ones stay protected.
    pub fn protect_default_branch(&mut self, branch: &TargetRef) {
        let name = normalize_branch_name(&branch.0);
        if canonical_branch(&name).is_none() || !self.default_branches.insert(name.clone()) {
            return;
        }
        if !self.protected_branches.contains(&name) {
            self.protected_branches.push(name);
        }
    }

    /// Makes `Recipe(target)` computable.
    pub fn track_target(&mut self, target: &TargetRef) {
        self.recipes.entry(recipe_key(target)).or_insert(None);
    }

    /// Off by default. Lets an attempt be resumed after an interruption without its owner.
    pub fn auto_continue(&self) -> bool {
        self.auto_continue
    }

    /// Off by default. Lets a root attempt finish a clean non-code task without human adoption.
    pub fn auto_complete_noncode(&self) -> bool {
        self.auto_complete_noncode
    }

    /// Off by default. Optional auto-merge into non-protected target patterns.
    pub fn auto_merge(&self) -> &AutoMergeMode {
        &self.auto_merge
    }

    pub fn rule_active(&self, rule: RuleId) -> bool {
        self.rules.get(&rule).is_some_and(|r| r.revoked_at_ms.is_none())
    }

    pub fn rule(&self, rule: RuleId) -> Option<&StandingRule> {
        self.rules.get(&rule)
    }

    pub fn rules(&self) -> impl Iterator<Item = &StandingRule> {
        self.rules.values()
    }

    pub fn active_rules(&self) -> impl Iterator<Item = &StandingRule> {
        self.rules().filter(|r| r.revoked_at_ms.is_none())
    }

    pub fn next_rule_id(&self) -> RuleId {
        RuleId(self.rules.last_key_value().map_or(1, |(id, _)| id.0.saturating_add(1)))
    }

    /// Usage statistics. Not part of any section digest.
    pub fn note_rule_match(&mut self, rule: RuleId, now_ms: u64) {
        if let Some(r) = self.rules.get_mut(&rule) {
            r.match_count = r.match_count.saturating_add(1);
            r.last_matched_at_ms = Some(now_ms);
        }
    }

    /// The policy after `change`, one revision later. Checks what the policy itself forbids; the
    /// authority for the change is checked by [`crate::amendment::check_amendment`].
    pub fn amend(&self, change: PolicyChange) -> Result<Self, PolicyError> {
        let mut next = self.clone();
        if let Some(cap) = change.host_cap {
            next.host_cap = cap;
        }
        if let Some(paths) = change.protected_paths {
            next.protected_paths = paths
                .iter()
                .map(|p| normalize_repo_path(p).filter(|n| !n.is_empty()))
                .collect::<Option<Vec<_>>>()
                .ok_or(PolicyError::AmendmentRejected("invalid protected path"))?;
        }
        if let Some(branches) = change.protected_branches {
            next.protected_branches = branches
                .iter()
                .map(|b| {
                    let name = normalize_branch_name(b);
                    let probe = name.strip_suffix('*').map(|p| format!("{p}x"));
                    canonical_branch(probe.as_deref().unwrap_or(&name)).map(|_| name)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(PolicyError::AmendmentRejected("invalid protected branch"))?;
            if !contains_all(&next.protected_branches, &self.branch_floor()) {
                return Err(PolicyError::AmendmentRejected(
                    "main, master and the default branch are always protected",
                ));
            }
        }
        if let Some(on) = change.auto_continue {
            next.auto_continue = on;
        }
        if let Some(on) = change.auto_complete_noncode {
            next.auto_complete_noncode = on;
        }
        if let Some(mode) = change.auto_merge {
            next.auto_merge = match mode {
                AutoMergeMode::Off => AutoMergeMode::Off,
                AutoMergeMode::On { target_patterns } => {
                    if target_patterns.is_empty() {
                        return Err(PolicyError::AmendmentRejected(
                            "auto_merge target_patterns must not be empty",
                        ));
                    }
                    let mut normalized = Vec::with_capacity(target_patterns.len());
                    for raw in target_patterns {
                        let pat = normalize_branch_name(&raw);
                        if pat.is_empty()
                            || pattern_may_hit_protected_branch(&pat, &next.protected_branches)
                        {
                            return Err(PolicyError::AutoMergeProtectedBranchDenied(raw));
                        }
                        if !normalized.contains(&pat) {
                            normalized.push(pat);
                        }
                    }
                    normalized.sort();
                    AutoMergeMode::On {
                        target_patterns: normalized,
                    }
                }
            };
        }
        if let Some((target, digest)) = change.recipe {
            next.recipes.insert(recipe_key(&target), Some(digest));
        }
        if let Some((rule, user, now_ms)) = change.revoke_rule {
            if !next.rule_active(rule) {
                return Err(PolicyError::AmendmentRejected("rule is not active"));
            }
            next.replay_rule_revoked(rule, user, now_ms);
        }
        if let Some(rule) = change.create_rule {
            // Rule IDs are never reused, revoked ones included.
            if rule.revoked_at_ms.is_some() || next.rules.contains_key(&rule.rule_id) {
                return Err(PolicyError::AmendmentRejected("rule id was already used"));
            }
            next.rules.insert(rule.rule_id, rule);
        }
        next.revision = self
            .revision
            .checked_add(1)
            .ok_or(PolicyError::AmendmentRejected("policy revision overflow"))?;
        Ok(next)
    }

    fn branch_floor(&self) -> Vec<String> {
        PROTECTED_BRANCH_FLOOR
            .iter()
            .map(|b| b.to_string())
            .chain(self.default_branches.iter().cloned())
            .collect()
    }

    /// `true` if `after` protects everything this policy protects.
    pub(crate) fn protection_is_kept_by(&self, after: &Self) -> bool {
        contains_all(&after.protected_paths, &self.protected_paths)
            && contains_all(&after.protected_branches, &self.protected_branches)
    }

    pub(crate) fn recipes_differ(&self, after: &Self) -> bool {
        self.recipes != after.recipes
    }

    /// Sections whose digest differs. Bot sections follow the settings and are not amended here.
    pub(crate) fn changed_sections(&self, after: &Self) -> Vec<SectionKey> {
        let recipes = self.recipes.keys().chain(after.recipes.keys());
        let rules = self.rules.keys().chain(after.rules.keys());
        let keys: BTreeSet<SectionKey> = [
            SectionKey::Cap(CapScope::Host),
            SectionKey::Protected,
            SectionKey::Autonomy,
        ]
        .into_iter()
        .chain(recipes.cloned().map(SectionKey::Recipe))
        .chain(rules.copied().map(SectionKey::Rule))
        .collect();
        keys.into_iter()
            .filter(|k| self.section_digest(k) != after.section_digest(k))
            .collect()
    }

    /// Restores one persisted rule.
    pub fn replay_rule_created(&mut self, rule: StandingRule) {
        self.rules.entry(rule.rule_id).or_insert(rule);
    }

    pub fn replay_rule_revoked(&mut self, rule: RuleId, user: UserId, now_ms: u64) {
        if let Some(r) = self.rules.get_mut(&rule) {
            if r.revoked_at_ms.is_none() {
                r.revoked_at_ms = Some(now_ms);
                r.revoked_by = Some(user);
            }
        }
    }

    /// Re-applies one persisted amendment. Only one that carried presence may loosen what is in
    /// force; any other can only tighten, whatever it says.
    pub fn replay_amendment(&mut self, new_revision: u64, change: PolicyChange, presence: bool) {
        self.revision = self.revision.max(new_revision);
        if let Some(cap) = change.host_cap {
            let cap = cap.meet(CapSet::HOST_CEILING);
            self.host_cap = if presence { cap } else { self.host_cap.meet(cap) };
        }
        let restore = |into: &mut Vec<String>, from: Option<Vec<String>>, floor: Vec<String>| {
            let Some(from) = from else { return };
            if presence {
                into.clear();
            }
            for item in from.into_iter().chain(floor) {
                if !into.contains(&item) {
                    into.push(item);
                }
            }
        };
        let floor = self.branch_floor();
        restore(&mut self.protected_paths, change.protected_paths, Vec::new());
        restore(&mut self.protected_branches, change.protected_branches, floor);
        if let Some(on) = change.auto_continue {
            self.auto_continue = on && (presence || self.auto_continue);
        }
        if let Some(on) = change.auto_complete_noncode {
            self.auto_complete_noncode = on && (presence || self.auto_complete_noncode);
        }
        if let Some(mode) = change.auto_merge {
            self.auto_merge = match (mode, presence) {
                (AutoMergeMode::Off, _) => AutoMergeMode::Off,
                (AutoMergeMode::On { target_patterns }, true) => {
                    let mut normalized = Vec::with_capacity(target_patterns.len());
                    for raw in target_patterns {
                        let pat = normalize_branch_name(&raw);
                        if !pat.is_empty()
                            && !pattern_may_hit_protected_branch(&pat, &self.protected_branches)
                            && !normalized.contains(&pat)
                        {
                            normalized.push(pat);
                        }
                    }
                    if normalized.is_empty() {
                        AutoMergeMode::Off
                    } else {
                        normalized.sort();
                        AutoMergeMode::On {
                            target_patterns: normalized,
                        }
                    }
                }
                (AutoMergeMode::On { target_patterns }, false) => match &self.auto_merge {
                    AutoMergeMode::Off => AutoMergeMode::Off,
                    AutoMergeMode::On {
                        target_patterns: current,
                    } => {
                        let cur_lower: BTreeSet<String> =
                            current.iter().map(|p| p.to_ascii_lowercase()).collect();
                        let kept: Vec<String> = target_patterns
                            .into_iter()
                            .map(|p| normalize_branch_name(&p))
                            .filter(|p| {
                                cur_lower.contains(&p.to_ascii_lowercase())
                                    && !pattern_may_hit_protected_branch(
                                        p,
                                        &self.protected_branches,
                                    )
                            })
                            .collect();
                        if kept.is_empty() {
                            AutoMergeMode::Off
                        } else {
                            let mut kept = kept;
                            kept.sort();
                            kept.dedup();
                            AutoMergeMode::On {
                                target_patterns: kept,
                            }
                        }
                    }
                },
            };
        }
    }

    /// `None` if the section does not exist.
    fn section_digest(&self, key: &SectionKey) -> Option<[u8; 32]> {
        let hasher = match key {
            SectionKey::Cap(CapScope::Host) => {
                let mut h = SectionHasher::new("cap-host");
                h.put(&self.host_cap.0.to_be_bytes());
                h
            }
            SectionKey::Cap(CapScope::Bot(bot)) => {
                let mut h = SectionHasher::new("cap-bot");
                h.put(self.bots.get(bot)?);
                h
            }
            SectionKey::Protected => {
                let mut h = SectionHasher::new("protected");
                h.put_all(self.protected_paths.iter().collect::<BTreeSet<_>>().into_iter());
                h.put_all(self.protected_branches.iter().collect::<BTreeSet<_>>().into_iter());
                h
            }
            SectionKey::Recipe(target) => {
                let mut h = SectionHasher::new("recipe");
                match self.recipes.get(target)? {
                    Some(pinned) => h.put(pinned),
                    None => h.put(b"unpinned"),
                }
                h
            }
            SectionKey::Autonomy => {
                let mut h = SectionHasher::new("autonomy");
                h.put(&[
                    u8::from(self.auto_continue),
                    u8::from(self.auto_complete_noncode),
                ]);
                match &self.auto_merge {
                    AutoMergeMode::Off => h.put(&[0]),
                    AutoMergeMode::On { target_patterns } => {
                        h.put(&[1]);
                        let sorted: BTreeSet<&String> = target_patterns.iter().collect();
                        h.put_all(sorted.into_iter());
                    }
                }
                h
            }
            SectionKey::Rule(rule) => match self.rules.get(rule)? {
                r if r.revoked_at_ms.is_some() => SectionHasher::new("rule-revoked"),
                r => {
                    let mut h = SectionHasher::new("rule-active");
                    h.put(&r.predicate_digest);
                    h.put(r.scope.repo_instance_id.0.as_bytes());
                    match &r.scope.bots {
                        RuleBots::One(bot) => h.put(bot.0.as_bytes()),
                        RuleBots::AllBots => h.put(b"*"),
                    }
                    h
                }
            },
        };
        Some(hasher.finish())
    }

    /// `H(sorted (SectionKey, section_digest))`, or `None` if any section is missing.
    pub fn deps_digest(&self, keys: &BTreeSet<SectionKey>) -> Option<[u8; 32]> {
        let mut h = Sha256::new();
        h.update(b"ADE-POLICY-DEPS-V4\0");
        h.update((keys.len() as u64).to_be_bytes());
        for key in keys {
            let (tag, id): (u8, Vec<u8>) = match key {
                SectionKey::Cap(CapScope::Host) => (0, Vec::new()),
                SectionKey::Cap(CapScope::Bot(b)) => (1, b.0.as_bytes().to_vec()),
                SectionKey::Protected => (2, Vec::new()),
                SectionKey::Recipe(t) => (3, t.0.as_bytes().to_vec()),
                SectionKey::Autonomy => (4, Vec::new()),
                SectionKey::Rule(r) => (5, r.0.to_be_bytes().to_vec()),
            };
            h.update([tag]);
            h.update((id.len() as u64).to_be_bytes());
            h.update(&id);
            h.update(self.section_digest(key)?);
        }
        Some(h.finalize().into())
    }

    pub fn issue_deps(&self, object: &DepObject, cap_chain: &BTreeSet<BotId>) -> Option<PolicyDeps> {
        Some(PolicyDeps {
            issued_at_rev: self.revision,
            deps_digest: self.deps_digest(&dep_keys(object, cap_chain)?)?,
        })
    }

    /// `Valid(o, P)`. A digest that cannot be computed counts as unequal.
    pub fn deps_valid(
        &self,
        deps: &PolicyDeps,
        object: &DepObject,
        cap_chain: &BTreeSet<BotId>,
    ) -> bool {
        dep_keys(object, cap_chain).and_then(|keys| self.deps_digest(&keys))
            == Some(deps.deps_digest)
    }
}

fn contains_all(set: &[String], required: &[String]) -> bool {
    required.iter().all(|r| set.contains(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(ids: &[&str]) -> BTreeSet<BotId> {
        ids.iter().map(|i| BotId((*i).into())).collect()
    }

    fn policy() -> PolicyEnvelope {
        let mut p = PolicyEnvelope::new(
            CapSet::DEFAULT_LOCAL_SAFE,
            &TargetRef("refs/heads/develop".into()),
        );
        p.set_bot(BotId("a".into()), [1; 32]);
        p.set_bot(BotId("b".into()), [2; 32]);
        p.track_target(&TargetRef("refs/heads/develop".into()));
        p
    }

    fn rule(id: u64) -> StandingRule {
        crate::rules::tests::file_rule(id, "a", "src/a.rs")
    }

    fn create(p: &PolicyEnvelope, id: u64) -> PolicyEnvelope {
        p.amend(PolicyChange { create_rule: Some(rule(id)), ..Default::default() }).unwrap()
    }

    #[test]
    fn only_listed_sections_invalidate_an_object() {
        let target = TargetRef("refs/heads/develop".into());
        let p = policy();
        let objects = |p: &PolicyEnvelope| {
            [
                (DepObject::Action, chain(&["a"])),
                (DepObject::Action, chain(&["a", "b"])),
                (DepObject::VerifiedCandidate(target.clone()), chain(&[])),
            ]
            .map(|(o, c)| (p.issue_deps(&o, &c).unwrap(), o, c))
        };
        let issued = objects(&p);
        let still_valid = |p: &PolicyEnvelope| {
            [0, 1, 2].map(|i| p.deps_valid(&issued[i].0, &issued[i].1, &issued[i].2))
        };
        assert_eq!(still_valid(&p), [true; 3]);

        type Change = fn(&mut PolicyEnvelope);
        let cases: [(Change, [bool; 3]); 8] = [
            (|p| *p = create(p, 1), [true; 3]),
            (|p| p.set_bot(BotId("c".into()), [7; 32]), [true; 3]),
            (|p| p.set_bot(BotId("b".into()), [7; 32]), [true, false, true]),
            (|p| p.remove_bot(&BotId("a".into())), [false, false, true]),
            (
                |p| {
                    let host_cap = Some(CapSet::CAP_READ_REPO);
                    *p = p.amend(PolicyChange { host_cap, ..Default::default() }).unwrap();
                },
                [false, false, true],
            ),
            (
                |p| {
                    let protected_paths = Some(vec!["ci/verify.sh".into()]);
                    *p = p.amend(PolicyChange { protected_paths, ..Default::default() }).unwrap();
                },
                [false; 3],
            ),
            (|p| p.protect_default_branch(&TargetRef("trunk".into())), [false; 3]),
            (
                |p| {
                    p.recipes
                        .insert(TargetRef("develop".into()), Some([3; 32]));
                },
                [true, true, false],
            ),
        ];
        for (i, (change, expected)) in cases.into_iter().enumerate() {
            let mut p = p.clone();
            change(&mut p);
            assert_eq!(still_valid(&p), expected, "case {i}");
        }
    }

    #[test]
    fn a_rule_section_changes_on_revocation_and_missing_sections_fail_closed() {
        let mut p = policy();
        let rule = |n| DepObject::ExecuteStandingRule(RuleId(n));
        let c = chain(&["a"]);
        assert_eq!(p.issue_deps(&rule(1), &c), None);
        p = create(&create(&p, 1), 2);
        assert_eq!(p.next_rule_id(), RuleId(3));
        let (d1, d2) = (p.issue_deps(&rule(1), &c).unwrap(), p.issue_deps(&rule(2), &c).unwrap());
        let revoke = || PolicyChange {
            revoke_rule: Some((RuleId(1), UserId("alice".into()), 9)),
            ..Default::default()
        };
        p = p.amend(revoke()).unwrap();
        assert!(!p.deps_valid(&d1, &rule(1), &c));
        assert!(p.deps_valid(&d2, &rule(2), &c));
        let again = PolicyChange { create_rule: Some(self::rule(1)), ..Default::default() };
        assert!(p.amend(again).is_err(), "rule IDs are never reused");
        assert!(p.amend(revoke()).is_err());

        assert_eq!(p.issue_deps(&DepObject::Action, &chain(&[])), None);
        assert_eq!(p.issue_deps(&DepObject::Action, &chain(&["ghost"])), None);
        let unknown = DepObject::VerifiedCandidate(TargetRef("never-seen".into()));
        assert_eq!(p.issue_deps(&unknown, &c), None);
        assert!(!p.deps_valid(&PolicyDeps::unknown(), &unknown, &c));
        assert!(!p.deps_valid(&PolicyDeps::unknown(), &DepObject::Action, &c));
    }

    #[test]
    fn protected_branch_floor_cannot_be_amended_away() {
        let full = policy().protected_branches().to_vec();
        let set = |branches: Vec<String>| {
            let protected_branches = Some(branches);
            policy().amend(PolicyChange { protected_branches, ..Default::default() })
        };
        for floor in ["main", "master", "develop"] {
            let without = full.iter().filter(|b| *b != floor).cloned().collect();
            assert!(set(without).is_err(), "{floor}");
        }
        let more = full.iter().cloned().chain(["staging".into()]).collect();
        let next = set(more).unwrap();
        assert_eq!(policy().changed_sections(&next), [SectionKey::Protected]);
        assert_eq!(next.revision(), policy().revision() + 1);
    }

    #[test]
    fn replay_loosens_only_with_presence() {
        let loosen = || PolicyChange {
            host_cap: Some(CapSet::TOP),
            protected_paths: Some(vec![]),
            protected_branches: Some(vec!["staging".into()]),
            auto_continue: Some(true),
            ..Default::default()
        };
        let mut before = policy();
        before.protected_paths = vec!["ci/x".into()];
        let mut p = before.clone();
        p.replay_amendment(2, loosen(), false);
        assert_eq!((p.host_cap(), p.auto_continue()), (before.host_cap(), false));
        assert!(before.protection_is_kept_by(&p));

        p.replay_amendment(3, loosen(), true);
        assert_eq!((p.host_cap(), p.auto_continue()), (CapSet::HOST_CEILING, true));
        assert!(p.protected_paths().is_empty());
        assert_eq!(p.protected_branches(), ["staging", "main", "master", "develop"]);
    }
}
