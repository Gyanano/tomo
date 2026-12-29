// M4: 串行合并队列（队首集成权 + 四值验证 + 权威 CAS）与 CQRS 游标前缀投影
// 覆盖定理: T5, T7, T9
// v2.2 增量（覆盖 T7.2 强化式、T7.5；§8.3.1）:
//   B20  规范化目标、受保护分支下限、auto_merge 开关
//   B21  持久合并意图：DurableMergeIntent -> 权威 CAS -> 回执；崩溃恢复的 4 种情形
//   B22  ReviewProof 与 VerifiedCandidate 绑定相同的 3 个 OID
//   B23  AutoMerge 在入队与 CAS 两个时点检查；CAS 时的检查是最终守卫
//   B25  验证证明绑定 Protected 与 Recipe 两节；节变更使候选失效并消耗重验额度，额度不重置
// merge_cas_head 是人类批准路径的原子抽象（CAS 与回执合成 1 步）；3 步协议由 record_merge_intent、
// intent_cas、record_receipt 建模。
module m4_merge_and_projection {
  pure val S_QUEUED = "Queued"
  pure val S_VERIFYING = "Verifying"
  pure val S_READY = "ReadyToMerge"
  pure val S_INTEGRATING = "Integrating"
  pure val S_INTEGRATED = "Integrated"
  pure val S_WAITING_HUMAN = "WaitingHuman"
  pure val S_FAILED = "Failed"

  pure val V_NONE = "None"
  pure val V_PASSED = "Passed"
  pure val V_FAILED = "Failed"
  pure val V_FLAKY = "Flaky"
  pure val V_INFRA = "InfraError"

  pure val CANDS = Set(1, 2, 3)
  pure val MAX_REVERIFY = 2

  type Cand = {
    id: int,
    state: str,
    base_oid: int,
    cand_oid: int,
    verify: str,
    verified_base: int,
    verified_cand: int,
    reverify_left: int,
    tree_oid: int,        // v2.1: 候选树 OID（与提交 OID 是 2 个不同的量）
    verified_tree: int,   // v2.1: 验证证明绑定的树 OID
    base_tree: int        // v2.1: 非代码采纳瞬间真实 HEAD 的树 OID（未采纳时为 0）
  }

  // v2.1（F09 / F11）: 真实 HEAD 的树、内核发起的引用写入次数、最近一次内核写入 HEAD OID、已被非代码采纳的候选
  type RefFacts = {
    head_tree: int,
    kernel_ref_writes: int,
    last_kernel_head: int,
    adopted: Set[int]
  }
  var refs: RefFacts

  // ===== v2.2 类型 =====
  pure val TRUST_EXTERNAL = 0
  pure val TRUST_INTERNAL = 1
  // 引用规范化: 解析符号引用并统一大小写；无法解析的目标返回 "unknown"，按受保护处理
  pure val RAW_TARGETS = Set("refs/heads/int", "refs/heads/Main", "HEAD", "refs/heads/???")
  pure def canonical(raw: str, default_branch: str): str =
    if (raw == "refs/heads/int") "int"
    else if (raw == "refs/heads/Main") "main"
    else if (raw == "HEAD") default_branch
    else "unknown"

  type Pol = {
    rev: int,                  // 全局历史序号；新建规则也推进它
    protected_sec: int,        // Protected 节摘要
    recipe_sec: int,           // Recipe(target) 节摘要
    auto_merge: bool,
    default_branch: str,
    protected: Set[str]        // 受保护分支集（规范化名称）
  }
  type Deps = { protected_sec: int, recipe_sec: int }

  type Review = { exists: bool, cand: int, base: int, tree: int, deps: Deps, independent: bool, same_family: bool }

  // 候选的补充事实
  type Facts = {
    vdeps: Deps,               // 验证证明绑定的策略节
    review: Review,
    trust: int,                // min(creation_trust, ExecutionTrust)
    tamper_clean: bool,        // 不触及 entry_closure；无用例减少、无新增 skip
    path_hits: bool,           // protected_hits(candidate) 非空
    siblings: int              // 同一工单的其他候选数
  }

  type Intent = { op: int, cid: int, src: str, old_oid: int, cand_oid: int, tree_oid: int, phase: str }
  // phase: "None" | "Pending"。CAS 是否已执行属于外部事实（mq.real_ops），内核只能通过探测得知

  type AutoRec = {
    cid: int, head: bool, single: bool, proof_ok: bool, review_ok: bool, target_ok: bool, paths_ok: bool,
    tamper_ok: bool, trust_ok: bool, enabled: bool, authorized: bool
  }

  type Mq = {
    pol: Pol, raw_target: str, facts: int -> Facts, intent: Intent, next_op: int,
    real_ops: Set[int],        // 真实引用上已执行的合并操作
    recorded: Set[int],        // 已写回执的合并操作
    manual: Set[int],          // 转人工对账的合并操作
    evidence: bool,            // 恢复时能否确认引用推进的归属
    crashed: bool,
    auto_log: Set[AutoRec],    // 幽灵: 每次 AutoMerge CAS 瞬间的事实
    sources: Set[(int, str)],  // (操作, 授权来源)
    invalidations: int -> int, // 幽灵: 已消耗的重验次数
    rule_steps: Set[(int, bool)] // 幽灵: 新建规则是否保持全部候选有效
  }
  var mq: Mq

