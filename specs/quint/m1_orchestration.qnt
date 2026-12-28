// M1: 双层工单编排、DAG 失败传播、Best-of-N 唯一赢家、交付物条件发布与派生预算
// 覆盖定理: T1, T3, T5
// v2.1 增量（覆盖 T1.3, T1.4, T4.4, T6.2, T7.4, T8.3, T9.5）:
//   F03  已分配尝试集合 allocated；未分配的尝试处于 Free，不参与任何业务跃迁
//   F06  子尝试与父尝试属于同一工单（v2.0 模型里尝试 4 属于工单 102、父尝试却属于工单 100，已修正）
//   E2   spawn_worker / child_return / resume_from_children 与 Returned 状态
//   E4   CompletionKind（VerifiedMerge / NonCodeDecision）与 adopt_non_code
//   E1   record_deferred_launch / claim_deferred_launch / cancel_deferred_launch
//   E6   工单 creation_trust 与尝试 ExecutionTrust 单调
//   E5   终态注意力闭环与收件箱投影等价
// 本模块不建模崩溃。延迟启动在崩溃与恢复交错下的至多一次性质由 Lean `DeferredLaunch.lean` 与 TLC M1 覆盖。
module m1_orchestration {
  // WorkItem 状态
  pure val W_ABSENT = "Absent"
  pure val W_BLOCKED = "Blocked"
  pure val W_RUNNABLE = "Runnable"
  pure val W_RUNNING = "Running"
  pure val W_WAITING_HUMAN = "WaitingHuman"
  pure val W_SUCCEEDED = "Succeeded"
  pure val W_FAILED = "Failed"
  pure val W_CANCELLED = "Cancelled"

  // Attempt 状态
  pure val A_FREE = "Free"
  pure val A_QUEUED = "Queued"
  pure val A_EXECUTING = "Executing"
  pure val A_WAITING_CHILDREN = "WaitingChildren"
  pure val A_RETURNED = "Returned"
  pure val A_INTEGRATED = "Integrated"
  pure val A_FAILED = "Failed"
  pure val A_CANCELLED = "Cancelled"

  // 完成种类
  pure val CK_NONE = "None"
  pure val CK_VERIFIED = "VerifiedMerge"
  pure val CK_NONCODE = "NonCodeDecision"

  // 延迟启动阶段
  pure val D_NONE = "None"
  pure val D_PENDING = "Pending"
  pure val D_LAUNCHED = "Launched"
  pure val D_CANCELLED = "Cancelled"

  // 信任级别（数值越小越不可信）
  pure val TRUST_UNTRUSTED_EXTERNAL = 0
  pure val TRUST_INTERNAL_DERIVED = 1
  pure val TRUST_HUMAN = 2
  pure val TRUST_KERNEL = 3

  pure val WORKS = Set(100, 101, 102, 103)
  pure val ATTEMPTS = Set(1, 2, 3, 4, 5, 6)
  pure val WORKER_POOL = Set(5)        // 可分配给子尝试的编号
  pure val DEFERRED_POOL = Set(6)      // 可分配给延迟启动的编号
  pure val DEFERRED_WORK = 103
  pure val D_MAX = 2
  pure val INITIAL_SPAWN_BUDGET = 3
  pure val MAX_SLOTS = 2
  pure val BASE_TREE = 500

  type Attempt = {
    id: int,
    work_id: int,
    parent_id: int,      // 0 = root
    depth: int,
    spec_rev: int,
    state: str,
    trust: int,          // ExecutionTrust
    auto_allow_on_untrusted: bool,
    holds_slot: bool,
    has_return_evidence: bool,
    base_tree: int,
    cand_tree: int,
    dispatch_count: int  // 物理派发次数
  }

  type Artifact = {
    version: int,
    content_hash: int,
    trust: int,
    tombstoned: bool,
    producer: int
  }

  var work_state: int -> str
  var work_accepted_rev: int -> int
  var deps: int -> Set[int]
  var winner: int -> int
  var inbox_reasons: Set[(int, str)]

  var attempts: int -> Attempt
  var spawn_used: int            // 根任务总派生计数（单调递增）
  var active_spawns: int

  // Artifact 表: (artifact_id, version) -> Artifact
  var artifacts: (int, int) -> Artifact
  var published_initial_hash: (int, int) -> int
  var tombstone_audit: Set[(int, int)]
  var latest_version: int -> int
  var cycle_rejected: bool

  // ===== v2.1 状态 =====
  var allocated: Set[int]                 // F03: 已分配尝试集合
  var completion_kind: int -> str         // E4
  var deferred_phase: int -> str          // E1
  var deferred_claims: int -> int         // 幽灵: 逻辑认领次数
  var declared_trust: int -> int          // E6: 工单声明信任
  var creation_trust: int -> int          // E6: 工单创建信任（写入后不变）
  var head_oid: int                       // 真实权威引用
  var merge_count: int                    // 合并日志长度
  var adopt_ref_delta: int -> int         // 幽灵: 非代码采纳那一步造成的 head_oid 与 merge_count 变化量之和
  var open_attn: Set[(int, str)]          // E5: 内核未关闭注意力索引 (attempt_id, dedupe_key)
  var inbox_open: Set[(int, str)]         // E5: ArbiterInboxProjector 折叠出的未关闭集合

