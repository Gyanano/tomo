// M3: L0 三分授权（OneShotApproval / ScopedGrant / AmendPolicy）、实时父子权限格与两阶段外部效果账本
// 覆盖定理: T4, T8
// v2.2 增量（覆盖 T4.6, T4.7, T4.8；§8.3.1）:
//   B25  分节策略与 policy_deps：令牌、授权、规则证明按依赖节判定有效性，policy_rev 只作历史序号
//   B26~B31  三档授权卡、offered_tiers、StandingRule、ApproveAndAmend、ScopedGrant v2.2 契约
//   B32  指认式规则提议；B34 在场挑战抽象；B36 软偏好自组合；B38 HumanAnswered
//   B42  唯一授权来源、Tx2 重检、CancelledBeforeDispatch
// 幽灵字段（az.decisions、az.deducts、az.allows、az.rule_creates、az.dispatches）记录判定时刻的事实，
// 它们的计算不依赖动作的守卫。
// 抽象: 容量上限取 3（全部规则）和 1（AllBots 规则），对应规约的 50 和 10；同一时刻至多 1 份活跃 ScopedGrant，
// 签发新授权等于撤销旧授权。
module m3_auth_and_effects {
  pure val EFF_INTENT = "Intent"
  pure val EFF_DISPATCHING = "Dispatching"
  pure val EFF_COMMITTED = "Committed"
  pure val EFF_FAILED_PROVEN = "FailedProven"
  pure val EFF_UNKNOWN = "Unknown"
  pure val EFF_CANCELLED = "CancelledBeforeDispatch"

  pure val CLS_TICKET_WRITEBACK = "TicketWriteback"
  pure val CLS_BRANCH_PUSH = "NonProtectedPush"
  pure val CLS_PROTECTED_BRANCH = "ProtectedBranchPush"
  pure val CLS_POLICY_RELAX = "PolicyRelax"
  pure val CLS_PROTECTED_PATH = "ProtectedPathWrite"

  // v2.2 新增的动作（每个动作归入 1 个类集合，见 classes_of）
  pure val CLS_FILE = "WorkspaceFile"
  pure val CLS_SHELL = "SandboxShell"
  pure val CLS_MCP = "ManagedMcp"
  pure val CLS_NET = "NetworkHost"
  pure val CLS_NET_SHELL = "NetworkShell"     // 同时属于 K1b 与 K5
  pure val CLS_DELETE = "DestructiveDelete"
  pure val ALL_CLS = Set(CLS_TICKET_WRITEBACK, CLS_BRANCH_PUSH, CLS_PROTECTED_BRANCH, CLS_POLICY_RELAX,
    CLS_PROTECTED_PATH, CLS_FILE, CLS_SHELL, CLS_MCP, CLS_NET, CLS_NET_SHELL, CLS_DELETE)

  pure val FORBIDDEN_SCOPED = Set(CLS_PROTECTED_BRANCH, CLS_POLICY_RELAX, CLS_PROTECTED_PATH, CLS_DELETE)
  pure val ALL_CAPS = Set(1, 2, 3, 4) // 4-atom lattice

  type Token = {
    id: int,
    attempt_id: int,
    epoch: int,
    req_id: int,
    policy_rev: int,           // 历史归属，不参与有效性判定（v2.2 B25）
    deps: str -> int,
    spent: bool,
    revoked: bool
  }

  type Effect = {
    id: int,
    attempt_id: int,
    auth_kind: str,     // "OneShot" | "ScopedGrant" | "Rule"
    src_id: int,        // 授权来源编号: token_id | grant_id | rule_id
    deps: str -> int,   // 授权来源绑定的策略节摘要
    action_class: str,
    phase: str,
    dispatch_count: int,
    cap_checked: bool
  }

  var parent_local_cap: Set[int]
  var child_local_cap: Set[int]
  var policy_rev: int

  var tokens: int -> Token
  var next_token_id: int
  var active_req: int -> int        // attempt_id -> pending request id (0=none)
  var scoped_remaining: int
  var scoped_rev: int

  var effects: int -> Effect
  var next_effect_id: int
  var external_exec_count: int -> int // effect_id -> 外部世界真实执行次数
  var host_crashed: bool

  // v2.1（E7 / F14）: 仓库实例绑定与受保护状态。
  // applied_* 记录"最近一次被接受的变更请求"携带的绑定，以及接受瞬间内核自己的绑定。
  type RepoBinding = {
    instance_id: int,
    mount_gen: int,
    protected_state: int,
    applied_req_repo: int,
    applied_req_gen: int,
    applied_k_repo: int,
    applied_k_gen: int
  }
  var repo: RepoBinding

  // ===== v2.2 类型与常量 =====
  pure val TRUST_EXTERNAL = 0
  pure val TRUST_INTERNAL = 1
  pure val ATTEMPTS = Set(1, 2, 3)
  // 尝试 1、2 属于工单 1（2 是 1 的子尝试），尝试 3 是工单 2 的根尝试。尝试 i 属于 Bot i
  pure def work_of(aid: int): int = if (aid == 3) 2 else 1
  pure def ancestors(aid: int): Set[int] = if (aid == 2) Set(1) else Set()
  pure def cap_chain(aid: int): Set[int] = ancestors(aid).union(Set(aid))

  pure val ONCE = "Once"
  pure val SESSION = "Session"
  pure val ALWAYS = "Always"
  pure val AUTH_CHANNEL = 0
  pure val AUTH_PRESENCE = 1
  pure val MAX_RULES = 3
  pure val MAX_ALLBOTS = 1
  pure val GRANT_USES = 3
  pure val RULE_IDS = Set(1, 2, 3, 4)
  pure val LOW_RISK = Set("K1a", "K1b", "K2", "K3")
  pure val RULE_CLASSES = Set("K1a", "K1b", "K1c", "K2", "K3", "K4", "K5")

  pure def classes_of(cls: str): Set[str] =
    if (cls == CLS_FILE) Set("K1a")
    else if (cls == CLS_SHELL) Set("K1b")
    else if (cls == CLS_MCP) Set("K1c")
    else if (cls == CLS_TICKET_WRITEBACK or cls == CLS_BRANCH_PUSH) Set("K4")
    else if (cls == CLS_NET) Set("K5")
    else if (cls == CLS_NET_SHELL) Set("K1b", "K5")
    else if (cls == CLS_PROTECTED_PATH) Set("K6")
    else if (cls == CLS_PROTECTED_BRANCH) Set("K7")
    else if (cls == CLS_DELETE) Set("K8")
    else Set("K9")

  // 档位矩阵 Row(K)
  pure def row(k: str): Set[str] =
    if (LOW_RISK.contains(k) or k == "K1c") Set(ONCE, SESSION, ALWAYS)
    else if (k == "K4" or k == "K5") Set(ONCE, SESSION)
    else if (k == "K9") Set()
    else Set(ONCE)

  // 策略分节与依赖键表
  pure def cap_key(bot: int): str = if (bot == 1) "CapBot1" else if (bot == 2) "CapBot2" else "CapBot3"
  pure def rule_key(rid: int): str =
    if (rid == 1) "Rule1" else if (rid == 2) "Rule2" else if (rid == 3) "Rule3" else "Rule4"
  pure val SECTIONS = Set("CapHost", "CapBot1", "CapBot2", "CapBot3", "Protected", "Autonomy",
    "Rule1", "Rule2", "Rule3", "Rule4")
  pure def dep_keys(aid: int): Set[str] =
    Set("CapHost", "Protected").union(cap_chain(aid).map(b => cap_key(b)))
  pure def deps_of(sec: str -> int, ks: Set[str]): str -> int = ks.mapBy(k => sec.get(k))
  pure def deps_valid(deps: str -> int, sec: str -> int): bool =
    deps.keys().forall(k => deps.get(k) == sec.get(k))

  type Grant = {
    id: int, work: int, root: int, classes: Set[str], taint_ack: bool, revoked: bool,
    mount_gen: int, deps: str -> int
  }
  type Rule = {
    id: int, cls: str, bot: int,       // bot = 0 表示 AllBots
    origin: str, auth: int, closure: int, revoked: bool
  }
  type Card = { open: bool, req: int, cls: str, deps: str -> int }
  type Cmd = { id: int, user: int, kind: str, repo: int, gen: int, auth: int, challenge: int }

