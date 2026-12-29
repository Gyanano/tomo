import ADEProofs.PermissionAlgebra
import ADEProofs.DeferredLaunch
import ADEProofs.TrustTaint
import ADEProofs.ProjectionDeterminism
import ADEProofs.PolicyDeps
import ADEProofs.MigrationNoForge
import ADEProofs.AuthorizationTiers
import ADEProofs.AutonomyNonInterference
import ADEProofs.AutonomyBudget
import ADEProofs.AutoMerge
import ADEProofs.CoreKernelInvariants
import ADEProofs.InterruptionResume

/-! §4.1.2 T4.7(d)、域 5 B35。按用途核验策略证明。
DispatchApprovedPlan 依赖键待定，按规约末尾约束只允许签发事务内使用。
人类主体的唯一命令见 MigrationNoForge，回答与续接见各自入口。 -/
namespace ADE.Audit
open PolicyDeps MigrationNoForge

structure Context where
  policy : Envelope
  chain : Chain
  subject : Nat
  repo : Nat
  target : Nat
  input : Nat
  tx : Nat

inductive Evidence where
  | sectionProof (p : Proof)
  | plan (id tx subject repo digest : Nat)

def purpose (ctx : Context) : PolicyDecisionKind → Option Object
  | .continueTurn => some .continueTurn
  | .completeNonCode => some .completeNonCode
  | .resume i => some (.resume i)
  | .executeRule r => some (.executeRule ctx.chain r)
  | .enqueueAutoMerge => some (.autoMerge ctx.target)
  | .dispatchApprovedPlan _ => none

def ValidPolicyProof (ctx : Context) (k : PolicyDecisionKind) : Evidence → Prop
  | .sectionProof p => ∃ o, purpose ctx k = some o ∧ Bound p o ctx.subject ctx.repo ctx.target ctx.input ctx.policy
  | .plan id tx a repo digest => k = .dispatchApprovedPlan id ∧ tx = ctx.tx ∧
      a = ctx.subject ∧ repo = ctx.repo ∧ digest = ctx.input

structure AuthorityState where
  tokens : List Nat
  grants : List Nat
  rules : List Nat
  preferences : List Nat
  policy : Envelope
  credits : List Nat
  approvals : List Nat
  leases : List Nat

structure State where
  authority : AuthorityState
  log : List (Principal × Evidence)
  decisions : Nat

inductive PolicyCommit (s : State) (ctx : Context) (ev : Evidence) : Principal → State → Prop where
  | record (k : PolicyDecisionKind) : ctx.policy = s.authority.policy → ValidPolicyProof ctx k ev →
      PolicyCommit s ctx ev (.Policy k)
        { s with log := (.Policy k,ev) :: s.log, decisions := s.decisions + 1 }

theorem t4_7_policy_no_mint {s ctx ev actor t} (h : PolicyCommit s ctx ev actor t) :
    (∃ k, actor = .Policy k ∧ ValidPolicyProof ctx k ev) ∧
    t.authority = s.authority ∧ t.log = (actor,ev) :: s.log ∧ ∀ u, actor ≠ .Human u := by
  cases h with
  | record k _ hv => exact ⟨⟨k,rfl,hv⟩,rfl,rfl,fun _ h => by cases h⟩

theorem plan_no_cross_transaction {ctx k id tx a repo digest}
    (h : ValidPolicyProof ctx k (.plan id tx a repo digest)) : tx = ctx.tx := h.2.1

theorem witness_policy_commit :
    ∃ s ctx ev t, PolicyCommit s ctx ev (.Policy .completeNonCode) t ∧ t.decisions = 1 := by
  refine ⟨⟨⟨[],[],[],[],sample,[],[8],[]⟩,[],0⟩,⟨sample,root 1,0,3,0,1,7⟩,
    .sectionProof CoreKernel.completionProof,_,.record _ rfl ?_,rfl⟩
  exact ⟨.completeNonCode,rfl,rfl,rfl,rfl,rfl,rfl,by
    simp [CoreKernel.completionProof,sign,issue,Valid,DepKeys,sample]⟩

