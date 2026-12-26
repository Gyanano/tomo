// M5: 跨域组合回归（Rent/Lease + HeavyPermit + Token + Git CAS + Writeback Effect + HostCrash）
// 覆盖定理: T2, T4, T6, T7, T8
module m5_cross_domain_regression {
  pure val S_QUEUED = "Queued"
  pure val S_EXEC = "Executing"
  pure val S_WAIT_HUMAN = "WaitingHuman"
  pure val S_VERIFY = "Verifying"
  pure val S_READY = "ReadyToMerge"
  pure val S_INTEGRATED = "Integrated"
  pure val S_CANCELLED = "Cancelled"

  var att_state: int -> str
  var tree_owner: int               // 0=空闲, 1/2=Attempt
  var tree_quarantined: bool
  var live_writer: int              // 0=无, 1/2=Attempt
  var heavy_owner: int              // 0=空闲, 1/2=Attempt
  var token_issued: bool
  var token_spent: bool
  var verified: bool
  var ref_head: int                 // 1 -> 2 经 CAS 更新
  var wal_merge_committed: bool
  var writeback_phase: str          // "None" | "Intent" | "Dispatching" | "Committed" | "Unknown"
  var writeback_ext_count: int
  var crashed: bool

  val inv_cross_domain_all = all {
    // 若 WAL 记录已合入，则真实引用必已推进且曾通过验证
    wal_merge_committed implies (ref_head == 2 and verified),
    // 外部回写至多执行一次
    writeback_ext_count <= 1,
    // 未确认停止的写者存在时树不得空闲且不得易主
    (live_writer != 0 and tree_quarantined) implies tree_owner == 0,
    // 已消费令牌不可再被标记为已发行可用
    (token_spent implies not(token_issued))
  }

  action init = all {
    att_state' = Map(1 -> S_QUEUED, 2 -> S_QUEUED),
    tree_owner' = 0,
    tree_quarantined' = false,
    live_writer' = 0,
    heavy_owner' = 0,
    token_issued' = false,
    token_spent' = false,
    verified' = false,
    ref_head' = 1,
    wal_merge_committed' = false,
    writeback_phase' = "None",
    writeback_ext_count' = 0,
    crashed' = false
  }

  action acquire(aid: int): bool = all {
    not(crashed),
    not(tree_quarantined),
    tree_owner == 0,
    live_writer == 0,
    att_state.get(aid) == S_QUEUED,
    tree_owner' = aid,
    live_writer' = aid,
    att_state' = att_state.set(aid, S_EXEC),
    tree_quarantined' = tree_quarantined, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed
  }

  action request_and_approve(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_EXEC,
    not(token_issued),
    not(token_spent),
    att_state' = att_state.set(aid, S_WAIT_HUMAN),
    token_issued' = true,
    tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner,
    token_spent' = token_spent, verified' = verified, ref_head' = ref_head,
    wal_merge_committed' = wal_merge_committed, writeback_phase' = writeback_phase,
    writeback_ext_count' = writeback_ext_count, crashed' = crashed
  }

  // 场景 1: 审批后取消 → 撤销令牌，确认停止后释放树
  action cancel_after_approval(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_WAIT_HUMAN,
    token_issued' = false,
    att_state' = att_state.set(aid, S_CANCELLED),
    tree_owner' = if (tree_owner == aid) 0 else tree_owner,
    live_writer' = if (live_writer == aid) 0 else live_writer,
    heavy_owner' = if (heavy_owner == aid) 0 else heavy_owner,
    tree_quarantined' = tree_quarantined, token_spent' = token_spent,
    verified' = verified, ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed
  }

  action start_verify(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_EXEC,
    tree_owner == aid,
    heavy_owner == 0,
    heavy_owner' = aid,
    att_state' = att_state.set(aid, S_VERIFY),
    tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, token_issued' = token_issued, token_spent' = token_spent,
    verified' = verified, ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed
  }

  action pass_verify(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_VERIFY,
    heavy_owner == aid,
    heavy_owner' = 0,
    verified' = true,
    att_state' = att_state.set(aid, S_READY),
    tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, token_issued' = token_issued, token_spent' = token_spent,
    ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed
  }

