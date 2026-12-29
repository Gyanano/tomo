//! Approval tiers a card may offer (`docs/ade-spec.md` v2.2 §3 Domain 5 B26, T4.8 a/b).

use std::collections::BTreeSet;

use ade_proto::{
    ActionManifest, ApprovalTier, ControlClass, IsolationCapabilities, RuleActionClass, SandboxTier,
    TierSet, TrustLevel,
};

use crate::evaluator::PolicyEvalContext;
use crate::rules::{generalize, known_digest, predicate_hits_protected, MAX_ACTIVE_RULES};

/// Executable identity of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellIdentity {
    pub has_exe_digest: bool,
    pub entry_closure_nonempty: bool,
    pub is_batch_script: bool,
    pub shim_chain_empty: bool,
}

impl ShellIdentity {
    pub fn of(manifest: &ActionManifest) -> Self {
        Self {
            has_exe_digest: known_digest(manifest.exe_digest).is_some(),
            entry_closure_nonempty: !manifest.identity.entry_closure.is_empty(),
            is_batch_script: is_batch_script(&manifest.exe_path),
            shim_chain_empty: manifest.identity.shim_chain.is_empty(),
        }
    }

    pub fn supports_always(&self) -> bool {
        self.has_exe_digest
            && self.entry_closure_nonempty
            && !self.is_batch_script
            && self.shim_chain_empty
    }
}

/// `cmd.exe` parses the arguments of these files again, so `argv` does not say what will run.
/// Windows ignores trailing dots and spaces in a file name.
pub fn is_batch_script(path: &str) -> bool {
    let name = path.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    name.ends_with(".cmd") || name.ends_with(".bat")
}

/// `Row(K)` from the point of view of a card. K4 and K5 get rules on the rules page only.
fn row(class: ControlClass) -> &'static [ApprovalTier] {
    use ApprovalTier::{Always, Once, Session};
    match class {
        ControlClass::K1a
        | ControlClass::K1b
        | ControlClass::K1c
        | ControlClass::K2
        | ControlClass::K3 => &[Once, Session, Always],
        ControlClass::K4 | ControlClass::K5 => &[Once, Session],
        ControlClass::K6 | ControlClass::K7 | ControlClass::K8 => &[Once],
        ControlClass::K9 => &[],
    }
}

/// Pure. An action in several classes gets the intersection of their rows, never the row of its
/// most harmless class. No class at all means classification failed, and nothing is offered.
pub fn offered_tiers(
    classes: &BTreeSet<ControlClass>,
    protected_hit: bool,
    trust: TrustLevel,
    isolation: &IsolationCapabilities,
    shell_identity: Option<&ShellIdentity>,
    active_rules: usize,
) -> TierSet {
    use ApprovalTier::{Always, Once, Session};
    if classes.is_empty() {
        return TierSet::new();
    }
    let mut tiers = TierSet::from([Once, Session, Always]);
    tiers.retain(|t| classes.iter().all(|c| row(*c).contains(t)));
    if protected_hit {
        tiers.retain(|t| *t == Once);
    }
    if trust == TrustLevel::UntrustedExternal {
        tiers.remove(&Always);
        if !(classes.iter().all(|c| c.allowed_when_tainted()) && isolation.enforced_isolation()) {
            tiers.remove(&Session);
        }
    }
    let is_shell = classes
        .iter()
        .filter_map(|c| RuleActionClass::from_control(*c))
        .any(RuleActionClass::is_shell);
    if (is_shell && !shell_identity.is_some_and(ShellIdentity::supports_always))
        || active_rules >= MAX_ACTIVE_RULES
    {
        tiers.remove(&Always);
    }
    tiers
}

/// `OfferedTiers(s, m)` for a manifest. `Always` also needs a predicate that can be stored.
pub fn manifest_tiers(manifest: &ActionManifest, ctx: &PolicyEvalContext<'_>) -> TierSet {
    let classes = ctx.control_classes(manifest);
    let protected = classes.contains(&ControlClass::K6) || classes.contains(&ControlClass::K7);
    let mut tiers = offered_tiers(
        &classes,
        protected,
        ctx.trust,
        ctx.isolation,
        Some(&ShellIdentity::of(manifest)),
        ctx.policy.active_rules().count(),
    );
    if !generalize(manifest, &classes).is_some_and(|p| !predicate_hits_protected(&p, ctx.policy)) {
        tiers.remove(&ApprovalTier::Always);
    }
    tiers
}

