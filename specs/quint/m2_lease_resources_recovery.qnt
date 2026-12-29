// M2: 隔离空间租约、人类共编、重负载许可账本、父子释槽、429 冷却上限与崩溃恢复隔离
// 覆盖定理: T2, T5, T6, T8
// v2.2 增量（覆盖 T5.2 的工作区部分、T6.3；§8.3.1）:
//   B11  RootBudget 5 个分量；回合准入时预留 tokens 与 wall，回合结束时按实际用量结算
//   B12  只有人类能补充预算，按 command_id 去重
//   B10/B15  冷却耗尽转 Interrupted：工作区转 Retained、写快照，中断期间禁止 GC；续接受退避与次数约束
//   T6.3(e)  崩溃恢复把未结算的预留按全额扣减，可用额不增加
// 抽象: 2 个尝试属于同一根工单，共用 1 份 RootBudget。每回合预留 RESERVE 单位 tokens 与 wall。
module m2_lease_resources_recovery {
  pure val T_IDLE = "Idle"
  pure val T_LEASED = "Leased"
  pure val T_REVOKING = "Revoking"
  pure val T_RETAINED = "Retained"
  pure val T_RECLAIMING = "Reclaiming"
  pure val T_DELETING = "Deleting"
  pure val T_QUARANTINED = "Quarantined"
  pure val T_ABSENT = "Absent"

  pure val A_QUEUED = "Queued"
  pure val A_EXECUTING = "Executing"
  pure val A_WAITING_CHILDREN = "WaitingChildren"
  pure val A_COOLDOWN = "Cooldown"
  pure val A_WAITING_HUMAN = "WaitingHuman"
  pure val A_DONE = "Done"
  pure val A_CANCELLED = "Cancelled"

  pure val H_RESERVED = "Reserved"
  pure val H_RUNNING = "Running"
  pure val H_STOPPING = "Stopping"
  pure val H_CONFIRMED_STOPPED = "ConfirmedStopped"
  pure val H_UNKNOWN = "Unknown"

  pure val ATTEMPTS = Set(1, 2)
  pure val TREES = Set(1, 2)
  pure val MAX_SLOTS = 1
  pure val MAX_HEAVY = 1
  pure val MAX_COOLDOWN_RETRIES = 2

  // ===== v2.2 常量与类型 =====
  pure val RESERVE = 2             // 1 个回合的预留上限
  pure val INIT_TURNS = 8
  pure val INIT_UNITS = 16         // tokens 与 wall 的初值
  pure val INIT_SPAWNS = 2
  pure val INIT_MATES = 1
  pure val REPLENISH = 2           // 每条人类补充命令增加的 turns；tokens 与 wall 各增加 REPLENISH * RESERVE
  pure val MAX_RESUMES = 3
  pure val MAX_CLOCK = 12
  pure val HUMAN = 99
  pure val K_INTERRUPTED = "Interrupted"
  pure val K_BUDGET = "BudgetExhausted"

  // tokens、wall 是已结算余额。可用额 = 已结算余额 - 未结算预留
  type RootBudget = { turns: int, tokens: int, wall: int, spawns: int, mates: int }

  type Intr = { active: bool, iid: int, count: int, not_before: int, interrupted_at: int }

  type V22 = {
    left: RootBudget,
    used: RootBudget,                 // 幽灵: 累计扣减量
    reserved: int -> int,             // 每个尝试未结算的预留（tokens 与 wall 各 1 份）
    human_cmds: Set[int],
    clock: int,
    next_iid: int,
    intr: int -> Intr,
    resumes: Set[{ aid: int, auth: str, at: int, not_before: int, interrupted_at: int, count: int }],
    recoveries: Set[{ durable: int, available: int, turns_before: int, turns_after: int }]
  }
  var v22: V22

  pure def backoff(n: int): int = if (n == 0) 1 else if (n == 1) 2 else 4

  pure def reserved_total(v: V22): int = v.reserved.keys().fold(0, (acc, i) => acc + v.reserved.get(i))
  pure def available(v: V22): int = v.left.tokens - reserved_total(v)