-- T4(2)。没有 AmendPolicy 时，父权限、子权限和资源上界都只能收紧。
open PermissionAlgebra in
theorem t4_effective_ratchet (parent child bound pLimit cLimit bLimit : Cap64) :
    let p := capRatchet parent pLimit
    let c := effectiveChild (capRatchet child cLimit) p (capRatchet bound bLimit)
    capLe p parent = true ∧ capLe c p = true ∧ capLe c (effectiveChild child parent bound) = true := by
  have h := ratchet_preserves_parent_child_order parent child pLimit cLimit (capRatchet bound bLimit)
  refine ⟨h.1,h.2,?_⟩
  rw [capLe_iff_getLsbD]
  intro i _ hi
  simp [effectiveChild,capRatchet,capMeet,BitVec.getLsbD_and] at hi ⊢
  exact ⟨⟨hi.1.1.1,hi.1.2.1⟩,hi.2.1⟩

end ADE.Audit

-- 全量声明审计。保持每条公理报告单行，供 Phase 0 门禁逐条比对。
-- 该旧定理全名会让 Lean 在 120 列处折行。透明别名直接引用原证明，保留其全部依赖。
abbrev ADE.Audit.deduct := @ADE.PermissionAlgebra.scoped_grant_deduct_strictly_decreases

-- PermissionAlgebra
#print axioms ADE.PermissionAlgebra.pred_le_refl
#print axioms ADE.PermissionAlgebra.pred_le_trans
#print axioms ADE.PermissionAlgebra.pred_meet_le_left
#print axioms ADE.PermissionAlgebra.pred_meet_le_right
#print axioms ADE.PermissionAlgebra.pred_le_join_left
#print axioms ADE.PermissionAlgebra.pred_le_join_right
#print axioms ADE.PermissionAlgebra.pred_meet_comm
#print axioms ADE.PermissionAlgebra.pred_join_comm
#print axioms ADE.PermissionAlgebra.pred_absorb_meet_join
#print axioms ADE.PermissionAlgebra.pred_absorb_join_meet
#print axioms ADE.PermissionAlgebra.pred_ratchet_mono
#print axioms ADE.PermissionAlgebra.capLe_iff_getLsbD
#print axioms ADE.PermissionAlgebra.capLe_refl
#print axioms ADE.PermissionAlgebra.capLe_antisymm
#print axioms ADE.PermissionAlgebra.capLe_trans
#print axioms ADE.PermissionAlgebra.capMeet_idem
#print axioms ADE.PermissionAlgebra.capJoin_idem
#print axioms ADE.PermissionAlgebra.capMeet_comm
#print axioms ADE.PermissionAlgebra.capJoin_comm
#print axioms ADE.PermissionAlgebra.capMeet_assoc
#print axioms ADE.PermissionAlgebra.capJoin_assoc
#print axioms ADE.PermissionAlgebra.capAbsorb_meet_join
#print axioms ADE.PermissionAlgebra.capAbsorb_join_meet
#print axioms ADE.PermissionAlgebra.capMeet_top
#print axioms ADE.PermissionAlgebra.capJoin_bot
#print axioms ADE.PermissionAlgebra.capMeet_le_left
#print axioms ADE.PermissionAlgebra.capMeet_le_right
#print axioms ADE.PermissionAlgebra.capLe_join_left
#print axioms ADE.PermissionAlgebra.capLe_join_right
#print axioms ADE.PermissionAlgebra.ratchet_preserves_parent_child_order
#print axioms ADE.PermissionAlgebra.delegation_chain_bounded_by_root
#print axioms ADE.PermissionAlgebra.scoped_grant_blocks_all_forbidden
#print axioms ADE.Audit.deduct
#print axioms ADE.PermissionAlgebra.t4_specialist_no_escalation
#print axioms ADE.PermissionAlgebra.t4_specialist_chain_bounded_by_root
#print axioms ADE.PermissionAlgebra.witness_specialist_nonempty_cap
#print axioms ADE.PermissionAlgebra.t4_specialist_tier_floor
#print axioms ADE.PermissionAlgebra.witness_specialist_tier_raised
#print axioms ADE.PermissionAlgebra.t4_binding_mismatch_noop
#print axioms ADE.PermissionAlgebra.t4_repo_instance_mismatch_noop
#print axioms ADE.PermissionAlgebra.witness_matching_request_applies
#print axioms ADE.PermissionAlgebra.witness_stale_repo_rejected_and_fresh_accepted

