/-!
# ADE v2.0 微内核无界状态机安全不变式机器证明（Lean 4，∀N, ∀t，零 sorry）

所有域（WorkItem / Attempt / Workspace / Artifact / Token / Effect / OID / Epoch / Generation）
均采用无界 `Nat` 建模，通过结构归纳证明 `∀ s, Reachable s → KernelInv s`：
- T1: DAG 启动守卫 (`InvT1_DagGuard`) 与 Best-of-N 唯一赢家 (`InvT1_UniqueWinner`)
- T2: 物理写者排他 (`InvT2_PhysicalExclusion`) 与安全 GC (`InvT2_SafeGC`)
- T3: 存在期内交付物不可覆盖 (`InvT3_ArtifactImmutability`)、深度与总派生预算上界 (`InvT3_DelegationBounds`)
- T4: 效果授权安全 (`InvT4_AuthBeforeEffect`) 与令牌单次消费 (`InvT4_SingleUseToken`)
- T6: 等待态不占执行槽位 (`InvT6_WaitingReleasesSlot`)
- T7: 禁止零验证合入与候选/基线绑定 (`InvT7_VerifiedMerge`)
- T8: 外部副作用至多执行一次 (`InvT8_ExternalAtMostOnce`) 与 `Unknown` 禁盲重试
-/

namespace ADE.CoreKernel

inductive WorkState where
  | Blocked | Runnable | Running | WaitingHuman | Succeeded | Failed | Cancelled
  deriving DecidableEq, Repr

inductive AttemptState where
  | Queued | Executing | WaitingChildren | WaitingHuman | Cooldown
  | Verifying | ReadyToMerge | Integrating | Integrated | Failed | Cancelled
  deriving DecidableEq, Repr

inductive TreeState where
  | Idle | Leased | Revoking | Retained | Reclaiming | Deleting | Quarantined | Absent
  deriving DecidableEq, Repr

inductive VerifyOutcome where
  | None | Pending | Passed | Failed | Flaky | InfraError | Invalidated
  deriving DecidableEq, Repr

inductive EffectPhase where
  | None | Intent | Dispatching | Committed | FailedProven | Unknown | CancelledBeforeDispatch
  deriving DecidableEq, Repr

structure MergeRecord where
  workId : Nat
  attemptId : Nat
  oldOid : Nat
  newOid : Nat
  verifiedBase : Nat
  verifiedCand : Nat
  outcome : VerifyOutcome
  deriving Repr

structure ArtifactRec where
  contentHash : Nat
  initialHash : Nat
  tombstoned : Bool

structure KernelState where
  -- 参数上界（任意无界自然数）
  dMax : Nat
  maxSpawnBudget : Nat
  -- T1: 工单与依赖
  workState : Nat → WorkState
  deps : Nat → List Nat
  winner : Nat → Option Nat
  -- Attempt 状态
  attWork : Nat → Nat
  attState : Nat → AttemptState
  attDepth : Nat → Nat
  attVerify : Nat → VerifyOutcome
  attBase : Nat → Nat
  attCand : Nat → Nat
  attVerifiedBase : Nat → Nat
  attVerifiedCand : Nat → Nat
  attHoldsSlot : Nat → Bool
  -- T2: 工作区租约与物理写者
  treeState : Nat → TreeState
  treeOwner : Nat → Option Nat
  liveWriter : Nat → Nat → Prop
  backupSnapshot : Nat → Bool
  -- T3: 黑板与派生计数
  artifacts : Nat → Nat → Option ArtifactRec
  tombstoneAudit : Nat → Nat → Prop
  spawnUsed : Nat
  -- T4: 审批令牌
  tokIssued : Nat → Bool
  tokSpentCount : Nat → Nat
  -- T7: 合并历史
  mergeLog : List MergeRecord
  -- T8: 两阶段外部效果与真实执行次数
  effPhase : Nat → EffectPhase
  effAuthTok : Nat → Option Nat
  effScopedAllowed : Nat → Bool
  externalExecCount : Nat → Nat
  crashed : Bool

