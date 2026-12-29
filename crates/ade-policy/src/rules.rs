//! Standing rules: how one is derived, created and matched (`docs/ade-spec.md` v2.2 §3 Domain 5
//! B28, B29; T4.8 c/d).

use std::collections::{BTreeMap, BTreeSet};

use ade_proto::{
    is_plain_workspace_path, ActionClass, ActionManifest, ActionPredicate, ArgvTail, AuthMethod,
    ControlClass, PolicyDecisionKind, PolicyProofRef, RuleActionClass, RuleBots, RuleOrigin,
    StandingRule, TrustLevel,
};

use crate::capset::PolicyError;
use crate::envelope::{DepObject, PolicyEnvelope};
use crate::evaluator::{required_capability, PolicyEvalContext};
use crate::evidence::{PolicyDecisionProof, PolicyTarget};
use crate::protected_paths::{
    is_protected_path, matches_target_pattern, path_pattern_overlaps_protected,
    pattern_may_hit_protected_branch,
};
use crate::tiers::{is_batch_script, session_proves_human, ShellIdentity};

pub const MAX_ACTIVE_RULES: usize = 50;
pub const MAX_ALL_BOTS_RULES: usize = 10;
pub const MAX_PENDING_RULE_PROPOSALS: usize = 3;

/// An all-zero digest stands for "not computed".
pub fn known_digest(digest: [u8; 32]) -> Option<[u8; 32]> {
    (digest != [0; 32]).then_some(digest)
}

fn rule_classes(classes: &BTreeSet<ControlClass>) -> Option<BTreeSet<RuleActionClass>> {
    classes.iter().map(|c| RuleActionClass::from_control(*c)).collect()
}

/// Paths the action writes, in the order they are stored in `path_scope`.
fn written_paths(manifest: &ActionManifest) -> BTreeSet<&String> {
    let target = (manifest.action_class == ActionClass::WorkspaceFileWrite)
        .then_some(&manifest.target_resource);
    manifest.affected_paths.iter().chain(target).collect()
}

/// Copies the manifest field by field into the predicate that matches exactly this action. It never
/// widens anything. `None` if the action cannot be expressed by a rule or exceeds its sizes.
pub fn generalize(
    manifest: &ActionManifest,
    classes: &BTreeSet<ControlClass>,
) -> Option<ActionPredicate> {
    let paths = written_paths(manifest);
    // A literal that looks like a pattern would match more than the human saw.
    if paths.iter().any(|p| !is_plain_workspace_path(p)) || manifest.target_resource.contains('*') {
        return None;
    }
    let action_class = rule_classes(classes)?;
    let is_shell = action_class.iter().any(|c| c.is_shell());
    if is_shell
        && (!ShellIdentity::of(manifest).supports_always()
            || known_digest(manifest.identity.env_policy_digest).is_none())
    {
        return None;
    }
    let predicate = ActionPredicate {
        exe_digest: known_digest(manifest.exe_digest),
        argv_prefix: manifest.argv.clone(),
        argv_tail: ArgvTail::Exact,
        cwd_rel: manifest.cwd_rel.clone(),
        env_policy_digest: manifest.identity.env_policy_digest,
        path_scope: paths.into_iter().cloned().collect(),
        tool_id: manifest.identity.tool.clone(),
        // The target of a file write is one of its paths.
        target_pattern: (manifest.action_class != ActionClass::WorkspaceFileWrite)
            .then(|| manifest.target_resource.clone()),
        entry_closure: manifest.identity.entry_closure.clone(),
        action_class,
    };
    predicate.validate().ok()?;
    Some(predicate)
}

fn path_in_scope(path: &str, scope: &[String]) -> bool {
    is_plain_workspace_path(path)
        && scope.iter().any(|pattern| match pattern.strip_suffix("/**") {
            Some(dir) => path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')),
            None => path == pattern,
        })
}

/// `true` if the predicate covers, or may cover, a protected path or branch.
pub fn predicate_hits_protected(predicate: &ActionPredicate, policy: &PolicyEnvelope) -> bool {
    let paths = policy.protected_paths();
    predicate
        .path_scope
        .iter()
        .any(|p| path_pattern_overlaps_protected(p, paths))
        || predicate.target_pattern.as_ref().is_some_and(|target| {
            // A name with `:` is a connector resource. Git refuses it as a branch name.
            predicate.action_class.contains(&RuleActionClass::K4)
                && !target.contains(':')
                && pattern_may_hit_protected_branch(target, policy.protected_branches())
        })
}

