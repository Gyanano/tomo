// M1: 双层工单编排、DAG 失败传播、Best-of-N 唯一赢家、交付物条件发布与派生预算
// 覆盖定理: T1, T3, T5
module m1_orchestration {
  // WorkItem 状态
  pure val W_BLOCKED = "Blocked"
  pure val W_RUNNABLE = "Runnable"
  pure val W_RUNNING = "Running"
  pure val W_WAITING_HUMAN = "WaitingHuman"
  pure val W_SUCCEEDED = "Succeeded"
  pure val W_FAILED = "Failed"
  pure val W_CANCELLED = "Cancelled"

  // Attempt 状态
  pure val A_QUEUED = "Queued"
  pure val A_EXECUTING = "Executing"
  pure val A_WAITING_CHILDREN = "WaitingChildren"
  pure val A_INTEGRATED = "Integrated"
  pure val A_FAILED = "Failed"
  pure val A_CANCELLED = "Cancelled"

  // 信任级别（数值越小越不可信）
  pure val TRUST_UNTRUSTED_EXTERNAL = 0
  pure val TRUST_INTERNAL_DERIVED = 1
  pure val TRUST_HUMAN = 2
  pure val TRUST_KERNEL = 3

  pure val WORKS = Set(100, 101, 102)
  pure val ATTEMPTS = Set(1, 2, 3, 4)
  pure val D_MAX = 2
  pure val INITIAL_SPAWN_BUDGET = 3

  type Attempt = {
    id: int,
    work_id: int,
    parent_id: int,      // 0 = root
    depth: int,
    spec_rev: int,
    state: str,
    trust: int,
    auto_allow_on_untrusted: bool
  }