/-- 无界初始状态约束。 -/
def Init (s : KernelState) : Prop :=
  (∀ w, s.workState w = WorkState.Blocked ∨ s.workState w = WorkState.Runnable) ∧
  (∀ w, s.winner w = none) ∧
  (∀ a, s.attState a = AttemptState.Queued) ∧
  (∀ a, s.attDepth a ≤ s.dMax) ∧
  (∀ a, s.attVerify a = VerifyOutcome.None) ∧
  (∀ a, s.attHoldsSlot a = false) ∧
  (∀ x, s.treeState x = TreeState.Idle) ∧
  (∀ x, s.treeOwner x = none) ∧
  (∀ x w, ¬s.liveWriter x w) ∧
  (∀ id v, s.artifacts id v = none) ∧
  s.spawnUsed = 0 ∧
  (∀ t, s.tokIssued t = false ∧ s.tokSpentCount t = 0) ∧
  s.mergeLog = [] ∧
  (∀ e, s.effPhase e = EffectPhase.None ∧ s.effAuthTok e = none ∧ s.effScopedAllowed e = false ∧ s.externalExecCount e = 0) ∧
  s.crashed = false

/-- 组合无界安全不变式（T1, T2, T3, T4, T6, T7, T8）。 -/
structure KernelInv (s : KernelState) : Prop where
  -- T1.1: DAG 启动守卫
  t1_dag_guard : ∀ a, s.attState a = AttemptState.Executing →
    ∀ d, d ∈ s.deps (s.attWork a) → s.workState d = WorkState.Succeeded
  -- T1.2: Best-of-N 唯一赢家
  t1_unique_winner : ∀ a, s.attState a = AttemptState.Integrated →
    s.winner (s.attWork a) = some a
  -- T2.1: 任意工作区物理写者至多 1 个
  t2_physical_exclusion : ∀ x w1 w2,
    s.liveWriter x w1 → s.liveWriter x w2 → w1 = w2
  -- T2.2: Deleting 态必无租约、无存活写者且已写入私有备份快照
  t2_safe_gc : ∀ x, s.treeState x = TreeState.Deleting →
    s.treeOwner x = none ∧ (∀ w, ¬s.liveWriter x w) ∧ s.backupSnapshot x = true
  -- T2.3: 不可授权状态禁止持有租约
  t2_no_grant_unsafe : ∀ x,
    (s.treeState x = TreeState.Revoking ∨ s.treeState x = TreeState.Reclaiming ∨
     s.treeState x = TreeState.Deleting ∨ s.treeState x = TreeState.Quarantined ∨
     s.treeState x = TreeState.Absent) →
    s.treeOwner x = none
  -- T3.1: 存在期内交付物内容哈希不可覆盖；墓碑必入审计
  t3_artifact_immutable : ∀ id v rec, s.artifacts id v = some rec →
    (rec.tombstoned = false → rec.contentHash = rec.initialHash) ∧
    (rec.tombstoned = true → s.tombstoneAudit id v)
  -- T3.2: 委派深度与总派生预算上界
  t3_depth_bound : ∀ a, s.attDepth a ≤ s.dMax
  t3_spawn_bound : s.spawnUsed ≤ s.maxSpawnBudget
  -- T4.1: 任何令牌消费次数至多 1 次
  t4_single_use : ∀ t, s.tokSpentCount t ≤ 1
  -- T4.2: 任何已进入 Intent/Dispatching/Committed/Unknown 的效果必有已消费令牌或合法 ScopedGrant
  t4_auth_before_effect : ∀ e,
    (s.effPhase e = EffectPhase.Intent ∨ s.effPhase e = EffectPhase.Dispatching ∨
     s.effPhase e = EffectPhase.Committed ∨ s.effPhase e = EffectPhase.Unknown) →
    (∃ t, s.effAuthTok e = some t ∧ s.tokSpentCount t = 1) ∨ s.effScopedAllowed e = true
  -- T6.1: 等待/终态不得持有执行槽位
  t6_waiting_releases_slot : ∀ a,
    (s.attState a = AttemptState.WaitingChildren ∨ s.attState a = AttemptState.WaitingHuman ∨
     s.attState a = AttemptState.Cooldown ∨ s.attState a = AttemptState.Integrated ∨
     s.attState a = AttemptState.Failed ∨ s.attState a = AttemptState.Cancelled) →
    s.attHoldsSlot a = false
  -- T7.1: 合并历史每条记录必须经过 VerifyOutcome.Passed 且基线/候选严格匹配
  t7_verified_merge : ∀ m, m ∈ s.mergeLog →
    m.outcome = VerifyOutcome.Passed ∧ m.oldOid = m.verifiedBase ∧ m.newOid = m.verifiedCand
  -- T7.2: ReadyToMerge 必然持有 VerifyOutcome.Passed 证明
  t7_ready_verified : ∀ a, s.attState a = AttemptState.ReadyToMerge →
    s.attVerify a = VerifyOutcome.Passed
  -- T8.1: 任意效果外部真实执行至多 1 次（防崩溃盲重试双写）
  t8_external_at_most_once : ∀ e, s.externalExecCount e ≤ 1
  -- T8.2: 外部已执行 1 次必曾进入 Dispatching/Committed/Unknown
  t8_exec_implies_dispatched : ∀ e, s.externalExecCount e = 1 →
    (s.effPhase e = EffectPhase.Dispatching ∨ s.effPhase e = EffectPhase.Committed ∨
     s.effPhase e = EffectPhase.Unknown)