  pure val NO_REVIEW: Review = {
    exists: false, cand: 0, base: 0, tree: 0, deps: { protected_sec: 0, recipe_sec: 0 }, independent: false, same_family: true
  }
  pure val NO_INTENT: Intent = { op: 0, cid: 0, src: "None", old_oid: 0, cand_oid: 0, tree_oid: 0, phase: "None" }

  pure def deps_now(p: Pol): Deps = { protected_sec: p.protected_sec, recipe_sec: p.recipe_sec }
  pure def is_protected(p: Pol, raw: str): bool = {
    val t = canonical(raw, p.default_branch)
    t == "unknown" or p.protected.contains(t)
  }
  pure def review_bound(c: Cand, f: Facts, p: Pol): bool = and {
    f.review.exists, f.review.independent,
    f.review.cand == c.verified_cand, f.review.base == c.verified_base, f.review.tree == c.verified_tree,
    f.review.deps == deps_now(p)
  }
  pure def next_head(cid: int): int = if (cid < 3) cid + 1 else 0

  var target_head: int
  var queue_head: int              // 队首持有集成权（0=空）
  var cands: int -> Cand
  var merge_log: Set[(int, int, int, int, str)] // (id, old_oid, new_oid, verified_cand, verify_outcome)
  var inbox: Set[(int, str)]

  // CQRS 投影状态（模拟事件前缀 0..log_len，与游标去重）
  var log_len: int
  var proj_cursor: int
  var proj_sum: int                // 等价于 1..proj_cursor 之和（确定性折叠目标）

  // T7.5(b): CAS 时的全部合取项
  def auto_facts(cid: int): AutoRec = {
    val c = cands.get(cid)
    val f = mq.facts.get(cid)
    {
      cid: cid, head: queue_head == cid, single: f.siblings == 0,
      proof_ok: c.verify == V_PASSED and c.verified_cand == c.cand_oid and c.verified_tree == c.tree_oid
        and c.verified_base == target_head and f.vdeps == deps_now(mq.pol),
      review_ok: review_bound(c, f, mq.pol),
      target_ok: not(is_protected(mq.pol, mq.raw_target)),
      paths_ok: not(f.path_hits), tamper_ok: f.tamper_clean, trust_ok: f.trust >= TRUST_INTERNAL,
      enabled: mq.pol.auto_merge, authorized: true
    }
  }
  pure def auto_ok(r: AutoRec): bool = and {
    r.head, r.single, r.proof_ok, r.review_ok, r.target_ok, r.paths_ok, r.tamper_ok, r.trust_ok, r.enabled, r.authorized
  }

  pure def expected_sum(k: int): int = k * (k + 1) / 2

  val inv_type_ok =
    target_head >= 1 and CANDS.forall(i => cands.get(i).reverify_left >= 0)

  // T7.1: 禁止零验证合入，仅 V_PASSED 可入账且基线/候选严格匹配
  val inv_t7_no_zero_verify_merge =
    merge_log.forall(m => m._5 == V_PASSED and m._2 > 0 and m._3 == m._4)

  // T7.2: ReadyToMerge 必然持有有效 V_PASSED 证据
  val inv_t7_candidate_bound =
    CANDS.forall(i => {
      val c = cands.get(i)
      c.state == S_READY implies (c.verify == V_PASSED and c.verified_cand == c.cand_oid)
    })

  // T7.3: Flaky/InfraError 绝不合入
  val inv_t7_flaky_never_merges =
    merge_log.forall(m => m._5 != V_FLAKY and m._5 != V_INFRA)

  // T9.1: 游标前缀折叠等价性
  val inv_t9_projection_prefix_eq =
    proj_cursor <= log_len and proj_sum == expected_sum(proj_cursor)

  // T7.3（v2.1 / F11）: 内核发起的每一次引用写入都对应 1 条通过验证且推进至真实 verified_cand 的合并记录
  val inv_t7_ref_mutation_verified = and {
    // v2.2（B21）: CAS 已执行而回执未写的合并操作计入窗口
    refs.kernel_ref_writes == merge_log.size() + mq.real_ops.exclude(mq.recorded).size(),
    merge_log.forall(m => m._5 == V_PASSED and m._3 == m._4 and m._2 != m._3),
    CANDS.forall(i => {
      val c = cands.get(i)
      c.state == S_READY implies c.verified_tree == c.tree_oid
    }),
    (refs.kernel_ref_writes > 0 and mq.real_ops == mq.recorded) implies
      merge_log.exists(m => m._4 == refs.last_kernel_head and m._5 == V_PASSED)
  }

  // T7.4（v2.1）: 被非代码采纳的候选零差异、没有合并记录
  val inv_t7_noncode_adoption_zero_diff =
    refs.adopted.forall(i => {
      val c = cands.get(i)
      and {
        c.state == S_INTEGRATED,
        c.tree_oid == c.base_tree,
        not(merge_log.exists(m => m._1 == i))
      }
    })

  // ===== v2.2 不变量 =====
  // T7.2（v2.2 强化）: ReadyToMerge 的证明绑定当前策略节（Integrating 由 CAS 时的守卫检查）
  val inv_t7_ready_proof_valid =
    CANDS.forall(i => cands.get(i).state == S_READY implies mq.facts.get(i).vdeps == deps_now(mq.pol))

  // T7.5(b): 每次 AutoMerge CAS 都满足全部合取项
  val inv_t7_auto_merge_cas_guard = mq.auto_log.forall(r => auto_ok(r))