  // 准入 1 个回合: turns 减 1，预留 RESERVE
  pure def can_admit(v: V22): bool = and {
    v.left.turns > 0,
    v.left.tokens - reserved_total(v) >= RESERVE,
    v.left.wall - reserved_total(v) >= RESERVE
  }
  pure def admit(v: V22, aid: int): V22 = {
    ...v,
    left: { ...v.left, turns: v.left.turns - 1 },
    used: { ...v.used, turns: v.used.turns + 1 },
    reserved: v.reserved.set(aid, RESERVE)
  }
  // 结算: 按实际用量扣减并释放预留。驱动没有上报用量时 usage 取预留全额
  pure def settle(v: V22, aid: int, usage: int): V22 = {
    val r = v.reserved.get(aid)
    val c = if (usage < r) usage else r
    {
      ...v,
      left: { ...v.left, tokens: v.left.tokens - c, wall: v.left.wall - c },
      used: { ...v.used, tokens: v.used.tokens + c, wall: v.used.wall + c },
      reserved: v.reserved.set(aid, 0)
    }
  }
  pure def interrupt_rec(v: V22, aid: int): V22 = {
    val i = v.intr.get(aid)
    {
      ...v,
      next_iid: v.next_iid + 1,
      intr: v.intr.set(aid, {
        active: true, iid: v.next_iid, count: i.count, interrupted_at: v.clock, not_before: v.clock + backoff(i.count)
      })
    }
  }

  var tree_state: int -> str
  var tree_gen: int -> int
  var tree_owner: int -> int           // 0=无, 1/2=Attempt, 99=Human
  var live_writers: int -> Set[int]    // 物理写者集合（99=Human）
  var backup_snapshot: int -> bool

  var att_state: int -> str
  var att_tree: int -> int
  var att_cooldown_used: int -> int
  var exec_slots: Set[int]             // 持有执行槽位的 attempt_id
  var heavy_phase: int -> str          // attempt_id -> H_* | "None"
  var human_edit_recorded: bool
  var next_gen: int
  var inbox: Set[(int, str)]
  var host_crashed: bool

  val active_heavy_count =
    ATTEMPTS.filter(i => {
      val p = heavy_phase.get(i)
      p == H_RESERVED or p == H_RUNNING or p == H_STOPPING or p == H_UNKNOWN
    }).size()

  // T2.1: 物理写者互斥
  val inv_t2_exclusion =
    TREES.forall(t => live_writers.get(t).size() <= 1)

  // T2.2: 安全 GC（Deleting 态必须无租约、无存活物理写者、且已写私有备份快照）
  val inv_t2_safe_gc =
    TREES.forall(t =>
      tree_state.get(t) == T_DELETING implies (
        tree_owner.get(t) == 0 and
        live_writers.get(t).size() == 0 and
        backup_snapshot.get(t)
      )
    )

  // T2.3: 不可授权状态禁止持有租约
  val inv_t2_no_grant_unsafe =
    TREES.forall(t => {
      val st = tree_state.get(t)
      (st == T_REVOKING or st == T_RECLAIMING or st == T_DELETING or st == T_QUARANTINED or st == T_ABSENT)
        implies tree_owner.get(t) == 0
    })

  // T6.1: 等待态必须释放执行槽位（杜绝父子单槽死锁）
  val inv_t6_slot_release =
    exec_slots.size() <= MAX_SLOTS and
    ATTEMPTS.forall(i => {
      val st = att_state.get(i)
      (st == A_WAITING_CHILDREN or st == A_COOLDOWN or st == A_WAITING_HUMAN or st == A_DONE or st == A_CANCELLED)
        implies not(exec_slots.contains(i))
    })

  // T6.2: 重载许可上限 + 有限冷却重试
  val inv_t6_heavy_bound =
    active_heavy_count <= MAX_HEAVY and
    ATTEMPTS.forall(i => att_cooldown_used.get(i) <= MAX_COOLDOWN_RETRIES)

  // T8.1: 有存活写者的树禁止处于 Idle
  val inv_t8_no_reuse_live_writer =
    TREES.forall(t => live_writers.get(t).size() > 0 implies tree_state.get(t) != T_IDLE)

  // T6.2（v2.1）: 全局并发上限；持有槽位的尝试必处于 Executing（父唤醒恰好占用 1 个槽位）
  val inv_t6_slot_bound =
    exec_slots.size() <= MAX_SLOTS and
    exec_slots.forall(i => att_state.get(i) == A_EXECUTING)

  // ===== v2.2 不变量 =====
  // T6 / T6.3: 5 个分量与可用额恒非负
  val inv_t6_budget_nonneg = and {
    v22.left.turns >= 0, v22.left.tokens >= 0, v22.left.wall >= 0, v22.left.spawns >= 0, v22.left.mates >= 0,
    v22.left.tokens - reserved_total(v22) >= 0,
    v22.left.wall - reserved_total(v22) >= 0
  }

  // T6.3(a)(b)(f): 余额 + 累计扣减 = 初值 + 不同人类命令的补充量。非人类步不能使余额增加
  val inv_t6_budget_conserved = {
    val n = v22.human_cmds.size()
    and {
      v22.left.turns + v22.used.turns == INIT_TURNS + REPLENISH * n,
      v22.left.tokens + v22.used.tokens == INIT_UNITS + REPLENISH * RESERVE * n,
      v22.left.wall + v22.used.wall == INIT_UNITS + REPLENISH * RESERVE * n,
      v22.left.spawns + v22.used.spawns == INIT_SPAWNS,
      v22.left.mates + v22.used.mates == INIT_MATES
    }
  }