/-- 受控微内核原子跃迁关系。 -/
inductive Step : KernelState → KernelState → Prop where
  | startAttempt (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hqueued : s.attState a = AttemptState.Queued)
      (hdeps : ∀ d, d ∈ s.deps (s.attWork a) → s.workState d = WorkState.Succeeded) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.Executing else s.attState i
        attHoldsSlot := fun i => if i = a then true else s.attHoldsSlot i }

  | waitChildren (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hexec : s.attState a = AttemptState.Executing) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.WaitingChildren else s.attState i
        attHoldsSlot := fun i => if i = a then false else s.attHoldsSlot i }

  | acquireTree (s : KernelState) (x a : Nat)
      (hnotCrash : s.crashed = false)
      (hidle : s.treeState x = TreeState.Idle)
      (hnoOwner : s.treeOwner x = none)
      (hnoWriter : ∀ w, ¬s.liveWriter x w) :
      Step s { s with
        treeState := fun i => if i = x then TreeState.Leased else s.treeState i
        treeOwner := fun i => if i = x then some a else s.treeOwner i
        liveWriter := fun i w => if i = x then w = a else s.liveWriter i w }

  | quarantineTree (s : KernelState) (x : Nat)
      (hleased : s.treeState x = TreeState.Leased) :
      Step s { s with
        treeState := fun i => if i = x then TreeState.Quarantined else s.treeState i
        treeOwner := fun i => if i = x then none else s.treeOwner i }

  | beginGC (s : KernelState) (x : Nat)
      (hnotCrash : s.crashed = false)
      (hret : s.treeState x = TreeState.Retained)
      (hnoOwner : s.treeOwner x = none)
      (hnoWriter : ∀ w, ¬s.liveWriter x w)
      (hsnap : s.backupSnapshot x = true) :
      Step s { s with
        treeState := fun i => if i = x then TreeState.Deleting else s.treeState i }

  | finishGC (s : KernelState) (x : Nat)
      (hnotCrash : s.crashed = false)
      (hdel : s.treeState x = TreeState.Deleting) :
      Step s { s with
        treeState := fun i => if i = x then TreeState.Absent else s.treeState i }

  | publishArtifact (s : KernelState) (id v chash : Nat)
      (hnotCrash : s.crashed = false)
      (hfresh : s.artifacts id v = none) :
      Step s { s with
        artifacts := fun i j =>
          if i = id ∧ j = v then some { contentHash := chash, initialHash := chash, tombstoned := false }
          else s.artifacts i j }

  | tombstoneArtifact (s : KernelState) (id v : Nat) (rec : ArtifactRec)
      (hnotCrash : s.crashed = false)
      (hfound : s.artifacts id v = some rec) :
      Step s { s with
        artifacts := fun i j =>
          if i = id ∧ j = v then some { rec with tombstoned := true } else s.artifacts i j
        tombstoneAudit := fun i j => (i = id ∧ j = v) ∨ s.tombstoneAudit i j }

  | spawnChild (s : KernelState)
      (hnotCrash : s.crashed = false)
      (hbud : s.spawnUsed < s.maxSpawnBudget) :
      Step s { s with spawnUsed := s.spawnUsed + 1 }

  | issueToken (s : KernelState) (t : Nat)
      (hnotCrash : s.crashed = false)
      (hfresh : s.tokIssued t = false) :
      Step s { s with
        tokIssued := fun i => if i = t then true else s.tokIssued i }

  | consumeTokenAndIntent (s : KernelState) (t e : Nat)
      (hnotCrash : s.crashed = false)
      (hiss : s.tokIssued t = true)
      (hunspent : s.tokSpentCount t = 0)
      (heffNone : s.effPhase e = EffectPhase.None) :
      Step s { s with
        tokSpentCount := fun i => if i = t then 1 else s.tokSpentCount i
        effPhase := fun i => if i = e then EffectPhase.Intent else s.effPhase i
        effAuthTok := fun i => if i = e then some t else s.effAuthTok i }

  | useScopedGrantAndIntent (s : KernelState) (e : Nat)
      (hnotCrash : s.crashed = false)
      (heffNone : s.effPhase e = EffectPhase.None) :
      Step s { s with
        effPhase := fun i => if i = e then EffectPhase.Intent else s.effPhase i
        effScopedAllowed := fun i => if i = e then true else s.effScopedAllowed i }

  | beginDispatch (s : KernelState) (e : Nat)
      (hnotCrash : s.crashed = false)
      (hint : s.effPhase e = EffectPhase.Intent) :
      Step s { s with
        effPhase := fun i => if i = e then EffectPhase.Dispatching else s.effPhase i }

  | externalApply (s : KernelState) (e : Nat)
      (hnotCrash : s.crashed = false)
      (hdisp : s.effPhase e = EffectPhase.Dispatching)
      (hzero : s.externalExecCount e = 0) :
      Step s { s with
        externalExecCount := fun i => if i = e then 1 else s.externalExecCount i }

  | commitEffect (s : KernelState) (e : Nat)
      (hnotCrash : s.crashed = false)
      (hdisp : s.effPhase e = EffectPhase.Dispatching)
      (hone : s.externalExecCount e = 1) :
      Step s { s with
        effPhase := fun i => if i = e then EffectPhase.Committed else s.effPhase i }

  | verifyPassed (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hver : s.attState a = AttemptState.Verifying) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.ReadyToMerge else s.attState i
        attVerify := fun i => if i = a then VerifyOutcome.Passed else s.attVerify i
        attVerifiedBase := fun i => if i = a then s.attBase a else s.attVerifiedBase i
        attVerifiedCand := fun i => if i = a then s.attCand a else s.attVerifiedCand i }

  | verifyFlaky (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hver : s.attState a = AttemptState.Verifying) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.WaitingHuman else s.attState i
        attVerify := fun i => if i = a then VerifyOutcome.Flaky else s.attVerify i
        attHoldsSlot := fun i => if i = a then false else s.attHoldsSlot i }

  | mergeCas (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hready : s.attState a = AttemptState.ReadyToMerge)
      (hpass : s.attVerify a = VerifyOutcome.Passed)
      (hnoWin : s.winner (s.attWork a) = none) :
      Step s { s with
        winner := fun w => if w = s.attWork a then some a else s.winner w
        workState := fun w => if w = s.attWork a then WorkState.Succeeded else s.workState w
        attState := fun i =>
          if i = a then AttemptState.Integrated
          else if s.attWork i = s.attWork a then AttemptState.Cancelled
          else s.attState i
        attHoldsSlot := fun i =>
          if i = a ∨ s.attWork i = s.attWork a then false else s.attHoldsSlot i
        mergeLog := {
          workId := s.attWork a,
          attemptId := a,
          oldOid := s.attVerifiedBase a,
          newOid := s.attVerifiedCand a,
          verifiedBase := s.attVerifiedBase a,
          verifiedCand := s.attVerifiedCand a,
          outcome := VerifyOutcome.Passed
        } :: s.mergeLog }

  | hostCrash (s : KernelState)
      (hnotCrash : s.crashed = false) :
      Step s { s with crashed := true }

  | recoverMarkUnknown (s : KernelState) (e : Nat)
      (hcrash : s.crashed = true)
      (hdisp : s.effPhase e = EffectPhase.Dispatching) :
      Step s { s with
        crashed := false
        effPhase := fun i => if i = e then EffectPhase.Unknown else s.effPhase i }

