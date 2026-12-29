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
// v2.2 增量（覆盖 T1.5, T5.2, T6.3；§4.1.2、§8.3.1）:
//   B04  turn_outcome：AskHuman / Continue / Yield；Complete 由 integrate_winner 与 policy_complete_noncode 承担
//   B02  spawn_workers(k)：整批原子派生
//   B24  policy_complete_noncode：Policy 主体的非代码自主完结
//   B39  interrupt / resume_interrupted / abandon_interrupted、归属判定 Owns、派发来源 dispatch_origin
//   幽灵字段（ctl.resumes、ctl.policy_done、ctl.interrupts、ctl.spawn_batches）记录每一步的前态事实，
//   它们的计算不依赖动作的守卫。删除任何一个守卫，对应的不变量都会被违反。
// 抽象: 回合预算只保留 turns 分量，全部工单共用 1 份（其余分量、预留与结算见 M2）。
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
  pure val A_WAITING_HUMAN = "WaitingHuman"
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
  pure val ATTEMPTS = Set(1, 2, 3, 4, 5, 6, 7, 8)
  pure val WORKER_POOL = Set(5, 7, 8)        // 可分配给子尝试的编号
  pure val DEFERRED_POOL = Set(6)      // 可分配给延迟启动的编号
  pure val DEFERRED_WORK = 103
  pure val D_MAX = 2
  pure val INITIAL_SPAWN_BUDGET = 3
  pure val MAX_SLOTS = 2
  pure val BASE_TREE = 500

  // ===== v2.2 常量 =====
  pure val INITIAL_TURNS = 10
  pure val REPLENISH_TURNS = 2
  pure val MAX_RESUMES = 3
  pure val MAX_CLOCK = 12
  pure val REASONS = Set("RateLimited", "TransportError", "ProcessCrashed")
  // 注意力项的键
  pure val K_INTERRUPTED = "Interrupted"
  pure val K_ASK = "AskHuman"
  pure val K_BUDGET = "BudgetExhausted"
  pure val APPROVAL_KEY = "NeedsApproval"

  // 每个尝试所属的 Bot（会话绑定，不取自模型参数）。尝试 1 属于 Bot 1，其余属于 Bot 2 与 Bot 3
  pure def bot_of(aid: int): int = if (aid == 1) 1 else if (aid == 4) 3 else 2

  // B05: 派发来源，创建后不可修改。owner_bot = 0 表示没有派发归属者
  type Origin = { plan: int, owner_bot: int, owner_work: int }
  pure def dispatch_origin(w: int): Origin =
    if (w == 101 or w == 103) { plan: 1, owner_bot: 1, owner_work: 100 }
    else { plan: 0, owner_bot: 0, owner_work: 0 }

  // 退避曲线（抽象时间单位）：2^n，上限 4
  pure def backoff(n: int): int = if (n == 0) 1 else if (n == 1) 2 else 4
  pure def max_int(a: int, b: int): int = if (a >= b) a else b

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

  // ===== v2.2 状态 =====
  type Ext = {
    deleg_gen: int,            // 父尝试的当前委派代际
    born_gen: int,             // 子尝试创建时父尝试的委派代际
    epoch: int,
    intr_id: int,              // 当前或最近一次中断的编号（0 = 从未中断）
    resume_count: int,
    not_before: int,
    reason: str,               // observed.normalized_reason；守卫不读取它（T5.2 d）
    effect: str,               // "None" | "Dispatching" | "Unknown"
    dirty: bool,               // 工作区有未追踪或未提交内容
    writer_unconfirmed: bool,  // 存在未确认停止的物理写者
    retained: bool,            // 工作区 Retained 并且现场快照已写入
    mate_deadline: int         // > 0: 正在等待 1 次未完结的 ask_teammate 调用
  }

  type ResumeRec = {
    target: int, iid: int, auth: str, principal: str,
    authorized: bool, unresolved: bool, workspace_ok: bool,
    at: int, not_before: int, count: int,
    approvals_kept: bool, others_same: bool, trust_ok: bool, turn_charged: bool
  }

  type PolicyDone = {
    aid: int, parent: int, cands: Set[int], prior_winner: int, trust: int, enabled: bool,
    effect: str, open_items: int, dirty: bool, writer_unconfirmed: bool, zero_diff: bool, ref_delta: int
  }

  type Ctl = {
    clock: int, next_iid: int,
    turns_left: int, turns_run: int, replenish_cmds: Set[int],
    auto_continue: bool, auto_complete: bool,
    msgs: Set[int],                    // 收到过经认证人类消息、因而有 1 个消息回合的 Bot
    resumes: Set[ResumeRec],
    rejected: Set[(int, int)],         // ResumeRejected: (调用者, 目标)
    policy_done: Set[PolicyDone],
    interrupts: Set[(int, bool)],      // (中断编号, 其他尝试的状态是否都不变)
    spawn_batches: Set[(int, int, int)] // (批次, 请求的 k, 实际创建的子尝试数)
  }

  var ext: int -> Ext
  var ctl: Ctl

  pure val EXT0: Ext = {
    deleg_gen: 0, born_gen: 0, epoch: 1, intr_id: 0, resume_count: 0, not_before: 0, reason: "None",
    effect: "None", dirty: false, writer_unconfirmed: false, retained: false, mate_deadline: 0
  }

  pure def charge_turn(c: Ctl): Ctl = { ...c, turns_left: c.turns_left - 1, turns_run: c.turns_run + 1 }

  // T5.2(c) 里只依赖中断事实的那部分守卫。参数是整条 Ext，不变量据此核对它不依赖 reason
  pure def resume_admissible(e: Ext, now: int, auth: str): bool = and {
    e.intr_id > 0,
    e.effect == "None",
    e.retained,
    not(e.writer_unconfirmed),
    auth == "Human" or (now >= e.not_before and e.resume_count < MAX_RESUMES)
  }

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

  def is_interrupted(i: int): bool =
    attempts.get(i).state == A_WAITING_HUMAN and ext.get(i).intr_id > 0
      and open_attn.contains((i, K_INTERRUPTED))

  def children_of(p: int): Set[int] =
    ATTEMPTS.filter(i => and {
      allocated.contains(i), attempts.get(i).parent_id == p, ext.get(i).born_gen == ext.get(p).deleg_gen
    })

  // 工单的候选: 没有失败也没有被取消的根尝试
  def candidates(w: int): Set[int] =
    ATTEMPTS.filter(i => and {
      allocated.contains(i), attempts.get(i).work_id == w, attempts.get(i).parent_id == 0,
      attempts.get(i).state != A_FAILED, attempts.get(i).state != A_CANCELLED
    })

  def open_items(aid: int): Set[(int, str)] = open_attn.filter(p => p._1 == aid)

  def plan_open(plan: int): bool =
    WORKS.exists(w => and {
      dispatch_origin(w).plan == plan,
      Set(W_BLOCKED, W_RUNNABLE, W_RUNNING, W_WAITING_HUMAN).contains(work_state.get(w))
    })

  // 归属围栏（域 8 中断契约第 4 条）。caller 的 2 种编码:
  //   1..8    以该尝试的会话身份调用
  //   100 + b Bot b 的、由经认证人类消息触发的回合
  // 判定只读取 DAG 事实和会话绑定，没有按 Bot 角色区分的分支
  def owns(caller: int, t: int): bool = {
    val d = dispatch_origin(attempts.get(t).work_id)
    val parent_path = ATTEMPTS.exists(o => and {
      o == caller,
      attempts.get(t).parent_id == o,
      attempts.get(o).state == A_EXECUTING,
      ext.get(o).deleg_gen == ext.get(t).born_gen
    })
    val origin_ok = and {
      d.owner_bot != 0,
      not(Set(W_SUCCEEDED, W_FAILED, W_CANCELLED).contains(work_state.get(attempts.get(t).work_id))),
      plan_open(d.plan)
    }
    val owner_root = ATTEMPTS.exists(o => and {
      o == caller,
      bot_of(o) == d.owner_bot,
      attempts.get(o).work_id == d.owner_work,
      attempts.get(o).parent_id == 0,
      attempts.get(o).state == A_EXECUTING
    })
    val owner_message = caller == 100 + d.owner_bot and ctl.msgs.contains(d.owner_bot)
    parent_path or (origin_ok and (owner_root or owner_message))
  }

  def authorized_resume(auth: str, caller: int, t: int): bool =
    if (auth == "Human") true
    else if (auth == "Owner") owns(caller, t)
    else caller == t and ctl.auto_continue and attempts.get(t).trust >= TRUST_INTERNAL_DERIVED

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

  // ===== v2.2 不变量 =====
  // T1.5: 每一次 Policy 自主完结都满足全部前置条件
  val inv_t1_policy_complete_guard =
    ctl.policy_done.forall(r => and {
      r.parent == 0,
      r.cands == Set(r.aid),
      r.prior_winner == 0,
      r.trust >= TRUST_INTERNAL_DERIVED,
      r.enabled,
      r.effect == "None",
      r.open_items == 0,
      not(r.dirty),
      not(r.writer_unconfirmed),
      r.zero_diff,
      r.ref_delta == 0,
      winner.get(attempts.get(r.aid).work_id) == r.aid,
      completion_kind.get(attempts.get(r.aid).work_id) == CK_NONCODE
    })

  // T5.2(a) 与 T5: 停在 WaitingHuman 的尝试不占槽位并且收件箱可见；中断的尝试另外保留现场快照
  val inv_t5_interrupted_visible =
    allocated.forall(i => (attempts.get(i).state == A_WAITING_HUMAN) implies (and {
      not(attempts.get(i).holds_slot),
      Set(K_INTERRUPTED, K_ASK, K_BUDGET).exists(k => inbox_open.contains((i, k))),
      inbox_open.contains((i, K_INTERRUPTED)) implies ext.get(i).retained
    }))

  // T5.2(b): 中断不改变其他任何尝试
  val inv_t5_interrupt_frame = ctl.interrupts.forall(p => p._2)

  // T5.2(c) 与 T4.7(f): 续接围栏
  val inv_t5_resume_fence =
    ctl.resumes.forall(r => and {
      r.authorized,
      not(r.unresolved),
      r.workspace_ok,
      r.approvals_kept,
      r.others_same,
      r.trust_ok,
      r.turn_charged,
      (r.principal == "Human") iff (r.auth == "Human")
    })

  // T5.2(d): 续接守卫与 normalized_reason 无关（对每个原因取值逐一比较守卫结果）
  val inv_t5_resume_reason_independent =
    allocated.forall(i => REASONS.forall(q => Set("Human", "Owner", "Self").forall(a =>
      resume_admissible({ ...ext.get(i), reason: q }, ctl.clock, a) == resume_admissible(ext.get(i), ctl.clock, a))))

  // T5: Yield 绑定真实的等待对象（同代际的子尝试，或未完结并且带期限的队友调用）
  val inv_t5_yield_has_object =
    allocated.forall(i => (attempts.get(i).state == A_WAITING_CHILDREN) implies
      (children_of(i).size() > 0 or ext.get(i).mate_deadline > 0))

  // T6.3(b)(f): 每个准入的回合恰好扣减 1 次；只有不同的人类命令能补充
  val inv_t6_turns_charged = and {
    ctl.turns_left >= 0,
    ctl.turns_left + ctl.turns_run == INITIAL_TURNS + REPLENISH_TURNS * ctl.replenish_cmds.size()
  }

  // T6.3(g): 非人类续接受退避与次数约束
  val inv_t6_resume_backoff =
    ctl.resumes.forall(r => (r.auth != "Human") implies (r.at >= r.not_before and r.count < MAX_RESUMES))

  // T3 / T6.2: 整批派生要么全部创建，要么不生效
  val inv_t3_spawn_workers_atomic = ctl.spawn_batches.forall(b => b._2 == b._3)

  val inv_v22 = all {
    inv_t1_policy_complete_guard,
    inv_t5_interrupted_visible,
    inv_t5_interrupt_frame,
    inv_t5_resume_fence,
    inv_t5_resume_reason_independent,
    inv_t5_yield_has_object,
    inv_t6_turns_charged,
    inv_t6_resume_backoff,
    inv_t3_spawn_workers_atomic
  }

  val inv_all = all {
    inv_v22,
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
      6 -> free_attempt(6),
      7 -> free_attempt(7),
      8 -> free_attempt(8)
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
    inbox_open' = Set(),
    ext' = ATTEMPTS.mapBy(i => EXT0),
    ctl' = {
      clock: 0, next_iid: 1, turns_left: INITIAL_TURNS, turns_run: 0, replenish_cmds: Set(),
      auto_continue: false, auto_complete: false, msgs: Set(),
      resumes: Set(), rejected: Set(), policy_done: Set(), interrupts: Set(), spawn_batches: Set()
    }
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
      // v2.2（B11）: 准入 1 个回合之前扣减 1 次 turns
      ctl.turns_left > 0,
      work_state' = work_state.set(w, W_RUNNING),
      attempts' = attempts.set(aid, {
        ...a, state: A_EXECUTING, holds_slot: true, dispatch_count: a.dispatch_count + 1
      }),
      winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, ext' = ext, ctl' = charge_turn(ctl), completion_kind' = completion_kind,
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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      ext' = ext, ctl' = ctl, completion_kind' = completion_kind.set(w, CK_VERIFIED),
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
      // v2.2（B24）: 人类采纳与自主完结共用同一组物理事实检查
      not(ext.get(aid).dirty),
      not(ext.get(aid).writer_unconfirmed),
      ext.get(aid).effect == "None",
      winner' = winner.set(w, aid),
      work_state' = work_state.set(w, W_SUCCEEDED),
      ext' = ext, ctl' = ctl, completion_kind' = completion_kind.set(w, CK_NONCODE),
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
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      winner' = winner, allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
      keep_dag, keep_spawn, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 派生计数原子扣减（不可突破 INITIAL_SPAWN_BUDGET）
  action consume_spawn_budget: bool = all {
    spawn_used < INITIAL_SPAWN_BUDGET,
    spawn_used' = spawn_used + 1,
    active_spawns' = active_spawns + 1,
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // E2 / F05 / F06 / v2.2 B02: 根尝试在 1 个事务内派生 k 个子尝试并让出执行槽位。
  // 任一前置条件不成立时整批不生效；子尝试与父尝试属于同一工单，并绑定新的委派代际
  action spawn_workers(pid: int, cids: Set[int]): bool = {
    val p = attempts.get(pid)
    val k = cids.size()
    val gen = ext.get(pid).deleg_gen + 1
    val new_atts = ATTEMPTS.mapBy(i =>
      if (i == pid) { ...p, state: A_WAITING_CHILDREN, holds_slot: false }
      else if (cids.contains(i)) {
        ...free_attempt(i),
        work_id: p.work_id, parent_id: pid, depth: p.depth + 1, spec_rev: p.spec_rev,
        state: A_QUEUED, trust: p.trust, base_tree: p.base_tree, cand_tree: p.base_tree
      }
      else attempts.get(i))
    all {
      allocated.contains(pid),
      k >= 1,
      cids.subseteq(WORKER_POOL),
      cids.forall(c => not(allocated.contains(c))),
      p.state == A_EXECUTING,
      p.parent_id == 0,
      p.depth + 1 <= D_MAX,
      spawn_used + k <= INITIAL_SPAWN_BUDGET,
      attempts' = new_atts,
      ext' = ATTEMPTS.mapBy(i =>
        if (i == pid) { ...ext.get(i), deleg_gen: gen, epoch: ext.get(i).epoch + 1 }
        else if (cids.contains(i)) { ...EXT0, born_gen: gen }
        else ext.get(i)),
      allocated' = allocated.union(cids),
      spawn_used' = spawn_used + k,
      active_spawns' = active_spawns + k,
      ctl' = { ...ctl, spawn_batches: ctl.spawn_batches.union(Set((
        ctl.spawn_batches.size() + 1, k,
        ATTEMPTS.filter(i => new_atts.get(i).parent_id == pid and not(allocated.contains(i))).size()))) },
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      completion_kind' = completion_kind,
      keep_dag, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // spawn_worker 等于 k = 1 的 spawn_workers
  action spawn_worker(pid: int, cid: int): bool = spawn_workers(pid, Set(cid))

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
      allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
      keep_dag, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // E2 / F04 / v2.2 B03: 父尝试唤醒。守卫：同一委派代际的每个子尝试是终态或者处于 Interrupted、
  // 没有未确认停止的子写者、工单仍在运行、尚无赢家、依赖与规格版本仍然满足、存在空闲槽位与剩余回合预算。效果：恰好占用 1 个槽位；ExecutionTrust 取父子最小值
  action resume_from_children(pid: int): bool = {
    val p = attempts.get(pid)
    val w = p.work_id
    val kids = children_of(pid)
    all {
      allocated.contains(pid),
      p.state == A_WAITING_CHILDREN,
      ext.get(pid).mate_deadline == 0,
      kids.size() > 0,
      kids.forall(i => is_terminal(attempts.get(i).state) or is_interrupted(i)),
      kids.forall(i => not(ext.get(i).writer_unconfirmed)),
      work_state.get(w) == W_RUNNING,
      winner.get(w) == 0,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      p.spec_rev == work_accepted_rev.get(w),
      held_slots < MAX_SLOTS,
      ctl.turns_left > 0,
      attempts' = attempts.set(pid, {
        ...p, state: A_EXECUTING, holds_slot: true,
        trust: kids.fold(p.trust, (acc, i) => min_trust(acc, attempts.get(i).trust))
      }),
      work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
      allocated' = allocated, ext' = ext, ctl' = charge_turn(ctl), completion_kind' = completion_kind,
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
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
    winner' = winner, inbox_reasons' = inbox_reasons, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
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
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_trust, keep_refs, keep_attn
  }

  // E5: 未结束的尝试提出注意力项；内核索引与收件箱投影消费同一条事件
  action raise_attention(aid: int, key: str): bool = all {
    allocated.contains(aid),
    not(is_terminal(attempts.get(aid).state)),
    open_attn' = open_attn.union(Set((aid, key))),
    inbox_open' = inbox_open.union(Set((aid, key))),
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
  }

  // E5: AttentionResolved（幂等：重复关闭不改变状态）
  action resolve_attention(aid: int, key: str): bool = all {
    allocated.contains(aid),
    open_attn' = open_attn.exclude(Set((aid, key))),
    inbox_open' = inbox_open.exclude(Set((aid, key))),
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    allocated' = allocated, ext' = ext, ctl' = ctl, completion_kind' = completion_kind,
    keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
  }

  // ===== v2.2 动作 =====
  action keep_work = all {
    work_state' = work_state, winner' = winner, inbox_reasons' = inbox_reasons,
    allocated' = allocated, completion_kind' = completion_kind
  }

  action tick: bool = all {
    ctl.clock < MAX_CLOCK,
    ctl' = { ...ctl, clock: ctl.clock + 1 },
    attempts' = attempts, ext' = ext,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // 人类经 Arbiter 通道修改 Autonomy 节
  action set_autonomy(cont: bool, complete: bool): bool = all {
    ctl' = { ...ctl, auto_continue: cont, auto_complete: complete },
    attempts' = attempts, ext' = ext,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // 人类向某个 Bot 发送 1 条经认证的消息
  action human_message(bot: int): bool = all {
    ctl' = { ...ctl, msgs: ctl.msgs.union(Set(bot)) },
    attempts' = attempts, ext' = ext,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // T6.3(f): 人类补充回合预算，按 command_id 去重；重复命令是 no-op
  action replenish_turns(cmd: int): bool = all {
    ctl' = if (ctl.replenish_cmds.contains(cmd)) ctl
           else { ...ctl, turns_left: ctl.turns_left + REPLENISH_TURNS, replenish_cmds: ctl.replenish_cmds.union(Set(cmd)) },
    attempts' = attempts, ext' = ext,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // 效果相位与物理事实的变化（完整账本见 M3，租约见 M2）
  action set_effect(aid: int, phase: str): bool = all {
    allocated.contains(aid),
    val cur = ext.get(aid).effect
    or {
      cur == "None" and phase == "Dispatching" and attempts.get(aid).state == A_EXECUTING,
      cur == "Dispatching" and (phase == "Unknown" or phase == "None"),
      cur == "Unknown" and phase == "None"
    },
    ext' = ext.set(aid, { ...ext.get(aid), effect: phase }),
    ctl' = ctl, attempts' = attempts,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  action set_workspace_facts(aid: int, is_dirty: bool, unconfirmed: bool): bool = all {
    allocated.contains(aid),
    ext' = ext.set(aid, { ...ext.get(aid), dirty: is_dirty, writer_unconfirmed: unconfirmed }),
    ctl' = ctl, attempts' = attempts,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // B04: 回合以 AskHuman 结束，或者被内核降级为 AskHuman（key 说明原因）
  action ask_human(aid: int, key: str): bool = {
    val a = attempts.get(aid)
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      attempts' = attempts.set(aid, { ...a, state: A_WAITING_HUMAN, holds_slot: false }),
      open_attn' = open_attn.union(Set((aid, key))),
      inbox_open' = inbox_open.union(Set((aid, key))),
      ext' = ext, ctl' = ctl,
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // B04: Continue。守卫不成立时内核按 AskHuman 处理，不静默停止
  action turn_continue(aid: int): bool = {
    val a = attempts.get(aid)
    val ok = and {
      ctl.auto_continue,
      a.trust >= TRUST_INTERNAL_DERIVED,
      ext.get(aid).effect != "Unknown",
      ctl.turns_left > 0
    }
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      if (ok) all {
        ctl' = charge_turn(ctl),
        attempts' = attempts, ext' = ext,
        keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
      } else ask_human(aid, if (ctl.turns_left == 0) K_BUDGET else K_ASK)
    }
  }

  // 人类回答或处理预算决策之后，尝试恢复执行。只关闭对应的 1 个注意力项，待批授权卡保留
  action human_continue(aid: int, key: str): bool = {
    val a = attempts.get(aid)
    all {
      allocated.contains(aid),
      a.state == A_WAITING_HUMAN,
      not(is_interrupted(aid)),
      Set(K_ASK, K_BUDGET).contains(key),
      open_attn.contains((aid, key)),
      work_state.get(a.work_id) == W_RUNNING,
      winner.get(a.work_id) == 0,
      held_slots < MAX_SLOTS,
      ctl.turns_left > 0,
      attempts' = attempts.set(aid, { ...a, state: A_EXECUTING, holds_slot: true }),
      open_attn' = open_attn.exclude(Set((aid, key))),
      inbox_open' = inbox_open.exclude(Set((aid, key))),
      ctl' = charge_turn(ctl),
      ext' = ext.set(aid, { ...ext.get(aid), mate_deadline: 0 }),
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // B04 / B19: Yield { waiting_on: Teammate }。应答回合扣减 1 次 turns；等待带期限
  action yield_teammate(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      ctl.turns_left > 0,
      attempts' = attempts.set(aid, { ...a, state: A_WAITING_CHILDREN, holds_slot: false }),
      ext' = ext.set(aid, { ...ext.get(aid), mate_deadline: ctl.clock + 2 }),
      ctl' = charge_turn(ctl),
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
    }
  }

  // 队友回答、取消或超时（how）之后唤醒；没有回合预算时升级到收件箱
  action wake_from_teammate(aid: int, how: str, answer_trust: int): bool = {
    val a = attempts.get(aid)
    val t = if (how == "Answered") min_trust(a.trust, answer_trust) else a.trust
    val next_ext = ext.set(aid, { ...ext.get(aid), mate_deadline: 0 })
    all {
      allocated.contains(aid),
      a.state == A_WAITING_CHILDREN,
      ext.get(aid).mate_deadline > 0,
      how == "TimedOut" implies ctl.clock >= ext.get(aid).mate_deadline,
      if (ctl.turns_left > 0) all {
        held_slots < MAX_SLOTS,
        attempts' = attempts.set(aid, { ...a, state: A_EXECUTING, holds_slot: true, trust: t }),
        ctl' = charge_turn(ctl), ext' = next_ext, keep_attn
      } else all {
        attempts' = attempts.set(aid, { ...a, state: A_WAITING_HUMAN, trust: t }),
        open_attn' = open_attn.union(Set((aid, K_BUDGET))),
        inbox_open' = inbox_open.union(Set((aid, K_BUDGET))),
        ctl' = ctl, ext' = next_ext
      },
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // B39: 中断。归还槽位、保留现场快照、发出注意力项；不改变其他尝试。
  // 无法确认旧写者已停时不进入 Interrupted（M2 的隔离流程处理这种情形）
  action interrupt(aid: int, reason: str, retry_after: int): bool = {
    val a = attempts.get(aid)
    val e = ext.get(aid)
    val new_atts = attempts.set(aid, { ...a, state: A_WAITING_HUMAN, holds_slot: false })
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      not(e.writer_unconfirmed),
      attempts' = new_atts,
      ext' = ext.set(aid, {
        ...e, intr_id: ctl.next_iid, reason: reason, retained: true,
        not_before: ctl.clock + max_int(backoff(e.resume_count), retry_after)
      }),
      ctl' = { ...ctl, next_iid: ctl.next_iid + 1,
        interrupts: ctl.interrupts.union(Set((ctl.next_iid,
          ATTEMPTS.forall(x => x == aid or new_atts.get(x) == attempts.get(x))))) },
      open_attn' = open_attn.union(Set((aid, K_INTERRUPTED))),
      inbox_open' = inbox_open.union(Set((aid, K_INTERRUPTED))),
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // B39: 原位续接。3 条放行路径共用同一个入口: Human / Owner / Self。
  // note_trust 是归属者附带文本的信任，按最低值折叠
  action resume_interrupted(aid: int, iid: int, auth: str, caller: int, note_trust: int): bool = {
    val a = attempts.get(aid)
    val e = ext.get(aid)
    val w = a.work_id
    val t = if (auth == "Owner") min_trust(a.trust, note_trust) else a.trust
    val new_atts = attempts.set(aid, { ...a, state: A_EXECUTING, holds_slot: true, trust: t })
    val new_open = open_attn.exclude(Set((aid, K_INTERRUPTED)))
    val new_ctl = charge_turn(ctl)
    all {
      allocated.contains(aid),
      is_interrupted(aid),
      e.intr_id == iid,
      resume_admissible(e, ctl.clock, auth),
      authorized_resume(auth, caller, aid),
      work_state.get(w) == W_RUNNING,
      winner.get(w) == 0,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      a.spec_rev == work_accepted_rev.get(w),
      held_slots < MAX_SLOTS,
      ctl.turns_left > 0,
      attempts' = new_atts,
      ext' = ext.set(aid, { ...e, epoch: e.epoch + 1, resume_count: e.resume_count + 1, retained: false }),
      open_attn' = new_open,
      inbox_open' = inbox_open.exclude(Set((aid, K_INTERRUPTED))),
      ctl' = { ...new_ctl, resumes: ctl.resumes.union(Set({
        target: aid, iid: iid, auth: auth,
        principal: if (auth == "Human") "Human" else "Policy",
        authorized: authorized_resume(auth, caller, aid),
        unresolved: e.effect != "None",
        workspace_ok: e.retained and not(e.writer_unconfirmed),
        at: ctl.clock, not_before: e.not_before, count: e.resume_count,
        approvals_kept: open_attn.filter(p => p._2 == APPROVAL_KEY) == new_open.filter(p => p._2 == APPROVAL_KEY),
        others_same: ATTEMPTS.forall(x => x == aid or new_atts.get(x) == attempts.get(x)),
        trust_ok: new_atts.get(aid).trust <= a.trust,
        turn_charged: new_ctl.turns_left == ctl.turns_left - 1
      })) },
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // 非归属者的续接请求: 受保护状态不变，只写入 ResumeRejected
  action reject_resume(aid: int, caller: int): bool = all {
    allocated.contains(aid),
    is_interrupted(aid),
    not(owns(caller, aid)),
    ctl' = { ...ctl, rejected: ctl.rejected.union(Set((caller, aid))) },
    attempts' = attempts, ext' = ext,
    keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs, keep_attn
  }

  // B39: 放弃中断的尝试。可放行的主体与续接相同；关闭该尝试名下全部注意力项（T9.5）
  action abandon_interrupted(aid: int, auth: str, caller: int): bool = {
    val new_atts = attempts.set(aid, { ...attempts.get(aid), state: A_FAILED })
    all {
      allocated.contains(aid),
      is_interrupted(aid),
      authorized_resume(auth, caller, aid),
      attempts' = new_atts,
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      ext' = ext, ctl' = ctl,
      keep_work, keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust, keep_refs
    }
  }

  // B24 / T1.5: Policy 主体的非代码自主完结。单候选检查与胜出写入在同一步
  action policy_complete_noncode(aid: int): bool = {
    val a = attempts.get(aid)
    val e = ext.get(aid)
    val w = a.work_id
    val new_head = head_oid
    val new_merge_count = merge_count
    val new_atts = attempts.set(aid, { ...a, state: A_INTEGRATED, holds_slot: false })
    all {
      allocated.contains(aid),
      a.state == A_EXECUTING,
      a.parent_id == 0,
      candidates(w) == Set(aid),
      winner.get(w) == 0,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      a.spec_rev == work_accepted_rev.get(w),
      a.cand_tree == a.base_tree,
      not(e.dirty),
      not(e.writer_unconfirmed),
      e.effect == "None",
      a.trust >= TRUST_INTERNAL_DERIVED,
      ctl.auto_complete,
      open_items(aid).size() == 0,
      winner' = winner.set(w, aid),
      work_state' = work_state.set(w, W_SUCCEEDED),
      completion_kind' = completion_kind.set(w, CK_NONCODE),
      attempts' = new_atts,
      head_oid' = new_head,
      merge_count' = new_merge_count,
      adopt_ref_delta' = adopt_ref_delta.set(w, (new_head - head_oid) + (new_merge_count - merge_count)),
      ctl' = { ...ctl, policy_done: ctl.policy_done.union(Set({
        aid: aid, parent: a.parent_id, cands: candidates(w), prior_winner: winner.get(w),
        trust: a.trust, enabled: ctl.auto_complete, effect: e.effect, open_items: open_items(aid).size(),
        dirty: e.dirty, writer_unconfirmed: e.writer_unconfirmed, zero_diff: a.cand_tree == a.base_tree,
        ref_delta: (new_head - head_oid) + (new_merge_count - merge_count)
      })) },
      open_attn' = close_terminal(open_attn, new_atts),
      inbox_open' = close_terminal(inbox_open, new_atts),
      ext' = ext, inbox_reasons' = inbox_reasons, allocated' = allocated,
      keep_dag, keep_spawn, keep_ledger, keep_deferred, keep_trust
    }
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
    resolve_attention(aid, key),
    tick,
    nondet c = oneOf(Set(true, false))
    nondet d = oneOf(Set(true, false))
    set_autonomy(c, d),
    nondet b = oneOf(Set(1, 2))
    human_message(b),
    nondet c = oneOf(Set(1, 2))
    replenish_turns(c),
    nondet aid = oneOf(ATTEMPTS)
    nondet ph = oneOf(Set("None", "Dispatching", "Unknown"))
    set_effect(aid, ph),
    nondet aid = oneOf(ATTEMPTS)
    nondet d = oneOf(Set(true, false))
    nondet u = oneOf(Set(true, false))
    set_workspace_facts(aid, d, u),
    nondet pid = oneOf(ATTEMPTS)
    nondet cids = oneOf(Set(Set(5, 7), Set(7, 8), Set(5, 7, 8)))
    spawn_workers(pid, cids),
    nondet aid = oneOf(ATTEMPTS)
    ask_human(aid, K_ASK),
    nondet aid = oneOf(ATTEMPTS)
    turn_continue(aid),
    nondet aid = oneOf(ATTEMPTS)
    nondet key = oneOf(Set(K_ASK, K_BUDGET))
    human_continue(aid, key),
    nondet aid = oneOf(ATTEMPTS)
    yield_teammate(aid),
    nondet aid = oneOf(ATTEMPTS)
    nondet how = oneOf(Set("Answered", "Cancelled", "TimedOut"))
    nondet tr = oneOf(Set(TRUST_UNTRUSTED_EXTERNAL, TRUST_INTERNAL_DERIVED))
    wake_from_teammate(aid, how, tr),
    nondet aid = oneOf(ATTEMPTS)
    nondet rs = oneOf(REASONS)
    nondet ra = oneOf(Set(0, 3))
    interrupt(aid, rs, ra),
    nondet aid = oneOf(ATTEMPTS)
    nondet iid = oneOf(Set(1, 2, 3, 4))
    nondet au = oneOf(Set("Human", "Owner", "Self"))
    nondet cl = oneOf(ATTEMPTS.union(Set(101, 102)))
    nondet tr = oneOf(Set(TRUST_UNTRUSTED_EXTERNAL, TRUST_HUMAN))
    resume_interrupted(aid, iid, au, cl, tr),
    nondet aid = oneOf(ATTEMPTS)
    nondet cl = oneOf(ATTEMPTS.union(Set(101, 102)))
    reject_resume(aid, cl),
    nondet aid = oneOf(ATTEMPTS)
    nondet au = oneOf(Set("Human", "Owner", "Self"))
    nondet cl = oneOf(ATTEMPTS)
    abandon_interrupted(aid, au, cl),
    nondet aid = oneOf(ATTEMPTS)
    policy_complete_noncode(aid)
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

  // ===== v2.2 正向可达性见证（编号见 docs/ade-spec.md §4.1.2） =====

  // W01: Policy 自主完结可达，HEAD 未变
  run test_w01_policy_complete_noncode = {
    init
      .then(set_autonomy(false, true))
      .then(start_attempt(1))
      .then(policy_complete_noncode(1))
      .expect(and {
        completion_kind.get(100) == CK_NONCODE,
        winner.get(100) == 1,
        ctl.policy_done.size() == 1,
        head_oid == 1,
        merge_count == 0,
        inv_all
      })
  }

  // T1.5 的 4 个反面: 开关关闭、污点、未终结效果、多候选时自主完结都不可执行
  run test_policy_complete_refused_when_disabled = {
    init.then(start_attempt(1)).then(policy_complete_noncode(1)).fail()
  }
  run test_policy_complete_refused_when_tainted = {
    init
      .then(set_autonomy(false, true))
      .then(start_attempt(1))
      .then(publish_artifact(1, 1, 0, 11, TRUST_UNTRUSTED_EXTERNAL))
      .then(consume_untrusted_artifact(1, 1, 1))
      .then(policy_complete_noncode(1))
      .fail()
  }
  run test_policy_complete_refused_with_unknown_effect = {
    init
      .then(set_autonomy(false, true))
      .then(start_attempt(1))
      .then(set_effect(1, "Dispatching"))
      .then(set_effect(1, "Unknown"))
      .then(policy_complete_noncode(1))
      .fail()
  }
  run test_policy_complete_refused_with_two_candidates = {
    init
      .then(set_autonomy(false, true))
      .then(start_attempt(1))
      .then(policy_complete_noncode(1))
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .then(policy_complete_noncode(2))
      .fail()
  }

  // W03: 连续 Continue 直到预算耗尽，停在 WaitingHuman 并且收件箱可见；人类补充后恢复，重复命令不重复充值
  run test_w03_continue_until_budget_exhausted = {
    init
      .then(set_autonomy(true, false))
      .then(start_attempt(1))
      .then((INITIAL_TURNS - 1).reps(_ => turn_continue(1)))
      .expect(and { ctl.turns_left == 0, attempts.get(1).state == A_EXECUTING, inv_all })
      .then(turn_continue(1))
      .expect(and {
        attempts.get(1).state == A_WAITING_HUMAN,
        inbox_open.contains((1, K_BUDGET)),
        inv_all
      })
      .then(replenish_turns(1))
      .then(replenish_turns(1))
      .expect(and { ctl.turns_left == REPLENISH_TURNS, inv_all })
      .then(human_continue(1, K_BUDGET))
      .expect(and { attempts.get(1).state == A_EXECUTING, ctl.turns_left == 1, inv_all })
  }

  // W05: k = 2 的批量派生，子尝试全部 Returned 之后父尝试恢复
  run test_w05_spawn_workers_batch_returns = {
    init
      .then(start_attempt(1))
      .then(spawn_workers(1, Set(5, 7)))
      .expect(and { spawn_used == 2, children_of(1) == Set(5, 7), inv_all })
      .then(start_attempt(5))
      .then(start_attempt(7))
      .then(publish_artifact(5, 1, 0, 42, TRUST_INTERNAL_DERIVED))
      .then(publish_artifact(7, 1, 1, 43, TRUST_INTERNAL_DERIVED))
      .then(child_return(5))
      .then(child_return(7))
      .then(resume_from_children(1))
      .expect(and { attempts.get(1).state == A_EXECUTING, held_slots == 1, inv_all })
  }

  // M27 的反面: 预算不足时整批不生效
  run test_spawn_workers_over_budget_refused = {
    init
      .then(consume_spawn_budget)
      .then(start_attempt(1))
      .then(spawn_workers(1, Set(5, 7, 8)))
      .fail()
  }

  // W15: 回答澄清问题只关闭该项，独立的待批请求保留
  run test_w15_answer_keeps_pending_approval = {
    init
      .then(start_attempt(1))
      .then(raise_attention(1, APPROVAL_KEY))
      .then(ask_human(1, K_ASK))
      .then(human_continue(1, K_ASK))
      .expect(and {
        attempts.get(1).state == A_EXECUTING,
        open_attn == Set((1, APPROVAL_KEY)),
        inv_all
      })
  }

  // W24: 队友回答、取消、超时 3 条路径都释放槽位并且恢复；预算耗尽时升级到收件箱
  run test_w24_teammate_three_paths = {
    init
      .then(start_attempt(1))
      .then(yield_teammate(1))
      .expect(and { held_slots == 0, inv_all })
      .then(wake_from_teammate(1, "Answered", TRUST_UNTRUSTED_EXTERNAL))
      .expect(and {
        attempts.get(1).state == A_EXECUTING,
        attempts.get(1).trust == TRUST_UNTRUSTED_EXTERNAL,
        inv_all
      })
      .then(yield_teammate(1))
      .then(wake_from_teammate(1, "Cancelled", TRUST_HUMAN))
      .expect(and { attempts.get(1).trust == TRUST_UNTRUSTED_EXTERNAL, inv_all })
      .then(yield_teammate(1))
      .then(tick)
      .then(tick)
      .then(wake_from_teammate(1, "TimedOut", TRUST_HUMAN))
      .expect(and { attempts.get(1).state == A_EXECUTING, held_slots == 1, inv_all })
  }
  run test_w24_teammate_escalates_without_budget = {
    init
      .then(set_autonomy(true, false))
      .then(start_attempt(1))
      .then((INITIAL_TURNS - 2).reps(_ => turn_continue(1)))
      .then(yield_teammate(1))
      .expect(ctl.turns_left == 0)
      .then(wake_from_teammate(1, "Answered", TRUST_INTERNAL_DERIVED))
      .expect(and {
        attempts.get(1).state == A_WAITING_HUMAN,
        inbox_open.contains((1, K_BUDGET)),
        inv_all
      })
  }

  // W29: 3 个子尝试中 2 个中断、1 个健康返回；父尝试被唤醒并续接 2 个；3 个全部 Returned
  run test_w29_two_interrupted_one_healthy = {
    init
      .then(start_attempt(1))
      .then(spawn_workers(1, Set(5, 7, 8)))
      .then(start_attempt(5))
      .then(start_attempt(7))
      .then(interrupt(5, "ProcessCrashed", 0))
      .expect(and { attempts.get(7).state == A_EXECUTING, inbox_open.contains((5, K_INTERRUPTED)), inv_all })
      .then(interrupt(7, "RateLimited", 0))
      .then(start_attempt(8))
      .then(publish_artifact(8, 1, 0, 11, TRUST_INTERNAL_DERIVED))
      .then(child_return(8))
      .then(resume_from_children(1))
      .expect(and { attempts.get(1).state == A_EXECUTING, inv_all })
      .then(tick)
      .then(resume_interrupted(5, 1, "Owner", 1, TRUST_HUMAN))
      .expect(and { attempts.get(5).state == A_EXECUTING, attempts.get(7).state == A_WAITING_HUMAN, inv_all })
      .then(publish_artifact(5, 1, 1, 22, TRUST_INTERNAL_DERIVED))
      .then(child_return(5))
      .then(resume_interrupted(7, 2, "Owner", 1, TRUST_HUMAN))
      .then(publish_artifact(7, 1, 2, 33, TRUST_INTERNAL_DERIVED))
      .then(child_return(7))
      .expect(and {
        Set(5, 7, 8).forall(i => attempts.get(i).state == A_RETURNED),
        ctl.resumes.size() == 2,
        open_attn.size() == 0,
        inv_all
      })
  }

  // W30: 人类向归属 Bot 发消息，该 Bot 续接它派发给另一个 Bot 的中断工单
  run test_w30_owner_message_resumes_dispatched_work = {
    init
      .then(start_attempt(1))
      .then(integrate_winner(1))
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .then(interrupt(2, "TransportError", 0))
      .then(tick)
      .then(human_message(1))
      .then(resume_interrupted(2, 1, "Owner", 101, TRUST_HUMAN))
      .expect(and {
        attempts.get(2).state == A_EXECUTING,
        bot_of(2) != 1,
        ctl.resumes.forall(r => r.principal == "Policy"),
        inv_all
      })
  }

  // 归属根尝试（处于 Executing）续接它派发的工单
  run test_owner_root_resumes_dispatched_work = {
    init
      .then(record_deferred_launch(103, TRUST_HUMAN, Set()))
      .then(claim_deferred_launch(103, 6))
      .then(start_attempt(1))
      .then(start_attempt(6))
      .then(interrupt(6, "ProcessCrashed", 0))
      .then(tick)
      .then(resume_interrupted(6, 1, "Owner", 1, TRUST_HUMAN))
      .expect(and { attempts.get(6).state == A_EXECUTING, attempts.get(1).state == A_EXECUTING, inv_all })
  }

  // S04 的反面: 非归属者的续接不可执行，受保护状态不变并留下 ResumeRejected
  run test_nonowner_resume_rejected = {
    init
      .then(start_attempt(1))
      .then(integrate_winner(1))
      .then(unlock_work_item(101))
      .then(start_attempt(2))
      .then(start_attempt(3))
      .then(interrupt(2, "ProcessCrashed", 0))
      .then(tick)
      .then(reject_resume(2, 3))
      .expect(and {
        ctl.rejected.contains((3, 2)),
        attempts.get(2).state == A_WAITING_HUMAN,
        inbox_open.contains((2, K_INTERRUPTED)),
        inv_all
      })
      .then(resume_interrupted(2, 1, "Owner", 3, TRUST_HUMAN))
      .fail()
  }

  // S05 与 S07 的反面: Unknown 效果阻断续接，人类续接也一样；非人类续接不能早于退避到期
  run test_resume_blocked_by_unknown_effect = {
    init
      .then(start_attempt(1))
      .then(set_effect(1, "Dispatching"))
      .then(set_effect(1, "Unknown"))
      .then(interrupt(1, "ProcessCrashed", 0))
      .then(resume_interrupted(1, 1, "Human", 0, TRUST_HUMAN))
      .fail()
  }
  run test_resume_blocked_before_backoff = {
    init
      .then(set_autonomy(true, false))
      .then(start_attempt(1))
      .then(interrupt(1, "RateLimited", 3))
      .then(tick)
      .then(resume_interrupted(1, 1, "Self", 1, TRUST_HUMAN))
      .fail()
  }

  // S06 的反面: 续接保留待批授权卡
  run test_resume_keeps_pending_approval = {
    init
      .then(start_attempt(1))
      .then(raise_attention(1, APPROVAL_KEY))
      .then(interrupt(1, "ProcessCrashed", 0))
      .then(resume_interrupted(1, 1, "Human", 0, TRUST_HUMAN))
      .expect(and { open_attn == Set((1, APPROVAL_KEY)), inv_all })
  }

  // W31: 根尝试中断后，自身 Bot 在退避到期后续接，并申报 AskHuman
  run test_w31_self_resume_then_ask_human = {
    init
      .then(set_autonomy(true, false))
      .then(start_attempt(1))
      .then(interrupt(1, "RateLimited", 0))
      .then(tick)
      .then(resume_interrupted(1, 1, "Self", 1, TRUST_HUMAN))
      .then(ask_human(1, K_ASK))
      .expect(and {
        attempts.get(1).state == A_WAITING_HUMAN,
        inbox_open == Set((1, K_ASK)),
        ctl.resumes.forall(r => r.principal != "Human"),
        inv_all
      })
  }

  // W32: 续接次数达到上限后停在收件箱，人类续接成功
  run test_w32_resume_cap_then_human = {
    init
      .then(set_autonomy(true, false))
      .then(start_attempt(1))
      .then(interrupt(1, "TransportError", 0))
      .then(tick)
      .then(resume_interrupted(1, 1, "Self", 1, TRUST_HUMAN))
      .then(interrupt(1, "TransportError", 0))
      .then(2.reps(_ => tick))
      .then(resume_interrupted(1, 2, "Self", 1, TRUST_HUMAN))
      .then(interrupt(1, "TransportError", 0))
      .then(4.reps(_ => tick))
      .then(resume_interrupted(1, 3, "Self", 1, TRUST_HUMAN))
      .then(interrupt(1, "TransportError", 0))
      .then(4.reps(_ => tick))
      .expect(and {
        ctl.clock >= ext.get(1).not_before,
        not(resume_admissible(ext.get(1), ctl.clock, "Self")),
        inbox_open.contains((1, K_INTERRUPTED)),
        inv_all
      })
      .then(resume_interrupted(1, 4, "Human", 0, TRUST_HUMAN))
      .expect(and { attempts.get(1).state == A_EXECUTING, ctl.resumes.size() == 4, inv_all })
  }

  // 放弃中断的子尝试: 注意力项关闭，父尝试仍可继续
  run test_abandon_interrupted_child = {
    init
      .then(start_attempt(1))
      .then(spawn_worker(1, 5))
      .then(start_attempt(5))
      .then(interrupt(5, "ProcessCrashed", 0))
      .then(resume_from_children(1))
      .then(abandon_interrupted(5, "Owner", 1))
      .expect(and { attempts.get(5).state == A_FAILED, open_attn.size() == 0, inv_all })
  }
}