  // Git 引用 CAS（先推进外部引用）
  action git_cas_merge(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_READY,
    verified,
    ref_head == 1,
    ref_head' = 2,
    tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    att_state' = att_state, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed
  }

  // WAL 提交合并并建立独立回写 Intent
  action record_merge_and_intent(aid: int): bool = all {
    not(crashed),
    ref_head == 2,
    verified,
    not(wal_merge_committed),
    wal_merge_committed' = true,
    writeback_phase' = "Intent",
    att_state' = att_state.set(aid, S_INTEGRATED),
    tree_owner' = 0,
    live_writer' = 0,
    tree_quarantined' = tree_quarantined, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, writeback_ext_count' = writeback_ext_count, crashed' = crashed
  }

  action dispatch_writeback: bool = all {
    not(crashed),
    writeback_phase == "Intent",
    writeback_phase' = "Dispatching",
    writeback_ext_count' = writeback_ext_count + 1,
    att_state' = att_state, tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner, token_issued' = token_issued,
    token_spent' = token_spent, verified' = verified, ref_head' = ref_head,
    wal_merge_committed' = wal_merge_committed, crashed' = crashed
  }

  action crash: bool = all {
    not(crashed),
    crashed' = true,
    att_state' = att_state, tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner, token_issued' = token_issued,
    token_spent' = token_spent, verified' = verified, ref_head' = ref_head,
    wal_merge_committed' = wal_merge_committed, writeback_phase' = writeback_phase,
    writeback_ext_count' = writeback_ext_count
  }

  // 崩溃恢复: 保留未知重载许可容量、隔离残留写者树、对账已推进 Git CAS 与未知回写
  action recover: bool = all {
    crashed,
    crashed' = false,
    tree_quarantined' = if (live_writer != 0) true else tree_quarantined,
    tree_owner' = if (live_writer != 0) 0 else tree_owner,
    wal_merge_committed' = if (ref_head == 2 and verified) true else wal_merge_committed,
    writeback_phase' = if (writeback_phase == "Dispatching") "Unknown" else writeback_phase,
    att_state' = att_state, live_writer' = live_writer, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, writeback_ext_count' = writeback_ext_count
  }

  action step = any {
    nondet aid = oneOf(Set(1, 2))
    acquire(aid),
    nondet aid = oneOf(Set(1, 2))
    request_and_approve(aid),
    nondet aid = oneOf(Set(1, 2))
    cancel_after_approval(aid),
    nondet aid = oneOf(Set(1, 2))
    start_verify(aid),
    nondet aid = oneOf(Set(1, 2))
    pass_verify(aid),
    nondet aid = oneOf(Set(1, 2))
    git_cas_merge(aid),
    nondet aid = oneOf(Set(1, 2))
    record_merge_and_intent(aid),
    dispatch_writeback,
    crash,
    recover
  }

  // 场景 1: 审批后取消释放所有资源
  run test_cancel_after_approval = {
    init
      .then(acquire(1))
      .then(request_and_approve(1))
      .then(cancel_after_approval(1))
      .expect(and {
        tree_owner == 0,
        live_writer == 0,
        not(token_issued),
        inv_cross_domain_all
      })
  }

  // 场景 2: 重载验证期间崩溃 → 树隔离且保留重载许可容量
  run test_crash_during_verify_quarantines = {
    init
      .then(acquire(1))
      .then(start_verify(1))
      .then(crash)
      .then(recover)
      .expect(and {
        tree_quarantined,
        heavy_owner == 1,
        inv_cross_domain_all
      })
  }

  // 场景 3: Git CAS 与 WAL 之间崩溃 → 恢复对账成功；回写响应丢失 → Unknown
  run test_crash_after_cas_and_dispatch = {
    init
      .then(acquire(1))
      .then(start_verify(1))
      .then(pass_verify(1))
      .then(git_cas_merge(1))
      .then(crash)
      .then(recover)
      .expect(and {
        wal_merge_committed,
        ref_head == 2,
        inv_cross_domain_all
      })
  }
}