/-- 可达状态集（从任意满足 `Init` 的初态经任意有限步 `Step` 到达）。 -/
inductive Reachable : KernelState → Prop where
  | init (s : KernelState) (h : Init s) : Reachable s
  | step (s s' : KernelState) (hr : Reachable s) (hs : Step s s') : Reachable s'

theorem init_satisfies_inv (s : KernelState) (h : Init s) : KernelInv s := by
  rcases h with ⟨_, hwin, hatt, hdepth, hver, hslot, htree, howner, hlw, hart, hspawn, htok, hlog, heff, _⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, hdepth, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro a ha; rw [hatt a] at ha; cases ha
  · intro a ha; rw [hatt a] at ha; cases ha
  · intro x w1 _ hw1; exact (hlw x w1 hw1).elim
  · intro x hx; rw [htree x] at hx; cases hx
  · intro x hx; rw [htree x] at hx
    rcases hx with hx | hx | hx | hx | hx <;> cases hx
  · intro id v rec hr; rw [hart id v] at hr; cases hr
  · omega
  · intro t; rw [(htok t).2]; omega
  · intro e he; rw [(heff e).1] at he
    rcases he with he | he | he | he <;> cases he
  · intro a _; exact hslot a
  · intro m hm; rw [hlog] at hm; cases hm
  · intro a ha; rw [hatt a] at ha; cases ha
  · intro e; rw [(heff e).2.2.2]; omega
  · intro e he; rw [(heff e).2.2.2] at he; cases he