  pure def min_trust(a: int, b: int): int = if (a <= b) a else b

  pure def is_terminal(st: str): bool =
    st == A_INTEGRATED or st == A_FAILED or st == A_CANCELLED or st == A_RETURNED

  pure def free_attempt(i: int): Attempt = {
    id: i, work_id: 100, parent_id: 0, depth: 0, spec_rev: 1, state: A_FREE,
    trust: TRUST_KERNEL, auto_allow_on_untrusted: false, holds_slot: false,
    has_return_evidence: false, base_tree: BASE_TREE, cand_tree: BASE_TREE, dispatch_count: 0
  }

  // 终态尝试名下的注意力项全部关闭
  pure def close_terminal(oa: Set[(int, str)], atts: int -> Attempt): Set[(int, str)] =
    oa.filter(p => not(is_terminal(atts.get(p._1).state)))

  val held_slots = ATTEMPTS.filter(i => attempts.get(i).holds_slot).size()

  val inv_type_ok = all {
    spawn_used >= 0,
    spawn_used <= INITIAL_SPAWN_BUDGET,
    ATTEMPTS.forall(i => attempts.get(i).depth >= 0 and attempts.get(i).depth <= D_MAX),
    // F03: 已分配 ⇔ 不处于 Free
    ATTEMPTS.forall(i => allocated.contains(i) iff (attempts.get(i).state != A_FREE))
  }

  // T1.1: DAG 启动守卫（依赖必须全部 Succeeded 且规格版本一致）
  val inv_t1_dag_guard =
    ATTEMPTS.forall(i => {
      val a = attempts.get(i)
      a.state == A_EXECUTING implies (
        deps.get(a.work_id).forall(d => work_state.get(d) == W_SUCCEEDED)
        and a.spec_rev == work_accepted_rev.get(a.work_id)
      )
    })

  // T1.2: Best-of-N 唯一赢家
  val inv_t1_unique_winner =
    WORKS.forall(w =>
      ATTEMPTS.filter(i =>
        attempts.get(i).work_id == w and attempts.get(i).state == A_INTEGRATED
      ).size() <= 1
    )

  // DAG 无环（依赖图里没有自环）
  val inv_t1_acyclic =
    WORKS.forall(w => not(deps.get(w).contains(w)))

  // T3.1: 存在期内 Artifact 版本 -> content_hash 恒定不变（允许带审计墓碑删除）
  val inv_t3_artifact_immutable =
    artifacts.keys().forall(k => {
      val art = artifacts.get(k)
      (not(art.tombstoned) implies art.content_hash == published_initial_hash.get(k))
      and (art.tombstoned implies tombstone_audit.contains(k))
    })

  // T3.2: 委派深度有界 + 派生总数有界
  val inv_t3_delegation_bounded =
    spawn_used <= INITIAL_SPAWN_BUDGET and
    ATTEMPTS.forall(i => {
      val a = attempts.get(i)
      a.depth <= D_MAX and a.parent_id != a.id
    })

  // 信任传播: 禁止在受外部不可信输入污染时触发 AutoAllow
  val inv_trust_no_auto_allow_untrusted =
    ATTEMPTS.forall(i => not(attempts.get(i).auto_allow_on_untrusted))

  // T1.3（v2.1）: Worker 与父尝试同工单、永不进入 Integrated、永不成为赢家；
  //               Returned 只属于带返回证据的子尝试
  val inv_t1_worker_never_winner =
    allocated.forall(i => {
      val a = attempts.get(i)
      and {
        (a.parent_id != 0) implies (and {
          a.state != A_INTEGRATED,
          winner.get(a.work_id) != i,
          ATTEMPTS.exists(p => a.parent_id == p and allocated.contains(p)
            and attempts.get(p).work_id == a.work_id)
        }),
        (a.state == A_RETURNED) implies (a.parent_id != 0 and a.has_return_evidence)
      }
    })

  // T1.4（v2.1）: 工单 Succeeded ⇔ 完成种类已写入；有完成种类必有赢家
  val inv_t1_completion_total =
    WORKS.forall(w => and {
      (work_state.get(w) == W_SUCCEEDED) iff (completion_kind.get(w) != CK_NONE),
      (completion_kind.get(w) != CK_NONE) implies (winner.get(w) != 0)
    })

