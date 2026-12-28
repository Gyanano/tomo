import ADEProofs.PermissionAlgebra
import ADEProofs.CoreKernelInvariants
import ADEProofs.ProjectionDeterminism
import ADEProofs.TrustTaint
import ADEProofs.DeferredLaunch

-- 审计所有核心无界定理的公理足迹：严禁出现 sorryAx 或任何自定义公理！
#print axioms ADE.PermissionAlgebra.ratchet_preserves_parent_child_order
#print axioms ADE.PermissionAlgebra.delegation_chain_bounded_by_root
#print axioms ADE.PermissionAlgebra.scoped_grant_blocks_all_forbidden
#print axioms ADE.PermissionAlgebra.scoped_grant_deduct_strictly_decreases
#print axioms ADE.CoreKernel.kernel_safety_unbounded
#print axioms ADE.CoreKernel.t1_best_of_n_unique_winner
#print axioms ADE.CoreKernel.t8_external_at_most_once
#print axioms ADE.Projection.t9_snapshot_delta_prefix_equivalence
#print axioms ADE.Projection.t9_duplicate_delta_idempotent
#print axioms ADE.Projection.t9_fold_cursor_monotonic

-- ==================== v2.1 新增定理与正向可达性见证 ====================

-- T1.3 / T1.4 / T7.3 / T7.4（CoreKernelInvariants）
#print axioms ADE.CoreKernel.kernel_safety_v21
#print axioms ADE.CoreKernel.t1_worker_never_winner
#print axioms ADE.CoreKernel.t1_returned_is_child_with_evidence
#print axioms ADE.CoreKernel.t1_kind_iff_succeeded
#print axioms ADE.CoreKernel.t7_step_ref_mutation_verified
#print axioms ADE.CoreKernel.t7_noncode_adoption_zero_merge
#print axioms ADE.CoreKernel.t7_noncode_work_has_no_merge_record
#print axioms ADE.CoreKernel.t1_adopted_dependency_unblocks
#print axioms ADE.CoreKernel.witness_verified_merge_winner_reachable
#print axioms ADE.CoreKernel.witness_noncode_adoption_winner_reachable
#print axioms ADE.CoreKernel.witness_returned_child_and_parent_wake_reachable
#print axioms ADE.CoreKernel.t4_scoped_requires_cap
#print axioms ADE.CoreKernel.v21_tree_correspondence
#print axioms ADE.CoreKernel.t7_noncode_adoption_actual_trees_equal
#print axioms ADE.CoreKernel.witness_integrating_blocks_adopt
#print axioms ADE.CoreKernel.t6_slot_holders_exact
#print axioms ADE.CoreKernel.t6_max_one_slot_mutual_exclusion

-- T4.3 / T4.5（PermissionAlgebra）
#print axioms ADE.PermissionAlgebra.t4_specialist_no_escalation
#print axioms ADE.PermissionAlgebra.t4_specialist_chain_bounded_by_root
#print axioms ADE.PermissionAlgebra.t4_specialist_tier_floor
#print axioms ADE.PermissionAlgebra.t4_binding_mismatch_noop
#print axioms ADE.PermissionAlgebra.t4_repo_instance_mismatch_noop
#print axioms ADE.PermissionAlgebra.witness_specialist_nonempty_cap
#print axioms ADE.PermissionAlgebra.witness_specialist_tier_raised
#print axioms ADE.PermissionAlgebra.witness_matching_request_applies
#print axioms ADE.PermissionAlgebra.witness_stale_repo_rejected_and_fresh_accepted

-- T4.4（TrustTaint）
#print axioms ADE.TrustTaint.t4_taint_le_declared
#print axioms ADE.TrustTaint.t4_deps_precede
#print axioms ADE.TrustTaint.t4_taint_no_upstream_escalation
#print axioms ADE.TrustTaint.t4_taint_no_upstream_escalation_trans
#print axioms ADE.TrustTaint.t4_taint_immutable
#print axioms ADE.TrustTaint.t4_exec_trust_monotone
#print axioms ADE.TrustTaint.t4_untrusted_upstream_blocks_auto_allow
#print axioms ADE.TrustTaint.t4_untrusted_input_blocks_auto_allow
#print axioms ADE.TrustTaint.witness_taint_lowered_reachable
#print axioms ADE.TrustTaint.witness_auto_allow_possible
#print axioms ADE.TrustTaint.witness_exec_trust_lowered

-- T8.3 / T1.4 启动前置（DeferredLaunch）
#print axioms ADE.DeferredLaunch.t8_deferred_launch_at_most_once
#print axioms ADE.DeferredLaunch.t8_dispatch_requires_claim_and_lease
#print axioms ADE.DeferredLaunch.t1_deferred_launch_requires_runnable
#print axioms ADE.DeferredLaunch.t8_created_iff_has_launch_record
#print axioms ADE.DeferredLaunch.witness_deferred_launch_crash_recover_dispatch
#print axioms ADE.DeferredLaunch.witness_crash_after_lease_not_redispatched
#print axioms ADE.DeferredLaunch.witness_deferred_launch_cancelled

-- T9.5（ProjectionDeterminism）
#print axioms ADE.Projection.t9_kernel_index_eq_inbox_fold
#print axioms ADE.Projection.t9_attention_resolved_closes
#print axioms ADE.Projection.t9_attention_resolved_preserves_others
#print axioms ADE.Projection.t9_attention_resolved_idempotent
#print axioms ADE.Projection.t9_terminal_closes_all
#print axioms ADE.Projection.t9_terminal_closes_all_in_inbox
#print axioms ADE.Projection.witness_attention_open_and_closed