-- DeferredLaunch
#print axioms ADE.DeferredLaunch.wOKs_of_eq
#print axioms ADE.DeferredLaunch.wok_init
#print axioms ADE.DeferredLaunch.wok_record
#print axioms ADE.DeferredLaunch.wok_claim
#print axioms ADE.DeferredLaunch.wok_cancel
#print axioms ADE.DeferredLaunch.wok_begin
#print axioms ADE.DeferredLaunch.wok_spawn
#print axioms ADE.DeferredLaunch.wok_clear_inflight
#print axioms ADE.DeferredLaunch.inv_setW
#print axioms ADE.DeferredLaunch.init_inv
#print axioms ADE.DeferredLaunch.step_preserves_inv
#print axioms ADE.DeferredLaunch.reachable_inv
#print axioms ADE.DeferredLaunch.t8_deferred_launch_at_most_once
#print axioms ADE.DeferredLaunch.t8_dispatch_requires_claim_and_lease
#print axioms ADE.DeferredLaunch.t1_deferred_launch_requires_runnable
#print axioms ADE.DeferredLaunch.t8_created_iff_has_launch_record
#print axioms ADE.DeferredLaunch.witness_deferred_launch_crash_recover_dispatch
#print axioms ADE.DeferredLaunch.witness_crash_after_lease_not_redispatched
#print axioms ADE.DeferredLaunch.witness_deferred_launch_cancelled

-- TrustTaint
#print axioms ADE.TrustTaint.meet_le_left
#print axioms ADE.TrustTaint.meet_le_right
#print axioms ADE.TrustTaint.meet_eq_or
#print axioms ADE.TrustTaint.eq_untrusted_of_rank_le_zero
#print axioms ADE.TrustTaint.rank_le_of_eq_le_eq
#print axioms ADE.TrustTaint.mem_of_list_eq
#print axioms ADE.TrustTaint.foldTrust_le_init
#print axioms ADE.TrustTaint.foldTrust_le_dep
#print axioms ADE.TrustTaint.empty_inv
#print axioms ADE.TrustTaint.create_preserves_inv
#print axioms ADE.TrustTaint.reachable_inv
#print axioms ADE.TrustTaint.t4_taint_le_declared
#print axioms ADE.TrustTaint.t4_deps_precede
#print axioms ADE.TrustTaint.t4_taint_no_upstream_escalation
#print axioms ADE.TrustTaint.t4_taint_no_upstream_escalation_trans
#print axioms ADE.TrustTaint.t4_taint_immutable
#print axioms ADE.TrustTaint.t4_exec_trust_monotone
#print axioms ADE.TrustTaint.exec_le_creation
#print axioms ADE.TrustTaint.autoAllow_untrusted
#print axioms ADE.TrustTaint.t4_untrusted_upstream_blocks_auto_allow
#print axioms ADE.TrustTaint.t4_untrusted_input_blocks_auto_allow
#print axioms ADE.TrustTaint.dag1_reachable
#print axioms ADE.TrustTaint.witnessDag_reachable
#print axioms ADE.TrustTaint.witness_taint_lowered_reachable
#print axioms ADE.TrustTaint.witness_auto_allow_possible
#print axioms ADE.TrustTaint.witness_exec_trust_lowered
#print axioms ADE.TrustTaint.memory_write_bound
#print axioms ADE.TrustTaint.teammate_reply_bound
#print axioms ADE.TrustTaint.trust_fold_monotone
#print axioms ADE.TrustTaint.human_answered_no_laundering
#print axioms ADE.TrustTaint.witness_w11_tainted_answer

-- ProjectionDeterminism
#print axioms ADE.Projection.t9_snapshot_delta_prefix_equivalence
#print axioms ADE.Projection.t9_duplicate_delta_idempotent
#print axioms ADE.Projection.t9_cursor_monotonic
#print axioms ADE.Projection.t9_fold_cursor_monotonic
#print axioms ADE.Projection.closeItem_ne_open
#print axioms ADE.Projection.closeItem_idem
#print axioms ADE.Projection.attn_rel_step
#print axioms ADE.Projection.attn_rel_fold
#print axioms ADE.Projection.attn_rel_init
#print axioms ADE.Projection.t9_kernel_index_eq_inbox_fold
#print axioms ADE.Projection.t9_attention_resolved_closes
#print axioms ADE.Projection.t9_attention_resolved_preserves_others
#print axioms ADE.Projection.t9_attention_resolved_idempotent
#print axioms ADE.Projection.first_close_frozen
#print axioms ADE.Projection.kernel_resolved_step_keeps_closed
#print axioms ADE.Projection.kernel_resolved_fold_keeps_closed
#print axioms ADE.Projection.t9_terminal_closes_all
#print axioms ADE.Projection.t9_terminal_closes_all_in_inbox
#print axioms ADE.Projection.witness_attention_open_and_closed