  type Az = {
    sec: str -> int,                   // 每个策略节的摘要（抽象为版本号）
    trust: int -> int, tier: int -> int, enforced: int -> bool,
    prot: Set[str],                    // 目标被策略列为受保护的动作
    closure: int,                      // 工作区里 entry_closure 的当前内容
    grant: Grant, rules: int -> Rule, card: int -> Card,
    closed_works: Set[int],
    ask: Set[int],                     // 未关闭的澄清问题（按尝试）
    soft: Set[int],                    // 软偏好 AutonomyGrant
    presence_up: bool, challenge: int, next_challenge: int,
    cmds: Set[Cmd],                    // 已接受的 Arbiter 命令
    hev: Set[Cmd],                     // 已提交的 Human 主体事件，字段取自它绑定的命令
    approved: Set[(int, int, str)],    // (尝试, 请求, 动作): 以 Once 或 Session 批准过
    proposals: Set[(int, int, str)],
    rejected: Set[(int, str)],         // (Bot, 谓词) 被人类拒绝过
    denied: Set[(int, str)],
    // 幽灵
    decisions: Set[{ tier: str, offered: Set[str], cap_ok: bool, deps_ok: bool }],
    deducts: Set[{ eid: int, scope_ok: bool, live: bool, mount_ok: bool, deps_ok: bool, prot: bool, taint_ok: bool }],
    allows: Set[{ eid: int, matched: bool, revoked: bool, prot: bool, trust: int, iso_ok: bool, deps_ok: bool }],
    rule_creates: Set[{ id: int, cls: str, bot: int, auth: int, presence_free: bool, prot: bool,
                        active_after: int, all_after: int, preserved: bool }],
    dispatches: Set[(int, bool)],      // (效果, 分发瞬间来源是否仍然有效)
    pure_steps: Set[(str, int, bool)]  // 回答与软偏好步: (种类, 序号, πauth 是否不变)
  }
  var az: Az

  pure def active_rules(a: Az): Set[int] = a.rules.keys().filter(r => not(a.rules.get(r).revoked))
  pure def allbots_rules(a: Az): Set[int] = active_rules(a).filter(r => a.rules.get(r).bot == 0)
  pure def isolated(a: Az, aid: int): bool = a.tier.get(aid) >= 1 and a.enforced.get(aid)
  pure def protected_hit(a: Az, cls: str): bool =
    a.prot.contains(cls) or classes_of(cls).exists(k => k == "K6" or k == "K7")

  // T4.8(b): 类集合取交集，再按受保护命中、污点、容量收窄。函数不读取 a.soft
  pure def offered_tiers(a: Az, aid: int, cls: str): Set[str] = {
    val base = Set(ONCE, SESSION, ALWAYS).filter(t => classes_of(cls).forall(k => row(k).contains(t)))
    base.filter(t => and {
      protected_hit(a, cls) implies t == ONCE,
      (a.trust.get(aid) == TRUST_EXTERNAL and t == SESSION) implies
        (classes_of(cls).subseteq(LOW_RISK) and isolated(a, aid)),
      t == ALWAYS implies (a.trust.get(aid) >= TRUST_INTERNAL and active_rules(a).size() < MAX_RULES)
    })
  }

  // T4.8(c): 免在场条件
  pure def presence_free(a: Az, aid: int, cls: str, bot: int, origin: str): bool = and {
    origin == "Card",
    bot == aid,
    a.tier.get(aid) >= 1,
    classes_of(cls).subseteq(LOW_RISK),
    classes_of(cls).exists(k => k == "K1b" or k == "K2") implies isolated(a, aid),
    not(active_rules(a).exists(r => a.rules.get(r).bot != bot and a.rules.get(r).cls == cls))
  }

  // T4.8(d): 规则匹配（只看谓词与作用域）
  pure def rule_matches(a: Az, r: Rule, aid: int, cls: str): bool = and {
    r.cls == cls,
    r.bot == 0 or r.bot == aid,
    r.closure == a.closure
  }
  pure def rule_allows(a: Az, r: Rule, aid: int, cls: str): bool = and {
    rule_matches(a, r, aid, cls),
    not(r.revoked),
    not(protected_hit(a, cls)),
    a.trust.get(aid) >= TRUST_INTERNAL,
    classes_of(cls).exists(k => k == "K1b" or k == "K2") implies isolated(a, aid)
  }

  // T4.8(e): 授权扣减守卫
  pure def in_scope(g: Grant, aid: int): bool =
    work_of(aid) == g.work and (aid == g.root or ancestors(aid).contains(g.root))
  pure def grant_live(a: Az, g: Grant): bool = not(g.revoked) and not(a.closed_works.contains(g.work))
  pure def taint_ok(a: Az, g: Grant, aid: int, cls: str): bool =
    a.trust.get(aid) >= TRUST_INTERNAL
      or (g.taint_ack and classes_of(cls).subseteq(LOW_RISK) and isolated(a, aid))
  pure def grant_allows(a: Az, g: Grant, aid: int, cls: str, mount: int): bool = and {
    in_scope(g, aid),
    g.classes.contains(cls),
    grant_live(a, g),
    g.mount_gen == mount,
    deps_valid(g.deps, a.sec),
    not(protected_hit(a, cls)),
    taint_ok(a, g, aid, cls)
  }

  // Human 主体事件只能与 1 条已接受的命令一起产生（T4.7 a）。在场强度消费 1 个一次性挑战
  pure def with_human(a: Az, kind: str, auth: int, r: RepoBinding): Az = {
    val c = { id: a.cmds.size() + 1, user: 1, kind: kind, repo: r.instance_id, gen: r.mount_gen, auth: auth,
              challenge: if (auth == AUTH_PRESENCE) a.challenge else 0 }
    { ...a, cmds: a.cmds.union(Set(c)), hev: a.hev.union(Set(c)),
      challenge: if (auth == AUTH_PRESENCE) 0 else a.challenge }
  }
  pure def auth_available(a: Az, auth: int): bool =
    auth == AUTH_CHANNEL or (a.presence_up and a.challenge > 0)

  // πauth: 清空不属于授权状态的字段之后比较
  pure def pi_auth(a: Az): Az = {
    ...a, soft: Set(), ask: Set(), cmds: Set(), hev: Set(), pure_steps: Set()
  }

  // 写入 1 条规则。preserved 记录: 既有令牌、授权、卡片的有效性都不因新建规则改变
  pure def add_rule(a: Az, toks: int -> Token, aid: int, cls: str, bot: int, origin: str, auth: int): Az = {
    val rid = a.rules.keys().size() + 1
    val sec2 = a.sec.set(rule_key(rid), a.sec.get(rule_key(rid)) + 1)
    val b = { ...a, sec: sec2, rules: a.rules.put(rid, {
      id: rid, cls: cls, bot: bot, origin: origin, auth: auth, closure: a.closure, revoked: false }) }
    { ...b, rule_creates: a.rule_creates.union(Set({
        id: rid, cls: cls, bot: bot, auth: auth,
        presence_free: presence_free(a, aid, cls, bot, origin), prot: protected_hit(a, cls),
        active_after: active_rules(b).size(), all_after: allbots_rules(b).size(),
        preserved: and {
          deps_valid(a.grant.deps, a.sec) == deps_valid(a.grant.deps, sec2),
          a.card.keys().forall(i => deps_valid(a.card.get(i).deps, a.sec) == deps_valid(a.card.get(i).deps, sec2)),
          toks.keys().forall(t => deps_valid(toks.get(t).deps, a.sec) == deps_valid(toks.get(t).deps, sec2))
        }
      })) }
  }

  // 实时父子有效权限（与父级实时求交）
  pure def effective_child(p_cap: Set[int], c_cap: Set[int]): Set[int] =
    c_cap.intersect(p_cap)

  // F07: 动作类别所需的能力原子，执行期按参与者实时有效权限中介
  pure def required_cap(cls: str): int =
    if (Set(CLS_TICKET_WRITEBACK, CLS_FILE, CLS_SHELL).contains(cls)) 1
    else if (Set(CLS_BRANCH_PUSH, CLS_MCP, CLS_NET, CLS_NET_SHELL).contains(cls)) 2
    else 4

  pure def actor_eff_cap(aid: int, p_cap: Set[int], c_cap: Set[int]): Set[int] =
    if (aid == 1) p_cap else if (aid == 2) effective_child(p_cap, c_cap) else ALL_CAPS

  // T4.8(f): Tx2 重检。来源未撤销，并且它绑定的策略节摘要仍然相等
  def source_still_valid(ef: Effect): bool = and {
    deps_valid(ef.deps, az.sec),
    ef.auth_kind == "OneShot" implies not(tokens.get(ef.src_id).revoked),
    ef.auth_kind == "ScopedGrant" implies (ef.src_id == az.grant.id and grant_live(az, az.grant)),
    ef.auth_kind == "Rule" implies not(az.rules.get(ef.src_id).revoked)
  }

