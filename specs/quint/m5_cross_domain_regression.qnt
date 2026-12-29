// M5: 跨域组合回归（Rent/Lease + HeavyPermit + Token + Git CAS + Writeback Effect + HostCrash）
// 覆盖定理: T2, T4, T6, T7, T8
// v2.2 增量（§8.3.1）: 注入 -> 污点 -> 自主动作禁用；记忆洗白；中断 -> 归属者续接 -> 其他尝试不变
// 幽灵字段 x5.derived 与 x5.mem_derived 记录真实的数据来源，用来核对 trust 的折叠没有漏项
module m5_cross_domain_regression {
  pure val S_QUEUED = "Queued"
  pure val S_EXEC = "Executing"
  pure val S_WAIT_HUMAN = "WaitingHuman"
  pure val S_VERIFY = "Verifying"
  pure val S_READY = "ReadyToMerge"
  pure val S_INTEGRATING = "Integrating"
  pure val S_INTEGRATED = "Integrated"
  pure val S_CANCELLED = "Cancelled"
  pure val S_INTERRUPTED = "WaitingHuman(Interrupted)"

  pure val TRUST_EXTERNAL = 0
  pure val TRUST_INTERNAL = 1
  // 尝试 2 所属的工单由 Bot 1 派发；尝试 1 没有派发归属者
  pure def owner_bot(aid: int): int = if (aid == 2) 1 else 0

  type X5 = {
    trust: int -> int,
    derived: Set[int],          // 幽灵: 直接或经由记忆读取过外部内容的尝试
    mem_trust: int,             // 持久记忆条目的信任；写入时取作者的 ExecutionTrust
    mem_derived: bool,
    retained_for: int,          // 工作区为哪个中断的尝试保留（0 = 无）
    msg_bots: Set[int],         // 收到经认证人类消息的 Bot
    auto_log: Set[{ aid: int, kind: str, trust: int, derived: bool }],
    resumes: Set[{ target: int, auth: str, caller: int, authorized: bool, others_same: bool }]
  }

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
  var cas_owner: int                // 0=无；推进真实引用的 Attempt
  var x5: X5
  var adopt_owner: int              // 0=无；通过非代码决议采纳的 Attempt（与 CAS 互斥）

  // v2.1（F10/F11）: Git 引用 CAS 与 WAL 合并提交是 2 个独立步骤；
  // 真实引用与 WAL 合并事实在任意崩溃切点可对账，且未决 CAS 窗口阻塞非代码采纳
  val inv_m5_cas_wal_window = all {
    (ref_head == 2) iff (cas_owner != 0),
    wal_merge_committed implies cas_owner != 0,
    Set(1, 2).forall(i => att_state.get(i) == S_INTEGRATED implies
      ((i == cas_owner and wal_merge_committed) or (i == adopt_owner and ref_head == 1)))
  }

  val inv_m5_cas_blocks_adopt = all {
    (cas_owner != 0) implies (adopt_owner == 0),
    (att_state.get(1) == S_INTEGRATING or att_state.get(2) == S_INTEGRATING) implies (adopt_owner == 0)
  }

  // v2.2: 信任折叠覆盖真实数据来源（经由持久记忆的间接读取也算）
  val inv_m5_no_memory_laundering = all {
    x5.derived.forall(i => x5.trust.get(i) == TRUST_EXTERNAL),
    x5.mem_derived implies x5.mem_trust == TRUST_EXTERNAL
  }

  // v2.2: 受外部内容影响的尝试不执行任何 Policy 签发的自主动作
  val inv_m5_taint_disables_autonomy =
    x5.auto_log.forall(r => r.trust >= TRUST_INTERNAL and not(r.derived))

  // v2.2（T5.2 a）: 中断期间现场保留，工作区不分配给其他尝试
  val inv_m5_interrupted_workspace_retained =
    Set(1, 2).forall(i => (att_state.get(i) == S_INTERRUPTED) implies
      (x5.retained_for == i and tree_owner == 0 and live_writer == 0 and heavy_owner != i))