/// `⟦predicate(r)⟧ ∋ m`, without the entry files.
fn covers(rule: &StandingRule, manifest: &ActionManifest, ctx: &PolicyEvalContext<'_>) -> bool {
    let p = &rule.action_predicate;
    let in_scope = rule.scope.repo_instance_id == *ctx.repo_instance_id
        && match &rule.scope.bots {
            RuleBots::One(bot) => bot == ctx.bot,
            RuleBots::AllBots => true,
        };
    let argv_ok = match p.argv_tail {
        ArgvTail::Exact => manifest.argv == p.argv_prefix,
        ArgvTail::WorkspacePaths => {
            manifest.argv.strip_prefix(p.argv_prefix.as_slice()).is_some_and(|tail| {
                tail.iter().all(|a| {
                    is_plain_workspace_path(a)
                        && !is_protected_path(a, ctx.policy.protected_paths())
                })
            })
        }
    };
    let target_ok = match &p.target_pattern {
        Some(pattern) => matches_target_pattern(pattern, &manifest.target_resource),
        None => manifest.action_class == ActionClass::WorkspaceFileWrite,
    };
    in_scope
        && rule_classes(&ctx.control_classes(manifest)).as_ref() == Some(&p.action_class)
        && known_digest(manifest.exe_digest) == p.exe_digest
        && argv_ok
        && manifest.cwd_rel == p.cwd_rel
        && manifest.identity.env_policy_digest == p.env_policy_digest
        && manifest.identity.tool == p.tool_id
        && target_ok
        && written_paths(manifest).into_iter().all(|path| path_in_scope(path, &p.path_scope))
        && (!p.is_shell() || ShellIdentity::of(manifest).supports_always())
}

/// Entry files whose current blobs decide whether a rule applies to this action.
pub fn entry_paths(manifest: &ActionManifest, ctx: &PolicyEvalContext<'_>) -> BTreeSet<String> {
    ctx.policy
        .active_rules()
        .filter(|r| covers(r, manifest, ctx))
        .flat_map(|r| r.action_predicate.entry_closure.iter().map(|e| e.path.clone()))
        .collect()
}

/// Conditions of a rule that must hold from the decision until dispatch.
pub fn check_rule_source(
    rule: &StandingRule,
    exe_digest: Option<[u8; 32]>,
    ctx: &PolicyEvalContext<'_>,
) -> Result<(), PolicyError> {
    let p = &rule.action_predicate;
    if !ctx.policy.rule_active(rule.rule_id) {
        return Err(PolicyError::RuleNotApplicable("the rule was revoked"));
    }
    if ctx.trust < TrustLevel::InternalDerived {
        return Err(PolicyError::RuleNotApplicable("the attempt has read external content"));
    }
    if exe_digest != p.exe_digest {
        return Err(PolicyError::RuleNotApplicable("another executable"));
    }
    if p.action_class.iter().any(|c| c.needs_isolation()) && !ctx.isolation.enforced_isolation() {
        return Err(PolicyError::IsolationNotEnforced);
    }
    if p.entry_closure.iter().any(|e| ctx.entry_blobs.get(&e.path) != Some(&e.blob_oid)) {
        return Err(PolicyError::RuleNotApplicable("an entry file has changed"));
    }
    Ok(())
}

/// Whole guard T4.8 (d) except the validity of the proof, which [`prove_rule`] adds.
pub fn check_rule(
    rule: &StandingRule,
    manifest: &ActionManifest,
    ctx: &PolicyEvalContext<'_>,
) -> Result<(), PolicyError> {
    if !covers(rule, manifest, ctx) {
        return Err(PolicyError::RuleNotApplicable("the action is not covered"));
    }
    if !required_capability(manifest.action_class).le(ctx.effective_cap) {
        return Err(PolicyError::EffectiveCapDenied(manifest.action_class.as_trace_str()));
    }
    check_rule_source(rule, known_digest(manifest.exe_digest), ctx)
}