  // T4.4（v2.1）: 信任污点单调
  val inv_t4_taint_monotone = and {
    // 工单: creation_trust 不高于声明信任，也不高于任何上游的 creation_trust
    WORKS.forall(w => (work_state.get(w) != W_ABSENT) implies (and {
      creation_trust.get(w) <= declared_trust.get(w),
      deps.get(w).forall(d => creation_trust.get(w) <= creation_trust.get(d))
    })),
    // 尝试: ExecutionTrust 不高于所属工单的 creation_trust（子尝试继承父尝试的信任）
    allocated.forall(i => attempts.get(i).trust <= creation_trust.get(attempts.get(i).work_id))
  }

  // T6.2（v2.1）: 全局并发上限；持有槽位的尝试必处于 Executing
  val inv_t6_slot_bound = and {
    held_slots <= MAX_SLOTS,
    ATTEMPTS.forall(i => attempts.get(i).holds_slot implies attempts.get(i).state == A_EXECUTING)
  }

  // T7.4（v2.1）: 非代码采纳零差异、零引用变更
  val inv_t7_noncode_adoption_zero_diff =
    WORKS.forall(w => (completion_kind.get(w) == CK_NONCODE) implies (and {
      adopt_ref_delta.get(w) == 0,
      ATTEMPTS.exists(i => and {
        winner.get(w) == i,
        attempts.get(i).work_id == w,
        attempts.get(i).cand_tree == attempts.get(i).base_tree
      })
    }))

  // T8.3（v2.1）: 延迟启动至多认领 1 次；每个尝试至多物理派发 1 次
  val inv_t8_deferred_once = and {
    WORKS.forall(w => and {
      deferred_claims.get(w) <= 1,
      (deferred_phase.get(w) == D_LAUNCHED) iff (deferred_claims.get(w) == 1)
    }),
    ATTEMPTS.forall(i => attempts.get(i).dispatch_count <= 1),
    DEFERRED_POOL.forall(i => allocated.contains(i) iff (deferred_phase.get(DEFERRED_WORK) == D_LAUNCHED))
  }

  // T9.5（v2.1）: 终态尝试名下没有未关闭注意力；内核索引等于收件箱投影
  val inv_t9_attention_closure = and {
    open_attn.forall(p => allocated.contains(p._1) and not(is_terminal(attempts.get(p._1).state))),
    open_attn == inbox_open
  }

  val inv_all = all {
    inv_type_ok,
    inv_t1_dag_guard,
    inv_t1_unique_winner,
    inv_t1_acyclic,
    inv_t3_artifact_immutable,
    inv_t3_delegation_bounded,
    inv_trust_no_auto_allow_untrusted,
    inv_t1_worker_never_winner,
    inv_t1_completion_total,
    inv_t4_taint_monotone,
    inv_t6_slot_bound,
    inv_t7_noncode_adoption_zero_diff,
    inv_t8_deferred_once,
    inv_t9_attention_closure
  }

  // ===== 帧条件辅助 =====
  action keep_ledger = all {
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version,
    cycle_rejected' = cycle_rejected
  }
  action keep_spawn = all { spawn_used' = spawn_used, active_spawns' = active_spawns }
  action keep_dag = all { work_accepted_rev' = work_accepted_rev, deps' = deps }
  action keep_deferred = all { deferred_phase' = deferred_phase, deferred_claims' = deferred_claims }
  action keep_trust = all { declared_trust' = declared_trust, creation_trust' = creation_trust }
  action keep_refs = all {
    head_oid' = head_oid, merge_count' = merge_count, adopt_ref_delta' = adopt_ref_delta
  }
  action keep_attn = all { open_attn' = open_attn, inbox_open' = inbox_open }