-- PolicyDeps
#print axioms ADE.PolicyDeps.cap_chain_complete
#print axioms ADE.PolicyDeps.inputs_match_table
#print axioms ADE.PolicyDeps.policy_deps_sound
#print axioms ADE.PolicyDeps.preserve_unrelated
#print axioms ADE.PolicyDeps.rule_create_preserves_unrelated
#print axioms ADE.PolicyDeps.tighten_invalidates_dependents
#print axioms ADE.PolicyDeps.revoke_invalidates_dependents
#print axioms ADE.PolicyDeps.ancestor_tightening_invalidates_grant
#print axioms ADE.PolicyDeps.witness_w18_reauthorize
#print axioms ADE.PolicyDeps.witness_w27_eight_parallel

-- MigrationNoForge
#print axioms ADE.MigrationNoForge.t4_7_human_unique
#print axioms ADE.MigrationNoForge.t4_7_one_transaction
#print axioms ADE.MigrationNoForge.t4_7_historical_human_no_forge
#print axioms ADE.MigrationNoForge.v3_scoped_grants_invalidated
#print axioms ADE.MigrationNoForge.witness_w22_mixed_history
#print axioms ADE.MigrationNoForge.witness_human_v4

-- AuthorizationTiers
#print axioms ADE.AuthorizationTiers.k9_unexpressible
#print axioms ADE.AuthorizationTiers.class_copy_exact
#print axioms ADE.AuthorizationTiers.generalize_within_displayed_scope
#print axioms ADE.AuthorizationTiers.t4_8_intersection
#print axioms ADE.AuthorizationTiers.decide_iff
#print axioms ADE.AuthorizationTiers.t4_8_decide
#print axioms ADE.AuthorizationTiers.t4_8_deny
#print axioms ADE.AuthorizationTiers.t4_8_tier_caps
#print axioms ADE.AuthorizationTiers.t4_8_rule_created
#print axioms ADE.AuthorizationTiers.t4_8_rule_use
#print axioms ADE.AuthorizationTiers.t4_8_grant_deducted
#print axioms ADE.AuthorizationTiers.t4_8_dispatch
#print axioms ADE.AuthorizationTiers.revoke_cancels_intent
#print axioms ADE.AuthorizationTiers.t4_amend_delta_auto
#print axioms ADE.AuthorizationTiers.sample_fresh
#print axioms ADE.AuthorizationTiers.sample_grant_live
#print axioms ADE.AuthorizationTiers.sample_card_creation
#print axioms ADE.AuthorizationTiers.sample_allowed
#print axioms ADE.AuthorizationTiers.witness_w07_session
#print axioms ADE.AuthorizationTiers.witness_w17_last_use
#print axioms ADE.AuthorizationTiers.witness_w10_taint_ack
#print axioms ADE.AuthorizationTiers.witness_w08_always
#print axioms ADE.AuthorizationTiers.witness_w09_revocation
#print axioms ADE.AuthorizationTiers.witness_w12_presence_page
#print axioms ADE.AuthorizationTiers.witness_w13_no_presence
#print axioms ADE.AuthorizationTiers.witness_w20_cancelled
#print axioms ADE.AuthorizationTiers.witness_w21_reconcile
#print axioms ADE.AuthorizationTiers.witness_w28_selective_revoke
#print axioms ADE.AuthorizationTiers.historical_no_replay
#print axioms ADE.AuthorizationTiers.witness_w16_history_confirmation
#print axioms ADE.AuthorizationTiers.session_issued_w07
#print axioms ADE.AuthorizationTiers.session_issued_w10
#print axioms ADE.AuthorizationTiers.decide_requires_fresh_deps
#print axioms ADE.AuthorizationTiers.stale_card_rejected_after_tightening
#print axioms ADE.AuthorizationTiers.k9_no_tier
#print axioms ADE.AuthorizationTiers.k9_no_grant
#print axioms ADE.AuthorizationTiers.t4_8_rule_count_serialized

