//! v2.2 分节策略依赖摘要模型（`docs/ade-spec.md` 域 5 B25：`DepKeys` 封闭表与 `Valid(o, P)`）。
//!
//! 「解析依赖节」与「求 SHA-256」分为 2 步。Kani 证明第 1 步，SHA-256 抗碰撞是假设。

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BotId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleId(pub u64);
/// 模型用整数身份代替分支名。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TargetRef(pub u64);

/// 变体的声明顺序就是摘要的规范化键序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SectionKey {
    CapHost,
    CapBot(BotId),
    Protected,
    Recipe(TargetRef),
    Autonomy,
    Rule(RuleId),
}

/// 携带 `policy_deps` 的对象种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepObject {
    ActionManifest,
    ApprovalToken,
    AuthorizationCard,
    ScopedGrant,
    VerifiedCandidate(TargetRef),
    ReviewProof(TargetRef),
    ExecuteStandingRule(RuleId),
    ContinueTurn,
    CompleteNonCode,
    ResumeInterrupted,
    EnqueueAutoMerge(TargetRef),
    DispatchApprovedPlan,
}

/// 依赖键表的 1 行。`cap_chain` 表示 `Cap(Host)` 加权限链上每个 Bot 的 `Cap(Bot(b))`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepRow {
    pub cap_chain: bool,
    pub protected: bool,
    pub recipe: Option<TargetRef>,
    pub autonomy: bool,
    pub rule: Option<RuleId>,
}

const NO_DEPS: DepRow = DepRow {
    cap_chain: false,
    protected: false,
    recipe: None,
    autonomy: false,
    rule: None,
};

/// `DepKeys` 封闭表。没有通配分支：新增对象种类时必须补 1 行，否则编译失败。
/// `DispatchApprovedPlan` 的依赖键在规约里未定，返回 `None`，它的证明不能跨事务有效。
pub fn dep_row(object: DepObject) -> Option<DepRow> {
    match object {
        DepObject::ActionManifest
        | DepObject::ApprovalToken
        | DepObject::AuthorizationCard
        | DepObject::ScopedGrant => Some(DepRow {
            cap_chain: true,
            protected: true,
            ..NO_DEPS
        }),
        DepObject::VerifiedCandidate(target) | DepObject::ReviewProof(target) => Some(DepRow {
            protected: true,
            recipe: Some(target),
            ..NO_DEPS
        }),
        DepObject::ExecuteStandingRule(rule) => Some(DepRow {
            cap_chain: true,
            protected: true,
            rule: Some(rule),
            ..NO_DEPS
        }),
        DepObject::ContinueTurn | DepObject::CompleteNonCode | DepObject::ResumeInterrupted => {
            Some(DepRow {
                autonomy: true,
                ..NO_DEPS
            })
        }
        DepObject::EnqueueAutoMerge(target) => Some(DepRow {
            protected: true,
            recipe: Some(target),
            autonomy: true,
            ..NO_DEPS
        }),
        DepObject::DispatchApprovedPlan => None,
    }
}

/// 模型的权限链长度上界。超出时失败关闭。
pub const MAX_CAP_CHAIN: usize = 4;
/// 最大的 1 行：`Cap(Host)` + 权限链 + `Protected` + `Rule`。
pub const MAX_DEP_KEYS: usize = MAX_CAP_CHAIN + 3;

/// 按 `SectionKey` 严格递增排列的依赖键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepKeys {
    slots: [Option<SectionKey>; MAX_DEP_KEYS],
    len: usize,
}

impl DepKeys {
    fn push(&mut self, key: SectionKey) {
        self.slots[self.len] = Some(key);
        self.len += 1;
    }

    pub fn slots(&self) -> &[Option<SectionKey>; MAX_DEP_KEYS] {
        &self.slots
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn contains(&self, key: SectionKey) -> bool {
        self.slots.contains(&Some(key))
    }
}

/// 权限链是集合：去重并排序。空链或超长链返回 `None`。
fn canonical_chain(chain: &[BotId]) -> Option<([BotId; MAX_CAP_CHAIN], usize)> {
    if chain.is_empty() || chain.len() > MAX_CAP_CHAIN {
        return None;
    }
    let mut out = [BotId(0); MAX_CAP_CHAIN];
    let mut len = 0;
    for &bot in chain {
        let mut pos = 0;
        while pos < len && out[pos] < bot {
            pos += 1;
        }
        if pos < len && out[pos] == bot {
            continue;
        }
        let mut i = len;
        while i > pos {
            out[i] = out[i - 1];
            i -= 1;
        }
        out[pos] = bot;
        len += 1;
    }
    Some((out, len))
}

/// 对象的依赖键集合。`cap_chain` 只在该行需要权限链时读取。
pub fn dep_keys(object: DepObject, cap_chain: &[BotId]) -> Option<DepKeys> {
    let row = dep_row(object)?;
    let mut keys = DepKeys {
        slots: [None; MAX_DEP_KEYS],
        len: 0,
    };
    if row.cap_chain {
        let (chain, len) = canonical_chain(cap_chain)?;
        keys.push(SectionKey::CapHost);
        for bot in chain.iter().take(len) {
            keys.push(SectionKey::CapBot(*bot));
        }
    }
    if row.protected {
        keys.push(SectionKey::Protected);
    }
    if let Some(target) = row.recipe {
        keys.push(SectionKey::Recipe(target));
    }
    if row.autonomy {
        keys.push(SectionKey::Autonomy);
    }
    if let Some(rule) = row.rule {
        keys.push(SectionKey::Rule(rule));
    }
    Some(keys)
}

/// 解析结果，即摘要的原像。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedSections<D> {
    slots: [Option<(SectionKey, D)>; MAX_DEP_KEYS],
}