  // T6.3(c): 占用执行槽位的回合必有预留
  val inv_t6_turn_reserved =
    ATTEMPTS.forall(i => att_state.get(i) == A_EXECUTING implies v22.reserved.get(i) == RESERVE)

  // T6.3(e): 恢复之后的可用额不超过持久值
  val inv_t6_recovery_budget_bound =
    v22.recoveries.forall(r => r.available <= r.durable and r.turns_after <= r.turns_before)

  // T6.3(g): 非人类续接的次数上限与退避间隔
  val inv_t6_resume_backoff =
    v22.resumes.forall(r => (r.auth != "Human") implies and {
      r.at >= r.not_before,
      r.at - r.interrupted_at >= backoff(r.count),
      r.count < MAX_RESUMES
    })

  // T5.2(a) / B10: 中断期间现场保留、快照已写、不占槽位、收件箱可见
  val inv_t5_interrupted_workspace_retained =
    ATTEMPTS.forall(i => v22.intr.get(i).active implies and {
      att_state.get(i) == A_WAITING_HUMAN,
      not(exec_slots.contains(i)),
      inbox.contains((i, K_INTERRUPTED)),
      TREES.exists(t => and {
        t == att_tree.get(i), tree_state.get(t) == T_RETAINED, backup_snapshot.get(t),
        tree_owner.get(t) == 0, live_writers.get(t).size() == 0
      })
    })

  val inv_v22 = all {
    inv_t6_budget_nonneg,
    inv_t6_budget_conserved,
    inv_t6_turn_reserved,
    inv_t6_recovery_budget_bound,
    inv_t6_resume_backoff,
    inv_t5_interrupted_workspace_retained
  }

  val inv_all = all {
    inv_v22,
    inv_t2_exclusion,
    inv_t2_safe_gc,
    inv_t2_no_grant_unsafe,
    inv_t6_slot_release,
    inv_t6_heavy_bound,
    inv_t8_no_reuse_live_writer,
    inv_t6_slot_bound
  }

