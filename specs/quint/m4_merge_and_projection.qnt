// M4: 串行合并队列（队首集成权 + 四值验证 + 权威 CAS）与 CQRS 游标前缀投影
// 覆盖定理: T5, T7, T9
module m4_merge_and_projection {
  pure val S_QUEUED = "Queued"
  pure val S_VERIFYING = "Verifying"
  pure val S_READY = "ReadyToMerge"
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

  var target_head: int
  var queue_head: int              // 队首持有集成权（0=空）
  var cands: int -> Cand
  var merge_log: Set[(int, int, int, int, str)] // (id, old_oid, new_oid, verified_cand, verify_outcome)
  var inbox: Set[(int, str)]

  // CQRS 投影状态（模拟事件前缀 0..log_len，与游标去重）
  var log_len: int
  var proj_cursor: int
  var proj_sum: int                // 等价于 1..proj_cursor 之和（确定性折叠目标）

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
    refs.kernel_ref_writes == merge_log.size(),
    merge_log.forall(m => m._5 == V_PASSED and m._3 == m._4 and m._2 != m._3),
    CANDS.forall(i => {
      val c = cands.get(i)
      c.state == S_READY implies c.verified_tree == c.tree_oid
    }),
    refs.kernel_ref_writes > 0 implies merge_log.exists(m => m._4 == refs.last_kernel_head and m._5 == V_PASSED)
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

  val inv_all = all {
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
    proj_sum' = 0
  }

  action begin_verify_head(cid: int): bool = {
    val c = cands.get(cid)
    all {
      queue_head == cid,
      c.state == S_QUEUED,
      cands' = cands.set(cid, { ...c, state: S_VERIFYING, base_oid: target_head }),
      target_head' = target_head, queue_head' = queue_head, merge_log' = merge_log,
      inbox' = inbox, log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }

  action finish_verify(cid: int, outcome: str): bool = {
    val c = cands.get(cid)
    all {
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
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }

  // 候选内容被修改 → 原验证立即失效
  action mutate_candidate(cid: int, new_cand_oid: int): bool = {
    val c = cands.get(cid)
    all {
      c.state == S_READY,
      new_cand_oid != c.cand_oid,
      cands' = cands.set(cid, {
        ...c, state: S_QUEUED, cand_oid: new_cand_oid, tree_oid: new_cand_oid + 1000,
        verify: V_NONE, verified_base: 0, verified_cand: 0, verified_tree: 0
      }),
      target_head' = target_head, queue_head' = queue_head, merge_log' = merge_log,
      inbox' = inbox, log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
    }
  }

  // 权威引用 CAS 合并（仅队首 + V_PASSED + 基线/候选全匹配）
  action merge_cas_head(cid: int): bool = {
    val c = cands.get(cid)
    all {
      queue_head == cid,
      c.state == S_READY,
      c.verify == V_PASSED,
      c.verified_base == target_head,
      c.verified_cand == c.cand_oid,
      // v2.1（F11）: 验证证明同时绑定候选提交与候选树
      c.verified_tree == c.tree_oid,
      target_head' = c.verified_cand,
      merge_log' = merge_log.union(Set((cid, c.verified_base, c.cand_oid, c.verified_cand, c.verify))),
      cands' = cands.set(cid, { ...c, state: S_INTEGRATED }),
      queue_head' = if (cid < 3) cid + 1 else 0,
      log_len' = log_len + 1,
      refs' = { ...refs, head_tree: c.tree_oid, last_kernel_head: c.verified_cand, kernel_ref_writes: refs.kernel_ref_writes + 1 },
      inbox' = inbox, proj_cursor' = proj_cursor, proj_sum' = proj_sum
    }
  }

  // v2.1（E4 / F09）: 非代码采纳。候选树必须等于当前真实 HEAD 的树（零差异）；
  // 采纳不推进引用、不写合并日志
  action adopt_non_code(cid: int): bool = {
    val c = cands.get(cid)
    all {
      queue_head == cid,
      c.state == S_QUEUED,
      c.tree_oid == refs.head_tree,
      cands' = cands.set(cid, { ...c, state: S_INTEGRATED, base_tree: refs.head_tree }),
      queue_head' = if (cid < 3) cid + 1 else 0,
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
    refs' = { ...refs, head_tree: refs.head_tree + 100 },
    queue_head' = queue_head, cands' = cands, merge_log' = merge_log,
    inbox' = inbox, proj_cursor' = proj_cursor, proj_sum' = proj_sum
  }

  // 基线落后时消耗独立重验预算；耗尽转人工收件箱
  action rebase_or_exhaust(cid: int): bool = {
    val c = cands.get(cid)
    all {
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
      log_len' = log_len, proj_cursor' = proj_cursor, proj_sum' = proj_sum, refs' = refs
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
    merge_log' = merge_log, inbox' = inbox, log_len' = log_len, refs' = refs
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
    apply_delta(f, t)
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
}