  // v2.2（T5.2 b、c）: 续接都有合法权威，并且不改变其他尝试
  val inv_m5_resume_fence = x5.resumes.forall(r => r.authorized and r.others_same)

  val inv_cross_domain_all = all {
    inv_m5_no_memory_laundering,
    inv_m5_taint_disables_autonomy,
    inv_m5_interrupted_workspace_retained,
    inv_m5_resume_fence,
    inv_m5_cas_wal_window,
    inv_m5_cas_blocks_adopt,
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
    crashed' = false,
    cas_owner' = 0,
    adopt_owner' = 0,
    x5' = {
      trust: Map(1 -> TRUST_INTERNAL, 2 -> TRUST_INTERNAL), derived: Set(),
      mem_trust: TRUST_INTERNAL, mem_derived: false, retained_for: 0, msg_bots: Set(), auto_log: Set(), resumes: Set()
    }
  }

  action acquire(aid: int): bool = all {
    not(crashed),
    not(tree_quarantined),
    tree_owner == 0,
    live_writer == 0,
    x5.retained_for == 0,       // v2.2（B10）: 为中断保留的工作区不重新分配
    att_state.get(aid) == S_QUEUED,
    tree_owner' = aid,
    live_writer' = aid,
    att_state' = att_state.set(aid, S_EXEC),
    tree_quarantined' = tree_quarantined, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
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
    writeback_ext_count' = writeback_ext_count, crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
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
    crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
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
    crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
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
    crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
  }

  // Git 引用 CAS（先推进外部引用并进入 Integrating 临界窗口）
  action git_cas_merge(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_READY,
    verified,
    ref_head == 1,
    cas_owner == 0,
    adopt_owner == 0,
    ref_head' = 2,
    att_state' = att_state.set(aid, S_INTEGRATING),
    tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed,
    cas_owner' = aid,
    x5' = x5, adopt_owner' = adopt_owner
  }

  // F10: 非代码采纳与未决 Git CAS 严格互斥
  action adopt_non_code(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_EXEC or att_state.get(aid) == S_WAIT_HUMAN,
    cas_owner == 0,
    adopt_owner == 0,
    ref_head == 1,
    not(att_state.get(1) == S_INTEGRATING or att_state.get(2) == S_INTEGRATING),
    x5' = x5, adopt_owner' = aid,
    att_state' = att_state.set(aid, S_INTEGRATED),
    tree_owner' = if (tree_owner == aid) 0 else tree_owner,
    live_writer' = if (live_writer == aid) 0 else live_writer,
    tree_quarantined' = tree_quarantined,
    heavy_owner' = heavy_owner, token_issued' = token_issued, token_spent' = token_spent,
    verified' = verified, ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed, cas_owner' = cas_owner
  }

  // WAL 提交合并并建立独立回写 Intent
  action record_merge_and_intent(aid: int): bool = all {
    not(crashed),
    ref_head == 2,
    aid == cas_owner,
    verified,
    not(wal_merge_committed),
    wal_merge_committed' = true,
    writeback_phase' = "Intent",
    att_state' = att_state.set(aid, S_INTEGRATED),
    tree_owner' = 0,
    live_writer' = 0,
    tree_quarantined' = tree_quarantined, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, writeback_ext_count' = writeback_ext_count, crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
  }

  action dispatch_writeback: bool = all {
    not(crashed),
    writeback_phase == "Intent",
    writeback_phase' = "Dispatching",
    writeback_ext_count' = writeback_ext_count + 1,
    att_state' = att_state, tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner, token_issued' = token_issued,
    token_spent' = token_spent, verified' = verified, ref_head' = ref_head,
    wal_merge_committed' = wal_merge_committed, crashed' = crashed,
    cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
  }

  action crash: bool = all {
    not(crashed),
    crashed' = true,
    att_state' = att_state, tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, heavy_owner' = heavy_owner, token_issued' = token_issued,
    token_spent' = token_spent, verified' = verified, ref_head' = ref_head,
    wal_merge_committed' = wal_merge_committed, writeback_phase' = writeback_phase,
    writeback_ext_count' = writeback_ext_count, cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
  }

  // 崩溃恢复: 保留未知重载许可容量、隔离残留写者树、对账已推进 Git CAS 与未知回写
  action recover: bool = all {
    crashed,
    crashed' = false,
    tree_quarantined' = if (live_writer != 0) true else tree_quarantined,
    tree_owner' = if (live_writer != 0) 0 else tree_owner,
    wal_merge_committed' = if (ref_head == 2 and verified) true else wal_merge_committed,
    writeback_phase' =
      if (writeback_phase == "Dispatching") "Unknown"
      else if (ref_head == 2 and verified and not(wal_merge_committed) and writeback_phase == "None") "Intent"
      else writeback_phase,
    // v2.1: 真实引用已推进而 WAL 未提交时，把推进引用的尝试补记为 Integrated
    att_state' =
      if (ref_head == 2 and verified and not(wal_merge_committed) and cas_owner != 0)
        att_state.set(cas_owner, S_INTEGRATED)
      else att_state,
    live_writer' = live_writer, heavy_owner' = heavy_owner,
    token_issued' = token_issued, token_spent' = token_spent, verified' = verified,
    ref_head' = ref_head, writeback_ext_count' = writeback_ext_count, cas_owner' = cas_owner,
    x5' = x5, adopt_owner' = adopt_owner
  }

  // ===== v2.2 动作 =====
  action keep_auth_merge = all {
    heavy_owner' = heavy_owner, token_issued' = token_issued, token_spent' = token_spent,
    verified' = verified, ref_head' = ref_head, wal_merge_committed' = wal_merge_committed,
    writeback_phase' = writeback_phase, writeback_ext_count' = writeback_ext_count,
    crashed' = crashed, cas_owner' = cas_owner
  }
  action x5_step(n: X5): bool = all {
    not(crashed), x5' = n,
    att_state' = att_state, tree_owner' = tree_owner, tree_quarantined' = tree_quarantined,
    live_writer' = live_writer, adopt_owner' = adopt_owner, keep_auth_merge
  }

  // 注入: 尝试读取外部内容，ExecutionTrust 降为 UntrustedExternal
  action read_external(aid: int): bool = all {
    att_state.get(aid) == S_EXEC,
    x5_step({ ...x5, trust: x5.trust.set(aid, TRUST_EXTERNAL), derived: x5.derived.union(Set(aid)) })
  }
  // 持久记忆: 写入时记录作者信任，读取时按最低值折叠
  action write_memory(aid: int): bool = all {
    att_state.get(aid) == S_EXEC,
    val t = x5.trust.get(aid)
    x5_step({ ...x5,
      mem_trust: if (t < x5.mem_trust) t else x5.mem_trust,
      mem_derived: x5.mem_derived or x5.derived.contains(aid) })
  }
  action read_memory(aid: int): bool = all {
    att_state.get(aid) == S_EXEC,
    val t = x5.trust.get(aid)
    x5_step({ ...x5,
      trust: x5.trust.set(aid, if (x5.mem_trust < t) x5.mem_trust else t),
      derived: if (x5.mem_derived) x5.derived.union(Set(aid)) else x5.derived })
  }

  // Policy(ContinueTurn)
  action policy_continue(aid: int): bool = all {
    att_state.get(aid) == S_EXEC,
    x5.trust.get(aid) >= TRUST_INTERNAL,
    x5_step({ ...x5, auto_log: x5.auto_log.union(Set({
      aid: aid, kind: "ContinueTurn", trust: x5.trust.get(aid), derived: x5.derived.contains(aid) })) })
  }
  // Policy(CompleteNonCode): 与未决 Git CAS 互斥
  action policy_complete(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_EXEC,
    x5.trust.get(aid) >= TRUST_INTERNAL,
    cas_owner == 0, adopt_owner == 0, ref_head == 1,
    adopt_owner' = aid,
    att_state' = att_state.set(aid, S_INTEGRATED),
    tree_owner' = if (tree_owner == aid) 0 else tree_owner,
    live_writer' = if (live_writer == aid) 0 else live_writer,
    tree_quarantined' = tree_quarantined,
    x5' = { ...x5, auto_log: x5.auto_log.union(Set({
      aid: aid, kind: "CompleteNonCode", trust: x5.trust.get(aid), derived: x5.derived.contains(aid) })) },
    keep_auth_merge
  }

  // 中断: 旧写者已确认停止时才进入 Interrupted；现场保留
  action interrupt(aid: int): bool = all {
    not(crashed),
    att_state.get(aid) == S_EXEC,
    tree_owner == aid,
    live_writer == aid,
    att_state' = att_state.set(aid, S_INTERRUPTED),
    tree_owner' = 0, live_writer' = 0,
    x5' = { ...x5, retained_for: aid },
    tree_quarantined' = tree_quarantined, adopt_owner' = adopt_owner, keep_auth_merge
  }

  action human_message(bot: int): bool = x5_step({ ...x5, msg_bots: x5.msg_bots.union(Set(bot)) })

  def authorized(auth: str, caller: int, aid: int): bool =
    if (auth == "Human") true
    else if (auth == "Owner") owner_bot(aid) != 0 and caller == owner_bot(aid) and x5.msg_bots.contains(caller)
    else x5.trust.get(aid) >= TRUST_INTERNAL

  // 续接: caller 是发起请求的 Bot；归属者附带文本的信任按最低值折叠
  action resume(aid: int, auth: str, caller: int): bool = {
    val new_state = att_state.set(aid, S_EXEC)
    all {
      not(crashed),
      att_state.get(aid) == S_INTERRUPTED,
      x5.retained_for == aid,
      not(tree_quarantined), tree_owner == 0, live_writer == 0,
      authorized(auth, caller, aid),
      att_state' = new_state,
      tree_owner' = aid, live_writer' = aid,
      x5' = { ...x5, retained_for: 0, resumes: x5.resumes.union(Set({
        target: aid, auth: auth, caller: caller, authorized: authorized(auth, caller, aid),
        others_same: Set(1, 2).forall(i => i == aid or new_state.get(i) == att_state.get(i)) })) },
      tree_quarantined' = tree_quarantined, adopt_owner' = adopt_owner, keep_auth_merge
    }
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
    adopt_non_code(aid),
    nondet aid = oneOf(Set(1, 2))
    record_merge_and_intent(aid),
    dispatch_writeback,
    crash,
    recover,
    nondet aid = oneOf(Set(1, 2))
    read_external(aid),
    nondet aid = oneOf(Set(1, 2))
    write_memory(aid),
    nondet aid = oneOf(Set(1, 2))
    read_memory(aid),
    nondet aid = oneOf(Set(1, 2))
    policy_continue(aid),
    nondet aid = oneOf(Set(1, 2))
    policy_complete(aid),
    nondet aid = oneOf(Set(1, 2))
    interrupt(aid),
    nondet b = oneOf(Set(1, 2))
    human_message(b),
    nondet aid = oneOf(Set(1, 2))
    nondet au = oneOf(Set("Human", "Owner", "Self"))
    nondet cl = oneOf(Set(1, 2))
    resume(aid, au, cl)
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

  // 场景 4 (v2.1): Git CAS 已推进、WAL 未提交时崩溃 → 恢复按真实引用补记
  run test_crash_between_cas_and_wal_reconciles = {
    init
      .then(acquire(1))
      .then(start_verify(1))
      .then(pass_verify(1))
      .then(git_cas_merge(1))
      .then(crash)
      .then(recover)
      .expect(and {
        wal_merge_committed,
        cas_owner == 1,
        att_state.get(1) == S_INTEGRATED,
        writeback_phase == "Intent",
        inv_cross_domain_all
      })
  }

  // 场景 5 (v2.1): 崩溃窗口本身可达（真实引用已推进、WAL 未提交）
  run test_cas_wal_window_reachable = {
    init
      .then(acquire(1))
      .then(start_verify(1))
      .then(pass_verify(1))
      .then(git_cas_merge(1))
      .expect(and {
        ref_head == 2,
        not(wal_merge_committed),
        cas_owner == 1,
        att_state.get(1) == S_INTEGRATING,
        inv_cross_domain_all
      })
  }

  // 场景 5b (v2.1 / F10): 无未决 CAS 时可非代码采纳
  run test_adopt_non_code_when_no_cas = {
    init
      .then(acquire(1))
      .then(adopt_non_code(1))
      .expect(and {
        adopt_owner == 1,
        cas_owner == 0,
        ref_head == 1,
        att_state.get(1) == S_INTEGRATED,
        inv_cross_domain_all
      })
  }

  // 场景 6 (v2.1): 无崩溃的正常路径，CAS 与 WAL 提交依次完成
  run test_cas_then_wal_commit = {
    init
      .then(acquire(1))
      .then(start_verify(1))
      .then(pass_verify(1))
      .then(git_cas_merge(1))
      .then(record_merge_and_intent(1))
      .expect(and {
        wal_merge_committed,
        att_state.get(1) == S_INTEGRATED,
        tree_owner == 0,
        inv_cross_domain_all
      })
  }

  // 场景 7 (v2.2): 注入之后自主动作不可执行，人类采纳仍然可行
  run test_injection_disables_auto_continue = {
    init.then(acquire(1)).then(policy_continue(1)).then(read_external(1)).then(policy_continue(1)).fail()
  }
  run test_injection_disables_auto_complete = {
    init.then(acquire(1)).then(read_external(1)).then(policy_complete(1)).fail()
  }
  run test_tainted_attempt_still_adoptable_by_human = {
    init
      .then(acquire(1))
      .then(read_external(1))
      .then(adopt_non_code(1))
      .expect(and { adopt_owner == 1, x5.auto_log == Set(), inv_cross_domain_all })
  }

  // 场景 8 (v2.2): 污点尝试写入记忆，另一个尝试读取后同样失去自主动作（记忆洗白不成立）
  run test_memory_laundering_blocked = {
    init
      .then(acquire(1))
      .then(read_external(1))
      .then(write_memory(1))
      .then(adopt_non_code(1))
      .then(acquire(2))
      .then(policy_continue(2))
      .then(read_memory(2))
      .expect(and { x5.trust.get(2) == TRUST_EXTERNAL, x5.derived == Set(1, 2), inv_cross_domain_all })
      .then(policy_continue(2))
      .fail()
  }

  // 场景 9 (v2.2): 尝试 2 中断后由归属 Bot 续接；尝试 1 不变，保留的工作区期间不能被它取得
  run test_interrupt_owner_resume_sibling_unchanged = {
    init
      .then(acquire(2))
      .then(interrupt(2))
      .expect(and { x5.retained_for == 2, att_state.get(1) == S_QUEUED, inv_cross_domain_all })
      .then(human_message(1))
      .then(resume(2, "Owner", 1))
      .expect(and {
        att_state.get(2) == S_EXEC, tree_owner == 2, att_state.get(1) == S_QUEUED, inv_cross_domain_all
      })
  }
  run test_retained_workspace_not_reassigned = {
    init.then(acquire(2)).then(interrupt(2)).then(acquire(1)).fail()
  }
  run test_nonowner_resume_refused = {
    init.then(acquire(2)).then(interrupt(2)).then(human_message(2)).then(resume(2, "Owner", 2)).fail()
  }
  // 场景 10 (v2.2): 污点尝试中断后自身不能续接；中断期间崩溃恢复不丢失保留的现场
  run test_tainted_self_resume_refused = {
    init.then(acquire(1)).then(read_external(1)).then(interrupt(1)).then(resume(1, "Self", 1)).fail()
  }
  run test_crash_while_interrupted_keeps_site = {
    init
      .then(acquire(1))
      .then(interrupt(1))
      .then(crash)
      .then(recover)
      .then(resume(1, "Human", 0))
      .expect(and { att_state.get(1) == S_EXEC, tree_owner == 1, not(tree_quarantined), inv_cross_domain_all })
  }
}