  // T7.5(c): 受保护分支集恒含 main、master 与当前默认分支
  val inv_t7_protected_floor =
    Set("main", "master", mq.pol.default_branch).subseteq(mq.pol.protected)

  // B21: 每次引用写入恰好有 1 个授权来源；回执只为真实执行过的操作补写；赢家只记 1 次
  val inv_t7_merge_intent_protocol = and {
    mq.recorded.subseteq(mq.real_ops),
    mq.real_ops.forall(o => mq.sources.filter(x => x._1 == o).size() == 1),
    // 已执行但未写回执的操作要么仍有意图可对账，要么已转人工并且收件箱可见
    mq.real_ops.exclude(mq.recorded).forall(o =>
      (mq.intent.phase == "Pending" and mq.intent.op == o)
        or (mq.manual.contains(o) and inbox.exists(x => x._2 == "MergeOwnershipUnknown"))),
    mq.recorded.size() <= merge_log.size(),
    CANDS.forall(i => merge_log.filter(m => m._1 == i).size() <= 1)
  }

  // T5 / B25: 重验额度不重置（剩余 + 已消耗 = 初值）
  val inv_t5_reverify_bounded =
    CANDS.forall(i => cands.get(i).reverify_left >= 0
      and cands.get(i).reverify_left + mq.invalidations.get(i) == MAX_REVERIFY)

  // B25: 新建规则不使无关的已验证候选失效
  val inv_rule_create_preserves_unrelated = mq.rule_steps.forall(r => r._2)

  val inv_v22 = all {
    inv_t7_ready_proof_valid,
    inv_t7_auto_merge_cas_guard,
    inv_t7_protected_floor,
    inv_t7_merge_intent_protocol,
    inv_t5_reverify_bounded,
    inv_rule_create_preserves_unrelated
  }

  val inv_all = all {
    inv_v22,
    inv_type_ok,
    inv_t7_no_zero_verify_merge,
    inv_t7_candidate_bound,
    inv_t7_flaky_never_merges,
    inv_t9_projection_prefix_eq,
    inv_t7_ref_mutation_verified,
    inv_t7_noncode_adoption_zero_diff
  }

