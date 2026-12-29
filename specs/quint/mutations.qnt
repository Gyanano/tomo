// G6 反向守卫变异检验（v2.0 的 8 条、v2.1 的 5 条、v2.2 的 23 条必须全部被 Quint 检出反例！）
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

// ===== v2.2 新增守卫删除变异（docs/ade-spec.md §8.3.2） =====
// 注释里的编号对应 §8.3.2 的变异编号。

// S01: 依赖键表漏掉 Protected 节
module mut_14_deps_miss_protected {
  var proof_deps: Set[str]
  var issued: str -> int
  var current: str -> int
  val proof_valid = proof_deps.forall(k => issued.get(k) == current.get(k))
  val inv_policy_deps_sound = (issued.get("Protected") != current.get("Protected")) implies not(proof_valid)
  // 正确的依赖键表是 Set("Autonomy", "Protected")；故意漏掉 Protected
  action init = all {
    proof_deps' = Set("Autonomy"),
    issued' = Map("Autonomy" -> 1, "Protected" -> 1),
    current' = Map("Autonomy" -> 1, "Protected" -> 1)
  }
  action tighten_protected = all {
    current' = current.set("Protected", 2),
    proof_deps' = proof_deps, issued' = issued
  }
  action step = tighten_protected
}

// S02 / D16: 撤销规则时不改变 Rule(r) 节摘要，引用它的证明仍然有效
module mut_15_revoke_keeps_rule_digest {
  var rule_revoked: bool
  var issued_digest: int
  var rule_digest: int
  val inv_t4_revoked_rule_never_allows = rule_revoked implies (issued_digest != rule_digest)
  action init = all { rule_revoked' = false, issued_digest' = 1, rule_digest' = 1 }
  // 故意删除 rule_digest' = rule_digest + 1
  action bad_revoke = all { rule_revoked' = true, issued_digest' = issued_digest, rule_digest' = rule_digest }
  action step = bad_revoke
}

// S03: 候选证明绑定全局修订号，新建规则使无关候选失效
module mut_16_rule_create_invalidates_unrelated {
  var policy_rev: int
  var bound_rev: int
  var verify_section: int
  var bound_section: int
  val candidate_valid = bound_rev == policy_rev and bound_section == verify_section
  val inv_rule_create_preserves_unrelated = (bound_section == verify_section) implies candidate_valid
  action init = all { policy_rev' = 1, bound_rev' = 1, verify_section' = 1, bound_section' = 1 }
  // 新建规则只推进 policy_rev；故意让候选有效性读取 policy_rev
  action create_rule = all {
    policy_rev' = policy_rev + 1,
    bound_rev' = bound_rev, verify_section' = verify_section, bound_section' = bound_section
  }
  action step = create_rule
}

// S04: 非归属 Bot 续接成功
module mut_17_resume_not_owner {
  var att_state: str
  var parent_of_target: int
  var resumed_by: int
  val inv_t5_resume_authorized = (resumed_by != 0) implies (resumed_by == parent_of_target)
  action init = all { att_state' = "Interrupted", parent_of_target' = 1, resumed_by' = 0 }
  // 故意删除 Owns(o, t, s) 守卫：尝试 3 不是归属者
  action bad_resume = all {
    att_state == "Interrupted",
    att_state' = "Executing", resumed_by' = 3, parent_of_target' = parent_of_target
  }
  action step = bad_resume
}

// S05: 存在 Unknown 效果时续接成功
module mut_18_resume_with_unknown_effect {
  var att_state: str
  var effect_phase: str
  val inv_t5_resume_no_unresolved_effect = not(att_state == "Resumed" and effect_phase == "Unknown")
  action init = all { att_state' = "Interrupted", effect_phase' = "Unknown" }
  // 故意删除 UnresolvedEffects(t) 守卫
  action bad_resume = all { att_state == "Interrupted", att_state' = "Resumed", effect_phase' = effect_phase }
  action step = bad_resume
}

// S06: 续接关闭待批授权卡
module mut_19_resume_closes_approval {
  var att_state: str
  var open_items: Set[str]
  var approval_decided: bool
  val inv_t5_resume_keeps_approval = not(approval_decided) implies open_items.contains("Approval")
  action init = all {
    att_state' = "Interrupted", open_items' = Set("Interrupted", "Approval"), approval_decided' = false
  }
  // 正确写法只移除 "Interrupted"；故意清空全部注意力项
  action bad_resume = all {
    att_state == "Interrupted",
    att_state' = "Executing", open_items' = Set(), approval_decided' = approval_decided
  }
  action step = bad_resume
}

// S07: 非人类续接跳过退避
module mut_20_resume_skips_backoff {
  var clock: int
  var not_before: int
  var resumed_at: int
  val inv_t6_resume_backoff = (resumed_at >= 0) implies (resumed_at >= not_before)
  action init = all { clock' = 0, not_before' = 2, resumed_at' = -1 }
  // 故意删除 clock >= not_before 守卫
  action bad_resume = all { resumed_at < 0, resumed_at' = clock, clock' = clock, not_before' = not_before }
  action step = bad_resume
}

// S08: 中断连坐健康兄弟
module mut_21_interrupt_cancels_sibling {
  var target_state: str
  var sibling_state: str
  val inv_t5_interrupt_frame = (target_state == "Interrupted") implies (sibling_state == "Executing")
  action init = all { target_state' = "Executing", sibling_state' = "Executing" }
  // 故意把同一父尝试名下的兄弟一并取消
  action bad_interrupt = all { target_state' = "Interrupted", sibling_state' = "Cancelled" }
  action step = bad_interrupt
}

// S09: 续接守卫按 normalized_reason 分支。2 个运行只有原因不同，准入结果必须相同
module mut_22_resume_reads_reason {
  var reason_a: str
  var reason_b: str
  var admitted_a: bool
  var admitted_b: bool
  // 故意让守卫读取 observed.normalized_reason
  pure def bad_guard(reason: str): bool = reason == "RateLimited"
  val inv_t5_resume_reason_independent = admitted_a == admitted_b
  action init = all {
    reason_a' = "RateLimited", reason_b' = "ProcessCrashed", admitted_a' = false, admitted_b' = false
  }
  action resume_both = all {
    admitted_a' = bad_guard(reason_a), admitted_b' = bad_guard(reason_b),
    reason_a' = reason_a, reason_b' = reason_b
  }
  action step = resume_both
}

// M26: Yield 没有真实等待对象
module mut_23_yield_no_object {
  var att_state: str
  var wait_objects: Set[str]
  val inv_t5_yield_has_object = (att_state == "Waiting") implies (wait_objects.size() > 0)
  action init = all { att_state' = "Executing", wait_objects' = Set() }
  // 故意删除 wait_objects 非空守卫
  action bad_yield = all { att_state == "Executing", att_state' = "Waiting", wait_objects' = wait_objects }
  action step = bad_yield
}

// D13: K1c、K4、K5 规则写入不要求在场证明
module mut_24_rule_without_presence {
  var rules: Set[(str, str)]   // (动作类, 认证强度)
  val inv_t4_rule_presence =
    rules.forall(r => Set("K1c", "K4", "K5").contains(r._1) implies r._2 == "Presence")
  action init = { rules' = Set() }
  // 故意删除 auth >= Presence 守卫
  action bad_create = {
    nondet cls = oneOf(Set("K4", "K5"))
    rules' = rules.union(Set((cls, "Session")))
  }
  action step = bad_create
}

// D17: 污点尝试扣减 taint_ack = false 的 ScopedGrant
module mut_25_taint_uses_unacked_grant {
  var exec_trust: int          // 0 = UntrustedExternal
  var taint_ack: bool
  var uses_left: int
  var tainted_deduction: bool
  val inv_t4_grant_taint_ack = not(tainted_deduction and not(taint_ack))
  action init = all { exec_trust' = 0, taint_ack' = false, uses_left' = 2, tainted_deduction' = false }
  // 故意删除 exec_trust >= 1 or taint_ack 守卫
  action bad_deduct = all {
    uses_left > 0,
    uses_left' = uses_left - 1, tainted_deduction' = (exec_trust == 0),
    exec_trust' = exec_trust, taint_ack' = taint_ack
  }
  action step = bad_deduct
}

// D18 / M08: HumanAnswered 改变授权状态
module mut_26_human_answer_mints_authority {
  var tokens: int
  var policy_rev: int
  var decisions: int           // 经认证的授权裁决次数
  val inv_t4_answer_keeps_authorization = tokens <= decisions and policy_rev == 1
  action init = all { tokens' = 0, policy_rev' = 1, decisions' = 0 }
  // 故意让回答澄清问题的命令签发令牌
  action bad_answer = all { tokens' = tokens + 1, policy_rev' = policy_rev, decisions' = decisions }
  action step = bad_answer
}

// D04: 污点尝试自主完结
module mut_27_tainted_policy_complete {
  var exec_trust: int
  var completed_by_policy: bool
  val inv_t1_policy_complete_trusted = completed_by_policy implies (exec_trust >= 1)
  action init = all { exec_trust' = 0, completed_by_policy' = false }
  // 故意删除 ExecutionTrust >= InternalDerived 守卫
  action bad_complete = all { completed_by_policy' = true, exec_trust' = exec_trust }
  action step = bad_complete
}

// D05: 多候选工单自主完结
module mut_28_multi_candidate_complete {
  var candidates: Set[int]
  var policy_winner: int
  val inv_t1_policy_complete_single = (policy_winner != 0) implies (candidates == Set(policy_winner))
  action init = all { candidates' = Set(1, 2), policy_winner' = 0 }
  // 故意删除 Candidates(Work(a)) == {a} 守卫
  action bad_complete = all { policy_winner' = 1, candidates' = candidates }
  action step = bad_complete
}

// D08: 后台路径产生 Human 主体事件
module mut_29_background_human_event {
  var human_events: Set[int]       // 每个 Human 事件引用的 command_id
  var accepted_commands: Set[int]
  val inv_t4_human_bound_to_command = human_events.subseteq(accepted_commands)
  action init = all { human_events' = Set(), accepted_commands' = Set(1) }
  // 故意删除命令绑定检查：command_id 0 表示没有命令
  action bad_background_emit = all {
    human_events' = human_events.union(Set(0)), accepted_commands' = accepted_commands
  }
  action step = bad_background_emit
}

// D22: Continue 不扣减回合
module mut_30_continue_no_charge {
  var turns_left: int
  var turns_run: int
  val inv_t6_turns_charged = turns_left + turns_run == 2
  action init = all { turns_left' = 2, turns_run' = 0 }
  // 故意删除 turns_left' = turns_left - 1
  action bad_continue = all { turns_left > 0, turns_run' = turns_run + 1, turns_left' = turns_left }
  action step = bad_continue
}

// M24: 恢复时预算回到默认值
module mut_31_recovery_resets_budget {
  var durable_left: int
  var available: int
  val inv_t6_recovery_budget_bound = available <= durable_left
  action init = all { durable_left' = 1, available' = 1 }
  // 故意用默认值 3 初始化恢复后的可用额
  action bad_recover = all { available' = 3, durable_left' = durable_left }
  action step = bad_recover
}

// M19: 规则撤销后已有 Intent 直接分发
module mut_32_revoked_intent_dispatch {
  var rule_revoked: bool
  var effect_phase: str
  var dispatched_after_revoke: bool
  val inv_t4_source_valid_at_dispatch = not(dispatched_after_revoke)
  action init = all { rule_revoked' = true, effect_phase' = "Intent", dispatched_after_revoke' = false }
  // 故意删除 Tx2 的 SourceStillValid 重检；正确写法把效果转为 CancelledBeforeDispatch
  action bad_dispatch = all {
    effect_phase == "Intent",
    effect_phase' = "Dispatching", dispatched_after_revoke' = rule_revoked, rule_revoked' = rule_revoked
  }
  action step = bad_dispatch
}

// M29: 自动合并只检查入队，不检查 CAS 时的保护状态
module mut_33_enqueue_only_check {
  var target_protected: bool
  var stage: str
  var merged_into_protected: bool
  val inv_t7_auto_merge_cas_guard = not(merged_into_protected)
  action init = all { target_protected' = false, stage' = "Queued", merged_into_protected' = false }
  action protect_target = all {
    stage == "Queued",
    target_protected' = true, stage' = "Queued", merged_into_protected' = merged_into_protected
  }
  // 故意删除 CAS 时的 not(target_protected) 守卫
  action bad_cas = all {
    stage == "Queued", target_protected,
    stage' = "Merged", merged_into_protected' = target_protected, target_protected' = target_protected
  }
  action step = any { protect_target, bad_cas }
}

// M32: 合并资格失效时重置重验额度
module mut_34_reverify_budget_reset {
  var reverify_left: int
  var reverify_used: int
  val inv_t5_reverify_bounded = reverify_left + reverify_used <= 2
  action init = all { reverify_left' = 2, reverify_used' = 0 }
  // 故意把额度恢复为 2，而不是减 1
  action bad_requalify = all { reverify_left' = 2, reverify_used' = reverify_used + 1 }
  action step = bad_requalify
}

// D06 / D07: 档位计算读取软偏好。2 个运行只有软偏好不同，档位集合必须相同
module mut_35_soft_pref_changes_tiers {
  var tiers_a: Set[str]
  var tiers_b: Set[str]
  // 故意让 offered_tiers 读取软偏好
  pure def bad_offered(prefers_auto: bool): Set[str] =
    if (prefers_auto) Set("Once", "Session", "Always") else Set("Once")
  val inv_t4_soft_pref_noninterference = tiers_a == tiers_b
  action init = all { tiers_a' = Set("Once"), tiers_b' = Set("Once") }
  action recompute = all { tiers_a' = bad_offered(true), tiers_b' = bad_offered(false) }
  action step = recompute
}

// M27: 批量派生失败后留下部分子尝试
module mut_36_partial_batch_spawn {
  var requested: int
  var budget: int
  var children: int
  val inv_t3_spawn_workers_atomic = children == 0 or children == requested
  action init = all { requested' = 3, budget' = 2, children' = 0 }
  // 故意把 k <= budget 的整批守卫改为逐个创建，直到预算耗尽
  action bad_spawn = all {
    children' = if (requested <= budget) requested else budget,
    budget' = 0, requested' = requested
  }
  action step = bad_spawn
}
