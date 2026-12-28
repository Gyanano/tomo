// G6 反向守卫变异检验（8 条必须全部被 Quint 检出反例！）
module mut_1_gc_drop_live_writer {
  var tree_owner: int
  var live_writers: int
  var deleted_with_writer: bool
  val inv = not(deleted_with_writer)
  action init = all { tree_owner' = 0, live_writers' = 1, deleted_with_writer' = false }
  // 故意删除 live_writers == 0 守卫
  action bad_gc = all { tree_owner == 0, deleted_with_writer' = (live_writers > 0), tree_owner' = tree_owner, live_writers' = live_writers }
  action step = bad_gc
}

module mut_2_artifact_overwrite {
  var content: int
  var initial_content: int
  val inv = content == initial_content
  action init = all { content' = 11, initial_content' = 11 }
  // 故意删除 expected_parent / non-overwrite 守卫
  action bad_overwrite = all { content' = 22, initial_content' = initial_content }
  action step = bad_overwrite
}

module mut_3_token_drop_req_epoch {
  var tok_req: int
  var cur_req: int
  var mismatch_consumed: bool
  val inv = not(mismatch_consumed)
  action init = all { tok_req' = 10, cur_req' = 20, mismatch_consumed' = false }
  // 故意删除 request_id 匹配守卫
  action bad_consume = all { mismatch_consumed' = (tok_req != cur_req), tok_req' = tok_req, cur_req' = cur_req }
  action step = bad_consume
}

module mut_4_parent_ratchet_no_meet {
  var parent_cap: Set[int]
  var child_cap: Set[int]
  val inv = child_cap.subseteq(parent_cap)
  action init = all { parent_cap' = Set(1, 2), child_cap' = Set(1, 2) }
  // 故意删除子权限与新父权限求交（复现 Astra 671 组反例）
  action bad_ratchet = all { parent_cap' = Set(1), child_cap' = child_cap }
  action step = bad_ratchet
}

module mut_5_scoped_grant_forbidden {
  var used_forbidden: bool
  val inv = not(used_forbidden)
  action init = all { used_forbidden' = false }
  // 故意删除 FORBIDDEN_SCOPED 守卫
  action bad_scoped = all { used_forbidden' = true }
  action step = bad_scoped
}

module mut_6_v1_zero_verify_merge {
  var verified: bool
  var merged_unverified: bool
  val inv = not(merged_unverified)
  // 复现 v1.0 缺陷：init 跳过验证直接赋予合并资格
  action init = all { verified' = false, merged_unverified' = false }
  action bad_merge = all { merged_unverified' = not(verified), verified' = verified }
  action step = bad_merge
}

module mut_7_unknown_blind_retry {
  var phase: str
  var exec_count: int
  val inv = exec_count <= 1
  action init = all { phase' = "Unknown", exec_count' = 1 }
  // 故意允许 Unknown 直接重试
  action bad_retry = all { phase == "Unknown", phase' = "Dispatching", exec_count' = exec_count + 1 }
  action step = bad_retry
}

module mut_8_projector_drop_dedup {
  var proj_cursor: int
  var proj_sum: int
  val inv = proj_sum == proj_cursor * (proj_cursor + 1) / 2
  action init = all { proj_cursor' = 1, proj_sum' = 1 }
  // 故意丢弃游标去重检查，重复应用 delta(1)
  action bad_redeliver = all { proj_cursor' = proj_cursor, proj_sum' = proj_sum + 1 }
  action step = bad_redeliver
}

// ===== v2.1 新增 5 条守卫删除变异 =====
// 每条变异的不变量使用它对应的 v2.1 子引理名称。
// `specs/run-phase0.sh` 按这个名称运行，并核对输出里的"不变量被违反"标记（A05）。

// T7.4: adopt_with_diff
module mut_9_adopt_with_diff {
  var base_tree: int
  var cand_tree: int
  var completion_kind: str
  var adopt_ref_delta: int
  val inv_t7_noncode_adoption_zero_diff =
    (completion_kind == "NonCodeDecision") implies (cand_tree == base_tree and adopt_ref_delta == 0)
  action init = all { base_tree' = 500, cand_tree' = 501, completion_kind' = "None", adopt_ref_delta' = 0 }
  // 故意删除 cand_tree == base_tree 守卫：带差异的候选被当作非代码决策采纳
  action bad_adopt = all {
    completion_kind' = "NonCodeDecision",
    base_tree' = base_tree, cand_tree' = cand_tree, adopt_ref_delta' = adopt_ref_delta
  }
  action step = bad_adopt
}

// T8.3: deferred_relaunch_active
module mut_10_deferred_relaunch_active {
  var phase: str
  var claims: int
  var active_attempts: int
  val inv_t8_deferred_once = claims <= 1 and active_attempts <= 1
  action init = all { phase' = "Launched", claims' = 1, active_attempts' = 1 }
  // 故意删除 phase == Pending 守卫：恢复之后对已 Launched 的工单再次认领并派发
  action bad_reclaim = all {
    phase' = "Launched", claims' = claims + 1, active_attempts' = active_attempts + 1
  }
  action step = bad_reclaim
}

// T4.4: taint_dropped
module mut_11_taint_dropped {
  var upstream_trust: int
  var declared_trust: int
  var creation_trust: int
  val inv_t4_taint_monotone =
    creation_trust <= declared_trust and creation_trust <= upstream_trust
  action init = all { upstream_trust' = 0, declared_trust' = 2, creation_trust' = 0 }
  // 故意删除"与上游取最小值"：creation_trust 直接取声明信任，上游污点丢失
  action bad_recompute = all {
    creation_trust' = declared_trust,
    upstream_trust' = upstream_trust, declared_trust' = declared_trust
  }
  action step = bad_recompute
}

// T9.5: sibling_cancel_no_resolve
module mut_12_sibling_cancel_no_resolve {
  var sibling_state: str
  var open_attn: Set[int]
  val inv_t9_attention_closure =
    (sibling_state == "Cancelled") implies (open_attn.size() == 0)
  action init = all { sibling_state' = "Executing", open_attn' = Set(3) }
  // 故意删除兄弟尝试被取消时的 AttentionResolved
  action bad_cancel = all { sibling_state' = "Cancelled", open_attn' = open_attn }
  action step = bad_cancel
}

// T4.5: stale_repo_instance
module mut_13_stale_repo_instance {
  var kernel_repo: int
  var protected_state: int
  var applied_req_repo: int
  var applied_k_repo: int
  val inv_t4_repo_instance_bound = applied_req_repo == applied_k_repo
  action init = all { kernel_repo' = 8, protected_state' = 40, applied_req_repo' = 8, applied_k_repo' = 8 }
  // 故意删除 repo_instance_id 匹配守卫：携带旧实例 7 的请求被接受并改写受保护状态
  action bad_apply = all {
    protected_state' = 41,
    applied_req_repo' = 7,
    applied_k_repo' = kernel_repo,
    kernel_repo' = kernel_repo
  }
  action step = bad_apply
}