/// Proof that `rule` allows this action now.
pub fn prove_rule(
    rule: &StandingRule,
    manifest: &ActionManifest,
    ctx: &PolicyEvalContext<'_>,
) -> Result<PolicyDecisionProof, PolicyError> {
    check_rule(rule, manifest, ctx)?;
    let deps = ctx
        .policy
        .issue_deps(&DepObject::ExecuteStandingRule(rule.rule_id), ctx.cap_chain)
        .ok_or(PolicyError::StalePolicyDeps)?;
    Ok(PolicyDecisionProof::issue(
        PolicyDecisionKind::ExecuteStandingRule(rule.rule_id),
        manifest.attempt_id,
        ctx.repo_instance_id.0.clone(),
        PolicyTarget::Attempt(manifest.attempt_id),
        manifest.canonical_digest(),
        deps,
    ))
}

/// First active rule that allows the action.
pub fn matching_rule(
    manifest: &ActionManifest,
    ctx: &PolicyEvalContext<'_>,
) -> Option<PolicyProofRef> {
    ctx.policy
        .active_rules()
        .find_map(|r| prove_rule(r, manifest, ctx).ok())
        .map(|proof| proof.to_ref())
}

/// The action a card rule comes from, with facts about its attempt.
#[derive(Clone, Copy)]
pub struct RuleSource<'a> {
    pub manifest: &'a ActionManifest,
    pub ctx: &'a PolicyEvalContext<'a>,
    /// Everything the action writes is in the attempt's private workspace, and the snapshot at
    /// the turn boundary restores it.
    pub recoverable: bool,
}

/// `PresenceFree(r, s)` of T4.8 (c). `source.ctx.policy` is the policy before the rule exists.
pub fn presence_free(rule: &StandingRule, source: Option<RuleSource<'_>>) -> bool {
    let (Some(src), RuleOrigin::Card { .. }) = (source, rule.origin) else {
        return false;
    };
    let ctx = src.ctx;
    let p = &rule.action_predicate;
    let one = RuleBots::One(ctx.bot.clone());
    rule.scope.bots == one
        && session_proves_human(ctx.isolation)
        && p.action_class.iter().all(|c| {
            matches!(
                c,
                RuleActionClass::K1a | RuleActionClass::K1b | RuleActionClass::K2 | RuleActionClass::K3
            )
        })
        && generalize(src.manifest, &ctx.control_classes(src.manifest)).as_ref() == Some(p)
        && (!p.action_class.iter().any(|c| c.needs_isolation())
            || ctx.isolation.enforced_isolation())
        && src.recoverable
        && !ctx
            .policy
            .active_rules()
            .any(|r| r.scope.bots != one && r.action_predicate == *p)
}

/// Whole guard T4.8 (c). `after` is the policy that already contains the rule, so capacity is
/// checked on the committed cardinality.
pub fn check_new_rule(
    rule: &StandingRule,
    after: &PolicyEnvelope,
    source: Option<RuleSource<'_>>,
) -> Result<(), PolicyError> {
    let p = &rule.action_predicate;
    p.validate().map_err(PolicyError::RuleRejected)?;
    if rule.predicate_digest != p.digest() {
        return Err(PolicyError::RuleRejected("predicate digest mismatch"));
    }
    if p.is_shell() && p.argv_prefix.first().is_some_and(|program| is_batch_script(program)) {
        return Err(PolicyError::RuleRejected("batch scripts cannot have a rule"));
    }
    if predicate_hits_protected(p, after) {
        return Err(PolicyError::RuleRejected("the rule covers a protected path or branch"));
    }
    if after.active_rules().count() > MAX_ACTIVE_RULES {
        return Err(PolicyError::RuleRejected("a repository may have at most 50 active rules"));
    }
    let all_bots = after.active_rules().filter(|r| r.scope.bots == RuleBots::AllBots);
    if all_bots.count() > MAX_ALL_BOTS_RULES {
        return Err(PolicyError::RuleRejected("at most 10 rules may apply to all Bots"));
    }
    if matches!(rule.origin, RuleOrigin::Card { .. }) {
        let exact = source.is_some_and(|s| {
            rule.scope.bots == RuleBots::One(s.ctx.bot.clone())
                && generalize(s.manifest, &s.ctx.control_classes(s.manifest)).as_ref() == Some(p)
        });
        if !exact {
            return Err(PolicyError::RuleRejected("a card rule must equal the displayed action"));
        }
    }
    if rule.auth_method < AuthMethod::Presence && !presence_free(rule, source) {
        return Err(PolicyError::PresenceRequired);
    }
    Ok(())
}