  action init = all {
    work_state' = Map(100 -> W_RUNNABLE, 101 -> W_BLOCKED, 102 -> W_BLOCKED, 103 -> W_ABSENT),
    work_accepted_rev' = Map(100 -> 1, 101 -> 1, 102 -> 1, 103 -> 1),
    deps' = Map(100 -> Set(), 101 -> Set(100), 102 -> Set(101), 103 -> Set()),
    winner' = Map(100 -> 0, 101 -> 0, 102 -> 0, 103 -> 0),
    inbox_reasons' = Set(),
    // F06: 4 个初始尝试都是各自工单的根尝试；子尝试只由 spawn_worker 动态创建
    attempts' = Map(
      1 -> { ...free_attempt(1), work_id: 100, state: A_QUEUED, trust: TRUST_INTERNAL_DERIVED },
      2 -> { ...free_attempt(2), work_id: 101, state: A_QUEUED, trust: TRUST_INTERNAL_DERIVED },
      3 -> { ...free_attempt(3), work_id: 101, state: A_QUEUED, trust: TRUST_INTERNAL_DERIVED },
      4 -> { ...free_attempt(4), work_id: 102, state: A_QUEUED, trust: TRUST_INTERNAL_DERIVED },
      5 -> free_attempt(5),
      6 -> free_attempt(6)
    ),
    spawn_used' = 0,
    active_spawns' = 0,
    artifacts' = Map(),
    published_initial_hash' = Map(),
    tombstone_audit' = Set(),
    latest_version' = Map(1 -> 0),
    cycle_rejected' = false,
    allocated' = Set(1, 2, 3, 4),
    completion_kind' = Map(100 -> CK_NONE, 101 -> CK_NONE, 102 -> CK_NONE, 103 -> CK_NONE),
    deferred_phase' = Map(100 -> D_NONE, 101 -> D_NONE, 102 -> D_NONE, 103 -> D_NONE),
    deferred_claims' = Map(100 -> 0, 101 -> 0, 102 -> 0, 103 -> 0),
    // 工单 100 来自内部派生材料；工单 101、102 由人类声明，但被上游拉低到 InternalDerived
    declared_trust' = Map(100 -> TRUST_INTERNAL_DERIVED, 101 -> TRUST_HUMAN, 102 -> TRUST_HUMAN, 103 -> TRUST_KERNEL),
    creation_trust' = Map(100 -> TRUST_INTERNAL_DERIVED, 101 -> TRUST_INTERNAL_DERIVED, 102 -> TRUST_INTERNAL_DERIVED, 103 -> TRUST_KERNEL),
    head_oid' = 1,
    merge_count' = 0,
    adopt_ref_delta' = Map(100 -> 0, 101 -> 0, 102 -> 0, 103 -> 0),
    open_attn' = Set(),
    inbox_open' = Set()
  }

  // 物理派发：Queued -> Executing，占用 1 个执行槽位
  action start_attempt(aid: int): bool = {
    val a = attempts.get(aid)
    val w = a.work_id
    all {
      allocated.contains(aid),
      a.state == A_QUEUED,
      work_state.get(w) == W_RUNNABLE or work_state.get(w) == W_RUNNING,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      a.spec_rev == work_accepted_rev.get(w),
      held_slots < MAX_SLOTS,
      work_state' = work_state.set(w, W_RUNNING),
      attempts' = attempts.set(aid, {
        ...a, state: A_EXECUTING, holds_slot: true, dispatch_count: a.dispatch_count + 1
      }),
      winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 尝试在自己的工作区里写入代码（候选树偏离基线树）
  action write_code(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      attempts' = attempts.set(aid, { ...a, cand_tree: a.base_tree + aid }),
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 验证合并：原子选举唯一赢家并撤销同工单其余候选（只有根尝试可以胜出）
  action integrate_winner(aid: int): bool = {
    val a = attempts.get(aid)
    val w = a.work_id
    val new_atts = ATTEMPTS.mapBy(i => {
      val cur = attempts.get(i)
      if (i == aid) { ...cur, state: A_INTEGRATED, holds_slot: false }
      else if (allocated.contains(i) and cur.work_id == w and not(is_terminal(cur.state)))
        { ...cur, state: A_CANCELLED, holds_slot: false }
      else cur
    })
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      a.parent_id == 0,
      winner.get(w) == 0,
      winner' = winner.set(w, aid),
      work_state' = work_state.set(w, W_SUCCEEDED),
      completion_kind' = completion_kind.set(w, CK_VERIFIED),
      attempts' = new_atts,
      head_oid' = head_oid + 1,
      merge_count' = merge_count + 1,
      adopt_ref_delta' = adopt_ref_delta,
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      inbox_reasons' = inbox_reasons, allocated' = allocated,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust
    }
  }

  // E4 / F09: 非代码采纳。候选树必须等于基线树；不推进引用、不写合并日志
  action adopt_non_code(aid: int): bool = {
    val a = attempts.get(aid)
    val w = a.work_id
    val new_head = head_oid
    val new_merge_count = merge_count
    val new_atts = ATTEMPTS.mapBy(i => {
      val cur = attempts.get(i)
      if (i == aid) { ...cur, state: A_INTEGRATED, holds_slot: false }
      else if (allocated.contains(i) and cur.work_id == w and not(is_terminal(cur.state)))
        { ...cur, state: A_CANCELLED, holds_slot: false }
      else cur
    })
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      a.parent_id == 0,
      winner.get(w) == 0,
      a.cand_tree == a.base_tree,
      winner' = winner.set(w, aid),
      work_state' = work_state.set(w, W_SUCCEEDED),
      completion_kind' = completion_kind.set(w, CK_NONCODE),
      attempts' = new_atts,
      head_oid' = new_head,
      merge_count' = new_merge_count,
      adopt_ref_delta' = adopt_ref_delta.set(w, (new_head - head_oid) + (new_merge_count - merge_count)),
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      inbox_reasons' = inbox_reasons, allocated' = allocated,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust
    }
  }

  action unlock_work_item(w: int): bool = all {
    work_state.get(w) == W_BLOCKED,
    deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
    work_state' = work_state.set(w, W_RUNNABLE),
    winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // 工单失败：名下全部未结束的尝试失败并释放槽位；未认领的延迟启动一并取消
  action fail_work_item(w: int): bool = {
    val new_atts = ATTEMPTS.mapBy(i => {
      val cur = attempts.get(i)
      if (allocated.contains(i) and cur.work_id == w and not(is_terminal(cur.state)))
        { ...cur, state: A_FAILED, holds_slot: false }
      else cur
    })
    all {
      work_state.get(w) == W_RUNNABLE or work_state.get(w) == W_RUNNING,
      work_state' = work_state.set(w, W_FAILED),
      attempts' = new_atts,
      inbox_reasons' = inbox_reasons.union(Set((w, "AttemptFailed"))),
      deferred_phase' =
        if (deferred_phase.get(w) == D_PENDING) deferred_phase.set(w, D_CANCELLED) else deferred_phase,
      deferred_claims' = deferred_claims,
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      winner' = winner, allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_trust, keep_refs
    }
  }

  action propagate_dep_failure(w: int): bool = all {
    work_state.get(w) == W_BLOCKED,
    deps.get(w).exists(d => work_state.get(d) == W_FAILED or work_state.get(d) == W_CANCELLED),
    work_state' = work_state.set(w, W_WAITING_HUMAN),
    inbox_reasons' = inbox_reasons.union(Set((w, "DependencyUnsatisfiable"))),
    deferred_phase' =
      if (deferred_phase.get(w) == D_PENDING) deferred_phase.set(w, D_CANCELLED) else deferred_phase,
    deferred_claims' = deferred_claims,
    winner' = winner, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_trust, keep_refs, keep_attn
  }

  // 条件发布 Artifact（expected_parent 必须等于当前 latest_version；禁止覆盖已存在版本）
  action publish_artifact(author_id: int, art_id: int, expected_parent: int, chash: int, src_trust: int): bool = {
    val cur_v = latest_version.get(art_id)
    val next_v = expected_parent + 1
    val key = (art_id, next_v)
    all {
      allocated.contains(author_id),
      expected_parent == cur_v,
      not(artifacts.keys().contains(key)),
      artifacts' = artifacts.put(key, { version: next_v, content_hash: chash, trust: src_trust, tombstoned: false, producer: author_id }),
      published_initial_hash' = published_initial_hash.put(key, chash),
      latest_version' = latest_version.set(art_id, next_v),
      tombstone_audit' = tombstone_audit, cycle_rejected' = cycle_rejected,
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 带审计记录的墓碑删除
  action tombstone_artifact(art_id: int, ver: int): bool = {
    val key = (art_id, ver)
    all {
      artifacts.keys().contains(key),
      not(artifacts.get(key).tombstoned),
      artifacts' = artifacts.set(key, { ...artifacts.get(key), tombstoned: true }),
      tombstone_audit' = tombstone_audit.union(Set(key)),
      published_initial_hash' = published_initial_hash, latest_version' = latest_version,
      cycle_rejected' = cycle_rejected,
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 派生计数原子扣减（不可突破 INITIAL_SPAWN_BUDGET）
  action consume_spawn_budget: bool = all {
    spawn_used < INITIAL_SPAWN_BUDGET,
    spawn_used' = spawn_used + 1,
    active_spawns' = active_spawns + 1,
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // 外部不可信 Artifact 污染下游 Attempt 信任级别（取最小值；ExecutionTrust 只降不升）
  action consume_untrusted_artifact(aid: int, art_id: int, ver: int): bool = {
    val a = attempts.get(aid)
    val key = (art_id, ver)
    all {
      allocated.contains(aid),
      artifacts.keys().contains(key),
      not(artifacts.get(key).tombstoned),
      a.state == A_EXECUTING,
      attempts' = attempts.set(aid, { ...a, trust: min_trust(a.trust, artifacts.get(key).trust) }),
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  action attempt_auto_allow(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      a.trust > TRUST_UNTRUSTED_EXTERNAL,
      attempts' = attempts.set(aid, { ...a, auto_allow_on_untrusted: a.auto_allow_on_untrusted or a.trust == TRUST_UNTRUSTED_EXTERNAL }),
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  action reject_cycle_edge: bool = all {
    not(cycle_rejected),
    // 试图加 100 -> 102（已存在 100->101->102 可达链）被拒绝
    cycle_rejected' = true,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version,
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // E2 / F05 / F06: 根尝试原子派生子尝试并让出执行槽位；子尝试与父尝试属于同一工单
  action spawn_worker(pid: int, cid: int): bool = {
    val p = attempts.get(pid)
    all {
      allocated.contains(pid),
      WORKER_POOL.contains(cid),
      not(allocated.contains(cid)),
      p.state == A_EXECUTING,
      p.parent_id == 0,
      p.depth + 1 <= D_MAX,
      spawn_used < INITIAL_SPAWN_BUDGET,
      attempts' = attempts
        .set(pid, { ...p, state: A_WAITING_CHILDREN, holds_slot: false })
        .set(cid, {
          ...free_attempt(cid),
          work_id: p.work_id, parent_id: pid, depth: p.depth + 1, spec_rev: p.spec_rev,
          state: A_QUEUED, trust: p.trust, base_tree: p.base_tree, cand_tree: p.base_tree
        }),
      allocated' = allocated.union(Set(cid)),
      spawn_used' = spawn_used + 1,
      active_spawns' = active_spawns + 1,
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      completion_kind' = completion_kind,
      keep_dag, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // E2 / F06: 子尝试返回。必须存在未墓碑化的真实 Artifact 证据，进入 Returned、释放槽位、关闭名下注意力项
  action child_return(cid: int): bool = {
    val c = attempts.get(cid)
    val new_atts = attempts.set(cid, {
      ...c, state: A_RETURNED, holds_slot: false, has_return_evidence: true
    })
    all {
      allocated.contains(cid),
      c.parent_id != 0,
      c.state == A_EXECUTING,
      artifacts.keys().exists(k => artifacts.get(k).producer == cid and not(artifacts.get(k).tombstoned)),
      attempts' = new_atts,
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      spawn_used' = spawn_used,
      active_spawns' = active_spawns - 1,
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // E2 / F04: 父尝试唤醒。守卫：全部子尝试已结束、工单仍在运行、尚无赢家、
  // 依赖与规格版本仍然满足、存在空闲槽位与剩余派生预算。效果：恰好占用 1 个槽位；ExecutionTrust 取父子最小值
  action resume_from_children(pid: int): bool = {
    val p = attempts.get(pid)
    val w = p.work_id
    val kids = ATTEMPTS.filter(i => allocated.contains(i) and attempts.get(i).parent_id == pid)
    all {
      allocated.contains(pid),
      p.state == A_WAITING_CHILDREN,
      kids.size() > 0,
      kids.forall(i => is_terminal(attempts.get(i).state)),
      work_state.get(w) == W_RUNNING,
      winner.get(w) == 0,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      p.spec_rev == work_accepted_rev.get(w),
      held_slots < MAX_SLOTS,
      spawn_used < INITIAL_SPAWN_BUDGET,
      attempts' = attempts.set(pid, {
        ...p, state: A_EXECUTING, holds_slot: true,
        trust: kids.fold(p.trust, (acc, i) => min_trust(acc, attempts.get(i).trust))
      }),
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // E1 / F01: 创建工单与记录延迟启动意图在同一步完成。
  // creation_trust = 声明信任与全部上游 creation_trust 的最小值
  action record_deferred_launch(w: int, declared: int, depset: Set[int]): bool = all {
    w == DEFERRED_WORK,
    work_state.get(w) == W_ABSENT,
    depset.forall(d => WORKS.contains(d) and d != w and work_state.get(d) != W_ABSENT),
    work_state' = work_state.set(w, W_BLOCKED),
    deps' = deps.set(w, depset),
    work_accepted_rev' = work_accepted_rev,
    declared_trust' = declared_trust.set(w, declared),
    creation_trust' = creation_trust.set(w,
      depset.fold(declared, (acc, d) => min_trust(acc, creation_trust.get(d)))),
    deferred_phase' = deferred_phase.set(w, D_PENDING),
    deferred_claims' = deferred_claims,
    winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_spawn, keep_ledger, keep_refs, keep_attn
  }

  // E1 / F02: 逻辑认领。前置条件是 Pending、依赖全部 Succeeded 且剩余派生预算充足；
  // 认领时扣减预算并分配 1 个新的根尝试，它的 ExecutionTrust 从工单 creation_trust 出发
  action claim_deferred_launch(w: int, aid: int): bool = all {
    deferred_phase.get(w) == D_PENDING,
    work_state.get(w) == W_BLOCKED or work_state.get(w) == W_RUNNABLE,
    deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
    DEFERRED_POOL.contains(aid),
    not(allocated.contains(aid)),
    spawn_used < INITIAL_SPAWN_BUDGET,
    spawn_used' = spawn_used + 1,
    active_spawns' = active_spawns,
    deferred_phase' = deferred_phase.set(w, D_LAUNCHED),
    deferred_claims' = deferred_claims.set(w, deferred_claims.get(w) + 1),
    work_state' = work_state.set(w, W_RUNNABLE),
    allocated' = allocated.union(Set(aid)),
    attempts' = attempts.set(aid, {
      ...free_attempt(aid),
      work_id: w, spec_rev: work_accepted_rev.get(w), state: A_QUEUED, trust: creation_trust.get(w)
    }),
    winner' = winner, inbox_reasons' = inbox_reasons, completion_kind' = completion_kind,
    keep_dag, keep_ledger, keep_trust, keep_refs, keep_attn
  }

  // 人类取消尚未认领的延迟启动：工单一并取消
  action cancel_deferred_launch(w: int): bool = all {
    deferred_phase.get(w) == D_PENDING,
    work_state.get(w) == W_BLOCKED or work_state.get(w) == W_RUNNABLE,
    deferred_phase' = deferred_phase.set(w, D_CANCELLED),
    deferred_claims' = deferred_claims,
    work_state' = work_state.set(w, W_CANCELLED),
    winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_trust, keep_refs, keep_attn
  }

  // E5: 未结束的尝试提出注意力项；内核索引与收件箱投影消费同一条事件
  action raise_attention(aid: int, key: str): bool = all {
    allocated.contains(aid),
    not(is_terminal(attempts.get(aid).state)),
    open_attn' = open_attn.union(Set((aid, key))),
    inbox_open' = inbox_open.union(Set((aid, key))),
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
  }

  // E5: AttentionResolved（幂等：重复关闭不改变状态）
  action resolve_attention(aid: int, key: str): bool = all {
    allocated.contains(aid),
    open_attn' = open_attn.exclude(Set((aid, key))),
    inbox_open' = inbox_open.exclude(Set((aid, key))),
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
  }

  action step = any {
    nondet aid = oneOf(ATTEMPTS)
    start_attempt(aid),
    nondet aid = oneOf(ATTEMPTS)
    write_code(aid),
    nondet aid = oneOf(ATTEMPTS)
    integrate_winner(aid),
    nondet aid = oneOf(ATTEMPTS)
    adopt_non_code(aid),
    nondet w = oneOf(WORKS)
    unlock_work_item(w),
    nondet w = oneOf(WORKS)
    fail_work_item(w),
    nondet w = oneOf(WORKS)
    propagate_dep_failure(w),
    nondet author = oneOf(ATTEMPTS)
    nondet ep = oneOf(Set(0, 1))
    nondet ch = oneOf(Set(11, 22))
    nondet tr = oneOf(Set(TRUST_UNTRUSTED_EXTERNAL, TRUST_INTERNAL_DERIVED))
    publish_artifact(author, 1, ep, ch, tr),
    nondet v = oneOf(Set(1, 2))
    tombstone_artifact(1, v),
    consume_spawn_budget,
    nondet aid = oneOf(ATTEMPTS)
    consume_untrusted_artifact(aid, 1, 1),
    nondet aid = oneOf(ATTEMPTS)
    attempt_auto_allow(aid),
    reject_cycle_edge,
    nondet pid = oneOf(ATTEMPTS)
    nondet cid = oneOf(WORKER_POOL)
    spawn_worker(pid, cid),
    nondet cid = oneOf(ATTEMPTS)
    child_return(cid),
    nondet pid = oneOf(ATTEMPTS)
    resume_from_children(pid),
    nondet declared = oneOf(Set(TRUST_UNTRUSTED_EXTERNAL, TRUST_HUMAN))
    nondet depset = oneOf(Set(Set(100), Set(100, 102)))
    record_deferred_launch(DEFERRED_WORK, declared, depset),
    nondet aid = oneOf(DEFERRED_POOL)
    claim_deferred_launch(DEFERRED_WORK, aid),
    cancel_deferred_launch(DEFERRED_WORK),
    nondet aid = oneOf(ATTEMPTS)
    nondet key = oneOf(Set("NeedsApproval", "NeedsInput"))
    raise_attention(aid, key),
    nondet aid = oneOf(ATTEMPTS)
    nondet key = oneOf(Set("NeedsApproval", "NeedsInput"))
    resolve_attention(aid, key)
  }

  // ===== G5 正向覆盖见证测试 =====
  run test_best_of_n_single_winner = {
    init
      .then(start_attempt(1))
      .then(integrate_winner(1))
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .then(start_attempt(3))
      .then(integrate_winner(2))
      .expect(and {
        attempts.get(2).state == A_INTEGRATED,
        attempts.get(3).state == A_CANCELLED,
        winner.get(101) == 2,
        completion_kind.get(101) == CK_VERIFIED,
        head_oid == 3,
        inv_all
      })
  }

  run test_dep_failure_propagates_to_inbox = {
    init
      .then(fail_work_item(100))
      .then(propagate_dep_failure(101))
      .expect(and {
        work_state.get(101) == W_WAITING_HUMAN,
        inbox_reasons.contains((101, "DependencyUnsatisfiable")),
        inv_all
      })
  }

  run test_artifact_cas_and_tombstone = {
    init
      .then(publish_artifact(1, 1, 0, 11, TRUST_UNTRUSTED_EXTERNAL))
      .then(tombstone_artifact(1, 1))
      .expect(and {
        artifacts.get((1, 1)).tombstoned,
        tombstone_audit.contains((1, 1)),
        inv_all
      })
  }

  run test_spawn_budget_exhaustion = {
    init
      .then(consume_spawn_budget)
      .then(consume_spawn_budget)
      .then(consume_spawn_budget)
      .expect(and {
        spawn_used == INITIAL_SPAWN_BUDGET,
        inv_all
      })
  }

  // ===== v2.1 正向可达性见证 =====

  // 见证 3: 子尝试返回与父唤醒可达；Worker 不胜出，父尝试随后经验证合并胜出
  run test_worker_return_and_parent_resume = {
    init
      .then(start_attempt(1))
      .then(spawn_worker(1, 5))
      .expect(and {
        attempts.get(1).state == A_WAITING_CHILDREN,
        not(attempts.get(1).holds_slot),
        attempts.get(5).work_id == 100,
        attempts.get(5).parent_id == 1,
        inv_all
      })
      .then(start_attempt(5))
      .then(raise_attention(5, "NeedsInput"))
      .expect(and { open_attn.contains((5, "NeedsInput")), inv_all })
      .then(publish_artifact(5, 1, 0, 42, TRUST_INTERNAL_DERIVED))
      .then(child_return(5))
      .expect(and {
        attempts.get(5).state == A_RETURNED,
        attempts.get(5).has_return_evidence,
        open_attn.size() == 0,
        inv_all
      })
      .then(resume_from_children(1))
      .expect(and {
        attempts.get(1).state == A_EXECUTING,
        attempts.get(1).holds_slot,
        held_slots == 1,
        inv_all
      })
      .then(integrate_winner(1))
      .expect(and {
        winner.get(100) == 1,
        attempts.get(5).state == A_RETURNED,
        completion_kind.get(100) == CK_VERIFIED,
        inv_all
      })
  }

  // 见证 2: 非代码采纳赢家可达；引用与合并日志不变；被采纳的依赖解除下游阻塞
  run test_noncode_adoption_unblocks_downstream = {
    init
      .then(start_attempt(1))
      .then(adopt_non_code(1))
      .expect(and {
        work_state.get(100) == W_SUCCEEDED,
        completion_kind.get(100) == CK_NONCODE,
        winner.get(100) == 1,
        head_oid == 1,
        merge_count == 0,
        inv_all
      })
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .expect(and {
        attempts.get(2).state == A_EXECUTING,
        inv_all
      })
  }

  // 见证 4（无崩溃部分）与见证 5: 延迟启动 record -> claim -> dispatch；
  // 工单 creation_trust 严格低于 declared_trust
  run test_deferred_launch_claim_once = {
    init
      .then(record_deferred_launch(103, TRUST_HUMAN, Set(100)))
      .expect(and {
        deferred_phase.get(103) == D_PENDING,
        declared_trust.get(103) == TRUST_HUMAN,
        creation_trust.get(103) == TRUST_INTERNAL_DERIVED,
        inv_all
      })
      .then(start_attempt(1))
      .then(integrate_winner(1))
      .then(claim_deferred_launch(103, 6))
      .expect(and {
        deferred_phase.get(103) == D_LAUNCHED,
        deferred_claims.get(103) == 1,
        allocated.contains(6),
        attempts.get(6).state == A_QUEUED,
        attempts.get(6).trust == TRUST_INTERNAL_DERIVED,
        inv_all
      })
      .then(start_attempt(6))
      .expect(and {
        attempts.get(6).state == A_EXECUTING,
        attempts.get(6).dispatch_count == 1,
        inv_all
      })
  }

  // 延迟启动取消路径
  run test_deferred_launch_cancelled = {
    init
      .then(record_deferred_launch(103, TRUST_HUMAN, Set(100)))
      .then(cancel_deferred_launch(103))
      .expect(and {
        deferred_phase.get(103) == D_CANCELLED,
        work_state.get(103) == W_CANCELLED,
        deferred_claims.get(103) == 0,
        inv_all
      })
  }

  // 终态注意力闭环: 兄弟尝试被取消时，它名下的注意力项一并关闭
  run test_sibling_cancel_closes_attention = {
    init
      .then(start_attempt(1))
      .then(integrate_winner(1))
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .then(start_attempt(3))
      .then(raise_attention(3, "NeedsApproval"))
      .expect(and { open_attn.contains((3, "NeedsApproval")), inbox_open.contains((3, "NeedsApproval")), inv_all })
      .then(integrate_winner(2))
      .expect(and {
        attempts.get(3).state == A_CANCELLED,
        open_attn.size() == 0,
        inbox_open.size() == 0,
        inv_all
      })
  }

  // 写过代码的尝试不能走非代码采纳，只能走验证合并
  run test_code_writer_merges_not_adopts = {
    init
      .then(start_attempt(1))
      .then(write_code(1))
      .expect(attempts.get(1).cand_tree != attempts.get(1).base_tree)
      .then(integrate_winner(1))
      .expect(and {
        completion_kind.get(100) == CK_VERIFIED,
        merge_count == 1,
        inv_all
      })
  }
}
