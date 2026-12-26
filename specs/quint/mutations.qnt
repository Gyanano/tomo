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