  action init = all {
    target_head' = 1,
    queue_head' = 1,
    // 候选 3 的提交 OID 与基线不同，但树与初始 HEAD 的树相同（零差异的非代码决策）
    cands' = Map(
      1 -> { id: 1, state: S_QUEUED, base_oid: 1, cand_oid: 11, verify: V_NONE, verified_base: 0, verified_cand: 0, reverify_left: MAX_REVERIFY, tree_oid: 511, verified_tree: 0, base_tree: 0 },
      2 -> { id: 2, state: S_QUEUED, base_oid: 1, cand_oid: 12, verify: V_NONE, verified_base: 0, verified_cand: 0, reverify_left: MAX_REVERIFY, tree_oid: 512, verified_tree: 0, base_tree: 0 },
      3 -> { id: 3, state: S_QUEUED, base_oid: 1, cand_oid: 13, verify: V_NONE, verified_base: 0, verified_cand: 0, reverify_left: MAX_REVERIFY, tree_oid: 500, verified_tree: 0, base_tree: 0 }
    ),
    refs' = { head_tree: 500, kernel_ref_writes: 0, last_kernel_head: 1, adopted: Set() },
    merge_log' = Set(),
    inbox' = Set(),
    log_len' = 0,
    proj_cursor' = 0,
    proj_sum' = 0,
    mq' = {
      pol: { rev: 1, protected_sec: 1, recipe_sec: 1, auto_merge: false, default_branch: "main", protected: Set("main", "master") },
      raw_target: "refs/heads/int",
      facts: CANDS.mapBy(i => {
        vdeps: { protected_sec: 0, recipe_sec: 0 }, review: NO_REVIEW, trust: TRUST_INTERNAL,
        tamper_clean: true, path_hits: false, siblings: 0 }),
      intent: NO_INTENT, next_op: 1, real_ops: Set(), recorded: Set(), manual: Set(), evidence: true, crashed: false,
      auto_log: Set(), sources: Set(), invalidations: CANDS.mapBy(i => 0), rule_steps: Set()
    }
  }

  // 内核在崩溃期间、以及存在未决合并意图期间不处理其他合并命令
  val kernel_idle = not(mq.crashed) and mq.intent.phase == "None"
  pure def consume_reverify(m: Mq, cid: int): Mq =
    { ...m, invalidations: m.invalidations.set(cid, m.invalidations.get(cid) + 1) }

  action begin_verify_head(cid: int): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      queue_head == cid,
      c.state == S_QUEUED,
      cands' = cands.set(cid, { ...c, state: S_VERIFYING, base_oid: target_head }),
      target_head' = target_head, queue_head' = queue_head, merge_log' = merge_log,
      inbox' = inbox, log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs, mq' = mq
    }
  }

  action finish_verify(cid: int, outcome: str): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      c.state == S_VERIFYING,
      if (outcome == V_PASSED) all {
        cands' = cands.set(cid, {
          ...c, state: S_READY, verify: V_PASSED,
          verified_base: c.base_oid, verified_cand: c.cand_oid, verified_tree: c.tree_oid
        }),
        inbox' = inbox,
        queue_head' = queue_head
      } else if (outcome == V_FLAKY or outcome == V_INFRA) all {
        // Flaky / InfraError 不自动唤醒 Bot 改代码，直接升级收件箱
        cands' = cands.set(cid, { ...c, state: S_WAITING_HUMAN, verify: outcome }),
        inbox' = inbox.union(Set((cid, outcome))),
        queue_head' = if (cid < 3) cid + 1 else 0
      } else all {
        cands' = cands.set(cid, { ...c, state: S_FAILED, verify: V_FAILED }),
        inbox' = inbox.union(Set((cid, "VerifyFailed"))),
        queue_head' = if (cid < 3) cid + 1 else 0
      },
      target_head' = target_head, merge_log' = merge_log,
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs, 
      // v2.2（B25）: 证明绑定验证完成时的 Protected 与 Recipe 节（验证期间的节变更由 change_section 处理）
      mq' = if (outcome == V_PASSED)
              { ...mq, facts: mq.facts.set(cid, { ...mq.facts.get(cid), vdeps: deps_now(mq.pol) }) }
            else mq
    }
  }

  // 候选内容被修改 → 原验证立即失效
  action mutate_candidate(cid: int, new_cand_oid: int): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      c.state == S_READY,
      new_cand_oid != c.cand_oid,
      cands' = cands.set(cid, {
        ...c, state: S_QUEUED, cand_oid: new_cand_oid, tree_oid: new_cand_oid + 1000,
        verify: V_NONE, verified_base: 0, verified_cand: 0, verified_tree: 0
      }),
      target_head' = target_head, queue_head' = queue_head, merge_log' = merge_log,
      inbox' = inbox, log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs, mq' = mq
    }
  }

  // 权威引用 CAS 合并（仅队首 + V_PASSED + 基线/候选全匹配）
  action merge_cas_head(cid: int): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      queue_head == cid,
      c.state == S_READY,
      c.verify == V_PASSED,
      c.verified_base == target_head,
      c.verified_cand == c.cand_oid,
      // v2.1（F11）: 验证证明同时绑定候选提交与候选树
      c.verified_tree == c.tree_oid,
      // v2.2（B46）: Valid(proof, P)
      mq.facts.get(cid).vdeps == deps_now(mq.pol),
      target_head' = c.verified_cand,
      merge_log' = merge_log.union(Set((cid, c.verified_base, c.cand_oid, c.verified_cand, c.verify))),
      cands' = cands.set(cid, { ...c, state: S_INTEGRATED }),
      queue_head' = if (cid < 3) cid + 1 else 0,
      log_len' = log_len + 1,
      mq' = mq,
      refs' = { ...refs, head_tree: c.tree_oid, last_kernel_head: c.verified_cand, kernel_ref_writes: refs.kernel_ref_writes + 1 },
      inbox' = inbox, proj_cursor' = proj_cursor, proj_sum' = proj_sum
    }
  }

  // v2.1（E4 / F09）: 非代码采纳。候选树必须等于当前真实 HEAD 的树（零差异）；
  // 采纳不推进引用、不写合并日志
  action adopt_non_code(cid: int): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      queue_head == cid,
      c.state == S_QUEUED,
      c.tree_oid == refs.head_tree,
      cands' = cands.set(cid, { ...c, state: S_INTEGRATED, base_tree: refs.head_tree }),
      queue_head' = if (cid < 3) cid + 1 else 0,
      mq' = mq,
      refs' = { ...refs, adopted: refs.adopted.union(Set(cid)) },
      target_head' = target_head, merge_log' = merge_log, inbox' = inbox,
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum
    }
  }

  // 外部推送导致基线漂移（模拟远端分支前进）
  action external_advance_head: bool = all {
    target_head < 5,
    target_head' = target_head + 1,
    log_len' = log_len + 1,
    // 外部推送带来新的树；它不是内核发起的引用写入
    mq' = mq,
    refs' = { ...refs, head_tree: refs.head_tree + 100 },
    queue_head' = queue_head, cands' = cands, merge_log' = merge_log,
    inbox' = inbox, proj_cursor' = proj_cursor, proj_sum' = proj_sum
  }

  // 基线落后时消耗独立重验预算；耗尽转人工收件箱
  action rebase_or_exhaust(cid: int): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      queue_head == cid,
      c.state == S_READY,
      c.verified_base != target_head,
      if (c.reverify_left > 0) all {
        cands' = cands.set(cid, {
          ...c, state: S_VERIFYING, base_oid: target_head,
          verify: V_NONE, verified_base: 0, verified_cand: 0, verified_tree: 0,
          reverify_left: c.reverify_left - 1
        }),
        inbox' = inbox,
        queue_head' = queue_head
      } else all {
        cands' = cands.set(cid, { ...c, state: S_WAITING_HUMAN }),
        inbox' = inbox.union(Set((cid, "ReverifyExhausted"))),
        queue_head' = if (cid < 3) cid + 1 else 0
      },
      target_head' = target_head, merge_log' = merge_log,
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs, 
      mq' = if (c.reverify_left > 0) consume_reverify(mq, cid) else mq
    }
  }

  // 游标增量投递（重复游标幂等忽略；缺口通过快照回补）
  action apply_delta(from_excl: int, to_incl: int): bool = all {
    to_incl <= log_len,
    from_excl < to_incl,
    if (from_excl == proj_cursor and to_incl == proj_cursor + 1) all {
      proj_cursor' = to_incl,
      proj_sum' = proj_sum + to_incl
    } else if (to_incl <= proj_cursor) all {
      // 重复区间，幂等忽略
      proj_cursor' = proj_cursor,
      proj_sum' = proj_sum
    } else all {
      // 检测到缺口，快照回补至 to_incl
      proj_cursor' = to_incl,
      proj_sum' = expected_sum(to_incl)
    },
    target_head' = target_head, queue_head' = queue_head, cands' = cands,
    merge_log' = merge_log, inbox' = inbox, log_len' = log_len, refs' = refs, mq' = mq
  }

  // ===== v2.2 动作 =====
  action keep_queue = all {
    target_head' = target_head, queue_head' = queue_head, cands' = cands, merge_log' = merge_log,
    inbox' = inbox, log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
  }
  action mq_step(m: Mq): bool = all { not(mq.crashed), mq' = m, keep_queue }

  // 候选、环境与策略事实
  action set_candidate_facts(cid: int, trust: int, tamper_clean: bool, path_hits: bool, siblings: int): bool =
    mq_step({ ...mq, facts: mq.facts.set(cid, {
      ...mq.facts.get(cid), trust: trust, tamper_clean: tamper_clean, path_hits: path_hits, siblings: siblings }) })

  // B22: 独立只读会话产出的评审证明，绑定当前候选的 3 个 OID
  action review_candidate(cid: int, independent: bool, same_family: bool): bool = {
    val c = cands.get(cid)
    all {
      c.state == S_READY,
      mq_step({ ...mq, facts: mq.facts.set(cid, { ...mq.facts.get(cid), review: {
        exists: true, cand: c.verified_cand, base: c.verified_base, tree: c.verified_tree,
        deps: deps_now(mq.pol), independent: independent, same_family: same_family } }) })
    }
  }

  action set_auto_merge(on: bool): bool =
    mq_step({ ...mq, pol: { ...mq.pol, auto_merge: on, rev: mq.pol.rev + 1 } })

  action set_target(raw: str): bool = all { mq.intent.phase == "None", mq_step({ ...mq, raw_target: raw }) }

  // B25: 新建规则只推进 rev，不改变 Protected 与 Recipe 节
  action create_standing_rule: bool = {
    val p2 = { ...mq.pol, rev: mq.pol.rev + 1 }
    all {
      mq.pol.rev < 6,
      mq_step({ ...mq, pol: p2, rule_steps: mq.rule_steps.union(Set((p2.rev, CANDS.forall(i =>
        (mq.facts.get(i).vdeps == deps_now(mq.pol)) == (mq.facts.get(i).vdeps == deps_now(p2)))))) })
    }
  }

  // Protected 或 Recipe 节变更: 正在验证或已就绪的候选失效，消耗 1 次重验额度；额度耗尽转收件箱。
  // 存在未决意图时策略仍可变更，此时由 CAS 时的守卫负责拦截
  action change_section(p2: Pol): bool = {
    val hit = CANDS.filter(i => cands.get(i).state == S_READY or cands.get(i).state == S_VERIFYING)
    val exhausted = hit.filter(i => cands.get(i).reverify_left == 0)
    val pending = mq.intent.phase == "Pending"
    all {
      not(mq.crashed),
      deps_now(p2) != deps_now(mq.pol),
      mq' = { ...hit.exclude(exhausted).fold(mq, (m, i) => consume_reverify(m, i)), pol: p2 },
      cands' = CANDS.mapBy(i => {
        val c = cands.get(i)
        if (exhausted.contains(i)) { ...c, state: S_WAITING_HUMAN }
        else if (hit.contains(i)) {
          ...c, state: S_VERIFYING, base_oid: target_head, reverify_left: c.reverify_left - 1,
          verify: V_NONE, verified_base: 0, verified_cand: 0, verified_tree: 0
        }
        else c
      }),
      inbox' = inbox.union(exhausted.map(i => (i, "ReverifyExhausted"))),
      queue_head' = if (exhausted.contains(queue_head) and not(pending)) next_head(queue_head) else queue_head,
      target_head' = target_head, merge_log' = merge_log, log_len' = log_len,
      proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }
  pure val FLOOR = Set("main", "master")
  // AmendPolicy 只能在下限之外增减受保护分支；内核没有移除下限成员的入口
  action protect_branch(b: str, add: bool): bool = all {
    mq.pol.protected.contains(b) != add,
    not(add) implies not(FLOOR.union(Set(mq.pol.default_branch)).contains(b)),
    change_section({ ...mq.pol, rev: mq.pol.rev + 1, protected_sec: mq.pol.protected_sec + 1,
      protected: if (add) mq.pol.protected.union(Set(b)) else mq.pol.protected.exclude(Set(b)) })
  }
  action change_recipe: bool =
    change_section({ ...mq.pol, rev: mq.pol.rev + 1, recipe_sec: mq.pol.recipe_sec + 1 })
  // 默认分支变化时同步更新受保护集
  action change_default_branch(b: str): bool = all {
    mq.pol.default_branch != b,
    change_section({ ...mq.pol, rev: mq.pol.rev + 1, protected_sec: mq.pol.protected_sec + 1,
      default_branch: b, protected: mq.pol.protected.union(Set(b)) })
  }

  // B21 第 1 步: 写入持久合并意图。AutoMerge 入队时检查 EligibleAtEnqueue（T7.5 b 的全部条件加异模型评审）
  action record_merge_intent(cid: int, src: str): bool = {
    val c = cands.get(cid)
    all {
      kernel_idle,
      queue_head == cid,
      c.state == S_READY,
      c.verified_base == target_head,
      if (src == "AutoMerge") auto_ok(auto_facts(cid)) and not(mq.facts.get(cid).review.same_family)
      else src == "Human",
      cands' = cands.set(cid, { ...c, state: S_INTEGRATING }),
      mq' = { ...mq, next_op: mq.next_op + 1, intent: {
        op: mq.next_op, cid: cid, src: src, old_oid: c.verified_base, cand_oid: c.verified_cand,
        tree_oid: c.verified_tree, phase: "Pending" } },
      target_head' = target_head, queue_head' = queue_head, merge_log' = merge_log, inbox' = inbox,
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }

  // CAS 时的最终守卫: 旧 OID 匹配、证明在当前策略下有效；AutoMerge 另需 T7.5(b) 全部成立
  def cas_guard(cid: int): bool = {
    val c = cands.get(cid)
    and {
      mq.intent.old_oid == target_head,
      mq.intent.cand_oid == c.cand_oid,
      c.verify == V_PASSED,
      c.verified_cand == c.cand_oid,
      c.verified_tree == c.tree_oid,
      mq.facts.get(cid).vdeps == deps_now(mq.pol),
      mq.intent.src == "AutoMerge" implies auto_ok(auto_facts(cid))
    }
  }

  // B21 第 2 步: 权威 CAS（外部事实）。回执尚未写入
  action intent_cas: bool = {
    val it = mq.intent
    all {
      not(mq.crashed),
      it.phase == "Pending",
      not(mq.real_ops.contains(it.op)),
      cas_guard(it.cid),
      target_head' = it.cand_oid,
      refs' = { ...refs, head_tree: it.tree_oid, last_kernel_head: it.cand_oid, kernel_ref_writes: refs.kernel_ref_writes + 1 },
      mq' = { ...mq,
        real_ops: mq.real_ops.union(Set(it.op)),
        sources: mq.sources.union(Set((it.op, it.src))),
        auto_log: if (it.src == "AutoMerge") mq.auto_log.union(Set(auto_facts(it.cid))) else mq.auto_log },
      queue_head' = queue_head, cands' = cands, merge_log' = merge_log, inbox' = inbox,
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum
    }
  }

  // B21 第 3 步的公共效果: 回执、赢家与队首推进在同一事务内
  action close_receipt(crash_flag: bool): bool = {
    val it = mq.intent
    val c = cands.get(it.cid)
    all {
      merge_log' = merge_log.union(Set((it.cid, it.old_oid, it.cand_oid, it.cand_oid, V_PASSED))),
      cands' = cands.set(it.cid, { ...c, state: S_INTEGRATED }),
      queue_head' = next_head(it.cid),
      log_len' = log_len + 1,
      mq' = { ...mq, crashed: crash_flag, recorded: mq.recorded.union(Set(it.op)), intent: NO_INTENT },
      target_head' = target_head, inbox' = inbox, refs' = refs, proj_cursor' = proj_cursor, proj_sum' = proj_sum
    }
  }
  action record_receipt: bool = all {
    not(mq.crashed),
    mq.intent.phase == "Pending",
    mq.real_ops.contains(mq.intent.op),
    close_receipt(false)
  }

  // CAS 时守卫不成立: 取消意图，AutoMerge 与 Human 都转人工决策，收件箱可见
  action cancel_intent(crash_flag: bool): bool = {
    val it = mq.intent
    all {
      cands' = cands.set(it.cid, { ...cands.get(it.cid), state: S_WAITING_HUMAN }),
      inbox' = inbox.union(Set((it.cid, "MergeDecision"))),
      queue_head' = next_head(it.cid),
      mq' = { ...mq, crashed: crash_flag, intent: NO_INTENT },
      target_head' = target_head, merge_log' = merge_log, log_len' = log_len,
      proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }
  action refuse_cas: bool = all {
    not(mq.crashed),
    mq.intent.phase == "Pending",
    not(mq.real_ops.contains(mq.intent.op)),
    not(cas_guard(mq.intent.cid)),
    cancel_intent(false)
  }

  // 崩溃。evidence 表示恢复时能否确认引用推进的归属（引用日志与对象可达性）
  action kernel_crash(evidence: bool): bool = all {
    not(mq.crashed),
    mq' = { ...mq, crashed: true, evidence: evidence },
    keep_queue
  }

  // 恢复的 4 种情形。引用在崩溃期间可能继续前进，所以判定依据是操作编号的证据，不是当前 HEAD 的值
  action kernel_recover: bool = {
    val it = mq.intent
    all {
      mq.crashed,
      if (it.phase == "None") all { mq' = { ...mq, crashed: false }, keep_queue }
      else if (not(mq.evidence)) all {
        // 情形 4: 无法确认归属，转人工对账
        cands' = cands.set(it.cid, { ...cands.get(it.cid), state: S_WAITING_HUMAN }),
        inbox' = inbox.union(Set((it.cid, "MergeOwnershipUnknown"))),
        queue_head' = next_head(it.cid),
        mq' = { ...mq, crashed: false, manual: mq.manual.union(Set(it.op)), intent: NO_INTENT },
        target_head' = target_head, merge_log' = merge_log, log_len' = log_len,
        proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
      }
      else if (mq.real_ops.contains(it.op)) close_receipt(false)     // 情形 2 与 3: 已执行，只补写 1 次回执
      else if (cas_guard(it.cid)) all { mq' = { ...mq, crashed: false }, keep_queue }  // 情形 1: 未执行，守卫仍成立，可重试
      else cancel_intent(false)                                       // 情形 1: 未执行，守卫不成立，取消
    }
  }

  action step = any {
    nondet cid = oneOf(CANDS)
    begin_verify_head(cid),
    nondet cid = oneOf(CANDS)
    nondet oc = oneOf(Set(V_PASSED, V_FAILED, V_FLAKY, V_INFRA))
    finish_verify(cid, oc),
    nondet cid = oneOf(CANDS)
    mutate_candidate(cid, 100 + cid),
    nondet cid = oneOf(CANDS)
    merge_cas_head(cid),
    nondet cid = oneOf(CANDS)
    adopt_non_code(cid),
    external_advance_head,
    nondet cid = oneOf(CANDS)
    rebase_or_exhaust(cid),
    nondet f = oneOf(Set(0, 1, 2))
    nondet t = oneOf(Set(1, 2, 3))
    apply_delta(f, t),
    nondet cid = oneOf(CANDS)
    nondet tr = oneOf(Set(TRUST_EXTERNAL, TRUST_INTERNAL))
    nondet tc = oneOf(Set(true, false))
    nondet ph = oneOf(Set(true, false))
    nondet sb = oneOf(Set(0, 1))
    set_candidate_facts(cid, tr, tc, ph, sb),
    nondet cid = oneOf(CANDS)
    nondet ind = oneOf(Set(true, false))
    nondet sf = oneOf(Set(true, false))
    review_candidate(cid, ind, sf),
    nondet on = oneOf(Set(true, false))
    set_auto_merge(on),
    nondet raw = oneOf(RAW_TARGETS)
    set_target(raw),
    create_standing_rule,
    nondet b = oneOf(Set("int", "main", "master", "release"))
    nondet add = oneOf(Set(true, false))
    protect_branch(b, add),
    change_recipe,
    nondet b = oneOf(Set("main", "int", "release"))
    change_default_branch(b),
    nondet cid = oneOf(CANDS)
    nondet src = oneOf(Set("Human", "AutoMerge"))
    record_merge_intent(cid, src),
    intent_cas,
    record_receipt,
    refuse_cas,
    nondet ev = oneOf(Set(true, false))
    kernel_crash(ev),
    kernel_recover
  }

  // ===== G5 正向覆盖见证测试 =====
  run test_flaky_never_merges_and_escalates = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_FLAKY))
      .expect(and {
        cands.get(1).state == S_WAITING_HUMAN,
        inbox.contains((1, V_FLAKY)),
        merge_log.size() == 0,
        inv_all
      })
  }

  run test_reverify_exhausted_escalates = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(external_advance_head)
      .then(rebase_or_exhaust(1))
      .then(finish_verify(1, V_PASSED))
      .then(external_advance_head)
      .then(rebase_or_exhaust(1))
      .then(finish_verify(1, V_PASSED))
      .then(external_advance_head)
      .then(rebase_or_exhaust(1))
      .expect(and {
        cands.get(1).state == S_WAITING_HUMAN,
        inbox.contains((1, "ReverifyExhausted")),
        inv_all
      })
  }

  run test_duplicate_delta_and_gap_resync = {
    init
      .then(external_advance_head)
      .then(external_advance_head)
      .then(apply_delta(0, 1))
      .then(apply_delta(0, 1)) // 重复
      .expect(and {
        proj_cursor == 1,
        proj_sum == 1,
        inv_all
      })
      .then(apply_delta(1, 2))
      .expect(and {
        proj_cursor == 2,
        proj_sum == 3,
        inv_all
      })
  }

  // v2.1: 验证合并推进真实 HEAD 的树，并且恰好记 1 次内核引用写入
  run test_verified_merge_advances_head_tree = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(merge_cas_head(1))
      .expect(and {
        cands.get(1).state == S_INTEGRATED,
        target_head == 11,
        refs.last_kernel_head == 11,
        refs.head_tree == 511,
        refs.kernel_ref_writes == 1,
        merge_log.size() == 1,
        inv_all
      })
  }

  // v2.1: 非代码采纳零差异；HEAD、合并日志、内核引用写入次数都不变
  run test_noncode_adoption_zero_merge = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_FAILED))
      .then(begin_verify_head(2))
      .then(finish_verify(2, V_FAILED))
      .then(adopt_non_code(3))
      .expect(and {
        cands.get(3).state == S_INTEGRATED,
        refs.adopted.contains(3),
        refs.head_tree == 500,
        refs.kernel_ref_writes == 0,
        target_head == 1,
        merge_log.size() == 0,
        inv_all
      })
  }

  // ===== v2.2 正向可达性见证（编号见 docs/ade-spec.md §4.1.2） =====
  // 候选 1 已验证、已由独立的异模型会话评审、auto_merge 已开启
  run auto_ready = init
    .then(set_auto_merge(true))
    .then(begin_verify_head(1))
    .then(finish_verify(1, V_PASSED))
    .then(review_candidate(1, true, false))

  // W02: AutoMerge 可达。目标非受保护，HEAD 推进，授权来源是 AutoMerge
  run test_w02_auto_merge = {
    auto_ready
      .then(record_merge_intent(1, "AutoMerge"))
      .then(intent_cas)
      .expect(and { target_head == 11, merge_log.size() == 0, inv_all })
      .then(record_receipt)
      .expect(and {
        cands.get(1).state == S_INTEGRATED, merge_log.size() == 1,
        mq.sources == Set((1, "AutoMerge")), mq.auto_log.size() == 1, inv_all
      })
  }

  // D01、D02、D03 的反面
  run test_auto_merge_refused_on_protected_alias = {
    auto_ready.then(set_target("refs/heads/Main")).then(record_merge_intent(1, "AutoMerge")).fail()
  }
  run test_auto_merge_refused_on_protected_path = {
    auto_ready.then(set_candidate_facts(1, TRUST_INTERNAL, true, true, 0)).then(record_merge_intent(1, "AutoMerge")).fail()
  }
  run test_auto_merge_refused_when_recipe_touched = {
    auto_ready.then(set_candidate_facts(1, TRUST_INTERNAL, false, false, 0)).then(record_merge_intent(1, "AutoMerge")).fail()
  }
  run test_protected_floor_cannot_shrink = {
    init.then(protect_branch("main", false)).fail()
  }
  // A17: 同模型家族的评审不满足入队资格
  run test_auto_merge_refused_same_family = {
    init
      .then(set_auto_merge(true))
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(review_candidate(1, true, true))
      .then(record_merge_intent(1, "AutoMerge"))
      .fail()
  }

  // M29 的反面: 入队之后目标被列为受保护，CAS 被拒并转人工
  run test_enqueue_then_protect_refuses_cas = {
    auto_ready
      .then(record_merge_intent(1, "AutoMerge"))
      .then(protect_branch("int", true))
      .then(refuse_cas)
      .expect(and {
        cands.get(1).state == S_WAITING_HUMAN, inbox.contains((1, "MergeDecision")),
        target_head == 1, merge_log.size() == 0, inv_all
      })
  }
  run test_enqueue_then_protect_cas_not_enabled = {
    auto_ready.then(record_merge_intent(1, "AutoMerge")).then(protect_branch("int", true)).then(intent_cas).fail()
  }

  // M28 的反面: rebase 之后旧 ReviewProof 失效
  run test_review_stale_after_rebase = {
    auto_ready
      .then(external_advance_head)
      .then(rebase_or_exhaust(1))
      .then(finish_verify(1, V_PASSED))
      .expect(and { not(review_bound(cands.get(1), mq.facts.get(1), mq.pol)), inv_all })
      .then(record_merge_intent(1, "AutoMerge"))
      .fail()
  }

  // W19: 策略连续变化导致重验耗尽，合并决议可见；额度不重置
  run test_w19_policy_churn_exhausts_reverify = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(change_recipe)
      .then(finish_verify(1, V_PASSED))
      .then(change_recipe)
      .then(finish_verify(1, V_PASSED))
      .then(change_recipe)
      .expect(and {
        cands.get(1).state == S_WAITING_HUMAN, inbox.contains((1, "ReverifyExhausted")),
        cands.get(1).reverify_left == 0, queue_head == 2, inv_all
      })
  }

  // W27（合并侧）: 新建规则之后已验证候选仍可合并
  run test_w27_rule_create_keeps_candidate = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(create_standing_rule)
      .then(merge_cas_head(1))
      .expect(and { cands.get(1).state == S_INTEGRATED, mq.pol.rev == 2, inv_all })
  }

  // W23 与情形 2、3: CAS 成功、回执写入前崩溃，HEAD 又继续前进；恢复后只记 1 次赢家
  run test_w23_crash_after_cas_records_once = {
    auto_ready
      .then(record_merge_intent(1, "AutoMerge"))
      .then(intent_cas)
      .then(kernel_crash(true))
      .then(kernel_recover)
      .expect(and {
        cands.get(1).state == S_INTEGRATED, merge_log.size() == 1, refs.kernel_ref_writes == 1, inv_all
      })
  }
  run test_recover_after_ref_moved_on = {
    init
      .then(external_advance_head)
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(record_merge_intent(1, "Human"))
      .then(kernel_crash(true))
      .then(external_advance_head)
      .then(kernel_recover)
      .expect(and {
        cands.get(1).state == S_WAITING_HUMAN, inbox.contains((1, "MergeDecision")), merge_log.size() == 0, inv_all
      })
  }
  // 情形 1: CAS 未执行，守卫仍成立，恢复后重试成功
  run test_recover_before_cas_retries = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(record_merge_intent(1, "Human"))
      .then(kernel_crash(true))
      .then(kernel_recover)
      .then(intent_cas)
      .then(record_receipt)
      .expect(and { merge_log.size() == 1, mq.sources == Set((1, "Human")), inv_all })
  }
  // 情形 4: 归属无法确认，转人工对账，不补造合并记录
  run test_recover_ambiguous_goes_manual = {
    init
      .then(begin_verify_head(1))
      .then(finish_verify(1, V_PASSED))
      .then(record_merge_intent(1, "Human"))
      .then(intent_cas)
      .then(kernel_crash(false))
      .then(kernel_recover)
      .expect(and {
        merge_log.size() == 0, cands.get(1).state == S_WAITING_HUMAN,
        inbox.contains((1, "MergeOwnershipUnknown")), mq.manual == Set(1), inv_all
      })
  }
}