  action init = all {
    tree_state' = Map(1 -> T_IDLE, 2 -> T_IDLE),
    tree_gen' = Map(1 -> 0, 2 -> 0),
    tree_owner' = Map(1 -> 0, 2 -> 0),
    live_writers' = Map(1 -> Set(), 2 -> Set()),
    backup_snapshot' = Map(1 -> false, 2 -> false),
    att_state' = Map(1 -> A_QUEUED, 2 -> A_QUEUED),
    att_tree' = Map(1 -> 0, 2 -> 0),
    att_cooldown_used' = Map(1 -> 0, 2 -> 0),
    exec_slots' = Set(),
    heavy_phase' = Map(1 -> "None", 2 -> "None"),
    human_edit_recorded' = false,
    next_gen' = 1,
    inbox' = Set(),
    host_crashed' = false,
    v22' = {
      left: { turns: INIT_TURNS, tokens: INIT_UNITS, wall: INIT_UNITS, spawns: INIT_SPAWNS, mates: INIT_MATES },
      used: { turns: 0, tokens: 0, wall: 0, spawns: 0, mates: 0 },
      reserved: Map(1 -> 0, 2 -> 0),
      human_cmds: Set(), clock: 0, next_iid: 1,
      intr: ATTEMPTS.mapBy(i => { active: false, iid: 0, count: 0, not_before: 0, interrupted_at: 0 }),
      resumes: Set(), recoveries: Set()
    }
  }

  action acquire_lease_and_slot(aid: int, tid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_QUEUED,
    tree_state.get(tid) == T_IDLE,
    live_writers.get(tid).size() == 0,
    exec_slots.size() < MAX_SLOTS,
    can_admit(v22),
    next_gen' = next_gen + 1,
    tree_state' = tree_state.set(tid, T_LEASED),
    tree_gen' = tree_gen.set(tid, next_gen),
    tree_owner' = tree_owner.set(tid, aid),
    live_writers' = live_writers.set(tid, Set(aid)),
    att_state' = att_state.set(aid, A_EXECUTING),
    att_tree' = att_tree.set(aid, tid),
    exec_slots' = exec_slots.union(Set(aid)),
    backup_snapshot' = backup_snapshot, att_cooldown_used' = att_cooldown_used,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    inbox' = inbox, host_crashed' = host_crashed, v22' = admit(v22, aid)
  }

  // 父任务等待子任务时立即释放执行槽位（修复 T6-B）
  action parent_wait_children(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_EXECUTING,
    att_state' = att_state.set(aid, A_WAITING_CHILDREN),
    exec_slots' = exec_slots.exclude(Set(aid)),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = settle(v22, aid, RESERVE)
  }

  // 先持租约再申请重载许可（全序 WorkspaceLease < HeavyPermit）
  action reserve_heavy(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_EXECUTING,
    att_tree.get(aid) > 0,
    active_heavy_count < MAX_HEAVY,
    heavy_phase.get(aid) == "None" or heavy_phase.get(aid) == H_CONFIRMED_STOPPED,
    heavy_phase' = heavy_phase.set(aid, H_RUNNING),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  action confirm_heavy_stopped(aid: int): bool = all {
    heavy_phase.get(aid) == H_RUNNING or heavy_phase.get(aid) == H_STOPPING,
    heavy_phase' = heavy_phase.set(aid, H_CONFIRMED_STOPPED),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  // 旧写者可以确认已停时，尝试才能进入 Interrupted: 自己仍持有租约，并且没有未确认停止的重载进程
  def stop_confirmed(aid: int): bool = and {
    TREES.exists(t => t == att_tree.get(aid) and tree_owner.get(t) == aid and tree_state.get(t) == T_LEASED),
    heavy_phase.get(aid) == "None" or heavy_phase.get(aid) == H_CONFIRMED_STOPPED
  }

  // 429 冷却（受 MAX_COOLDOWN_RETRIES 限制，超限必入收件箱）。
  // v2.2（B15）: 超限后转 Interrupted，不进入 Failed。收件箱里的 RateLimitExhausted 只是观察到的原因，守卫不读取它
  action observe_429(aid: int): bool = {
    val used = att_cooldown_used.get(aid)
    val tid = att_tree.get(aid)
    val exhausted = used >= MAX_COOLDOWN_RETRIES
    val intr = exhausted and stop_confirmed(aid)
    all {
      not(host_crashed),
      att_state.get(aid) == A_EXECUTING,
      exec_slots' = exec_slots.exclude(Set(aid)),
      att_cooldown_used' = if (exhausted) att_cooldown_used else att_cooldown_used.set(aid, used + 1),
      att_state' = att_state.set(aid, if (exhausted) A_WAITING_HUMAN else A_COOLDOWN),
      inbox' = inbox
        .union(if (exhausted) Set((aid, "RateLimitExhausted")) else Set())
        .union(if (intr) Set((aid, K_INTERRUPTED)) else Set()),
      tree_state' = if (intr) tree_state.set(tid, T_RETAINED) else tree_state,
      tree_owner' = if (intr) tree_owner.set(tid, 0) else tree_owner,
      live_writers' = if (intr) live_writers.set(tid, Set()) else live_writers,
      backup_snapshot' = if (intr) backup_snapshot.set(tid, true) else backup_snapshot,
      // 冷却保留本回合的预留；冷却耗尽时结算
      v22' = if (intr) interrupt_rec(settle(v22, aid, RESERVE), aid)
             else if (exhausted) settle(v22, aid, RESERVE) else v22,
      tree_gen' = tree_gen, att_tree' = att_tree, heavy_phase' = heavy_phase,
      human_edit_recorded' = human_edit_recorded, next_gen' = next_gen, host_crashed' = host_crashed
    }
  }

  action resume_from_cooldown(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_COOLDOWN,
    exec_slots.size() < MAX_SLOTS,
    att_state' = att_state.set(aid, A_EXECUTING),
    exec_slots' = exec_slots.union(Set(aid)),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  // v2.1（E2 / F04）: 父尝试从 WaitingChildren 唤醒。
  // 守卫：存在空闲执行槽位；父尝试仍持有自己的工作区租约（没有其他写者）。
  // 效果：恰好占用 1 个槽位。
  action resume_from_children(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_WAITING_CHILDREN,
    exec_slots.size() < MAX_SLOTS,
    can_admit(v22),
    TREES.exists(t => att_tree.get(aid) == t and tree_owner.get(t) == aid and tree_state.get(t) == T_LEASED),
    att_state' = att_state.set(aid, A_EXECUTING),
    exec_slots' = exec_slots.union(Set(aid)),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = admit(v22, aid)
  }

  // 人类编辑器在回合边界接管并归还
  action human_takeover_and_edit(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_IDLE,
    live_writers.get(tid).size() == 0,
    next_gen' = next_gen + 1,
    tree_state' = tree_state.set(tid, T_LEASED),
    tree_gen' = tree_gen.set(tid, next_gen),
    tree_owner' = tree_owner.set(tid, 99),
    live_writers' = live_writers.set(tid, Set(99)),
    human_edit_recorded' = true,
    backup_snapshot' = backup_snapshot, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  action human_release_tree(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_LEASED,
    tree_owner.get(tid) == 99,
    tree_state' = tree_state.set(tid, T_RETAINED),
    tree_owner' = tree_owner.set(tid, 0),
    live_writers' = live_writers.set(tid, Set()),
    tree_gen' = tree_gen, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, heavy_phase' = heavy_phase,
    human_edit_recorded' = human_edit_recorded, next_gen' = next_gen,
    inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  // Attempt 确认进程退出后释放租约进入 Retained
  action finish_with_usage(aid: int, usage: int): bool = {
    val tid = att_tree.get(aid)
    all {
      not(host_crashed),
      att_state.get(aid) == A_EXECUTING,
      tid > 0,
      heavy_phase.get(aid) == "None" or heavy_phase.get(aid) == H_CONFIRMED_STOPPED,
      att_state' = att_state.set(aid, A_DONE),
      exec_slots' = exec_slots.exclude(Set(aid)),
      tree_state' = tree_state.set(tid, T_RETAINED),
      tree_owner' = tree_owner.set(tid, 0),
      live_writers' = live_writers.set(tid, Set()),
      tree_gen' = tree_gen, backup_snapshot' = backup_snapshot,
      att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
      heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
      next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = settle(v22, aid, usage)
    }
  }

  // 驱动没有上报用量时按预留全额结算
  action finish_and_retain(aid: int): bool = finish_with_usage(aid, RESERVE)

  // GC 前强制写入私有保护快照
  action snapshot_for_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_RETAINED,
    backup_snapshot' = backup_snapshot.set(tid, true),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  action begin_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_RETAINED,
    tree_owner.get(tid) == 0,
    live_writers.get(tid).size() == 0,
    backup_snapshot.get(tid),
    // v2.2（B10）: 中断现场保留期间禁止 GC
    ATTEMPTS.forall(i => not(v22.intr.get(i).active and att_tree.get(i) == tid)),
    tree_state' = tree_state.set(tid, T_DELETING),
    tree_gen' = tree_gen, tree_owner' = tree_owner, live_writers' = live_writers,
    backup_snapshot' = backup_snapshot, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  action finish_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_DELETING,
    tree_state' = tree_state.set(tid, T_ABSENT),
    tree_gen' = tree_gen, tree_owner' = tree_owner, live_writers' = live_writers,
    backup_snapshot' = backup_snapshot, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed, v22' = v22
  }

  // 心跳丢失或无法确认进程停止 → Quarantined（绝不重新分配给其他 Attempt）
  action quarantine_tree(tid: int): bool = all {
    tree_state.get(tid) == T_LEASED,
    tree_state' = tree_state.set(tid, T_QUARANTINED),
    tree_owner' = tree_owner.set(tid, 0),
    inbox' = inbox.union(Set((tid, "RecoveryUnknown"))),
    tree_gen' = tree_gen, live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, heavy_phase' = heavy_phase,
    human_edit_recorded' = human_edit_recorded, next_gen' = next_gen, host_crashed' = host_crashed, v22' = v22
  }

  // ===== v2.2 动作 =====
  action keep_phys = all {
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, heavy_phase' = heavy_phase,
    human_edit_recorded' = human_edit_recorded, next_gen' = next_gen
  }

  action tick: bool = all {
    v22.clock < MAX_CLOCK,
    v22' = { ...v22, clock: v22.clock + 1 },
    keep_phys, inbox' = inbox, host_crashed' = host_crashed
  }

  // Continue: 结算当前回合并准入下一回合。预留不足时尝试停在收件箱（T6.3 d）
  action continue_turn(aid: int, usage: int): bool = {
    val s1 = settle(v22, aid, usage)
    val ok = can_admit(s1)
    all {
      not(host_crashed),
      att_state.get(aid) == A_EXECUTING,
      v22' = if (ok) admit(s1, aid) else s1,
      att_state' = if (ok) att_state else att_state.set(aid, A_WAITING_HUMAN),
      exec_slots' = if (ok) exec_slots else exec_slots.exclude(Set(aid)),
      inbox' = if (ok) inbox else inbox.union(Set((aid, K_BUDGET))),
      tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
      live_writers' = live_writers, backup_snapshot' = backup_snapshot, att_tree' = att_tree,
      att_cooldown_used' = att_cooldown_used, heavy_phase' = heavy_phase,
      human_edit_recorded' = human_edit_recorded, next_gen' = next_gen, host_crashed' = host_crashed
    }
  }

  // 派生与队友咨询在各自的事务内扣减对应分量
  action charge_spawn: bool = all {
    not(host_crashed),
    v22.left.spawns > 0,
    v22' = { ...v22,
      left: { ...v22.left, spawns: v22.left.spawns - 1 }, used: { ...v22.used, spawns: v22.used.spawns + 1 } },
    keep_phys, inbox' = inbox, host_crashed' = host_crashed
  }
  action charge_teammate: bool = all {
    not(host_crashed),
    v22.left.mates > 0,
    v22' = { ...v22,
      left: { ...v22.left, mates: v22.left.mates - 1 }, used: { ...v22.used, mates: v22.used.mates + 1 } },
    keep_phys, inbox' = inbox, host_crashed' = host_crashed
  }

  // T6.3(f): 只有人类能补充，按 command_id 去重；重复命令是 no-op
  action human_replenish(cmd: int): bool = all {
    not(host_crashed),
    v22' = if (v22.human_cmds.contains(cmd)) v22 else {
      ...v22,
      human_cmds: v22.human_cmds.union(Set(cmd)),
      left: { ...v22.left,
        turns: v22.left.turns + REPLENISH,
        tokens: v22.left.tokens + REPLENISH * RESERVE,
        wall: v22.left.wall + REPLENISH * RESERVE }
    },
    keep_phys, inbox' = inbox, host_crashed' = host_crashed
  }

  // 预算决策之后的人类恢复（尝试仍持有自己的租约）
  action resume_after_budget(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_WAITING_HUMAN,
    not(v22.intr.get(aid).active),
    inbox.contains((aid, K_BUDGET)),
    TREES.exists(t => t == att_tree.get(aid) and tree_owner.get(t) == aid and tree_state.get(t) == T_LEASED),
    exec_slots.size() < MAX_SLOTS,
    can_admit(v22),
    v22' = admit(v22, aid),
    att_state' = att_state.set(aid, A_EXECUTING),
    exec_slots' = exec_slots.union(Set(aid)),
    inbox' = inbox.exclude(Set((aid, K_BUDGET))),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, heavy_phase' = heavy_phase,
    human_edit_recorded' = human_edit_recorded, next_gen' = next_gen, host_crashed' = host_crashed
  }

  // B39: 原位续接。重新授予租约（代际递增），预留预算；非人类路径另受退避与次数约束
  action resume_interrupted(aid: int, iid: int, auth: str): bool = {
    val i = v22.intr.get(aid)
    val tid = att_tree.get(aid)
    all {
      not(host_crashed),
      i.active,
      i.iid == iid,
      auth == "Human" or (v22.clock >= i.not_before and i.count < MAX_RESUMES),
      TREES.exists(t => and {
        t == tid, tree_state.get(t) == T_RETAINED, tree_owner.get(t) == 0, live_writers.get(t).size() == 0
      }),
      exec_slots.size() < MAX_SLOTS,
      can_admit(v22),
      v22' = {
        val v = admit(v22, aid)
        {
          ...v,
          intr: v.intr.set(aid, { ...i, active: false, count: i.count + 1 }),
          resumes: v.resumes.union(Set({
            aid: aid, auth: auth, at: v22.clock, not_before: i.not_before,
            interrupted_at: i.interrupted_at, count: i.count
          }))
        }
      },
      next_gen' = next_gen + 1,
      tree_state' = tree_state.set(tid, T_LEASED),
      tree_gen' = tree_gen.set(tid, next_gen),
      tree_owner' = tree_owner.set(tid, aid),
      live_writers' = live_writers.set(tid, Set(aid)),
      att_state' = att_state.set(aid, A_EXECUTING),
      exec_slots' = exec_slots.union(Set(aid)),
      inbox' = inbox.exclude(Set((aid, K_INTERRUPTED))),
      backup_snapshot' = backup_snapshot.set(tid, false),
      att_tree' = att_tree, att_cooldown_used' = att_cooldown_used, heavy_phase' = heavy_phase,
      human_edit_recorded' = human_edit_recorded, host_crashed' = host_crashed
    }
  }

  // 崩溃只丢失易失状态。已扣减的 turns 与未结算的预留都是持久事实
  action host_crash: bool = all {
    not(host_crashed),
    host_crashed' = true,
    keep_phys, inbox' = inbox, v22' = v22
  }

  // T6.3(e) 与 T8: 恢复。stopped 是对账确认旧进程已停的尝试集合。
  //   已停: 现场保留并转 Interrupted。无法确认: 工作区隔离，尝试停在收件箱。
  //   未结算的预留按全额扣减；内核不用默认值初始化预算
  action host_recover(stopped: Set[int]): bool = {
    val running = ATTEMPTS.filter(i => att_state.get(i) == A_EXECUTING or att_state.get(i) == A_COOLDOWN)
    val intr = running.filter(i => stopped.contains(i) and stop_confirmed(i))
    val lost = running.exclude(intr)
    val settled = ATTEMPTS.fold(v22, (v, i) => settle(v, i, RESERVE))
    val after = intr.fold(settled, (v, i) => interrupt_rec(v, i))
    val intr_trees = TREES.filter(t => intr.exists(i => att_tree.get(i) == t))
    val lost_trees = TREES.filter(t => tree_state.get(t) == T_LEASED and lost.contains(tree_owner.get(t)))
    all {
      host_crashed,
      host_crashed' = false,
      v22' = { ...after, recoveries: after.recoveries.union(Set({
        durable: available(v22), available: available(after),
        turns_before: v22.left.turns, turns_after: after.left.turns
      })) },
      att_state' = ATTEMPTS.mapBy(i => if (running.contains(i)) A_WAITING_HUMAN else att_state.get(i)),
      exec_slots' = exec_slots.exclude(running),
      tree_state' = TREES.mapBy(t =>
        if (intr_trees.contains(t)) T_RETAINED else if (lost_trees.contains(t)) T_QUARANTINED else tree_state.get(t)),
      tree_owner' = TREES.mapBy(t =>
        if (intr_trees.contains(t) or lost_trees.contains(t)) 0 else tree_owner.get(t)),
      live_writers' = TREES.mapBy(t => if (intr_trees.contains(t)) Set() else live_writers.get(t)),
      backup_snapshot' = TREES.mapBy(t => intr_trees.contains(t) or backup_snapshot.get(t)),
      heavy_phase' = ATTEMPTS.mapBy(i =>
        if (heavy_phase.get(i) == H_RUNNING or heavy_phase.get(i) == H_STOPPING) H_UNKNOWN else heavy_phase.get(i)),
      inbox' = inbox
        .union(intr.map(i => (i, K_INTERRUPTED)))
        .union(lost.map(i => (i, "RecoveryUnknown"))),
      tree_gen' = tree_gen, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
      human_edit_recorded' = human_edit_recorded, next_gen' = next_gen
    }
  }

  action step = any {
    nondet aid = oneOf(ATTEMPTS)
    nondet tid = oneOf(TREES)
    acquire_lease_and_slot(aid, tid),
    nondet aid = oneOf(ATTEMPTS)
    parent_wait_children(aid),
    nondet aid = oneOf(ATTEMPTS)
    reserve_heavy(aid),
    nondet aid = oneOf(ATTEMPTS)
    confirm_heavy_stopped(aid),
    nondet aid = oneOf(ATTEMPTS)
    observe_429(aid),
    nondet aid = oneOf(ATTEMPTS)
    resume_from_cooldown(aid),
    nondet aid = oneOf(ATTEMPTS)
    resume_from_children(aid),
    nondet tid = oneOf(TREES)
    human_takeover_and_edit(tid),
    nondet tid = oneOf(TREES)
    human_release_tree(tid),
    nondet aid = oneOf(ATTEMPTS)
    nondet usage = oneOf(Set(0, 1, RESERVE))
    finish_with_usage(aid, usage),
    nondet tid = oneOf(TREES)
    snapshot_for_gc(tid),
    nondet tid = oneOf(TREES)
    begin_gc(tid),
    nondet tid = oneOf(TREES)
    finish_gc(tid),
    nondet tid = oneOf(TREES)
    quarantine_tree(tid),
    tick,
    nondet aid = oneOf(ATTEMPTS)
    nondet usage = oneOf(Set(0, 1, RESERVE))
    continue_turn(aid, usage),
    charge_spawn,
    charge_teammate,
    nondet cmd = oneOf(Set(1, 2))
    human_replenish(cmd),
    nondet aid = oneOf(ATTEMPTS)
    resume_after_budget(aid),
    nondet aid = oneOf(ATTEMPTS)
    nondet iid = oneOf(Set(1, 2, 3, 4))
    nondet auth = oneOf(Set("Human", "Owner", "Self"))
    resume_interrupted(aid, iid, auth),
    host_crash,
    nondet stopped = oneOf(ATTEMPTS.powerset())
    host_recover(stopped)
  }

  // ===== G5 正向覆盖见证测试 =====
  run test_parent_releases_slot_for_child = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(parent_wait_children(1))
      .then(acquire_lease_and_slot(2, 2))
      .then(finish_and_retain(2))
      .expect(and {
        att_state.get(2) == A_DONE,
        not(exec_slots.contains(1)),
        inv_all
      })
  }

  // v2.1: 子尝试结束并释放槽位之后，父尝试唤醒并恰好占用 1 个槽位
  run test_parent_resumes_after_child_releases_slot = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(parent_wait_children(1))
      .then(acquire_lease_and_slot(2, 2))
      .then(finish_and_retain(2))
      .then(resume_from_children(1))
      .expect(and {
        att_state.get(1) == A_EXECUTING,
        exec_slots == Set(1),
        tree_owner.get(1) == 1,
        inv_all
      })
  }

  run test_429_exhaustion_to_inbox = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(observe_429(1))
      .then(resume_from_cooldown(1))
      .then(observe_429(1))
      .then(resume_from_cooldown(1))
      .then(observe_429(1))
      .expect(and {
        att_state.get(1) == A_WAITING_HUMAN,
        inbox.contains((1, "RateLimitExhausted")),
        inv_all
      })
  }

  run test_human_edit_and_safe_gc = {
    init
      .then(human_takeover_and_edit(1))
      .then(human_release_tree(1))
      .then(snapshot_for_gc(1))
      .then(begin_gc(1))
      .then(finish_gc(1))
      .expect(and {
        human_edit_recorded,
        tree_state.get(1) == T_ABSENT,
        inv_all
      })
  }

  run test_quarantine_prevents_double_write = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(quarantine_tree(1))
      .expect(and {
        tree_state.get(1) == T_QUARANTINED,
        live_writers.get(1).contains(1),
        inv_all
      })
  }

  // ===== v2.2 正向可达性见证 =====

  // 预留不改变已结算余额，结算按实际用量扣减并退回剩余预留
  run test_reserve_then_settle_actual_usage = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .expect(and { v22.left.tokens == INIT_UNITS, available(v22) == INIT_UNITS - RESERVE, inv_all })
      .then(continue_turn(1, 1))
      .expect(and { v22.left.tokens == INIT_UNITS - 1, v22.left.turns == INIT_TURNS - 2, inv_all })
      .then(charge_spawn)
      .then(charge_teammate)
      .expect(and { v22.left.spawns == INIT_SPAWNS - 1, v22.left.mates == INIT_MATES - 1, inv_all })
  }

  // W26 与 T6.3(d): 预算耗尽停在收件箱；人类补充后恢复；重复命令不重复充值
  run test_w26_budget_exhausted_then_replenished = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then((INIT_TURNS - 1).reps(_ => continue_turn(1, RESERVE)))
      .expect(and { v22.left.turns == 0, att_state.get(1) == A_EXECUTING, inv_all })
      .then(continue_turn(1, RESERVE))
      .expect(and { att_state.get(1) == A_WAITING_HUMAN, inbox.contains((1, K_BUDGET)), inv_all })
      .then(human_replenish(1))
      .then(human_replenish(1))
      .expect(and { v22.left.turns == REPLENISH, inv_all })
      .then(resume_after_budget(1))
      .expect(and { att_state.get(1) == A_EXECUTING, not(inbox.contains((1, K_BUDGET))), inv_all })
  }

  // B15 与 B10: 冷却耗尽转 Interrupted；现场保留；退避到期后续接，租约代际递增
  run test_cooldown_exhausted_interrupts_and_resumes = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(observe_429(1))
      .then(resume_from_cooldown(1))
      .then(observe_429(1))
      .then(resume_from_cooldown(1))
      .then(observe_429(1))
      .expect(and { v22.intr.get(1).active, tree_state.get(1) == T_RETAINED, backup_snapshot.get(1), inv_all })
      .then(tick)
      .then(resume_interrupted(1, 1, "Self"))
      .expect(and {
        att_state.get(1) == A_EXECUTING, tree_gen.get(1) == 2, v22.left.turns == INIT_TURNS - 2, inv_all
      })
  }

  // 中断现场保留期间禁止 GC
  run test_gc_refused_while_interrupted = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(host_crash)
      .then(host_recover(Set(1)))
      .then(begin_gc(1))
      .fail()
  }

  // S07 的反面: 非人类续接不能早于退避到期；人类续接不受退避约束
  run test_self_resume_before_backoff_refused = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(host_crash)
      .then(host_recover(Set(1)))
      .then(resume_interrupted(1, 1, "Self"))
      .fail()
  }
  run test_human_resume_ignores_backoff = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(host_crash)
      .then(host_recover(Set(1)))
      .then(resume_interrupted(1, 1, "Human"))
      .expect(and { att_state.get(1) == A_EXECUTING, inv_all })
  }

  // T6.3(e): 回合中崩溃，恢复后可用额不增加；无法确认停止的工作区进入隔离
  run test_recovery_charges_outstanding_reservation = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(host_crash)
      .then(host_recover(Set(1)))
      .expect(and {
        v22.left.turns == INIT_TURNS - 1,
        v22.left.tokens == INIT_UNITS - RESERVE,
        available(v22) == INIT_UNITS - RESERVE,
        v22.recoveries.size() == 1,
        inv_all
      })
  }
  run test_recovery_quarantines_unconfirmed_writer = {
    init
      .then(acquire_lease_and_slot(1, 1))
      .then(host_crash)
      .then(host_recover(Set()))
      .expect(and {
        tree_state.get(1) == T_QUARANTINED,
        live_writers.get(1).contains(1),
        not(v22.intr.get(1).active),
        inbox.contains((1, "RecoveryUnknown")),
        inv_all
      })
  }
}