-- AutonomyNonInterference
#print axioms ADE.AutonomyNonInterference.t4_6_two_runs
#print axioms ADE.AutonomyNonInterference.t4_6_mutation
#print axioms ADE.AutonomyNonInterference.t4_6_preference_trace
#print axioms ADE.AutonomyNonInterference.t4_7_human_answered
#print axioms ADE.AutonomyNonInterference.t4_6_ask_answer
#print axioms ADE.AutonomyNonInterference.witness_w04_create
#print axioms ADE.AutonomyNonInterference.witness_w14_distinct_text
#print axioms ADE.AutonomyNonInterference.witness_w15_approval_preserved
#print axioms ADE.AutonomyNonInterference.grant_bypasses_second_card
#print axioms ADE.AutonomyNonInterference.witness_session_no_second_card

-- AutonomyBudget
#print axioms ADE.AutonomyBudget.t6_3_nonhuman_monotone
#print axioms ADE.AutonomyBudget.t6_3_turn_admission
#print axioms ADE.AutonomyBudget.segment_turn_bound
#print axioms ADE.AutonomyBudget.autonomous_turns_wellFounded
#print axioms ADE.AutonomyBudget.t6_3_growth_only_human
#print axioms ADE.AutonomyBudget.t6_3_no_recharge
#print axioms ADE.AutonomyBudget.t6_3_resume_bound
#print axioms ADE.AutonomyBudget.witness_w26_human_topup

-- AutoMerge
#print axioms ADE.AutoMerge.t7_5_protected_floor
#print axioms ADE.AutoMerge.t7_5_enqueue
#print axioms ADE.AutoMerge.t7_5_cas
#print axioms ADE.AutoMerge.protected_after_enqueue_blocks_cas
#print axioms ADE.AutoMerge.receipt_idempotent
#print axioms ADE.AutoMerge.recheck_no_reset
#print axioms ADE.AutoMerge.sample_checks
#print axioms ADE.AutoMerge.witness_w02_auto_merge
#print axioms ADE.AutoMerge.witness_w19_rechecks_exhausted
#print axioms ADE.AutoMerge.witness_w23_recovery