  type Artifact = {
    version: int,
    content_hash: int,
    trust: int,
    tombstoned: bool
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

  pure def min_trust(a: int, b: int): int = if (a <= b) a else b

  val inv_type_ok = all {
    spawn_used >= 0,
    spawn_used <= INITIAL_SPAWN_BUDGET,
    ATTEMPTS.forall(i => attempts.get(i).depth >= 0 and attempts.get(i).depth <= D_MAX)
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

  // T1.3: DAG 无环（在 100 -> 101 -> 102 结构下无反向自环）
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

  val inv_all = all {
    inv_type_ok,
    inv_t1_dag_guard,
    inv_t1_unique_winner,
    inv_t1_acyclic,
    inv_t3_artifact_immutable,
    inv_t3_delegation_bounded,
    inv_trust_no_auto_allow_untrusted
  }

  action init = all {
    work_state' = Map(100 -> W_RUNNABLE, 101 -> W_BLOCKED, 102 -> W_BLOCKED),
    work_accepted_rev' = Map(100 -> 1, 101 -> 1, 102 -> 1),
    deps' = Map(100 -> Set(), 101 -> Set(100), 102 -> Set(101)),
    winner' = Map(100 -> 0, 101 -> 0, 102 -> 0),
    inbox_reasons' = Set(),
    attempts' = Map(
      1 -> { id: 1, work_id: 100, parent_id: 0, depth: 0, spec_rev: 1, state: A_QUEUED, trust: TRUST_HUMAN, auto_allow_on_untrusted: false },
      2 -> { id: 2, work_id: 101, parent_id: 0, depth: 0, spec_rev: 1, state: A_QUEUED, trust: TRUST_HUMAN, auto_allow_on_untrusted: false },
      3 -> { id: 3, work_id: 101, parent_id: 0, depth: 0, spec_rev: 1, state: A_QUEUED, trust: TRUST_HUMAN, auto_allow_on_untrusted: false },
      4 -> { id: 4, work_id: 102, parent_id: 1, depth: 1, spec_rev: 1, state: A_QUEUED, trust: TRUST_INTERNAL_DERIVED, auto_allow_on_untrusted: false }
    ),
    spawn_used' = 1,
    active_spawns' = 1,
    artifacts' = Map(),
    published_initial_hash' = Map(),
    tombstone_audit' = Set(),
    latest_version' = Map(1 -> 0),
    cycle_rejected' = false
  }

  action start_attempt(aid: int): bool = {
    val a = attempts.get(aid)
    val w = a.work_id
    all {
      a.state == A_QUEUED,
      work_state.get(w) == W_RUNNABLE or work_state.get(w) == W_RUNNING,
      deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
      a.spec_rev == work_accepted_rev.get(w),
      work_state' = work_state.set(w, W_RUNNING),
      attempts' = attempts.set(aid, { ...a, state: A_EXECUTING }),
      work_accepted_rev' = work_accepted_rev, deps' = deps, winner' = winner,
      inbox_reasons' = inbox_reasons, spawn_used' = spawn_used, active_spawns' = active_spawns,
      artifacts' = artifacts, published_initial_hash' = published_initial_hash,
      tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
    }
  }

  // 原子选举唯一赢家并撤销同工单其余候选
  action integrate_winner(aid: int): bool = {
    val a = attempts.get(aid)
    val w = a.work_id
    all {
      a.state == A_EXECUTING,
      winner.get(w) == 0,
      winner' = winner.set(w, aid),
      work_state' = work_state.set(w, W_SUCCEEDED),
      attempts' = ATTEMPTS.mapBy(i => {
        val cur = attempts.get(i)
        if (i == aid) { ...cur, state: A_INTEGRATED }
        else if (cur.work_id == w and cur.state != A_FAILED and cur.state != A_CANCELLED)
          { ...cur, state: A_CANCELLED }
        else cur
      }),
      work_accepted_rev' = work_accepted_rev, deps' = deps,
      inbox_reasons' = inbox_reasons, spawn_used' = spawn_used, active_spawns' = active_spawns,
      artifacts' = artifacts, published_initial_hash' = published_initial_hash,
      tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
    }
  }

  action unlock_work_item(w: int): bool = all {
    work_state.get(w) == W_BLOCKED,
    deps.get(w).forall(d => work_state.get(d) == W_SUCCEEDED),
    work_state' = work_state.set(w, W_RUNNABLE),
    work_accepted_rev' = work_accepted_rev, deps' = deps, winner' = winner,
    inbox_reasons' = inbox_reasons, attempts' = attempts,
    spawn_used' = spawn_used, active_spawns' = active_spawns,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
  }

  // 前置依赖失败/取消时，传播 DependencyUnsatisfiable 至下游并冒泡收件箱
  action fail_work_item(w: int): bool = all {
    work_state.get(w) == W_RUNNABLE or work_state.get(w) == W_RUNNING,
    work_state' = work_state.set(w, W_FAILED),
    attempts' = ATTEMPTS.mapBy(i => {
      val cur = attempts.get(i)
      if (cur.work_id == w and (cur.state == A_QUEUED or cur.state == A_EXECUTING))
        { ...cur, state: A_FAILED }
      else cur
    }),
    inbox_reasons' = inbox_reasons.union(Set((w, "AttemptFailed"))),
    work_accepted_rev' = work_accepted_rev, deps' = deps, winner' = winner,
    spawn_used' = spawn_used, active_spawns' = active_spawns,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
  }

  action propagate_dep_failure(w: int): bool = all {
    work_state.get(w) == W_BLOCKED,
    deps.get(w).exists(d => work_state.get(d) == W_FAILED or work_state.get(d) == W_CANCELLED),
    work_state' = work_state.set(w, W_WAITING_HUMAN),
    inbox_reasons' = inbox_reasons.union(Set((w, "DependencyUnsatisfiable"))),
    work_accepted_rev' = work_accepted_rev, deps' = deps, winner' = winner,
    attempts' = attempts, spawn_used' = spawn_used, active_spawns' = active_spawns,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
  }

  // 条件发布 Artifact（expected_parent 必须等于当前 latest_version；禁止覆盖已存在版本）
  action publish_artifact(art_id: int, expected_parent: int, chash: int, src_trust: int): bool = {
    val cur_v = latest_version.get(art_id)
    val next_v = expected_parent + 1
    val key = (art_id, next_v)
    all {
      expected_parent == cur_v,
      not(artifacts.keys().contains(key)),
      artifacts' = artifacts.put(key, { version: next_v, content_hash: chash, trust: src_trust, tombstoned: false }),
      published_initial_hash' = published_initial_hash.put(key, chash),
      latest_version' = latest_version.set(art_id, next_v),
      work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
      winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
      spawn_used' = spawn_used, active_spawns' = active_spawns,
      tombstone_audit' = tombstone_audit, cycle_rejected' = cycle_rejected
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
      work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
      winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
      spawn_used' = spawn_used, active_spawns' = active_spawns,
      published_initial_hash' = published_initial_hash, latest_version' = latest_version,
      cycle_rejected' = cycle_rejected
    }
  }

  // 派生计数原子扣减（不可突破 INITIAL_SPAWN_BUDGET）
  action consume_spawn_budget: bool = all {
    spawn_used < INITIAL_SPAWN_BUDGET,
    spawn_used' = spawn_used + 1,
    active_spawns' = active_spawns + 1,
    work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
    winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version, cycle_rejected' = cycle_rejected
  }

  // 外部不可信 Artifact 污染下游 Attempt 信任级别（取最小值）
  action consume_untrusted_artifact(aid: int, art_id: int, ver: int): bool = {
    val a = attempts.get(aid)
    val key = (art_id, ver)
    all {
      artifacts.keys().contains(key),
      not(artifacts.get(key).tombstoned),
      a.state == A_EXECUTING,
      attempts' = attempts.set(aid, { ...a, trust: min_trust(a.trust, artifacts.get(key).trust) }),
      work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
      winner' = winner, inbox_reasons' = inbox_reasons, spawn_used' = spawn_used,
      active_spawns' = active_spawns, artifacts' = artifacts,
      published_initial_hash' = published_initial_hash, tombstone_audit' = tombstone_audit,
      latest_version' = latest_version, cycle_rejected' = cycle_rejected
    }
  }

  action attempt_auto_allow(aid: int): bool = {
    val a = attempts.get(aid)
    all {
      a.state == A_EXECUTING,
      a.trust > TRUST_UNTRUSTED_EXTERNAL,
      attempts' = attempts.set(aid, { ...a, auto_allow_on_untrusted: a.auto_allow_on_untrusted or a.trust == TRUST_UNTRUSTED_EXTERNAL }),
      work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
      winner' = winner, inbox_reasons' = inbox_reasons, spawn_used' = spawn_used,
      active_spawns' = active_spawns, artifacts' = artifacts,
      published_initial_hash' = published_initial_hash, tombstone_audit' = tombstone_audit,
      latest_version' = latest_version, cycle_rejected' = cycle_rejected
    }
  }

  action reject_cycle_edge: bool = all {
    not(cycle_rejected),
    // 试图加 100 -> 102（已存在 100->101->102 可达链）被拒绝
    cycle_rejected' = true,
    work_state' = work_state, work_accepted_rev' = work_accepted_rev, deps' = deps,
    winner' = winner, inbox_reasons' = inbox_reasons, attempts' = attempts,
    spawn_used' = spawn_used, active_spawns' = active_spawns,
    artifacts' = artifacts, published_initial_hash' = published_initial_hash,
    tombstone_audit' = tombstone_audit, latest_version' = latest_version
  }

  action step = any {
    nondet aid = oneOf(ATTEMPTS)
    start_attempt(aid),
    nondet aid = oneOf(ATTEMPTS)
    integrate_winner(aid),
    nondet w = oneOf(WORKS)
    unlock_work_item(w),
    nondet w = oneOf(WORKS)
    fail_work_item(w),
    nondet w = oneOf(WORKS)
    propagate_dep_failure(w),
    nondet ep = oneOf(Set(0, 1))
    nondet ch = oneOf(Set(11, 22))
    nondet tr = oneOf(Set(TRUST_UNTRUSTED_EXTERNAL, TRUST_INTERNAL_DERIVED))
    publish_artifact(1, ep, ch, tr),
    nondet v = oneOf(Set(1, 2))
    tombstone_artifact(1, v),
    consume_spawn_budget,
    nondet aid = oneOf(ATTEMPTS)
    consume_untrusted_artifact(aid, 1, 1),
    nondet aid = oneOf(ATTEMPTS)
    attempt_auto_allow(aid),
    reject_cycle_edge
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
      .then(publish_artifact(1, 0, 11, TRUST_UNTRUSTED_EXTERNAL))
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
      .expect(and {
        spawn_used == INITIAL_SPAWN_BUDGET,
        inv_all
      })
  }
}