theorem step_preserves_inv (s s' : KernelState) (hi : KernelInv s) (hs : Step s s') :
    KernelInv s' := by
  cases hs with
  | startAttempt a _ hqueued hdeps =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = a
      · subst hia; exact hdeps
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

  | waitChildren a _ hexec =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

  | acquireTree x a _ hidle hnoOwner hnoWriter =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, ?_, ?_, ?_,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i w1 w2 hw1 hw2
      by_cases hix : i = x
      · subst hix; simp at hw1 hw2; exact hw1.trans hw2.symm
      · simp [hix] at hw1 hw2; exact hi.t2_physical_exclusion i w1 w2 hw1 hw2
    · intro i hst
      by_cases hix : i = x
      · subst hix; simp at hst
      · simp [hix] at hst ⊢; exact hi.t2_safe_gc i hst
    · intro i hst
      by_cases hix : i = x
      · subst hix; simp at hst
      · simp [hix] at hst ⊢; exact hi.t2_no_grant_unsafe i hst

  | quarantineTree x hleased =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, ?_, ?_,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hix : i = x
      · subst hix; simp at hst
      · simp [hix] at hst ⊢; exact hi.t2_safe_gc i hst
    · intro i hst
      by_cases hix : i = x
      · subst hix; simp
      · simp [hix] at hst ⊢; exact hi.t2_no_grant_unsafe i hst

  | beginGC x _ hret hnoOwner hnoWriter hsnap =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, ?_, ?_,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hix : i = x
      · subst hix; exact ⟨hnoOwner, hnoWriter, hsnap⟩
      · simp [hix] at hst ⊢; exact hi.t2_safe_gc i hst
    · intro i hst
      by_cases hix : i = x
      · subst hix; exact hnoOwner
      · simp [hix] at hst ⊢; exact hi.t2_no_grant_unsafe i hst

  | finishGC x _ hdel =>
    have hnoOwner := (hi.t2_safe_gc x hdel).1
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, ?_, ?_,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hix : i = x
      · subst hix; simp at hst
      · simp [hix] at hst ⊢; exact hi.t2_safe_gc i hst
    · intro i hst
      by_cases hix : i = x
      · subst hix; exact hnoOwner
      · simp [hix] at hst ⊢; exact hi.t2_no_grant_unsafe i hst

  | publishArtifact id v chash _ hfresh =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, ?_, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i j rec hr
      by_cases hij : i = id ∧ j = v
      · rcases hij with ⟨rfl, rfl⟩
        simp at hr
        subst hr
        exact ⟨fun _ => rfl, fun h => by cases h⟩
      · simp [hij] at hr
        exact hi.t3_artifact_immutable i j rec hr

  | tombstoneArtifact id v rec _ hfound =>
    have hprev := hi.t3_artifact_immutable id v rec hfound
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, ?_, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    · intro i j r' hr'
      by_cases hij : i = id ∧ j = v
      · rcases hij with ⟨rfl, rfl⟩
        simp at hr'
        subst hr'
        constructor
        · intro h; cases h
        · intro _; left; exact ⟨rfl, rfl⟩
      · simp [hij] at hr'
        have hp := hi.t3_artifact_immutable i j r' hr'
        exact ⟨hp.1, fun ht => Or.inr (hp.2 ht)⟩

  | spawnChild _ hbud =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, ?_,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
            hi.t8_exec_implies_dispatched⟩
    dsimp; omega

  | issueToken t _ _ =>
    exact ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
           hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
           hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
           hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
           hi.t8_exec_implies_dispatched⟩

  | consumeTokenAndIntent t e _ hiss hunspent heffNone =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            ?_, ?_, hi.t6_waiting_releases_slot, hi.t7_verified_merge, hi.t7_ready_verified,
            hi.t8_external_at_most_once, ?_⟩
    · intro i
      by_cases hit : i = t
      · subst hit; simp
      · simp [hit]; exact hi.t4_single_use i
    · intro i hph
      by_cases hie : i = e
      · subst hie; left; exact ⟨t, by simp, by simp⟩
      · simp [hie] at hph ⊢
        rcases hi.t4_auth_before_effect i hph with ⟨tk, htok, hcnt⟩ | hsc
        · left
          refine ⟨tk, htok, ?_⟩
          by_cases htk_eq : tk = t
          · subst htk_eq; simp
          · simp [htk_eq, hcnt]
        · right; exact hsc
    · intro i hex
      by_cases hie : i = e
      · subst hie
        have hd := hi.t8_exec_implies_dispatched i hex
        rw [heffNone] at hd
        rcases hd with hd | hd | hd <;> cases hd
      · simp [hie]; exact hi.t8_exec_implies_dispatched i hex

  | useScopedGrantAndIntent e _ heffNone =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, ?_, hi.t6_waiting_releases_slot, hi.t7_verified_merge,
            hi.t7_ready_verified, hi.t8_external_at_most_once, ?_⟩
    · intro i hph
      by_cases hie : i = e
      · subst hie; right; simp
      · simp [hie] at hph ⊢; exact hi.t4_auth_before_effect i hph
    · intro i hex
      by_cases hie : i = e
      · subst hie
        have hd := hi.t8_exec_implies_dispatched i hex
        rw [heffNone] at hd
        rcases hd with hd | hd | hd <;> cases hd
      · simp [hie]; exact hi.t8_exec_implies_dispatched i hex

  | beginDispatch e _ hint =>
    have hauth_e := hi.t4_auth_before_effect e (Or.inl hint)
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, ?_, hi.t6_waiting_releases_slot, hi.t7_verified_merge,
            hi.t7_ready_verified, hi.t8_external_at_most_once, ?_⟩
    · intro i hph
      by_cases hie : i = e
      · subst hie; exact hauth_e
      · simp [hie] at hph ⊢; exact hi.t4_auth_before_effect i hph
    · intro i hex
      by_cases hie : i = e
      · subst hie; left; simp
      · simp [hie]; exact hi.t8_exec_implies_dispatched i hex

  | externalApply e _ hdisp hzero =>
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
            hi.t7_verified_merge, hi.t7_ready_verified, ?_, ?_⟩
    · intro i
      by_cases hie : i = e
      · subst hie; simp
      · simp [hie]; exact hi.t8_external_at_most_once i
    · intro i hex
      by_cases hie : i = e
      · subst hie; left; exact hdisp
      · simp [hie] at hex; exact hi.t8_exec_implies_dispatched i hex

  | commitEffect e _ hdisp hone =>
    have hauth_e := hi.t4_auth_before_effect e (Or.inr (Or.inl hdisp))
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, ?_, hi.t6_waiting_releases_slot, hi.t7_verified_merge,
            hi.t7_ready_verified, hi.t8_external_at_most_once, ?_⟩
    · intro i hph
      by_cases hie : i = e
      · subst hie; exact hauth_e
      · simp [hie] at hph ⊢; exact hi.t4_auth_before_effect i hph
    · intro i hex
      by_cases hie : i = e
      · subst hie; right; left; simp
      · simp [hie]; exact hi.t8_exec_implies_dispatched i hex

  | verifyPassed a _ hver =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia] at hst ⊢; exact hi.t7_ready_verified i hst

  | verifyFlaky a _ hver =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst ⊢; exact hi.t7_ready_verified i hst

  | mergeCas a _ hready hpass hnoWin =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, ?_, ?_,
            hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · by_cases hw : s.attWork i = s.attWork a
        · simp [hia, hw] at hst
        · simp [hia, hw] at hst
          intro d hd
          have hprev := hi.t1_dag_guard i hst d hd
          by_cases hd_eq : d = s.attWork a
          · subst hd_eq; simp
          · simp [hd_eq, hprev]
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp
      · by_cases hw : s.attWork i = s.attWork a
        · simp [hia, hw] at hst
        · simp [hia, hw] at hst ⊢
          exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp
      · by_cases hw : s.attWork i = s.attWork a
        · simp [hia, hw]
        · simp [hia, hw] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro m hm
      cases hm with
      | head => exact ⟨rfl, rfl, rfl⟩
      | tail _ hmem => exact hi.t7_verified_merge m hmem
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · by_cases hw : s.attWork i = s.attWork a
        · simp [hia, hw] at hst
        · simp [hia, hw] at hst; exact hi.t7_ready_verified i hst

  | hostCrash _ =>
    exact ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
           hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
           hi.t4_single_use, hi.t4_auth_before_effect, hi.t6_waiting_releases_slot,
           hi.t7_verified_merge, hi.t7_ready_verified, hi.t8_external_at_most_once,
           hi.t8_exec_implies_dispatched⟩

  | recoverMarkUnknown e _ hdisp =>
    have hauth_e := hi.t4_auth_before_effect e (Or.inr (Or.inl hdisp))
    refine ⟨hi.t1_dag_guard, hi.t1_unique_winner, hi.t2_physical_exclusion, hi.t2_safe_gc,
            hi.t2_no_grant_unsafe, hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, ?_, hi.t6_waiting_releases_slot, hi.t7_verified_merge,
            hi.t7_ready_verified, hi.t8_external_at_most_once, ?_⟩
    · intro i hph
      by_cases hie : i = e
      · subst hie; exact hauth_e
      · simp [hie] at hph ⊢; exact hi.t4_auth_before_effect i hph
    · intro i hex
      by_cases hie : i = e
      · subst hie; right; right; simp
      · simp [hie]; exact hi.t8_exec_implies_dispatched i hex

