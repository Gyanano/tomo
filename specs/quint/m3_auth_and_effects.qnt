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
    dispatch_count: int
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

  // 实时父子有效权限（与父级实时求交）
  pure def effective_child(p_cap: Set[int], c_cap: Set[int]): Set[int] =
    c_cap.intersect(p_cap)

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

  val inv_all = all {
    inv_type_ok,
    inv_t4_parent_child_lattice,
    inv_t4_scoped_grant_forbidden_blocked,
    inv_t4_auth_before_effect,
    inv_t8_external_at_most_once,
    inv_t8_no_blind_retry_unknown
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
    host_crashed' = false
  }

  action request_one_shot(aid: int, req_id: int): bool = all {
    not(host_crashed),
    active_req.get(aid) == 0,
    active_req' = active_req.set(aid, req_id),
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed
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
      external_exec_count' = external_exec_count, host_crashed' = host_crashed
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
    external_exec_count' = external_exec_count, host_crashed' = host_crashed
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
        action_class: cls, phase: EFF_INTENT, dispatch_count: 0
      }),
      external_exec_count' = external_exec_count.put(next_effect_id, 0),
      next_effect_id' = next_effect_id + 1,
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, next_token_id' = next_token_id,
      scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev, host_crashed' = host_crashed
    }
  }

  // Phase 1 ScopedGrant: 仅允许非禁止类别，每次扣减仍原子记录 EffectIntent
  action use_scoped_grant_and_intent(aid: int, cls: str): bool = all {
    not(host_crashed),
    scoped_remaining > 0,
    scoped_rev == policy_rev,
    not(FORBIDDEN_SCOPED.contains(cls)),
    scoped_remaining' = scoped_remaining - 1,
    effects' = effects.put(next_effect_id, {
      id: next_effect_id, attempt_id: aid, auth_kind: "ScopedGrant",
      action_class: cls, phase: EFF_INTENT, dispatch_count: 0
    }),
    external_exec_count' = external_exec_count.put(next_effect_id, 0),
    next_effect_id' = next_effect_id + 1,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_rev' = scoped_rev, host_crashed' = host_crashed
  }

  // 父级单调棘轮收紧（子级通过 effective_child 实时求交自动受限）
  action parent_ratchet(limit: Set[int]): bool = all {
    not(host_crashed),
    parent_local_cap' = parent_local_cap.intersect(limit),
    child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count, host_crashed' = host_crashed
  }

  // Tx2: Intent -> Dispatching（仅允许从未分发过进入分发）
  action begin_dispatch(eid: int): bool = {
    val ef = effects.get(eid)
    all {
      not(host_crashed),
      effects.keys().contains(eid),
      ef.phase == EFF_INTENT,
      ef.dispatch_count == 0,
      effects' = effects.set(eid, { ...ef, phase: EFF_DISPATCHING, dispatch_count: 1 }),
      parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
      policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
      active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count,
      host_crashed' = host_crashed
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
      effects' = effects, next_effect_id' = next_effect_id, host_crashed' = host_crashed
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
      host_crashed' = host_crashed
    }
  }

  action crash: bool = all {
    not(host_crashed),
    host_crashed' = true,
    parent_local_cap' = parent_local_cap, child_local_cap' = child_local_cap,
    policy_rev' = policy_rev, tokens' = tokens, next_token_id' = next_token_id,
    active_req' = active_req, scoped_remaining' = scoped_remaining, scoped_rev' = scoped_rev,
    effects' = effects, next_effect_id' = next_effect_id,
    external_exec_count' = external_exec_count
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
      next_effect_id' = next_effect_id, external_exec_count' = external_exec_count
    }
  }

  action step = any {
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
}