/// Blobs of the entry files, by workspace path. A missing file has no entry.
pub type EntryBlobs = BTreeMap<String, String>;


#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::amendment::{check_amendment, review_amendment};
    use crate::capset::CapSet;
    use crate::envelope::PolicyChange;
    use crate::evaluator::{evaluate_action, AuthorizationDecision};
    use crate::tiers::manifest_tiers;
    use ade_proto::{
        ActionIdentity, ApprovalTier, AttemptEpoch, AttemptId, AuthorizationSource, BotId,
        EntryBlob, IsolationCapabilities, PolicyDeps, RepoInstanceId, RequestId, RuleId, RuleScope,
        SandboxTier, TargetRef, UserId, WorkItemId,
    };

    pub(crate) fn rule_of(id: u64, bot: &str, predicate: ActionPredicate) -> StandingRule {
        StandingRule {
            rule_id: RuleId(id),
            predicate_digest: predicate.digest(),
            action_predicate: predicate,
            scope: RuleScope {
                repo_instance_id: RepoInstanceId("repo-a".into()),
                bots: RuleBots::One(BotId(bot.into())),
            },
            issued_by: UserId("alice".into()),
            auth_method: AuthMethod::Presence,
            command_id: 1,
            origin: RuleOrigin::RulesPage,
            policy_rev_at_issue: 1,
            created_at_ms: 1,
            revoked_at_ms: None,
            revoked_by: None,
            last_matched_at_ms: None,
            match_count: 0,
        }
    }

    pub(crate) fn file_rule(id: u64, bot: &str, path: &str) -> StandingRule {
        let predicate = ActionPredicate {
            action_class: BTreeSet::from([RuleActionClass::K1a]),
            exe_digest: None,
            argv_prefix: vec![],
            argv_tail: ArgvTail::Exact,
            cwd_rel: ".".into(),
            env_policy_digest: [0; 32],
            path_scope: vec![path.into()],
            tool_id: None,
            target_pattern: None,
            entry_closure: vec![],
        };
        rule_of(id, bot, predicate)
    }

    struct World {
        policy: PolicyEnvelope,
        chain: BTreeSet<BotId>,
        isolation: IsolationCapabilities,
        trust: TrustLevel,
        bot: BotId,
        repo: RepoInstanceId,
        blobs: EntryBlobs,
    }

    impl World {
        fn new() -> Self {
            let main = TargetRef("refs/heads/main".into());
            let mut policy = PolicyEnvelope::new(CapSet::HOST_CEILING, &main);
            for bot in ["a", "b"] {
                policy.set_bot(BotId(bot.into()), [1; 32]);
            }
            Self {
                policy,
                chain: BTreeSet::from([BotId("a".into())]),
                isolation: IsolationCapabilities {
                    tier: SandboxTier::NativeLightweight,
                    network_denied: true,
                    workspace_only_write: true,
                    git_dir_readonly: true,
                    bot_home_readonly: true,
                    ..IsolationCapabilities::tier0_local("test", "")
                },
                trust: TrustLevel::HumanAuthored,
                bot: BotId("a".into()),
                repo: RepoInstanceId("repo-a".into()),
                blobs: EntryBlobs::from([("package.json".into(), "a".repeat(40))]),
            }
        }

        fn ctx(&self) -> PolicyEvalContext<'_> {
            PolicyEvalContext {
                policy: &self.policy,
                cap_chain: &self.chain,
                root_cap_chain: &self.chain,
                effective_cap: CapSet::HOST_CEILING,
                trust: self.trust,
                isolation: &self.isolation,
                work_item_id: WorkItemId(1),
                lineage: &[AttemptId(1)],
                work_live: true,
                mount_generation: 1,
                now_ms: 10,
                resolved_target: None,
                repo_instance_id: &self.repo,
                bot: &self.bot,
                entry_blobs: &self.blobs,
            }
        }

        fn manifest(&self, class: ActionClass, target: &str) -> ActionManifest {
            let shell = matches!(class, ActionClass::WorkspaceShell);
            ActionManifest {
                request_id: RequestId(1),
                attempt_id: AttemptId(1),
                attempt_epoch: AttemptEpoch(1),
                lease_generation: 1,
                action_class: class,
                exe_path: "/usr/bin/npm".into(),
                exe_digest: [7; 32],
                argv: if shell { vec!["npm".into(), "test".into()] } else { vec![] },
                cwd_rel: ".".into(),
                env_hash: [0; 32],
                tree_oid: "t".into(),
                target_resource: target.into(),
                expected_old: None,
                policy_deps: self
                    .policy
                    .issue_deps(&DepObject::Action, &self.chain)
                    .unwrap_or(PolicyDeps::unknown()),
                affected_paths: vec![],
                identity: ActionIdentity {
                    env_policy_digest: [9; 32],
                    entry_closure: vec![EntryBlob {
                        path: "package.json".into(),
                        blob_oid: "a".repeat(40),
                    }],
                    ..Default::default()
                },
            }
        }

        fn predicate(&self, m: &ActionManifest) -> Option<ActionPredicate> {
            generalize(m, &self.ctx().control_classes(m))
        }

        fn card_rule(&self, m: &ActionManifest) -> StandingRule {
            StandingRule {
                origin: RuleOrigin::Card {
                    request_id: m.request_id,
                    manifest_digest: m.canonical_digest(),
                },
                auth_method: AuthMethod::ChannelSession,
                ..rule_of(1, "a", self.predicate(m).unwrap())
            }
        }

        fn install(&mut self, rule: StandingRule) {
            let change = PolicyChange { create_rule: Some(rule), ..Default::default() };
            self.policy = self.policy.amend(change).unwrap();
        }

        fn allowed_by_rule(&self, m: &ActionManifest) -> bool {
            matches!(
                evaluate_action(m, &self.ctx(), &[]),
                AuthorizationDecision::Allow { source: AuthorizationSource::Rule(..), .. }
            )
        }
    }

    #[test]
    fn generalize_copies_the_manifest_and_matches_nothing_else() {
        let mut w = World::new();
        let m = w.manifest(ActionClass::WorkspaceShell, "npm test");
        let p = w.predicate(&m).unwrap();
        assert_eq!((p.argv_prefix.clone(), p.argv_tail), (m.argv.clone(), ArgvTail::Exact));
        assert_eq!(p.exe_digest, Some(m.exe_digest));
        assert_eq!(p.entry_closure, m.identity.entry_closure);
        assert_eq!(p.env_policy_digest, m.identity.env_policy_digest);
        assert_eq!(p.target_pattern.as_deref(), Some("npm test"));
        w.install(w.card_rule(&m));
        assert!(w.allowed_by_rule(&m));

        type Mutate = fn(&mut ActionManifest);
        let others: [Mutate; 9] = [
            |m| m.argv.push("--watch".into()),
            |m| m.argv[1] = "run".into(),
            |m| m.exe_digest = [8; 32],
            |m| m.cwd_rel = "sub".into(),
            |m| m.identity.env_policy_digest = [1; 32],
            |m| m.target_resource = "npm test 2".into(),
            |m| m.affected_paths = vec!["src/a.rs".into()],
            |m| m.identity.shim_chain = vec!["npm.sh".into()],
            |m| m.exe_path = "npm.cmd".into(),
        ];
        for (i, mutate) in others.into_iter().enumerate() {
            let mut other = m.clone();
            mutate(&mut other);
            assert!(!w.allowed_by_rule(&other), "case {i}");
        }
    }

    #[test]
    fn some_actions_have_no_predicate() {
        let w = World::new();
        type Mutate = fn(&mut ActionManifest);
        let cases: [Mutate; 9] = [
            |m| m.argv = vec!["x".into(); 9],
            |m| m.argv[1] = "x".repeat(129),
            |m| m.exe_digest = [0; 32],
            |m| m.identity.env_policy_digest = [0; 32],
            |m| m.identity.entry_closure.clear(),
            |m| m.exe_path = "npm.CMD".into(),
            |m| m.identity.shim_chain = vec!["shim".into()],
            |m| m.target_resource = "npm *".into(),
            |m| m.affected_paths = vec!["src/**".into()],
        ];
        for (i, mutate) in cases.into_iter().enumerate() {
            let mut m = w.manifest(ActionClass::WorkspaceShell, "npm test");
            assert!(manifest_tiers(&m, &w.ctx()).contains(&ApprovalTier::Always));
            mutate(&mut m);
            assert!(w.predicate(&m).is_none(), "case {i}");
            assert!(!manifest_tiers(&m, &w.ctx()).contains(&ApprovalTier::Always), "case {i}");
        }
        for class in [
            ActionClass::ProtectedPathWrite,
            ActionClass::ProtectedBranchPush,
            ActionClass::DestructiveDelete,
            ActionClass::UnknownExternalWrite,
            ActionClass::PolicyRelax,
            ActionClass::CredentialOrSandboxWeaken,
        ] {
            assert!(w.predicate(&w.manifest(class, "x")).is_none(), "{class:?}");
        }
        // An MCP tool without a hosted identity is an unknown external write.
        assert!(w.predicate(&w.manifest(ActionClass::HostedMcpTool, "x")).is_none());
    }

    #[test]
    fn every_guard_is_checked_again_when_a_rule_matches() {
        let mut w = World::new();
        let m = w.manifest(ActionClass::WorkspaceShell, "npm test");
        w.install(w.card_rule(&m));
        assert!(w.allowed_by_rule(&m));

        w.blobs.insert("package.json".into(), "b".repeat(40));
        assert!(!w.allowed_by_rule(&m), "package.json was edited");
        w.blobs.clear();
        assert!(!w.allowed_by_rule(&m), "package.json was deleted");
        w.blobs.insert("package.json".into(), "a".repeat(40));

        w.trust = TrustLevel::UntrustedExternal;
        assert!(!w.allowed_by_rule(&m), "tainted");
        w.trust = TrustLevel::InternalDerived;
        w.isolation.network_denied = false;
        assert!(!w.allowed_by_rule(&m), "isolation is gone");
        w.isolation.network_denied = true;
        w.repo = RepoInstanceId("repo-b".into());
        assert!(!w.allowed_by_rule(&m), "another repository");
        w.repo = RepoInstanceId("repo-a".into());
        w.bot = BotId("b".into());
        assert!(!w.allowed_by_rule(&m), "another Bot");
        w.bot = BotId("a".into());
        assert!(w.allowed_by_rule(&m));

        let revoke_rule = Some((RuleId(1), UserId("alice".into()), 20));
        w.policy = w.policy.amend(PolicyChange { revoke_rule, ..Default::default() }).unwrap();
        assert!(!w.allowed_by_rule(&m), "revoked");
    }

    #[test]
    fn a_protected_path_wins_over_an_older_rule() {
        let mut w = World::new();
        let mut rule = file_rule(1, "a", "src/**");
        rule.action_predicate.exe_digest = Some([7; 32]);
        rule.action_predicate.env_policy_digest = [9; 32];
        w.install(rule);
        let write = |w: &World, path: &str| {
            let mut m = w.manifest(ActionClass::WorkspaceFileWrite, path);
            m.affected_paths = vec![path.into()];
            m
        };
        assert!(w.allowed_by_rule(&write(&w, "src/ci/run.sh")));
        for outside in ["src", "srcx/a", "src/../b", "other/a"] {
            assert!(!w.allowed_by_rule(&write(&w, outside)), "{outside}");
        }
        let protected_paths = Some(vec!["src/ci".into()]);
        w.policy = w.policy.amend(PolicyChange { protected_paths, ..Default::default() }).unwrap();
        assert!(!w.allowed_by_rule(&write(&w, "src/ci/run.sh")));
        assert!(w.allowed_by_rule(&write(&w, "src/a.rs")));
    }

    #[test]
    fn workspace_path_tails_refuse_options_and_escapes() {
        let mut w = World::new();
        let mut m = w.manifest(ActionClass::WorkspaceShell, "npm test");
        let mut p = w.predicate(&m).unwrap();
        p.argv_tail = ArgvTail::WorkspacePaths;
        w.install(rule_of(1, "a", p));
        for (tail, ok) in [
            (vec![], true),
            (vec!["src/a.test.ts"], true),
            (vec!["src/a", "src/b"], true),
            (vec!["--config=evil.js"], false),
            (vec!["-x"], false),
            (vec!["../secret"], false),
            (vec!["/etc/passwd"], false),
            (vec![".github/workflows/ci.yml"], false),
        ] {
            m.argv = vec!["npm".into(), "test".into()];
            m.argv.extend(tail.iter().map(|t| t.to_string()));
            assert_eq!(w.allowed_by_rule(&m), ok, "{tail:?}");
        }
    }

    #[test]
    fn a_card_rule_is_presence_free_only_if_every_condition_holds() {
        let shell = |w: &World| w.manifest(ActionClass::WorkspaceShell, "npm test");
        let free = |w: &World, m: &ActionManifest, rule: &StandingRule, recoverable| {
            let ctx = w.ctx();
            presence_free(rule, Some(RuleSource { manifest: m, ctx: &ctx, recoverable }))
        };
        let w = World::new();
        let m = shell(&w);
        let rule = w.card_rule(&m);
        assert!(free(&w, &m, &rule, true));
        assert!(!free(&w, &m, &rule, false), "not restorable from a snapshot");
        assert!(!presence_free(&rule, None));

        let all = StandingRule {
            scope: RuleScope { bots: RuleBots::AllBots, ..rule.scope.clone() },
            ..rule.clone()
        };
        assert!(!free(&w, &m, &all, true));
        let page = StandingRule { origin: RuleOrigin::RulesPage, ..rule.clone() };
        assert!(!free(&w, &m, &page, true));
        let mut wider = rule.clone();
        wider.action_predicate.argv_tail = ArgvTail::WorkspacePaths;
        assert!(!free(&w, &m, &wider, true));

        let mut tier0 = World::new();
        tier0.isolation.bot_home_readonly = false;
        assert!(!free(&tier0, &shell(&tier0), &rule, true), "Tier 0");

        let mut w = World::new();
        w.install(StandingRule { rule_id: RuleId(9), ..all });
        assert!(!free(&w, &shell(&w), &rule, true), "the same predicate exists for more Bots");

        let mut tool = World::new().manifest(ActionClass::HostedMcpTool, "mcp:x");
        tool.identity.tool = Some(ade_proto::ToolId {
            server_digest: [1; 32],
            tool_name: "x".into(),
            input_schema_digest: [2; 32],
        });
        let w = World::new();
        let rule = w.card_rule(&tool);
        assert!(!free(&w, &tool, &rule, true), "K1c always needs presence");
    }

    #[test]
    fn creation_checks_presence_capacity_and_protected_targets() {
        let w = World::new();
        let check = |w: &World, rule: StandingRule| {
            let change = PolicyChange { create_rule: Some(rule.clone()), ..Default::default() };
            check_new_rule(&rule, &w.policy.amend(change)?, None)
        };
        for (class, target) in [
            (ActionClass::TicketWriteback, "ticket:local/1"),
            (ActionClass::NonProtectedBranchPush, "ade/x"),
            (ActionClass::NetworkEgress, "registry.npmjs.org"),
        ] {
            let p = w.predicate(&{
                let mut m = w.manifest(class, target);
                m.argv = vec!["tool".into()];
                m
            });
            let present = rule_of(1, "a", p.unwrap());
            let channel =
                StandingRule { auth_method: AuthMethod::ChannelSession, ..present.clone() };
            assert_eq!(check(&w, channel), Err(PolicyError::PresenceRequired), "{class:?}");
            assert_eq!(check(&w, present), Ok(()), "{class:?}");
        }
        let push = |target: &str| {
            let mut r = rule_of(1, "a", w.predicate(&w.manifest(ActionClass::TicketWriteback, "t")).unwrap());
            r.action_predicate.target_pattern = Some(target.into());
            r.predicate_digest = r.action_predicate.digest();
            r
        };
        for target in ["main", "refs/heads/Main", "ma*", "release/1", "HEAD"] {
            assert!(check(&w, push(target)).is_err(), "{target}");
        }
        assert_eq!(check(&w, push("ade/*")), Ok(()));
        for path in [".github/**", ".claude/x", ".ade/**", ".mcp.json"] {
            assert!(check(&w, file_rule(1, "a", path)).is_err(), "{path}");
        }

        let mut full = World::new();
        for id in 1..=50 {
            full.install(file_rule(id, "a", &format!("src/{id}.rs")));
        }
        assert!(matches!(
            check(&full, file_rule(51, "a", "src/x.rs")),
            Err(PolicyError::RuleRejected(_))
        ));
        let all_bots = |id: u64| {
            let mut r = file_rule(id, "a", &format!("src/{id}.rs"));
            r.scope.bots = RuleBots::AllBots;
            r
        };
        let mut shared = World::new();
        for id in 1..=10 {
            shared.install(all_bots(id));
        }
        assert!(check(&shared, all_bots(11)).is_err());
        assert_eq!(check(&shared, file_rule(11, "a", "src/x.rs")), Ok(()));
    }

    #[test]
    fn presence_is_required_for_every_kind_of_relaxation_and_for_no_tightening() {
        let mut w = World::new();
        let low = CapSet::DEFAULT_LOCAL_SAFE;
        let change = PolicyChange {
            host_cap: Some(low),
            protected_paths: Some(vec!["ci/x".into()]),
            create_rule: Some(file_rule(1, "a", "src/a.rs")),
            ..Default::default()
        };
        w.policy = w.policy.amend(change).unwrap();
        let base = w.policy.clone();
        let branches = base.protected_branches().to_vec();
        let relaxations = [
            PolicyChange { host_cap: Some(CapSet::HOST_CEILING), ..Default::default() },
            PolicyChange { protected_paths: Some(vec![]), ..Default::default() },
            PolicyChange {
                protected_branches: Some(vec!["main".into(), "master".into()]),
                ..Default::default()
            },
            PolicyChange { auto_continue: Some(true), ..Default::default() },
            PolicyChange {
                recipe: Some((TargetRef("main".into()), [1; 32])),
                ..Default::default()
            },
            PolicyChange { create_rule: Some(file_rule(2, "a", "src/b.rs")), ..Default::default() },
        ];
        for (i, change) in relaxations.into_iter().enumerate() {
            let after = base.amend(change).unwrap();
            assert!(review_amendment(&base, &after, None).presence_required, "case {i}");
            let rev = base.revision();
            let as_ = |auth| check_amendment(&base, &after, rev, None, auth);
            assert_eq!(as_(AuthMethod::ChannelSession), Err(PolicyError::PresenceRequired));
            assert!(as_(AuthMethod::Presence).is_ok(), "case {i}");
            assert!(
                check_amendment(&base, &after, rev - 1, None, AuthMethod::Presence).is_err(),
                "stale revision"
            );
        }
        // Widening an existing rule in place.
        let mut rule = file_rule(1, "a", "src/a.rs");
        rule.scope.bots = RuleBots::AllBots;
        let mut wide = PolicyEnvelope::new(low, &TargetRef("main".into()));
        wide.replay_rule_created(rule);
        let review = review_amendment(&base, &wide, Some(RuleId(1)));
        assert_eq!(review.delta_auto.rules, [RuleId(1)]);
        assert!(review.presence_required);

        let tightenings = [
            PolicyChange { host_cap: Some(CapSet::CAP_READ_REPO), ..Default::default() },
            PolicyChange {
                protected_paths: Some(vec!["ci/x".into(), "ci/y".into()]),
                protected_branches: Some(branches),
                auto_continue: Some(false),
                ..Default::default()
            },
            PolicyChange {
                revoke_rule: Some((RuleId(1), UserId("alice".into()), 5)),
                ..Default::default()
            },
        ];
        for (i, change) in tightenings.into_iter().enumerate() {
            let after = base.amend(change).unwrap();
            let auth = AuthMethod::ChannelSession;
            let review = check_amendment(&base, &after, base.revision(), None, auth).unwrap();
            assert!(!review.presence_required, "case {i}");
        }
        let too_much = base
            .amend(PolicyChange { host_cap: Some(CapSet::TOP), ..Default::default() })
            .unwrap();
        assert!(check_amendment(&base, &too_much, base.revision(), None, AuthMethod::Presence)
            .is_err());
    }
}