/-- 主定理：对于任意无界自然数规模与任意有限步可达状态，ADE 微内核全部安全不变式恒成立。 -/
theorem kernel_safety_unbounded (s : KernelState) (hr : Reachable s) : KernelInv s := by
  induction hr with
  | init s h => exact init_satisfies_inv s h
  | step _ _ _ hs ih => exact step_preserves_inv _ _ ih hs

/-- T1 无界推论：同工单不可能存在两个不同的 `Integrated` Attempt。 -/
theorem t1_best_of_n_unique_winner
    (s : KernelState) (hr : Reachable s) (a1 a2 : Nat)
    (hw : s.attWork a1 = s.attWork a2)
    (h1 : s.attState a1 = AttemptState.Integrated)
    (h2 : s.attState a2 = AttemptState.Integrated) :
    a1 = a2 := by
  have hi := kernel_safety_unbounded s hr
  have w1 := hi.t1_unique_winner a1 h1
  have w2 := hi.t1_unique_winner a2 h2
  rw [hw] at w1
  rw [w1] at w2
  injection w2

/-- T8 无界推论：任意外部效果在任意崩溃与恢复序列下真实执行次数恒 `≤ 1`。 -/
theorem t8_external_at_most_once (s : KernelState) (hr : Reachable s) (e : Nat) :
    s.externalExecCount e ≤ 1 :=
  (kernel_safety_unbounded s hr).t8_external_at_most_once e

end ADE.CoreKernel