  val inv_type_ok = scoped_remaining >= 0

  // ===== v2.2 不变量 =====
  // T4(1): 每条效果恰好 1 个授权来源，1 枚令牌至多支撑 1 条效果
  val inv_t4_exactly_one_source =
    effects.keys().forall(e => {
      val ef = effects.get(e)
      and {
        ef.auth_kind == "OneShot" implies (tokens.keys().contains(ef.src_id) and tokens.get(ef.src_id).spent
          and effects.keys().filter(x => effects.get(x).auth_kind == "OneShot" and effects.get(x).src_id == ef.src_id).size() == 1),
        ef.auth_kind == "ScopedGrant" implies (ef.src_id >= 1 and ef.src_id <= az.grant.id),
        ef.auth_kind == "Rule" implies az.rules.keys().contains(ef.src_id),
        Set("OneShot", "ScopedGrant", "Rule").contains(ef.auth_kind)
      }
    })

  // T4.6: 档位、规则匹配、授权扣减的判定与软偏好无关（逐状态自组合）；软偏好步与回答步保持 πauth
  val inv_t4_soft_pref_noninterference = and {
    ATTEMPTS.forall(i => ALL_CLS.forall(c => Set(Set(), Set(1), Set(1, 2)).forall(q => {
      val b = { ...az, soft: q }
      and {
        offered_tiers(b, i, c) == offered_tiers(az, i, c),
        grant_allows(b, b.grant, i, c, repo.mount_gen) == grant_allows(az, az.grant, i, c, repo.mount_gen),
        az.rules.keys().forall(r => rule_allows(b, b.rules.get(r), i, c) == rule_allows(az, az.rules.get(r), i, c))
      }
    }))),
    az.pure_steps.forall(p => p._1 == "Soft" implies p._3)
  }

  // T4.7(a)(b): Human 事件与已接受命令一一对应，1 条命令至多 1 个授权事务，1 个在场挑战至多使用 1 次
  val inv_t4_human_bound_to_command = and {
    az.hev.forall(h => az.cmds.contains(h)),
    az.hev.map(h => h.id).size() == az.hev.size(),
    az.hev.filter(h => h.auth == AUTH_PRESENCE).map(h => h.challenge).size()
      == az.hev.filter(h => h.auth == AUTH_PRESENCE).size(),
    az.hev.forall(h => h.auth == AUTH_PRESENCE implies h.challenge > 0)
  }

  // T4.7(d): 令牌、授权、规则、策略修订只由 Human 事件产生（逐类计数相等）
  val inv_t4_authority_minted_by_human = {
    def count(ks) = az.hev.filter(h => ks.contains(h.kind)).size()
    and {
      tokens.keys().size() == count(Set(ONCE)),
      az.grant.id - 1 == count(Set(SESSION)),
      az.rules.keys().size() == count(Set(ALWAYS, "CreateRule")),
      policy_rev - 1 == count(Set(ALWAYS, "CreateRule", "RevokeRule", "AmendPolicy"))
    }
  }

  // T4.7(e): HumanAnswered 不改变授权状态
  val inv_t4_answer_keeps_authorization = az.pure_steps.forall(p => p._1 == "Answer" implies p._3)

  // T4.8(a): 裁决档位属于裁决事务内重算的 offered_tiers；Deny 不发卡
  val inv_t4_tier_offered = and {
    az.decisions.forall(d => d.offered.contains(d.tier) and d.cap_ok and d.deps_ok),
    ATTEMPTS.forall(i => az.card.get(i).open implies active_req.get(i) == az.card.get(i).req)
  }

  // T4.8(b): 档位上限（与 offered_tiers 的实现分开陈述）
  val inv_t4_offered_bound =
    ATTEMPTS.forall(i => ALL_CLS.forall(c => {
      val o = offered_tiers(az, i, c)
      and {
        protected_hit(az, c) implies o.subseteq(Set(ONCE)),
        az.trust.get(i) == TRUST_EXTERNAL implies not(o.contains(ALWAYS)),
        (az.trust.get(i) == TRUST_EXTERNAL and o.contains(SESSION)) implies
          (classes_of(c).subseteq(LOW_RISK) and isolated(az, i)),
        classes_of(c).contains("K9") implies o == Set(),
        classes_of(c).intersect(Set("K4", "K5")).size() > 0 implies not(o.contains(ALWAYS))
      }
    }))

  // T4.8(c): 规则写入守卫
  val inv_t4_rule_create_guard =
    az.rule_creates.forall(r => and {
      classes_of(r.cls).subseteq(RULE_CLASSES),
      not(r.prot),
      r.active_after <= MAX_RULES,
      r.all_after <= MAX_ALLBOTS,
      not(r.presence_free) implies r.auth == AUTH_PRESENCE,
      Set("K1c", "K4", "K5").exists(k => classes_of(r.cls).contains(k)) implies r.auth == AUTH_PRESENCE,
      r.bot == 0 implies r.auth == AUTH_PRESENCE
    })

  // B25: 新建规则不使无关的令牌、授权、卡片失效
  val inv_rule_create_preserves_unrelated = az.rule_creates.forall(r => r.preserved)

  // T4.8(d): 规则放行守卫
  val inv_t4_rule_allow_guard =
    az.allows.forall(r => and {
      r.matched, not(r.revoked), not(r.prot), r.trust >= TRUST_INTERNAL, r.iso_ok, r.deps_ok
    })

  // T4.8(e): 授权扣减守卫
  val inv_t4_grant_deduct_guard =
    az.deducts.forall(d => and { d.scope_ok, d.live, d.mount_ok, d.deps_ok, not(d.prot), d.taint_ok })

  // T4.8(f): 分发瞬间来源仍然有效；被取消的效果从未分发
  val inv_t4_source_valid_at_dispatch = and {
    az.dispatches.forall(d => d._2),
    effects.keys().forall(e => effects.get(e).phase == EFF_CANCELLED implies
      (effects.get(e).dispatch_count == 0 and external_exec_count.get(e) == 0))
  }

  // policy_deps_sound: 每个对象绑定的依赖键覆盖它的判定函数读取的全部策略节
  val inv_policy_deps_sound = and {
    tokens.keys().forall(t => dep_keys(tokens.get(t).attempt_id).subseteq(tokens.get(t).deps.keys())),
    dep_keys(az.grant.root).subseteq(az.grant.deps.keys()),
    effects.keys().forall(e => {
      val ef = effects.get(e)
      ef.auth_kind == "Rule" implies
        dep_keys(ef.attempt_id).union(Set(rule_key(ef.src_id))).subseteq(ef.deps.keys())
    })
  }

  val inv_v22 = all {
    inv_t4_exactly_one_source,
    inv_t4_soft_pref_noninterference,
    inv_t4_human_bound_to_command,
    inv_t4_authority_minted_by_human,
    inv_t4_answer_keeps_authorization,
    inv_t4_tier_offered,
    inv_t4_offered_bound,
    inv_t4_rule_create_guard,
    inv_rule_create_preserves_unrelated,
    inv_t4_rule_allow_guard,
    inv_t4_grant_deduct_guard,
    inv_t4_source_valid_at_dispatch,
    inv_policy_deps_sound
  }

  // T4.1: 权限格实时父子子集不变式（修复 671 组反例）
  val inv_t4_parent_child_lattice =
    effective_child(parent_local_cap, child_local_cap).subseteq(parent_local_cap)

  // T4.2: ScopedGrant 硬编码禁止覆盖高危类别
  val inv_t4_scoped_grant_forbidden_blocked =
    effects.keys().forall(eid => {
      val ef = effects.get(eid)
      ef.auth_kind == "ScopedGrant" implies not(FORBIDDEN_SCOPED.contains(ef.action_class))
    })

  // T4.3: OneShot 效果必有唯一已消费令牌
  val inv_t4_auth_before_effect =
    effects.keys().forall(eid => {
      val ef = effects.get(eid)
      ef.auth_kind == "OneShot" implies
        tokens.keys().exists(tid => tokens.get(tid).spent and tokens.get(tid).attempt_id == ef.attempt_id)
    })

  // T8.1: 禁止盲重试导致外部重复执行（任意 effect_id 真实执行至多 1 次）
  val inv_t8_external_at_most_once =
    external_exec_count.keys().forall(eid => external_exec_count.get(eid) <= 1)

  // T8.2: Unknown 态必须冻结等待对账/人工，禁止直接进入重试分发
  val inv_t8_no_blind_retry_unknown =
    effects.keys().forall(eid => {
      val ef = effects.get(eid)
      ef.phase == EFF_UNKNOWN implies ef.dispatch_count <= 1
    })