/// `Tier(a) = 0`: the arbiter session does not prove that a human is acting, because the Bot runs
/// under the same user ID.
pub fn session_proves_human(isolation: &IsolationCapabilities) -> bool {
    isolation.effective_tier() > SandboxTier::LocalTrusted
}

#[cfg(test)]
mod tests {
    use super::*;
    use ApprovalTier::{Always, Once, Session};

    const CLASSES: [ControlClass; 11] = [
        ControlClass::K1a,
        ControlClass::K1b,
        ControlClass::K1c,
        ControlClass::K2,
        ControlClass::K3,
        ControlClass::K4,
        ControlClass::K5,
        ControlClass::K6,
        ControlClass::K7,
        ControlClass::K8,
        ControlClass::K9,
    ];

    const SHELL: ShellIdentity = ShellIdentity {
        has_exe_digest: true,
        entry_closure_nonempty: true,
        is_batch_script: false,
        shim_chain_empty: true,
    };

    fn isolation(enforced: bool) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            network_denied: enforced,
            workspace_only_write: enforced,
            git_dir_readonly: enforced,
            bot_home_readonly: enforced,
            ..IsolationCapabilities::tier0_local("test", "")
        }
    }

    /// All 2^11 class sets × 4 trust levels × isolation × protected hit.
    #[test]
    fn offered_tiers_is_the_intersection_of_all_rows() {
        let trusts = [
            TrustLevel::UntrustedExternal,
            TrustLevel::InternalDerived,
            TrustLevel::HumanAuthored,
            TrustLevel::TrustedKernel,
        ];
        for bits in 0u32..1 << CLASSES.len() {
            let set: BTreeSet<_> = CLASSES
                .iter()
                .enumerate()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, c)| *c)
                .collect();
            for (trust, enforced, protected) in trusts
                .into_iter()
                .flat_map(|t| [(t, false, false), (t, false, true), (t, true, false), (t, true, true)])
            {
                let got = offered_tiers(&set, protected, trust, &isolation(enforced), Some(&SHELL), 0);
                let has = |c| set.contains(&c);
                let hard = set.iter().any(|c| c.is_hard_prohibited());
                assert_eq!(got.contains(&Once), !set.is_empty() && !has(ControlClass::K9));
                assert!(!(hard || protected) || (!got.contains(&Session) && !got.contains(&Always)));
                if has(ControlClass::K4) || has(ControlClass::K5) {
                    assert!(!got.contains(&Always), "rules page only");
                }
                if trust == TrustLevel::UntrustedExternal {
                    assert!(!got.contains(&Always));
                    let covered = set.iter().all(|c| c.allowed_when_tainted()) && enforced;
                    assert!(!got.contains(&Session) || covered);
                }
            }
        }
    }

    #[test]
    fn a_command_without_stable_identity_gets_no_always() {
        let offer = |class, identity: Option<ShellIdentity>, active| {
            let set = BTreeSet::from([class]);
            let trust = TrustLevel::HumanAuthored;
            offered_tiers(&set, false, trust, &isolation(true), identity.as_ref(), active)
                .contains(&Always)
        };
        for class in [ControlClass::K1b, ControlClass::K2] {
            assert!(offer(class, Some(SHELL), 49));
            assert!(!offer(class, Some(SHELL), 50), "capacity");
            assert!(!offer(class, None, 0));
            for broken in [
                ShellIdentity { has_exe_digest: false, ..SHELL },
                ShellIdentity { entry_closure_nonempty: false, ..SHELL },
                ShellIdentity { is_batch_script: true, ..SHELL },
                ShellIdentity { shim_chain_empty: false, ..SHELL },
            ] {
                assert!(!offer(class, Some(broken), 0), "{broken:?}");
            }
        }
        assert!(offer(ControlClass::K1a, None, 0));
        for name in ["npm.cmd", "C:\\x\\RUN.BAT", "npm.cmd. "] {
            assert!(is_batch_script(name), "{name}");
        }
        assert!(!is_batch_script("/usr/bin/cmd"));
    }
}