/// 逐键读取节摘要。任一键缺失时返回 `None`。
pub fn resolve_sections<D: Copy>(
    keys: &DepKeys,
    lookup: impl Fn(SectionKey) -> Option<D>,
) -> Option<ResolvedSections<D>> {
    let mut slots = [None; MAX_DEP_KEYS];
    for (slot, key) in slots.iter_mut().zip(&keys.slots) {
        if let Some(key) = *key {
            *slot = Some((key, lookup(key)?));
        }
    }
    Some(ResolvedSections { slots })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutonomySwitches {
    pub auto_continue: bool,
    pub auto_complete_noncode: bool,
    /// 模型省略 `target_patterns`。
    pub auto_merge: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleStatus {
    Active,
    Revoked,
}

/// 分节策略信封。`sections` 只保存节摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEnvelope {
    revision: u64,
    autonomy: AutonomySwitches,
    rules: BTreeMap<RuleId, RuleStatus>,
    sections: BTreeMap<SectionKey, [u8; 32]>,
}

fn section_hash(tag: &[u8], body: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-POLICY-SECTION-V4\0");
    h.update((tag.len() as u64).to_be_bytes());
    h.update(tag);
    h.update(body);
    h.finalize().into()
}

impl PolicyEnvelope {
    pub fn new(autonomy: AutonomySwitches) -> Self {
        let mut policy = Self {
            revision: 0,
            autonomy,
            rules: BTreeMap::new(),
            sections: BTreeMap::new(),
        };
        policy.write_autonomy(autonomy);
        policy
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn autonomy(&self) -> AutonomySwitches {
        self.autonomy
    }

    fn write_autonomy(&mut self, a: AutonomySwitches) {
        self.autonomy = a;
        let body = [
            a.auto_continue as u8,
            a.auto_complete_noncode as u8,
            a.auto_merge as u8,
        ];
        self.sections
            .insert(SectionKey::Autonomy, section_hash(b"autonomy", &body));
    }

    fn bump(&mut self) -> Option<()> {
        self.revision = self.revision.checked_add(1)?;
        Some(())
    }

    pub fn set_autonomy(&mut self, autonomy: AutonomySwitches) -> Option<()> {
        self.bump()?;
        self.write_autonomy(autonomy);
        Some(())
    }

    /// 写 `Cap`、`Protected`、`Recipe` 节。`Autonomy` 和 `Rule` 有专用入口，这里返回 `None`。
    pub fn set_section(&mut self, key: SectionKey, body: &[u8]) -> Option<()> {
        match key {
            SectionKey::Autonomy | SectionKey::Rule(_) => return None,
            SectionKey::CapHost
            | SectionKey::CapBot(_)
            | SectionKey::Protected
            | SectionKey::Recipe(_) => {}
        }
        self.bump()?;
        self.sections.insert(key, section_hash(b"body", body));
        Some(())
    }

    /// `RuleId` 不复用：已存在或已撤销的编号返回 `None`。
    pub fn create_rule(&mut self, rule: RuleId, predicate: &[u8]) -> Option<()> {
        if self.rules.contains_key(&rule) {
            return None;
        }
        self.bump()?;
        self.rules.insert(rule, RuleStatus::Active);
        self.sections.insert(
            SectionKey::Rule(rule),
            section_hash(b"rule-active", predicate),
        );
        Some(())
    }

    pub fn revoke_rule(&mut self, rule: RuleId) -> Option<()> {
        if !self.rule_active(rule) {
            return None;
        }
        self.bump()?;
        self.rules.insert(rule, RuleStatus::Revoked);
        self.sections.insert(
            SectionKey::Rule(rule),
            section_hash(b"rule-revoked", &rule.0.to_be_bytes()),
        );
        Some(())
    }

    pub fn rule_active(&self, rule: RuleId) -> bool {
        self.rules.get(&rule) == Some(&RuleStatus::Active)
    }

    pub fn section(&self, key: SectionKey) -> Option<[u8; 32]> {
        self.sections.get(&key).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyDeps {
    /// 只作历史归属，不参与有效性判定。
    pub issued_at_rev: u64,
    pub deps_digest: [u8; 32],
}

/// `H(按键排序的 (SectionKey, section_digest) 列表)`。
pub fn deps_digest(policy: &PolicyEnvelope, keys: &DepKeys) -> Option<[u8; 32]> {
    let resolved = resolve_sections(keys, |key| policy.section(key))?;
    let mut h = Sha256::new();
    h.update(b"ADE-POLICY-DEPS-V4\0");
    h.update((keys.len() as u64).to_be_bytes());
    for (key, digest) in resolved.slots.iter().flatten() {
        let (tag, id) = match *key {
            SectionKey::CapHost => (0u8, 0),
            SectionKey::CapBot(b) => (1, b.0),
            SectionKey::Protected => (2, 0),
            SectionKey::Recipe(t) => (3, t.0),
            SectionKey::Autonomy => (4, 0),
            SectionKey::Rule(r) => (5, r.0),
        };
        h.update([tag]);
        h.update(id.to_be_bytes());
        h.update(digest);
    }
    Some(h.finalize().into())
}

pub fn issue_deps(policy: &PolicyEnvelope, keys: &DepKeys) -> Option<PolicyDeps> {
    Some(PolicyDeps {
        issued_at_rev: policy.revision(),
        deps_digest: deps_digest(policy, keys)?,
    })
}

/// `Valid(o, P)`。摘要无法计算时判为无效。
pub fn deps_valid(deps: &PolicyDeps, policy: &PolicyEnvelope, keys: &DepKeys) -> bool {
    deps_digest(policy, keys) == Some(deps.deps_digest)
}