-- CoreKernelInvariants
#print axioms ADE.CoreKernel.init_satisfies_inv
#print axioms ADE.CoreKernel.step_preserves_inv
#print axioms ADE.CoreKernel.kernel_safety_unbounded
#print axioms ADE.CoreKernel.t1_best_of_n_unique_winner
#print axioms ADE.CoreKernel.t8_external_at_most_once
#print axioms ADE.CoreKernel.mergeFree_queued
#print axioms ADE.CoreKernel.mergeFree_executing
#print axioms ADE.CoreKernel.mergeFree_waitingChildren
#print axioms ADE.CoreKernel.mergeFree_waitingHuman
#print axioms ADE.CoreKernel.mergeFree_cancelled
#print axioms ADE.CoreKernel.mergeFree_returned
#print axioms ADE.CoreKernel.V21Core.set_state
#print axioms ADE.CoreKernel.V21Core.set_parent
#print axioms ADE.CoreKernel.V21Core.set_returned
#print axioms ADE.CoreKernel.V21Core.set_winner
#print axioms ADE.CoreKernel.init_satisfies_inv_v21
#print axioms ADE.CoreKernel.step_preserves_inv_v21
#print axioms ADE.CoreKernel.kernel_safety_v21
#print axioms ADE.CoreKernel.v21_core
#print axioms ADE.CoreKernel.t1_worker_never_winner
#print axioms ADE.CoreKernel.t1_returned_is_child_with_evidence
#print axioms ADE.CoreKernel.t1_kind_iff_succeeded
#print axioms ADE.CoreKernel.t7_step_ref_mutation_verified
#print axioms ADE.CoreKernel.t7_noncode_adoption_zero_merge
#print axioms ADE.CoreKernel.t7_noncode_work_has_no_merge_record
#print axioms ADE.CoreKernel.t1_adopted_dependency_unblocks
#print axioms ADE.CoreKernel.witnessInit_init
#print axioms ADE.CoreKernel.sample_verified
#print axioms ADE.CoreKernel.witness_verified_merge_winner_reachable
#print axioms ADE.CoreKernel.witness_noncode_adoption_winner_reachable
#print axioms ADE.CoreKernel.not_worker_one
#print axioms ADE.CoreKernel.witness_returned_child_and_parent_wake_reachable
#print axioms ADE.CoreKernel.t4_scoped_requires_cap
#print axioms ADE.CoreKernel.v21_tree_correspondence
#print axioms ADE.CoreKernel.t7_noncode_adoption_actual_trees_equal
#print axioms ADE.CoreKernel.witness_integrating_blocks_adopt
#print axioms ADE.CoreKernel.t6_slot_holders_exact
#print axioms ADE.CoreKernel.t6_max_one_slot_mutual_exclusion
#print axioms ADE.CoreKernel.spawn_workers_atomic
#print axioms ADE.CoreKernel.t3_issued_spawn_budget
#print axioms ADE.CoreKernel.t3_issued_growth
#print axioms ADE.CoreKernel.parent_depth_exact
#print axioms ADE.CoreKernel.ce77_ancestor_depth
#print axioms ADE.CoreKernel.t3_no_self_ancestor
#print axioms ADE.CoreKernel.ce76_stale_spec_cannot_start
#print axioms ADE.CoreKernel.t7_ready_verified_v22
#print axioms ADE.CoreKernel.t7_step_ref_mutation_verified_v22
#print axioms ADE.CoreKernel.ce78_integrating_successor
#print axioms ADE.CoreKernel.t1_5_policy_complete_noncode
#print axioms ADE.CoreKernel.turn_fallback
#print axioms ADE.CoreKernel.turn_guarded
#print axioms ADE.CoreKernel.yield_requires_object
#print axioms ADE.CoreKernel.continue_debits_turn
#print axioms ADE.CoreKernel.running_reachable
#print axioms ADE.CoreKernel.witness_w01_policy_noncode
#print axioms ADE.CoreKernel.witness_w03_continue_exhausted
#print axioms ADE.CoreKernel.t4_exactly_one
#print axioms ADE.CoreKernel.witness_w06_once
#print axioms ADE.CoreKernel.witness_rule_execution
#print axioms ADE.CoreKernel.witness_w05_two_workers
#print axioms ADE.CoreKernel.witness_w25_choose_and_merge
#print axioms ADE.CoreKernel.witness_authenticated_spawn_growth
#print axioms ADE.CoreKernel.t1_executing_current_revision
#print axioms ADE.CoreKernel.t3_balance_exact
#print axioms ADE.CoreKernel.t4_invalid_intent_cancelled
#print axioms ADE.CoreKernel.kernel_safety_v22
#print axioms ADE.CoreKernel.witness_interrupt_wakes_parent
#print axioms ADE.CoreKernel.pending_cas_fence
#print axioms ADE.CoreKernel.pending_cas_blocks_noncode

-- InterruptionResume
#print axioms ADE.InterruptionResume.t5_2_interrupted
#print axioms ADE.InterruptionResume.interrupt_frame_condition
#print axioms ADE.InterruptionResume.resume_frame_condition
#print axioms ADE.InterruptionResume.resume_never_human_unless_command
#print axioms ADE.InterruptionResume.t5_2_resume
#print axioms ADE.InterruptionResume.resume_idempotent
#print axioms ADE.InterruptionResume.t5_2_observed_noninterference
#print axioms ADE.InterruptionResume.retry_after_only_raises
#print axioms ADE.InterruptionResume.sample_deps
#print axioms ADE.InterruptionResume.due_guard
#print axioms ADE.InterruptionResume.witness_w30_owner_message
#print axioms ADE.InterruptionResume.witness_w31_self_triage
#print axioms ADE.InterruptionResume.witness_w32_human_resume
#print axioms ADE.InterruptionResume.witness_w29_siblings
#print axioms ADE.InterruptionResume.witness_w24_teammate
#print axioms ADE.InterruptionResume.nonhuman_resume_extends_retries
#print axioms ADE.InterruptionResume.resume_human_command_bound
#print axioms ADE.InterruptionResume.interrupted_unknown_blocks_resume
#print axioms ADE.InterruptionResume.nonowner_blocked

-- Audit
#print axioms ADE.Audit.t4_7_policy_no_mint
#print axioms ADE.Audit.plan_no_cross_transaction
#print axioms ADE.Audit.witness_policy_commit
#print axioms ADE.Audit.t4_effective_ratchet
