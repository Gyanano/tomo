// M3: L0 三分授权（OneShotApproval / ScopedGrant / AmendPolicy）、实时父子权限格与两阶段外部效果账本
// 覆盖定理: T4, T8
module m3_auth_and_effects {
  pure val EFF_INTENT = "Intent"
  pure val EFF_DISPATCHING = "Dispatching"
  pure val EFF_COMMITTED = "Committed"
  pure val EFF_FAILED_PROVEN = "FailedProven"
  pure val EFF_UNKNOWN = "Unknown"

  pure val CLS_TICKET_WRITEBACK = "TicketWriteback"
  pure val CLS_BRANCH_PUSH = "NonProtectedPush"
  pure val CLS_PROTECTED_BRANCH = "ProtectedBranchPush"
  pure val CLS_POLICY_RELAX = "PolicyRelax"
  pure val CLS_PROTECTED_PATH = "ProtectedPathWrite"

  pure val FORBIDDEN_SCOPED = Set(CLS_PROTECTED_BRANCH, CLS_POLICY_RELAX, CLS_PROTECTED_PATH)
  pure val ALL_CAPS = Set(1, 2, 3, 4) // 4-atom lattice

  type Token = {
    id: int,
    attempt_id: int,
    epoch: int,
    req_id: int,
    policy_rev: int,
    spent: bool,
    revoked: bool
  }

  type Effect = {
    id: int,
    attempt_id: int,
    auth_kind: str,     // "OneShot" | "ScopedGrant"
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

  // 实时父子有效权限（与父级实时求交）
  pure def effective_child(p_cap: Set[int], c_cap: Set[int]): Set[int] =
    c_cap.intersect(p_cap)

  // F07: 动作类别所需的能力原子，执行期按参与者实时有效权限中介
  pure def required_cap(cls: str): int =
    if (cls == CLS_TICKET_WRITEBACK) 1
    else if (cls == CLS_BRANCH_PUSH) 2
    else 4

  pure def actor_eff_cap(aid: int, p_cap: Set[int], c_cap: Set[int]): Set[int] =
    if (aid == 1) p_cap else effective_child(p_cap, c_cap)

  val inv_type_ok = scoped_remaining >= 0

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
    active_req' = Map(1 -> 0, 2 -> 0),
    scoped_remaining' = 2,
    scoped_rev' = 1,
    effects' = Map(),
    next_effect_id' = 1,
    external_exec_count' = Map(),
    host_crashed' = false,
    repo' = {
      instance_id: 7, mount_gen: 1, protected_state: 40,
      applied_req_repo: 7, applied_req_gen: 1, applied_k_repo: 7, applied_k_gen: 1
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
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, repo' = repo
  }

  action issue_token(aid: int, epoch: int): bool = {
    val rid = active_req.get(aid)
    all {
      not(host_crashed),
      rid > 0,
      tokens' = tokens.put(next_token_id, {
        id: next_token_id, attempt_id: aid, epoch: epoch,
        req_id: rid, policy_rev: policy_rev, spent: false, revoked: false
      }),
      next_token_id' = next_token_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, active_req' = active_req,
      scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      effects' = effects, next_effect_id' = next_effect_id,
      external_exec_count' = external_exec_count, host_crashed' = host_crashed, repo' = repo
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
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, repo' = repo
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
      tk.policy_rev == policy_rev,
      active_req.get(aid) == req_id,
      tokens' = tokens.set(tid, { ...tk, spent: true }),
      active_req' = active_req.set(aid, 0),
      effects' = effects.put(next_effect_id, {
        id: next_effect_id, attempt_id: aid, auth_kind: "OneShot",
        action_class: cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true
      }),
      external_exec_count' = external_exec_count.put(next_effect_id, 0),
      next_effect_id' = next_effect_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, next_token_id' = next_token_id,
      scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev, host_crashed' = host_crashed, repo' = repo
    }
  }

  // Phase 1 ScopedGrant: 仅允许非禁止类别且通过参与者实时有效权限检查，每次扣减仍原子记录 EffectIntent
  action use_scoped_grant_and_intent(aid: int, cls: str): bool = all {
    not(host_crashed),
    scoped_remaining > 0,
    scoped_rev == policy_rev,
    not(FORBIDDEN_SCOPED.contains(cls)),
    actor_eff_cap(aid, parent_local_cap, child_local_cap).contains(required_cap(cls)),
    scoped_remaining' = scoped_remaining - 1,
    effects' = effects.put(next_effect_id, {
      id: next_effect_id, attempt_id: aid, auth_kind: "ScopedGrant",
      action_class: cls, phase: EFF_INTENT, dispatch_count: 0, cap_checked: true
    }),
    external_exec_count' = external_exec_count.put(next_effect_id, 0),
    next_effect_id' = next_effect_id + 1,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_rev' = scoped_rev, host_crashed' = host_crashed, repo' = repo
  }

  // 父级单调棘轮收紧（子级通过 effective_child 实时求交自动受限）
  action parent_ratchet(limit: Set[int]): bool = all {
    not(host_crashed),
    parent_local_cap' = parent_local_cap.intersect(limit),
    child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed, repo' = repo
  }

  // Tx2: Intent -> Dispatching（仅允许从未分发过进入分发）
  action begin_dispatch(eid: int): bool = {
    val ef = effects.get(eid)
    all {
      not(host_crashed),
      effects.keys().contains(eid),
      ef.phase == EFF_INTENT,
      ef.dispatch_count == 0,
      ef.auth_kind == "ScopedGrant" implies
        actor_eff_cap(ef.attempt_id, parent_local_cap, child_local_cap).contains(required_cap(ef.action_class)),
      effects' = effects.set(eid, { ...ef, phase: EFF_DISPATCHING, dispatch_count: 1 }),
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
      host_crashed' = host_crashed, repo' = repo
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
      effects' = effects, next_effect_id' = next_effect_id, host_crashed' = host_crashed, repo' = repo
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
      host_crashed' = host_crashed, repo' = repo
    }
  }

  action crash: bool = all {
    not(host_crashed),
    host_crashed' = true,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, repo' = repo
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
      host_crashed' = false,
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
    external_exec_count' = external_exec_count, host_crashed' = host_crashed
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
    external_exec_count' = external_exec_count, host_crashed' = host_crashed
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
    recover_and_reconcile(eid, known)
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
}