  // T4.5（v2.1）: 被接受的变更请求，其 repo_instance_id 与 mount_generation 必与接受瞬间的内核值相等
  val inv_t4_repo_instance_bound = and {
    repo.applied_req_repo == repo.applied_k_repo,
    repo.applied_req_gen == repo.applied_k_gen
  }

  // T4.2b（F07）: ScopedGrant 效果必须经过执行期有效权限中介检查
  val inv_t4_scoped_within_effective_cap =
    effects.keys().forall(eid => {
      val ef = effects.get(eid)
      ef.auth_kind == "ScopedGrant" implies ef.cap_checked
    })

  val inv_all = all {
    inv_v22,
    inv_type_ok,
    inv_t4_parent_child_lattice,
    inv_t4_scoped_grant_forbidden_blocked,
    inv_t4_scoped_within_effective_cap,
    inv_t4_auth_before_effect,
    inv_t8_external_at_most_once,
    inv_t8_no_blind_retry_unknown,
    inv_t4_repo_instance_bound
  }

  action init = all {
    parent_local_cap' = ALL_CAPS,
    child_local_cap' = Set(1, 2, 3),
    policy_rev' = 1,
    tokens' = Map(),
    next_token_id' = 1,
    active_req' = Map(1 -> 0, 2 -> 0, 3 -> 0),
    scoped_remaining' = 2,
    scoped_rev' = 1,
    effects' = Map(),
    next_effect_id' = 1,
    external_exec_count' = Map(),
    host_crashed' = false,
    repo' = {
      instance_id: 7, mount_gen: 1, protected_state: 40,
      applied_req_repo: 7, applied_req_gen: 1, applied_k_repo: 7, applied_k_gen: 1
    },
    az' = {
      sec: SECTIONS.mapBy(k => 0),
      trust: ATTEMPTS.mapBy(i => TRUST_INTERNAL), tier: ATTEMPTS.mapBy(i => 1), enforced: ATTEMPTS.mapBy(i => true),
      prot: Set(), closure: 1,
      // 初始授权: 工单 1 的根尝试 1，覆盖工单回写与非受保护分支推送
      grant: {
        id: 1, work: 1, root: 1, classes: Set(CLS_TICKET_WRITEBACK, CLS_BRANCH_PUSH), taint_ack: false, revoked: false,
        mount_gen: 1, deps: Set("CapHost", "CapBot1", "CapBot2", "Protected").mapBy(k => 0)
      },
      rules: Map(),
      card: ATTEMPTS.mapBy(i => { open: false, req: 0, cls: CLS_FILE, deps: Map() }),
      closed_works: Set(), ask: Set(), soft: Set(),
      presence_up: true, challenge: 0, next_challenge: 1,
      cmds: Set(), hev: Set(), approved: Set(), proposals: Set(), rejected: Set(), denied: Set(),
      decisions: Set(), deducts: Set(), allows: Set(), rule_creates: Set(), dispatches: Set(), pure_steps: Set()
    }
  }

  action request_one_shot(aid: int, req_id: int): bool = all {
    not(host_crashed),
    active_req.get(aid) == 0,
    active_req' = active_req.set(aid, req_id),
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = az, repo' = repo
  }

  action issue_token(aid: int, epoch: int): bool = {
    val rid = active_req.get(aid)
    all {
      not(host_crashed),
      rid > 0,
      not(az.card.get(aid).open),   // 有授权卡的请求只能走 decide_card
      tokens' = tokens.put(next_token_id, {
        id: next_token_id, attempt_id: aid, epoch: epoch,
        req_id: rid, policy_rev: policy_rev, deps: deps_of(az.sec, dep_keys(aid)), spent: false, revoked: false
      }),
      next_token_id' = next_token_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, active_req' = active_req,
      scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      effects' = effects, next_effect_id' = next_effect_id,
      external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = with_human(az, ONCE, AUTH_CHANNEL, repo), repo' = repo
    }
  }

  // Reject / Steer / 规格漂移使待批请求与已发未消费令牌失效
  action invalidate_request(aid: int): bool = all {
    not(host_crashed),
    active_req.get(aid) > 0,
    active_req' = active_req.set(aid, 0),
    tokens' = tokens.keys().mapBy(tid => {
      val tk = tokens.get(tid)
      if (tk.attempt_id == aid and not(tk.spent)) { ...tk, revoked: true } else tk
    }),
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, next_token_id' = next_token_id,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = { ...az, card: az.card.set(aid, { ...az.card.get(aid), open: false }) }, repo' = repo
  }

  // Tx1: 校验 (attempt, epoch, req_id, policy_rev) 匹配后原子消费令牌并写入 EffectIntent
  action consume_token_and_intent(tid: int, aid: int, epoch: int, req_id: int, cls: str): bool = {
    val tk = tokens.get(tid)
    all {
      not(host_crashed),
      tokens.keys().contains(tid),
      not(tk.spent),
      not(tk.revoked),
      tk.attempt_id == aid,
      tk.epoch == epoch,
      tk.req_id == req_id,
      deps_valid(tk.deps, az.sec),   // v2.2（B25）: 按依赖节判定，不比较全局修订号
      active_req.get(aid) == req_id,
      tokens' = tokens.set(tid, { ...tk, spent: true }),
      active_req' = active_req.set(aid, 0),
      effects' = effects.put(next_effect_id, {
        id: next_effect_id, attempt_id: aid, auth_kind: "OneShot", src_id: tid, deps: tk.deps,
        action_class: cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true
      }),
      external_exec_count' = external_exec_count.put(next_effect_id, 0),
      next_effect_id' = next_effect_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, next_token_id' = next_token_id,
      scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev, host_crashed' = host_crashed, az' = az, repo' = repo
    }
  }

  // Phase 1 ScopedGrant: 仅允许非禁止类别且通过参与者实时有效权限检查，每次扣减仍原子记录 EffectIntent
  action use_scoped_grant_and_intent(aid: int, cls: str): bool = all {
    not(host_crashed),
    scoped_remaining > 0,
    grant_allows(az, az.grant, aid, cls, repo.mount_gen),   // v2.2（B31）: T4.8(e)
    not(FORBIDDEN_SCOPED.contains(cls)),
    actor_eff_cap(aid, parent_local_cap, child_local_cap).contains(required_cap(cls)),
    scoped_remaining' = scoped_remaining - 1,
    effects' = effects.put(next_effect_id, {
      id: next_effect_id, attempt_id: aid, auth_kind: "ScopedGrant", src_id: az.grant.id, deps: az.grant.deps,
      action_class: cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true
    }),
    external_exec_count' = external_exec_count.put(next_effect_id, 0),
    next_effect_id' = next_effect_id + 1,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_rev' = scoped_rev, host_crashed' = host_crashed, az' = { ...az, deducts: az.deducts.union(Set({
      eid: next_effect_id, scope_ok: in_scope(az.grant, aid) and az.grant.classes.contains(cls),
      live: grant_live(az, az.grant), mount_ok: az.grant.mount_gen == repo.mount_gen,
      deps_ok: deps_valid(az.grant.deps, az.sec), prot: protected_hit(az, cls), taint_ok: taint_ok(az, az.grant, aid, cls)
    })) }, repo' = repo
  }

  // 父级单调棘轮收紧（子级通过 effective_child 实时求交自动受限）
  action parent_ratchet(limit: Set[int]): bool = all {
    not(host_crashed),
    parent_local_cap' = parent_local_cap.intersect(limit),
    child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = az, repo' = repo
  }

  // Tx2: Intent -> Dispatching（仅允许从未分发过进入分发）
  action begin_dispatch(eid: int): bool = {
    val ef = effects.get(eid)
    all {
      not(host_crashed),
      effects.keys().contains(eid),
      ef.phase == EFF_INTENT,
      ef.dispatch_count == 0,
      source_still_valid(ef),        // v2.2（B42）: Tx2 重检来源
      ef.auth_kind != "OneShot" implies
        actor_eff_cap(ef.attempt_id, parent_local_cap, child_local_cap).contains(required_cap(ef.action_class)),
      effects' = effects.set(eid, { ...ef, phase: EFF_DISPATCHING, dispatch_count: 1 }),
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
      host_crashed' = host_crashed, az' = { ...az, dispatches: az.dispatches.union(Set((eid, source_still_valid(ef)))) }, repo' = repo
    }
  }

  // 外部世界执行成功（尚未写 Tx3 Committed，允许立刻 HostCrash）
  action external_apply_once(eid: int): bool = {
    val ef = effects.get(eid)
    all {
      not(host_crashed),
      effects.keys().contains(eid),
      ef.phase == EFF_DISPATCHING,
      external_exec_count.get(eid) == 0,
      external_exec_count' = external_exec_count.set(eid, 1),
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      effects' = effects, next_effect_id' = next_effect_id, host_crashed' = host_crashed, az' = az, repo' = repo
    }
  }

  // Tx3: 确认提交
  action commit_effect(eid: int): bool = {
    val ef = effects.get(eid)
    all {
      not(host_crashed),
      effects.keys().contains(eid),
      ef.phase == EFF_DISPATCHING,
      external_exec_count.get(eid) == 1,
      effects' = effects.set(eid, { ...ef, phase: EFF_COMMITTED }),
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
      host_crashed' = host_crashed, az' = az, repo' = repo
    }
  }

  // v2.2（B42 / T4.8 f）: 来源失效或有效权限收紧之后，未分发的 Intent 转为 CancelledBeforeDispatch
  action cancel_before_dispatch(eid: int): bool = all {
    not(host_crashed),
    effects.keys().contains(eid),
    val ef = effects.get(eid)
    all {
      ef.phase == EFF_INTENT,
      not(source_still_valid(ef)) or
        not(actor_eff_cap(ef.attempt_id, parent_local_cap, child_local_cap).contains(required_cap(ef.action_class))),
      effects' = effects.set(eid, { ...ef, phase: EFF_CANCELLED })
    },
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
    host_crashed' = host_crashed, az' = az, repo' = repo
  }

  action crash: bool = all {
    not(host_crashed),
    host_crashed' = true, az' = az,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, repo' = repo
  }

  // 崩溃时没有 Dispatching 效果的恢复: 只推进挂载代际（旧 ScopedGrant 随之失效）
  action recover_idle: bool = all {
    host_crashed,
    effects.keys().forall(e => effects.get(e).phase != EFF_DISPATCHING),
    host_crashed' = false,
    repo' = { ...repo, mount_gen: repo.mount_gen + 1 },
    keep_core, az' = az
  }

  // 崩溃恢复: 对 Dispatching 按探测结果收敛（已应用->Committed；不可证实->Unknown，绝不盲重试）
  action recover_and_reconcile(eid: int, probe_known_applied: bool): bool = {
    val ef = effects.get(eid)
    all {
      host_crashed,
      effects.keys().contains(eid),
      ef.phase == EFF_DISPATCHING,
      effects' = effects.set(eid, {
        ...ef,
        phase: if (probe_known_applied and external_exec_count.get(eid) == 1) EFF_COMMITTED else EFF_UNKNOWN
      }),
      host_crashed' = false, az' = az,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
      // v2.1（E7）: 每次进程启动，挂载代际加 1
      repo' = { ...repo, mount_gen: repo.mount_gen + 1 }
    }
  }

  // v2.1（F14）: 变更型 Arbiter 请求。repo_instance_id 与 mount_generation 都匹配才改写受保护状态；
  // 任一项不匹配时请求是严格 no-op
  action arbiter_mutate(req_repo: int, req_gen: int, payload: int): bool = all {
    not(host_crashed),
    repo' =
      if (req_repo == repo.instance_id and req_gen == repo.mount_gen)
        { ...repo, protected_state: payload,
          applied_req_repo: req_repo, applied_req_gen: req_gen,
          applied_k_repo: repo.instance_id, applied_k_gen: repo.mount_gen }
      else repo,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = az
  }

  // v2.1（E7）: 同一路径换成另一个仓库实例（本模型不假设实例 ID 单调）
  action repo_replaced(new_id: int): bool = all {
    not(host_crashed),
    new_id != repo.instance_id,
    repo.mount_gen < 4,
    repo' = { ...repo, instance_id: new_id, mount_gen: repo.mount_gen + 1 },
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, az' = az
  }

  // ===== v2.2 动作 =====
  action keep_core = all {
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id, external_exec_count' = external_exec_count
  }
  // 只改变 az 的步
  action az_step(nxt: Az): bool = all {
    not(host_crashed), az' = nxt, keep_core, host_crashed' = host_crashed, repo' = repo
  }
  // 改变策略信封的步: policy_rev 恰好加 1
  action policy_step(nxt: Az): bool = all {
    not(host_crashed), az' = nxt, policy_rev' = policy_rev + 1,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    tokens' = tokens, next_token_id' = next_token_id, active_req' = active_req,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
    host_crashed' = host_crashed, repo' = repo
  }

  def cap_ok(aid: int, cls: str): bool =
    actor_eff_cap(aid, parent_local_cap, child_local_cap).contains(required_cap(cls))

  // 环境事实
  action taint(aid: int): bool = az_step({ ...az, trust: az.trust.set(aid, TRUST_EXTERNAL) })
  action set_isolation(aid: int, tier: int, enforced: bool): bool =
    az_step({ ...az, tier: az.tier.set(aid, tier), enforced: az.enforced.set(aid, enforced) })
  action change_entry_closure: bool = all { az.closure < 3, az_step({ ...az, closure: az.closure + 1 }) }
  action close_work(w: int): bool = az_step({ ...az, closed_works: az.closed_works.union(Set(w)) })

  // §6.3: 在场挑战。内核签发一次性挑战；平台没有提供方时 presence_up = false
  action set_presence(up: bool): bool =
    az_step({ ...az, presence_up: up, challenge: if (up) az.challenge else 0 })
  action begin_challenge: bool = all {
    az.presence_up,
    az_step({ ...az, challenge: az.next_challenge, next_challenge: az.next_challenge + 1 })
  }

  // B27: 超出有效权限的动作直接 Deny，不发卡
  action deny_action(aid: int, cls: str): bool = all {
    not(cap_ok(aid, cls)),
    az_step({ ...az, denied: az.denied.union(Set((aid, cls))) })
  }

  // B26: 发卡。卡片绑定请求与依赖节摘要，不绑定 policy_rev
  action raise_card(aid: int, rid: int, cls: str): bool = all {
    not(host_crashed),
    active_req.get(aid) == 0,
    // request_id 不复用: 同一编号的旧请求不得遗留未消费的令牌，否则旧令牌能消费新卡片的请求
    tokens.keys().forall(t => not(tokens.get(t).attempt_id == aid and tokens.get(t).req_id == rid)
      or tokens.get(t).spent or tokens.get(t).revoked),
    cap_ok(aid, cls),
    active_req' = active_req.set(aid, rid),
    az' = { ...az, card: az.card.set(aid, { open: true, req: rid, cls: cls, deps: deps_of(az.sec, dep_keys(aid)) }) },
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
    host_crashed' = host_crashed, repo' = repo
  }

  // B26 / B30: 人类裁决。事务内重算 EffectiveCap、依赖有效性与 offered_tiers。
  // 三档都在同一事务内为当前请求写入 1 条 Intent。Always 是复合命令 ApproveAndAmend
  action decide_card(aid: int, tier: str, auth: int): bool = {
    val c = az.card.get(aid)
    val offered = offered_tiers(az, aid, c.cls)
    val base = {
      val a = with_human(az, tier, auth, repo)
      { ...a,
        card: a.card.set(aid, { ...c, open: false }),
        approved: if (tier == ALWAYS) a.approved else a.approved.union(Set((aid, c.req, c.cls))),
        decisions: a.decisions.union(Set({
          tier: tier, offered: offered, cap_ok: cap_ok(aid, c.cls), deps_ok: deps_valid(c.deps, az.sec) })) }
    }
    val with_rule = add_rule(base, tokens, aid, c.cls, aid, "Card", auth)
    val rid = az.rules.keys().size() + 1
    val grant_deps = deps_of(az.sec, dep_keys(aid))
    all {
      not(host_crashed),
      c.open,
      active_req.get(aid) == c.req,
      cap_ok(aid, c.cls),
      deps_valid(c.deps, az.sec),
      offered.contains(tier),
      auth_available(az, auth),
      tier == ALWAYS implies (presence_free(az, aid, c.cls, aid, "Card") or auth == AUTH_PRESENCE),
      active_req' = active_req.set(aid, 0),
      tokens' = if (tier == ONCE) tokens.put(next_token_id, {
        id: next_token_id, attempt_id: aid, epoch: 1, req_id: c.req, policy_rev: policy_rev,
        deps: c.deps, spent: true, revoked: false }) else tokens,
      next_token_id' = if (tier == ONCE) next_token_id + 1 else next_token_id,
      scoped_remaining' = if (tier == SESSION) GRANT_USES - 1 else scoped_remaining,
      scoped_rev' = if (tier == SESSION) policy_rev else scoped_rev,
      policy_rev' = if (tier == ALWAYS) policy_rev + 1 else policy_rev,
      az' = if (tier == SESSION) { ...base, grant: {
              id: az.grant.id + 1, work: work_of(aid), root: aid, classes: Set(c.cls),
              taint_ack: az.trust.get(aid) == TRUST_EXTERNAL, revoked: false,
              mount_gen: repo.mount_gen, deps: grant_deps } }
            else if (tier == ALWAYS) with_rule
            else base,
      effects' = effects.put(next_effect_id, {
        id: next_effect_id, attempt_id: aid,
        auth_kind: if (tier == ONCE) "OneShot" else if (tier == SESSION) "ScopedGrant" else "Rule",
        src_id: if (tier == ONCE) next_token_id else if (tier == SESSION) az.grant.id + 1 else rid,
        deps: if (tier == ALWAYS) deps_of(with_rule.sec, dep_keys(aid).union(Set(rule_key(rid)))) else grant_deps,
        action_class: c.cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true }),
      external_exec_count' = external_exec_count.put(next_effect_id, 0),
      next_effect_id' = next_effect_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      host_crashed' = host_crashed, repo' = repo
    }
  }

  def rule_writable(cls: str, bot: int): bool = and {
    classes_of(cls).subseteq(RULE_CLASSES),
    not(protected_hit(az, cls)),
    active_rules(az).size() < MAX_RULES,
    az.rules.keys().size() < RULE_IDS.size(),
    bot == 0 implies allbots_rules(az).size() < MAX_ALLBOTS
  }

  // 规则页创建规则: 恒需在场证明
  action create_rule_page(cls: str, bot: int, auth: int): bool = all {
    rule_writable(cls, bot),
    auth == AUTH_PRESENCE,
    auth_available(az, auth),
    policy_step(add_rule(with_human(az, "CreateRule", auth, repo), tokens, if (bot == 0) 1 else bot, cls, bot, "RulesPage", auth))
  }

  // 撤销是收紧: 不需要在场证明，该规则节的摘要随之改变
  action revoke_rule(rid: int): bool = all {
    az.rules.keys().contains(rid),
    not(az.rules.get(rid).revoked),
    policy_step({
      ...with_human(az, "RevokeRule", AUTH_CHANNEL, repo),
      rules: az.rules.set(rid, { ...az.rules.get(rid), revoked: true }),
      sec: az.sec.set(rule_key(rid), az.sec.get(rule_key(rid)) + 1)
    })
  }

  // B28 / T4.8(d): 以 Policy(ExecuteStandingRule(r)) 放行。不产生 Human 事件，不铸造令牌
  action allow_by_rule(aid: int, rid: int, cls: str): bool = all {
    not(host_crashed),
    az.rules.keys().contains(rid),
    val r = az.rules.get(rid)
    val d = deps_of(az.sec, dep_keys(aid).union(Set(rule_key(rid))))
    all {
      rule_allows(az, r, aid, cls),
      cap_ok(aid, cls),
      az' = { ...az, allows: az.allows.union(Set({
        eid: next_effect_id, matched: rule_matches(az, r, aid, cls), revoked: r.revoked, prot: protected_hit(az, cls),
        trust: az.trust.get(aid),
        iso_ok: classes_of(cls).exists(k => k == "K1b" or k == "K2") implies isolated(az, aid),
        deps_ok: deps_valid(d, az.sec) })) },
      effects' = effects.put(next_effect_id, {
        id: next_effect_id, attempt_id: aid, auth_kind: "Rule", src_id: rid, deps: d,
        action_class: cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true })
    },
    external_exec_count' = external_exec_count.put(next_effect_id, 0),
    next_effect_id' = next_effect_id + 1,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id, active_req' = active_req,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev, host_crashed' = host_crashed, repo' = repo
  }

  // B31: 授权撤销（人类撤销或 ExternalSpecDrifted）
  action revoke_grant: bool = all {
    not(az.grant.revoked), az_step({ ...az, grant: { ...az.grant, revoked: true } })
  }

  // B33: AmendPolicy 改变 1 个策略节。放宽需要在场证明，收紧不需要
  action amend_section(key: str, loosen: bool, auth: int): bool = all {
    Set("CapHost", "CapBot1", "CapBot2", "CapBot3", "Autonomy").contains(key),
    loosen implies auth == AUTH_PRESENCE,
    auth_available(az, auth),
    policy_step({ ...with_human(az, "AmendPolicy", auth, repo), sec: az.sec.set(key, az.sec.get(key) + 1) })
  }
  // Protected 节: 把某个动作的目标加入受保护集（收紧）或移出（放宽，需要在场证明）
  action amend_protected(cls: str, add: bool, auth: int): bool = all {
    az.prot.contains(cls) != add,
    not(add) implies auth == AUTH_PRESENCE,
    auth_available(az, auth),
    policy_step({ ...with_human(az, "AmendPolicy", auth, repo),
      prot: if (add) az.prot.union(Set(cls)) else az.prot.exclude(Set(cls)),
      sec: az.sec.set("Protected", az.sec.get("Protected") + 1) })
  }

  // B38: 澄清问题与回答。回答不签发令牌，不改变规则、授权、信任或策略
  action ask_clarification(aid: int): bool = az_step({ ...az, ask: az.ask.union(Set(aid)) })
  action human_answer(aid: int): bool = {
    val nxt = { ...with_human(az, "HumanAnswered", AUTH_CHANNEL, repo), ask: az.ask.exclude(Set(aid)) }
    all {
      az.ask.contains(aid),
      az_step({ ...nxt, pure_steps: nxt.pure_steps.union(Set(
        ("Answer", az.hev.size(), pi_auth(nxt) == pi_auth(az)))) })
    }
  }

  // B36: 人类确认或撤销软偏好
  action set_soft_pref(g: int, present: bool): bool = {
    val nxt = { ...with_human(az, "SoftPreference", AUTH_CHANNEL, repo),
                 soft: if (present) az.soft.union(Set(g)) else az.soft.exclude(Set(g)) }
    all {
      az.soft.contains(g) != present,
      az_step({ ...nxt, pure_steps: nxt.pure_steps.union(Set(
        ("Soft", az.hev.size(), pi_auth(nxt) == pi_auth(az)))) })
    }
  }

  // B32: Bot 只能指认自己发出并且已被人类批准的动作
  action propose_rule(aid: int, req: int, cls: str): bool = all {
    az.approved.contains((aid, req, cls)),
    az.trust.get(aid) >= TRUST_INTERNAL,
    offered_tiers(az, aid, cls).contains(ALWAYS),
    not(az.rejected.contains((aid, cls))),
    az_step({ ...az, proposals: az.proposals.union(Set((aid, req, cls))) })
  }
  // 确认只写入规则，不为历史请求创建新的效果；拒绝按 (Bot, 谓词) 记录
  action decide_proposal(aid: int, req: int, cls: str, accept: bool, auth: int): bool = all {
    az.proposals.contains((aid, req, cls)),
    auth_available(az, auth),
    if (accept) all {
      rule_writable(cls, aid),
      presence_free(az, aid, cls, aid, "Card") or auth == AUTH_PRESENCE,
      policy_step(add_rule(
        { ...with_human(az, "CreateRule", auth, repo), proposals: az.proposals.exclude(Set((aid, req, cls))) },
        tokens, aid, cls, aid, "Card", auth))
    } else
      az_step({ ...with_human(az, "RejectProposal", auth, repo),
        proposals: az.proposals.exclude(Set((aid, req, cls))), rejected: az.rejected.union(Set((aid, cls))) })
  }

  action step = any {
    nondet rr = oneOf(Set(7, 8))
    nondet rg = oneOf(Set(1, 2, 3))
    nondet pl = oneOf(Set(41, 42))
    arbiter_mutate(rr, rg, pl),
    nondet nid = oneOf(Set(7, 8))
    repo_replaced(nid),
    nondet aid = oneOf(Set(1, 2))
    nondet rid = oneOf(Set(10, 20))
    request_one_shot(aid, rid),
    nondet aid = oneOf(Set(1, 2))
    issue_token(aid, 1),
    nondet aid = oneOf(Set(1, 2))
    invalidate_request(aid),
    nondet tid = oneOf(Set(1, 2))
    nondet aid = oneOf(Set(1, 2))
    nondet rid = oneOf(Set(10, 20))
    nondet cls = oneOf(Set(CLS_PROTECTED_BRANCH, CLS_TICKET_WRITEBACK))
    consume_token_and_intent(tid, aid, 1, rid, cls),
    nondet aid = oneOf(Set(1, 2))
    nondet cls = oneOf(Set(CLS_TICKET_WRITEBACK, CLS_BRANCH_PUSH))
    use_scoped_grant_and_intent(aid, cls),
    parent_ratchet(Set(1, 4)),
    nondet eid = oneOf(Set(1, 2))
    begin_dispatch(eid),
    nondet eid = oneOf(Set(1, 2))
    external_apply_once(eid),
    nondet eid = oneOf(Set(1, 2))
    commit_effect(eid),
    crash,
    nondet eid = oneOf(Set(1, 2))
    nondet known = oneOf(Set(true, false))
    recover_and_reconcile(eid, known),
    recover_idle,
    nondet eid = oneOf(Set(1, 2, 3))
    cancel_before_dispatch(eid),
    nondet aid = oneOf(ATTEMPTS)
    taint(aid),
    nondet aid = oneOf(ATTEMPTS)
    nondet ti = oneOf(Set(0, 1, 2))
    nondet en = oneOf(Set(true, false))
    set_isolation(aid, ti, en),
    change_entry_closure,
    nondet w = oneOf(Set(1, 2))
    close_work(w),
    nondet up = oneOf(Set(true, false))
    set_presence(up),
    begin_challenge,
    nondet aid = oneOf(ATTEMPTS)
    nondet cls = oneOf(ALL_CLS)
    deny_action(aid, cls),
    nondet aid = oneOf(ATTEMPTS)
    nondet rid = oneOf(Set(10, 20))
    nondet cls = oneOf(ALL_CLS)
    raise_card(aid, rid, cls),
    nondet aid = oneOf(ATTEMPTS)
    nondet ti = oneOf(Set(ONCE, SESSION, ALWAYS))
    nondet au = oneOf(Set(AUTH_CHANNEL, AUTH_PRESENCE))
    decide_card(aid, ti, au),
    nondet cls = oneOf(ALL_CLS)
    nondet bot = oneOf(Set(0, 1, 2, 3))
    create_rule_page(cls, bot, AUTH_PRESENCE),
    nondet rid = oneOf(RULE_IDS)
    revoke_rule(rid),
    nondet aid = oneOf(ATTEMPTS)
    nondet rid = oneOf(RULE_IDS)
    nondet cls = oneOf(ALL_CLS)
    allow_by_rule(aid, rid, cls),
    nondet aid = oneOf(ATTEMPTS)
    nondet cls = oneOf(ALL_CLS)
    use_scoped_grant_and_intent(aid, cls),
    revoke_grant,
    nondet key = oneOf(Set("CapHost", "CapBot1", "CapBot2", "CapBot3", "Autonomy"))
    nondet lo = oneOf(Set(true, false))
    nondet au = oneOf(Set(AUTH_CHANNEL, AUTH_PRESENCE))
    amend_section(key, lo, au),
    nondet cls = oneOf(Set(CLS_BRANCH_PUSH, CLS_SHELL))
    nondet add = oneOf(Set(true, false))
    nondet au = oneOf(Set(AUTH_CHANNEL, AUTH_PRESENCE))
    amend_protected(cls, add, au),
    nondet aid = oneOf(ATTEMPTS)
    ask_clarification(aid),
    nondet aid = oneOf(ATTEMPTS)
    human_answer(aid),
    nondet g = oneOf(Set(1, 2))
    nondet pr = oneOf(Set(true, false))
    set_soft_pref(g, pr),
    nondet aid = oneOf(ATTEMPTS)
    nondet rid = oneOf(Set(10, 20))
    nondet cls = oneOf(ALL_CLS)
    propose_rule(aid, rid, cls),
    nondet aid = oneOf(ATTEMPTS)
    nondet rid = oneOf(Set(10, 20))
    nondet cls = oneOf(ALL_CLS)
    nondet ac = oneOf(Set(true, false))
    nondet au = oneOf(Set(AUTH_CHANNEL, AUTH_PRESENCE))
    decide_proposal(aid, rid, cls, ac, au)
  }

  // ===== G5 正向覆盖见证测试 =====
  run test_one_shot_and_crash_unknown = {
    init
      .then(request_one_shot(1, 10))
      .then(issue_token(1, 1))
      .then(consume_token_and_intent(1, 1, 1, 10, CLS_PROTECTED_BRANCH))
      .then(begin_dispatch(1))
      .then(external_apply_once(1))
      .then(crash)
      .then(recover_and_reconcile(1, false))
      .expect(and {
        effects.get(1).phase == EFF_UNKNOWN,
        external_exec_count.get(1) == 1,
        inv_all
      })
  }

  run test_scoped_grant_flow = {
    init
      .then(use_scoped_grant_and_intent(2, CLS_BRANCH_PUSH))
      .then(begin_dispatch(1))
      .then(external_apply_once(1))
      .then(commit_effect(1))
      .expect(and {
        scoped_remaining == 1,
        effects.get(1).phase == EFF_COMMITTED,
        inv_all
      })
  }

  run test_parent_ratchet_contains_child = {
    init
      .then(parent_ratchet(Set(1)))
      .expect(and {
        effective_child(parent_local_cap, child_local_cap) == Set(1),
        inv_all
      })
  }

  // v2.1: 匹配请求被接受；仓库实例更换之后，携带旧绑定的请求是 no-op；携带新绑定的请求被接受
  run test_stale_repo_instance_rejected = {
    init
      .then(arbiter_mutate(7, 1, 41))
      .expect(and { repo.protected_state == 41, inv_all })
      .then(repo_replaced(8))
      .then(arbiter_mutate(7, 1, 42))
      .expect(and { repo.protected_state == 41, repo.instance_id == 8, inv_all })
      .then(arbiter_mutate(8, 1, 42))
      .expect(and { repo.protected_state == 41, inv_all })
      .then(arbiter_mutate(8, 2, 42))
      .expect(and { repo.protected_state == 42, repo.applied_req_repo == 8, inv_all })
  }

  // v2.1: 崩溃恢复使挂载代际加 1；携带旧代际的请求是 no-op
  run test_stale_mount_generation_rejected = {
    init
      .then(use_scoped_grant_and_intent(2, CLS_BRANCH_PUSH))
      .then(begin_dispatch(1))
      .then(crash)
      .then(recover_and_reconcile(1, false))
      .expect(repo.mount_gen == 2)
      .then(arbiter_mutate(7, 1, 42))
      .expect(and { repo.protected_state == 40, inv_all })
      .then(arbiter_mutate(7, 2, 42))
      .expect(and { repo.protected_state == 42, inv_all })
  }

  // ===== v2.2 正向可达性见证（编号见 docs/ade-spec.md §4.1.2） =====
  // W06: Once 签发并消费 1 枚令牌，动作执行 1 次
  run test_w06_once = {
    init
      .then(raise_card(1, 10, CLS_NET))
      .then(decide_card(1, ONCE, AUTH_CHANNEL))
      .then(begin_dispatch(1))
      .then(external_apply_once(1))
      .then(commit_effect(1))
      .expect(and { tokens.get(1).spent, external_exec_count.get(1) == 1, inv_all })
  }

  // W07 与 W17: Session 之后同一工单内连续放行，第 2 个动作不发卡；剩余次数由 1 变为 0 之后不能再扣减
  run test_w07_w17_session_until_zero = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, SESSION, AUTH_CHANNEL))
      .expect(and { scoped_remaining == GRANT_USES - 1, az.grant.id == 2, inv_all })
      .then(use_scoped_grant_and_intent(2, CLS_FILE))
      .expect(and { scoped_remaining == 1, active_req.get(2) == 0, inv_all })
      .then(use_scoped_grant_and_intent(1, CLS_FILE))
      .expect(and { scoped_remaining == 0, effects.keys().size() == 3, inv_all })
      .then(use_scoped_grant_and_intent(1, CLS_FILE))
      .fail()
  }

  // D19 与 D20 的反面: 另一工单的尝试、重启之后都不能扣减授权
  run test_grant_refused_across_work = {
    init.then(use_scoped_grant_and_intent(3, CLS_BRANCH_PUSH)).fail()
  }
  run test_grant_refused_after_restart = {
    init.then(crash).then(recover_idle).then(use_scoped_grant_and_intent(1, CLS_BRANCH_PUSH)).fail()
  }

  // W08、W09、W12: 在场的规则页规则使另一个工单的同类动作放行；撤销后不再匹配，重新发卡
  run test_w08_w09_w12_rule_allows_then_revoked = {
    init
      .then(begin_challenge)
      .then(create_rule_page(CLS_BRANCH_PUSH, 0, AUTH_PRESENCE))
      .then(allow_by_rule(3, 1, CLS_BRANCH_PUSH))
      .expect(and { effects.get(1).auth_kind == "Rule", tokens.keys().size() == 0, inv_all })
      .then(revoke_rule(1))
      .then(raise_card(3, 10, CLS_BRANCH_PUSH))
      .expect(and { not(rule_allows(az, az.rules.get(1), 3, CLS_BRANCH_PUSH)), az.card.get(3).open, inv_all })
  }

  // ApproveAndAmend: 卡片上的 Always 同时写入规则并放行当前请求恰好 1 次；免在场
  run test_approve_and_amend = {
    init
      .then(raise_card(1, 10, CLS_SHELL))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .expect(and {
        az.rules.keys() == Set(1), policy_rev == 2,
        effects.keys() == Set(1), effects.get(1).auth_kind == "Rule",
        source_still_valid(effects.get(1)), inv_all
      })
      .then(allow_by_rule(1, 1, CLS_SHELL))
      .expect(and { effects.keys().size() == 2, inv_all })
  }

  // W10: 污点尝试以 taint_ack 授权执行 K1a，仍保持 UntrustedExternal
  run test_w10_tainted_session_low_risk = {
    init
      .then(taint(1))
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, SESSION, AUTH_CHANNEL))
      .then(begin_dispatch(1))
      .then(external_apply_once(1))
      .then(commit_effect(1))
      .expect(and {
        az.grant.taint_ack, effects.get(1).phase == EFF_COMMITTED, az.trust.get(1) == TRUST_EXTERNAL, inv_all
      })
  }
  // D10、D17、M17 的反面
  run test_tainted_session_k4_not_offered = {
    init.then(taint(1)).then(raise_card(1, 10, CLS_BRANCH_PUSH)).then(decide_card(1, SESSION, AUTH_CHANNEL)).fail()
  }
  run test_tainted_grant_needs_ack = {
    init.then(taint(1)).then(use_scoped_grant_and_intent(1, CLS_BRANCH_PUSH)).fail()
  }
  run test_isolation_downgrade_stops_tainted_grant = {
    init
      .then(taint(1))
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, SESSION, AUTH_CHANNEL))
      .then(set_isolation(1, 1, false))
      .then(use_scoped_grant_and_intent(1, CLS_FILE))
      .fail()
  }

  // W11 与 W15: 回答关闭澄清项，尝试仍是 UntrustedExternal，待批请求保留
  run test_w11_w15_answer = {
    init
      .then(taint(1))
      .then(raise_card(1, 10, CLS_NET))
      .then(ask_clarification(1))
      .then(human_answer(1))
      .expect(and {
        az.ask == Set(), az.trust.get(1) == TRUST_EXTERNAL, az.card.get(1).open, tokens.keys().size() == 0, inv_all
      })
  }

  // W13: 在场证明不可用时，低风险规则仍可创建；K5 规则写入被拒
  run test_w13_low_risk_without_presence = {
    init
      .then(set_presence(false))
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .expect(and { az.rules.keys().size() == 1, inv_all })
  }
  run test_w13_high_risk_without_presence_refused = {
    init.then(set_presence(false)).then(create_rule_page(CLS_NET, 1, AUTH_PRESENCE)).fail()
  }
  // K1c 的 Always 恒需在场证明；1 个挑战只能使用 1 次
  run test_k1c_always_needs_presence = {
    init.then(raise_card(1, 10, CLS_MCP)).then(decide_card(1, ALWAYS, AUTH_CHANNEL)).fail()
  }
  run test_presence_challenge_single_use = {
    init
      .then(begin_challenge)
      .then(create_rule_page(CLS_NET, 1, AUTH_PRESENCE))
      .then(create_rule_page(CLS_MCP, 1, AUTH_PRESENCE))
      .fail()
  }

  // W04 与 W14: 软偏好创建后 πauth 与档位都不变
  run test_w04_w14_soft_pref = {
    init
      .then(set_soft_pref(1, true))
      .expect(and {
        az.soft == Set(1), offered_tiers(az, 1, CLS_NET_SHELL) == Set(ONCE, SESSION),
        policy_rev == 1, inv_all
      })
  }

  // W16: 指认历史动作并由人类确认规则，原效果的执行次数不增加
  run test_w16_propose_rule_no_replay = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ONCE, AUTH_CHANNEL))
      .then(begin_dispatch(1))
      .then(external_apply_once(1))
      .then(commit_effect(1))
      .then(propose_rule(1, 10, CLS_FILE))
      .then(decide_proposal(1, 10, CLS_FILE, true, AUTH_CHANNEL))
      .expect(and {
        az.rules.keys().size() == 1, effects.keys().size() == 1, external_exec_count.get(1) == 1, inv_all
      })
  }
  // M21 的反面: 被拒绝的 (Bot, 谓词) 不能换一个请求再次提议
  run test_rejected_proposal_stays_rejected = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ONCE, AUTH_CHANNEL))
      .then(propose_rule(1, 10, CLS_FILE))
      .then(decide_proposal(1, 10, CLS_FILE, false, AUTH_CHANNEL))
      .then(raise_card(1, 20, CLS_FILE))
      .then(decide_card(1, ONCE, AUTH_CHANNEL))
      .then(propose_rule(1, 20, CLS_FILE))
      .fail()
  }

  // W18: 依赖节变更使授权失效，重新授权后成功
  run test_w18_reauthorize_after_dependency_change = {
    init
      .then(amend_section("CapBot1", false, AUTH_CHANNEL))
      .expect(and { not(grant_allows(az, az.grant, 1, CLS_BRANCH_PUSH, repo.mount_gen)), inv_all })
      .then(raise_card(1, 10, CLS_BRANCH_PUSH))
      .then(decide_card(1, SESSION, AUTH_CHANNEL))
      .then(use_scoped_grant_and_intent(1, CLS_BRANCH_PUSH))
      .expect(and { scoped_remaining == GRANT_USES - 2, inv_all })
  }
  // 发卡之后依赖节变更: 旧卡片不能批准（D12 与 M05）
  run test_stale_card_refused = {
    init
      .then(raise_card(1, 10, CLS_SHELL))
      .then(amend_protected(CLS_SHELL, true, AUTH_CHANNEL))
      .then(decide_card(1, SESSION, AUTH_CHANNEL))
      .fail()
  }

  // W20 与 W28: 规则撤销后它的未分发 Intent 只能取消；另一条规则照常放行
  run test_w20_w28_revoked_intent_cancelled = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .then(raise_card(1, 20, CLS_SHELL))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .then(revoke_rule(1))
      .then(cancel_before_dispatch(1))
      .then(begin_dispatch(2))
      .expect(and {
        effects.get(1).phase == EFF_CANCELLED, effects.get(1).dispatch_count == 0,
        effects.get(2).phase == EFF_DISPATCHING, inv_all
      })
  }
  run test_revoked_intent_dispatch_refused = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .then(revoke_rule(1))
      .then(begin_dispatch(1))
      .fail()
  }

  // W21: 撤销时已处于 Dispatching 的效果继续对账
  run test_w21_dispatching_reconciles_after_revoke = {
    init
      .then(raise_card(1, 10, CLS_FILE))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .then(begin_dispatch(1))
      .then(revoke_rule(1))
      .then(external_apply_once(1))
      .then(commit_effect(1))
      .expect(and { effects.get(1).phase == EFF_COMMITTED, inv_all })
  }

  // W27: 其他尝试的卡片与授权不因新建规则失效
  run test_w27_rule_create_preserves_cards = {
    init
      .then(raise_card(2, 10, CLS_FILE))
      .then(raise_card(3, 20, CLS_NET))
      .then(raise_card(1, 10, CLS_SHELL))
      .then(decide_card(1, ALWAYS, AUTH_CHANNEL))
      .then(decide_card(2, ONCE, AUTH_CHANNEL))
      .then(decide_card(3, ONCE, AUTH_CHANNEL))
      .expect(and { effects.keys().size() == 3, inv_all })
  }

  // Deny 是独立终态: 不发卡
  run test_deny_raises_no_card = {
    init
      .then(deny_action(2, CLS_PROTECTED_BRANCH))
      .expect(and { az.denied.contains((2, CLS_PROTECTED_BRANCH)), not(az.card.get(2).open), inv_all })
  }
  // K9 的卡片不提供任何批准档位
  run test_k9_card_offers_nothing = {
    init
      .then(raise_card(1, 10, CLS_POLICY_RELAX))
      .expect(offered_tiers(az, 1, CLS_POLICY_RELAX) == Set())
      .then(decide_card(1, ONCE, AUTH_CHANNEL))
      .fail()
  }
}
