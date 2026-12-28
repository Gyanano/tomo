// M2: 隔离空间租约、人类共编、重负载许可账本、父子释槽、429 冷却上限与崩溃恢复隔离
// 覆盖定理: T2, T5, T6, T8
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

  val inv_all = all {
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
    host_crashed' = false
  }

  action acquire_lease_and_slot(aid: int, tid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_QUEUED,
    tree_state.get(tid) == T_IDLE,
    live_writers.get(tid).size() == 0,
    exec_slots.size() < MAX_SLOTS,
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
    inbox' = inbox, host_crashed' = host_crashed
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
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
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
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
  }

  action confirm_heavy_stopped(aid: int): bool = all {
    heavy_phase.get(aid) == H_RUNNING or heavy_phase.get(aid) == H_STOPPING,
    heavy_phase' = heavy_phase.set(aid, H_CONFIRMED_STOPPED),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_state' = att_state, att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    exec_slots' = exec_slots, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
  }

  // 429 冷却（受 MAX_COOLDOWN_RETRIES 限制，超限必入收件箱）
  action observe_429(aid: int): bool = {
    val used = att_cooldown_used.get(aid)
    all {
      not(host_crashed),
      att_state.get(aid) == A_EXECUTING,
      exec_slots' = exec_slots.exclude(Set(aid)),
      if (used < MAX_COOLDOWN_RETRIES) all {
        att_cooldown_used' = att_cooldown_used.set(aid, used + 1),
        att_state' = att_state.set(aid, A_COOLDOWN),
        inbox' = inbox
      } else all {
        att_cooldown_used' = att_cooldown_used,
        att_state' = att_state.set(aid, A_WAITING_HUMAN),
        inbox' = inbox.union(Set((aid, "RateLimitExhausted")))
      },
      tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
      live_writers' = live_writers, backup_snapshot' = backup_snapshot,
      att_tree' = att_tree, heavy_phase' = heavy_phase,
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
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
  }

  // v2.1（E2 / F04）: 父尝试从 WaitingChildren 唤醒。
  // 守卫：存在空闲执行槽位；父尝试仍持有自己的工作区租约（没有其他写者）。
  // 效果：恰好占用 1 个槽位。
  action resume_from_children(aid: int): bool = all {
    not(host_crashed),
    att_state.get(aid) == A_WAITING_CHILDREN,
    exec_slots.size() < MAX_SLOTS,
    TREES.exists(t => att_tree.get(aid) == t and tree_owner.get(t) == aid and tree_state.get(t) == T_LEASED),
    att_state' = att_state.set(aid, A_EXECUTING),
    exec_slots' = exec_slots.union(Set(aid)),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, backup_snapshot' = backup_snapshot,
    att_tree' = att_tree, att_cooldown_used' = att_cooldown_used,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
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
    heavy_phase' = heavy_phase, inbox' = inbox, host_crashed' = host_crashed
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
    inbox' = inbox, host_crashed' = host_crashed
  }

  // Attempt 确认进程退出后释放租约进入 Retained
  action finish_and_retain(aid: int): bool = {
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
      next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
    }
  }

  // GC 前强制写入私有保护快照
  action snapshot_for_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_RETAINED,
    backup_snapshot' = backup_snapshot.set(tid, true),
    tree_state' = tree_state, tree_gen' = tree_gen, tree_owner' = tree_owner,
    live_writers' = live_writers, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
  }

  action begin_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_RETAINED,
    tree_owner.get(tid) == 0,
    live_writers.get(tid).size() == 0,
    backup_snapshot.get(tid),
    tree_state' = tree_state.set(tid, T_DELETING),
    tree_gen' = tree_gen, tree_owner' = tree_owner, live_writers' = live_writers,
    backup_snapshot' = backup_snapshot, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
  }

  action finish_gc(tid: int): bool = all {
    not(host_crashed),
    tree_state.get(tid) == T_DELETING,
    tree_state' = tree_state.set(tid, T_ABSENT),
    tree_gen' = tree_gen, tree_owner' = tree_owner, live_writers' = live_writers,
    backup_snapshot' = backup_snapshot, att_state' = att_state, att_tree' = att_tree,
    att_cooldown_used' = att_cooldown_used, exec_slots' = exec_slots,
    heavy_phase' = heavy_phase, human_edit_recorded' = human_edit_recorded,
    next_gen' = next_gen, inbox' = inbox, host_crashed' = host_crashed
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
    human_edit_recorded' = human_edit_recorded, next_gen' = next_gen, host_crashed' = host_crashed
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
    finish_and_retain(aid),
    nondet tid = oneOf(TREES)
    snapshot_for_gc(tid),
    nondet tid = oneOf(TREES)
    begin_gc(tid),
    nondet tid = oneOf(TREES)
    finish_gc(tid),
    nondet tid = oneOf(TREES)
    quarantine_tree(tid)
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
}
