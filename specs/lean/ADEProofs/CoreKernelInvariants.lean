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

v2.1（Wave E）增量，见文件末尾 `V21Core`：
- T1.3: Worker 永不胜出 (`t1_worker_never_winner`)
- T1.4: 完成种类全性 (`t1_kind_iff_succeeded`) 与采纳依赖解除阻塞 (`t1_adopted_dependency_unblocks`)
- T7.3: 引用变更必经验证合并步 (`t7_step_ref_mutation_verified`)
- T7.4: 非代码采纳零合并 (`t7_noncode_adoption_zero_merge`)
- 正向可达性见证 3 条（验证合并赢家、非代码采纳赢家、子尝试返回与父唤醒）
-/

namespace ADE.CoreKernel

inductive WorkState where
  | Blocked | Runnable | Running | WaitingHuman | Succeeded | Failed | Cancelled
  deriving DecidableEq, Repr

inductive AttemptState where
  | Queued | Executing | WaitingChildren | WaitingHuman | Cooldown
  | Verifying | ReadyToMerge | Integrating | Integrated | Failed | Cancelled
  | Returned
  deriving DecidableEq, Repr

/-- v2.1 E4：工单完成种类（与 `WorkState.Succeeded` 正交）。 -/
inductive CompletionKind where
  | VerifiedMerge | NonCodeDecision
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
  producer : Nat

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
  -- v2.1 E2: 父子委派
  attParent : Nat → Option Nat
  attChildGen : Nat → Nat
  delegGen : Nat → Nat
  attReturnEvidence : Nat → Bool
  attSpecRev : Nat → Nat
  workAcceptedRev : Nat → Nat
  -- v2.1 F09/F11: commit OID 与 tree OID 是两个不同的量；`treeOf` 把 commit 映射到 tree
  treeOf : Nat → Nat
  attBaseTree : Nat → Nat
  attCandTree : Nat → Nat
  attVerifiedTree : Nat → Nat
  headOid : Nat
  -- v2.1 E4: 完成种类
  completionKind : Nat → Option CompletionKind
  -- v2.1 F07: 执行期有效能力授权位（ScopedGrant 必须绑定已授权能力，不可跳过）
  actionCapPermitted : Nat → Bool
  -- v2.1 F04: 全局并发执行槽位精确持有者集合（与 attHoldsSlot 严格双射）
  maxSlots : Nat
  slotHolders : List Nat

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
  s.crashed = false ∧
  (∀ a, s.attParent a = none) ∧
  (∀ w, s.completionKind w = none) ∧
  (∀ a, s.attBaseTree a = s.treeOf (s.attBase a) ∧ s.attCandTree a = s.treeOf (s.attCand a)) ∧
  s.slotHolders = []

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
      (hdeps : ∀ d, d ∈ s.deps (s.attWork a) → s.workState d = WorkState.Succeeded)
      (hcap : s.slotHolders.length < s.maxSlots)
      (hfree : a ∉ s.slotHolders) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.Executing else s.attState i
        attHoldsSlot := fun i => if i = a then true else s.attHoldsSlot i
        slotHolders := a :: s.slotHolders
        attBase := fun i => if i = a then s.headOid else s.attBase i
        attCand := fun i => if i = a then s.headOid else s.attCand i
        attBaseTree := fun i => if i = a then s.treeOf s.headOid else s.attBaseTree i
        attCandTree := fun i => if i = a then s.treeOf s.headOid else s.attCandTree i }

  | waitChildren (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hexec : s.attState a = AttemptState.Executing) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.WaitingChildren else s.attState i
        attHoldsSlot := fun i => if i = a then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ a)) }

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

  | publishArtifact (s : KernelState) (author id v chash : Nat)
      (hnotCrash : s.crashed = false)
      (hfresh : s.artifacts id v = none) :
      Step s { s with
        artifacts := fun i j =>
          if i = id ∧ j = v then some { contentHash := chash, initialHash := chash, tombstoned := false, producer := author }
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
      (heffNone : s.effPhase e = EffectPhase.None)
      (hcap : s.actionCapPermitted e = true) :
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
        attVerifiedCand := fun i => if i = a then s.attCand a else s.attVerifiedCand i
        attVerifiedTree := fun i => if i = a then s.attCandTree a else s.attVerifiedTree i }

  | verifyFlaky (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hver : s.attState a = AttemptState.Verifying) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.WaitingHuman else s.attState i
        attVerify := fun i => if i = a then VerifyOutcome.Flaky else s.attVerify i
        attHoldsSlot := fun i => if i = a then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ a)) }

  /-- v2.1 F10：显式进入 `Integrating` 合并临界窗口（期间禁止 `adoptNonCode` 抢占）。 -/
  | enterIntegrating (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hready : s.attState a = AttemptState.ReadyToMerge)
      (hpass : s.attVerify a = VerifyOutcome.Passed)
      (hnoWin : s.winner (s.attWork a) = none)
      (hroot : s.attParent a = none) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.Integrating else s.attState i }

  | mergeCas (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hready : s.attState a = AttemptState.ReadyToMerge)
      (hpass : s.attVerify a = VerifyOutcome.Passed)
      (hnoWin : s.winner (s.attWork a) = none)
      (hroot : s.attParent a = none)
      (hhead : s.headOid = s.attVerifiedBase a)
      (htree : s.attVerifiedTree a = s.treeOf (s.attVerifiedCand a)) :
      Step s { s with
        headOid := s.attVerifiedCand a
        completionKind := fun w =>
          if w = s.attWork a then some CompletionKind.VerifiedMerge else s.completionKind w
        winner := fun w => if w = s.attWork a then some a else s.winner w
        workState := fun w => if w = s.attWork a then WorkState.Succeeded else s.workState w
        attState := fun i =>
          if i = a then AttemptState.Integrated
          else if s.attWork i = s.attWork a then AttemptState.Cancelled
          else s.attState i
        attHoldsSlot := fun i =>
          if i = a ∨ s.attWork i = s.attWork a then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ a ∧ s.attWork i ≠ s.attWork a))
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

  -- ===== v2.1（Wave E）新增跃迁 =====

  /-- 根尝试提交候选进入内核验证；基线取当前权威 `headOid`，并实算 base/candidate 的 tree。 -/
  | submitCandidate (s : KernelState) (a cand : Nat)
      (hnotCrash : s.crashed = false)
      (hexec : s.attState a = AttemptState.Executing)
      (hroot : s.attParent a = none) :
      Step s { s with
        attState := fun i => if i = a then AttemptState.Verifying else s.attState i
        attVerify := fun i => if i = a then VerifyOutcome.Pending else s.attVerify i
        attBase := fun i => if i = a then s.headOid else s.attBase i
        attCand := fun i => if i = a then cand else s.attCand i
        attBaseTree := fun i => if i = a then s.treeOf s.headOid else s.attBaseTree i
        attCandTree := fun i => if i = a then s.treeOf cand else s.attCandTree i }

  /-- F05：子分配、预算扣减、父转 `WaitingChildren` 并释放槽位，合为单一原子跃迁。 -/
  | spawnWorker (s : KernelState) (p c : Nat)
      (hnotCrash : s.crashed = false)
      (hexec : s.attState p = AttemptState.Executing)
      (hfresh : s.attState c = AttemptState.Queued)
      (horphan : s.attParent c = none)
      (hne : c ≠ p)
      (hsame : s.attWork c = s.attWork p)
      (hnoWin : s.winner (s.attWork p) = none)
      (hbud : s.spawnUsed < s.maxSpawnBudget) :
      Step s { s with
        attState := fun i => if i = p then AttemptState.WaitingChildren else s.attState i
        attHoldsSlot := fun i => if i = p then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ p))
        spawnUsed := s.spawnUsed + 1
        attParent := fun i => if i = c then some p else s.attParent i
        attChildGen := fun i => if i = c then s.delegGen p else s.attChildGen i }

  /-- F06：子尝试只能携带由其自身生产且未墓碑化的 Artifact 作为返回证据进入 `Returned`。 -/
  | childReturn (s : KernelState) (c p id v : Nat) (rec : ArtifactRec)
      (hnotCrash : s.crashed = false)
      (hexec : s.attState c = AttemptState.Executing)
      (hchild : s.attParent c = some p)
      (hart : s.artifacts id v = some rec)
      (hlive : rec.tombstoned = false)
      (hprod : rec.producer = c) :
      Step s { s with
        attState := fun i => if i = c then AttemptState.Returned else s.attState i
        attHoldsSlot := fun i => if i = c then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ c))
        attReturnEvidence := fun i => if i = c then true else s.attReturnEvidence i }

  /-- F04：父尝试唤醒的完整守卫。 -/
  | resumeFromChildren (s : KernelState) (p x : Nat)
      (hnotCrash : s.crashed = false)
      (hwait : s.attState p = AttemptState.WaitingChildren)
      (hkids : ∀ c, s.attParent c = some p → s.attChildGen c = s.delegGen p →
        (s.attState c = AttemptState.Returned ∨ s.attState c = AttemptState.Failed ∨
         s.attState c = AttemptState.Cancelled))
      (hnoWriter : ∀ c, s.attParent c = some p → ∀ y, ¬s.liveWriter y c)
      (hactive : s.workState (s.attWork p) = WorkState.Runnable ∨
                 s.workState (s.attWork p) = WorkState.Running)
      (hdeps : ∀ d, d ∈ s.deps (s.attWork p) → s.workState d = WorkState.Succeeded)
      (hrev : s.attSpecRev p = s.workAcceptedRev (s.attWork p))
      (hlease : s.treeOwner x = some p ∧ s.treeState x = TreeState.Leased)
      (hnoWin : s.winner (s.attWork p) = none)
      (hbud : s.spawnUsed < s.maxSpawnBudget)
      (hslotFree : s.attHoldsSlot p = false ∧ ∀ c, s.attParent c = some p → s.attHoldsSlot c = false)
      (hcap : s.slotHolders.length < s.maxSlots)
      (hfree : p ∉ s.slotHolders) :
      Step s { s with
        attState := fun i => if i = p then AttemptState.Executing else s.attState i
        attHoldsSlot := fun i => if i = p then true else s.attHoldsSlot i
        slotHolders := p :: s.slotHolders
        delegGen := fun i => if i = p then s.delegGen p + 1 else s.delegGen i }

  /-- F09/F10/F11：非代码决议采纳。不改 `headOid`，不追加 `mergeLog`。 -/
  | adoptNonCode (s : KernelState) (a : Nat)
      (hnotCrash : s.crashed = false)
      (hstate : s.attState a = AttemptState.Executing ∨ s.attState a = AttemptState.WaitingHuman)
      (hroot : s.attParent a = none)
      (hnoWin : s.winner (s.attWork a) = none)
      (hzero : s.attCandTree a = s.attBaseTree a)
      (hnoCas : ∀ i, s.attWork i = s.attWork a → s.attState i ≠ AttemptState.Integrating) :
      Step s { s with
        completionKind := fun w =>
          if w = s.attWork a then some CompletionKind.NonCodeDecision else s.completionKind w
        winner := fun w => if w = s.attWork a then some a else s.winner w
        workState := fun w => if w = s.attWork a then WorkState.Succeeded else s.workState w
        attState := fun i =>
          if i = a then AttemptState.Integrated
          else if s.attWork i = s.attWork a then AttemptState.Cancelled
          else s.attState i
        attHoldsSlot := fun i =>
          if i = a ∨ s.attWork i = s.attWork a then false else s.attHoldsSlot i
        slotHolders := s.slotHolders.filter (fun i => decide (i ≠ a ∧ s.attWork i ≠ s.attWork a)) }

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
  | startAttempt a _ hqueued hdeps _ _ =>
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

  | publishArtifact author id v chash _ hfresh =>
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

  | useScopedGrantAndIntent e _ heffNone _ =>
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

  | enterIntegrating a _ hready hpass hnoWin hroot =>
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
      · simp [hia] at hst; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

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

  | submitCandidate a cand _ hexec hroot =>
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
      · subst hia; simp at hst
      · simp [hia] at hst ⊢; exact hi.t7_ready_verified i hst

  | spawnWorker p c _ hexec hfresh horphan hne hsame hnoWin hbud =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, ?_,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · show s.spawnUsed + 1 ≤ s.maxSpawnBudget
      omega
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

  | childReturn c p id v rec _ hexec hchild hart hlive _ =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = c
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = c
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = c
      · subst hia; simp
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = c
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

  | resumeFromChildren p x _ hwait hkids hnoWriter hactive hdeps hrev hlease hnoWin hbud _ _ _ =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge,
            ?_, hi.t8_external_at_most_once, hi.t8_exec_implies_dispatched⟩
    · intro i hst
      by_cases hia : i = p
      · subst hia; exact hdeps
      · simp [hia] at hst; exact hi.t1_dag_guard i hst
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t1_unique_winner i hst
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst ⊢; exact hi.t6_waiting_releases_slot i hst
    · intro i hst
      by_cases hia : i = p
      · subst hia; simp at hst
      · simp [hia] at hst; exact hi.t7_ready_verified i hst

  | adoptNonCode a _ hstate hroot hnoWin hzero hnoCas =>
    refine ⟨?_, ?_, hi.t2_physical_exclusion, hi.t2_safe_gc, hi.t2_no_grant_unsafe,
            hi.t3_artifact_immutable, hi.t3_depth_bound, hi.t3_spawn_bound,
            hi.t4_single_use, hi.t4_auth_before_effect, ?_, hi.t7_verified_merge, ?_,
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
    · intro i hst
      by_cases hia : i = a
      · subst hia; simp at hst
      · by_cases hw : s.attWork i = s.attWork a
        · simp [hia, hw] at hst
        · simp [hia, hw] at hst; exact hi.t7_ready_verified i hst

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

/-! ## v2.1（Wave E）增量不变式：T1.3 / T1.4 / T7.3 / T7.4

`V21Core` 只依赖状态的 8 个分量。不改这 8 个分量的跃迁按定义相等直接保持不变式；
改动它们的跃迁各由一条分量级引理（`set_state` / `set_parent` / `set_returned` / `set_winner`）覆盖。
-/

/-- 不在合并管线内：`st ∉ {Verifying, ReadyToMerge, Integrating, Integrated}`。 -/
abbrev MergeFree (st : AttemptState) : Prop :=
  st ≠ AttemptState.Verifying ∧ st ≠ AttemptState.ReadyToMerge ∧
  st ≠ AttemptState.Integrating ∧ st ≠ AttemptState.Integrated

theorem mergeFree_queued : MergeFree AttemptState.Queued := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

theorem mergeFree_executing : MergeFree AttemptState.Executing := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

theorem mergeFree_waitingChildren : MergeFree AttemptState.WaitingChildren := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

theorem mergeFree_waitingHuman : MergeFree AttemptState.WaitingHuman := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

theorem mergeFree_cancelled : MergeFree AttemptState.Cancelled := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

theorem mergeFree_returned : MergeFree AttemptState.Returned := by
  refine ⟨?_, ?_, ?_, ?_⟩ <;> (intro h; cases h)

structure V21Core
    (attState : Nat → AttemptState) (attParent : Nat → Option Nat) (attWork : Nat → Nat)
    (winner : Nat → Option Nat) (workState : Nat → WorkState)
    (kind : Nat → Option CompletionKind) (mergeLog : List MergeRecord)
    (evid : Nat → Bool) : Prop where
  -- T1.3: 子尝试不进入合并管线
  child_not_in_merge : ∀ a, attParent a ≠ none → MergeFree (attState a)
  -- T1.3: 赢家必为本工单的根尝试
  winner_is_root : ∀ w a, winner w = some a → attParent a = none ∧ attWork a = w
  -- T1.3: 子尝试与父尝试同工单
  child_same_work : ∀ c p, attParent c = some p → attWork c = attWork p
  -- T1.3: `Returned` 只属于子尝试，且必携返回证据
  returned_is_child : ∀ a, attState a = AttemptState.Returned →
    attParent a ≠ none ∧ evid a = true
  -- T1.4: Succeeded ⇔ completion_kind ≠ None
  kind_iff_succeeded : ∀ w, workState w = WorkState.Succeeded ↔ kind w ≠ none
  -- T1.4: 有完成种类必有赢家
  kind_implies_winner : ∀ w, kind w ≠ none → winner w ≠ none
  -- T7.4: 合并日志里的工单，完成种类必为 VerifiedMerge
  merge_record_kind : ∀ m, m ∈ mergeLog → kind m.workId = some CompletionKind.VerifiedMerge

abbrev KernelInvV21 (s : KernelState) : Prop :=
  V21Core s.attState s.attParent s.attWork s.winner s.workState s.completionKind
    s.mergeLog s.attReturnEvidence

/-- 单点改写某个尝试的状态。 -/
theorem V21Core.set_state
    {attState : Nat → AttemptState} {attParent : Nat → Option Nat} {attWork : Nat → Nat}
    {winner : Nat → Option Nat} {workState : Nat → WorkState}
    {kind : Nat → Option CompletionKind} {mergeLog : List MergeRecord} {evid : Nat → Bool}
    (h : V21Core attState attParent attWork winner workState kind mergeLog evid)
    (a : Nat) (st : AttemptState)
    (hmerge : attParent a ≠ none → MergeFree st)
    (hret : st = AttemptState.Returned → attParent a ≠ none ∧ evid a = true) :
    V21Core (fun i => if i = a then st else attState i) attParent attWork winner workState
      kind mergeLog evid := by
  refine ⟨?_, h.winner_is_root, h.child_same_work, ?_, h.kind_iff_succeeded,
          h.kind_implies_winner, h.merge_record_kind⟩
  · intro i hp
    show MergeFree (if i = a then st else attState i)
    by_cases hia : i = a
    · have e : (if i = a then st else attState i) = st := if_pos hia
      rw [e]
      have hp' : attParent a ≠ none := by
        rw [← hia]
        exact hp
      exact hmerge hp'
    · have e : (if i = a then st else attState i) = attState i := if_neg hia
      rw [e]
      exact h.child_not_in_merge i hp
  · intro i hst
    have hst' : (if i = a then st else attState i) = AttemptState.Returned := hst
    by_cases hia : i = a
    · rw [if_pos hia] at hst'
      rw [hia]
      exact hret hst'
    · rw [if_neg hia] at hst'
      exact h.returned_is_child i hst'

/-- 把一个尚未启动、尚无父尝试的尝试 `c` 挂到父尝试 `p` 之下。 -/
theorem V21Core.set_parent
    {attState : Nat → AttemptState} {attParent : Nat → Option Nat} {attWork : Nat → Nat}
    {winner : Nat → Option Nat} {workState : Nat → WorkState}
    {kind : Nat → Option CompletionKind} {mergeLog : List MergeRecord} {evid : Nat → Bool}
    (h : V21Core attState attParent attWork winner workState kind mergeLog evid)
    (c p : Nat)
    (hfree : MergeFree (attState c))
    (hsame : attWork c = attWork p)
    (hnoWin : ∀ w, winner w ≠ some c) :
    V21Core attState (fun i => if i = c then some p else attParent i) attWork winner workState
      kind mergeLog evid := by
  refine ⟨?_, ?_, ?_, ?_, h.kind_iff_succeeded, h.kind_implies_winner, h.merge_record_kind⟩
  · intro i hp
    have hp' : (if i = c then some p else attParent i) ≠ none := hp
    by_cases hic : i = c
    · rw [hic]; exact hfree
    · rw [if_neg hic] at hp'
      exact h.child_not_in_merge i hp'
  · intro w a hw
    show (if a = c then some p else attParent a) = none ∧ attWork a = w
    by_cases hac : a = c
    · rw [hac] at hw
      exact absurd hw (hnoWin w)
    · have e : (if a = c then some p else attParent a) = attParent a := if_neg hac
      rw [e]
      exact h.winner_is_root w a hw
  · intro c' p' hcp
    have hcp' : (if c' = c then some p else attParent c') = some p' := hcp
    by_cases hcc : c' = c
    · rw [if_pos hcc] at hcp'
      have hpp : p = p' := Option.some.inj hcp'
      rw [hcc, ← hpp]
      exact hsame
    · rw [if_neg hcc] at hcp'
      exact h.child_same_work c' p' hcp'
  · intro i hst
    have hold := h.returned_is_child i hst
    refine ⟨?_, hold.2⟩
    show (if i = c then some p else attParent i) ≠ none
    by_cases hic : i = c
    · have e : (if i = c then some p else attParent i) = some p := if_pos hic
      rw [e]
      intro hh
      cases hh
    · have e : (if i = c then some p else attParent i) = attParent i := if_neg hic
      rw [e]
      exact hold.1

/-- 子尝试 `c` 携返回证据进入 `Returned`。 -/
theorem V21Core.set_returned
    {attState : Nat → AttemptState} {attParent : Nat → Option Nat} {attWork : Nat → Nat}
    {winner : Nat → Option Nat} {workState : Nat → WorkState}
    {kind : Nat → Option CompletionKind} {mergeLog : List MergeRecord} {evid : Nat → Bool}
    (h : V21Core attState attParent attWork winner workState kind mergeLog evid)
    (c p : Nat) (hchild : attParent c = some p) :
    V21Core (fun i => if i = c then AttemptState.Returned else attState i) attParent attWork
      winner workState kind mergeLog (fun i => if i = c then true else evid i) := by
  have hne : attParent c ≠ none := by
    rw [hchild]
    intro hh
    cases hh
  refine ⟨?_, h.winner_is_root, h.child_same_work, ?_, h.kind_iff_succeeded,
          h.kind_implies_winner, h.merge_record_kind⟩
  · intro i hp
    show MergeFree (if i = c then AttemptState.Returned else attState i)
    by_cases hic : i = c
    · have e : (if i = c then AttemptState.Returned else attState i) = AttemptState.Returned :=
        if_pos hic
      rw [e]
      exact mergeFree_returned
    · have e : (if i = c then AttemptState.Returned else attState i) = attState i := if_neg hic
      rw [e]
      exact h.child_not_in_merge i hp
  · intro i hst
    have hst' : (if i = c then AttemptState.Returned else attState i) = AttemptState.Returned :=
      hst
    show attParent i ≠ none ∧ (if i = c then true else evid i) = true
    by_cases hic : i = c
    · have e : (if i = c then true else evid i) = true := if_pos hic
      refine ⟨?_, e⟩
      rw [hic]
      exact hne
    · rw [if_neg hic] at hst'
      have hold := h.returned_is_child i hst'
      have e : (if i = c then true else evid i) = evid i := if_neg hic
      refine ⟨hold.1, ?_⟩
      rw [e]
      exact hold.2

/-- 选定赢家 `a`（验证合并或非代码采纳共用），同工单其余尝试转 `Cancelled`。 -/
theorem V21Core.set_winner
    {attState : Nat → AttemptState} {attParent : Nat → Option Nat} {attWork : Nat → Nat}
    {winner : Nat → Option Nat} {workState : Nat → WorkState}
    {kind : Nat → Option CompletionKind} {mergeLog : List MergeRecord} {evid : Nat → Bool}
    (h : V21Core attState attParent attWork winner workState kind mergeLog evid)
    (a : Nat) (k : CompletionKind) (log' : List MergeRecord)
    (hroot : attParent a = none)
    (hnoWin : winner (attWork a) = none)
    (hlog : ∀ m, m ∈ log' →
      (m ∈ mergeLog ∨ (m.workId = attWork a ∧ k = CompletionKind.VerifiedMerge))) :
    V21Core
      (fun i =>
        if i = a then AttemptState.Integrated
        else if attWork i = attWork a then AttemptState.Cancelled
        else attState i)
      attParent attWork
      (fun w => if w = attWork a then some a else winner w)
      (fun w => if w = attWork a then WorkState.Succeeded else workState w)
      (fun w => if w = attWork a then some k else kind w)
      log' evid := by
  refine ⟨?_, ?_, h.child_same_work, ?_, ?_, ?_, ?_⟩
  · intro i hp
    show MergeFree (if i = a then AttemptState.Integrated
      else if attWork i = attWork a then AttemptState.Cancelled else attState i)
    by_cases hia : i = a
    · rw [hia] at hp
      exact absurd hroot hp
    · by_cases hw : attWork i = attWork a
      · have e : (if i = a then AttemptState.Integrated
            else if attWork i = attWork a then AttemptState.Cancelled else attState i)
            = AttemptState.Cancelled := by
          rw [if_neg hia, if_pos hw]
        rw [e]
        exact mergeFree_cancelled
      · have e : (if i = a then AttemptState.Integrated
            else if attWork i = attWork a then AttemptState.Cancelled else attState i)
            = attState i := by
          rw [if_neg hia, if_neg hw]
        rw [e]
        exact h.child_not_in_merge i hp
  · intro w b hw
    have hw' : (if w = attWork a then some a else winner w) = some b := hw
    by_cases hwa : w = attWork a
    · rw [if_pos hwa] at hw'
      have hab : a = b := Option.some.inj hw'
      rw [← hab]
      exact ⟨hroot, hwa.symm⟩
    · rw [if_neg hwa] at hw'
      exact h.winner_is_root w b hw'
  · intro i hst
    have hst' : (if i = a then AttemptState.Integrated
        else if attWork i = attWork a then AttemptState.Cancelled else attState i)
        = AttemptState.Returned := hst
    by_cases hia : i = a
    · rw [if_pos hia] at hst'
      cases hst'
    · by_cases hw : attWork i = attWork a
      · rw [if_neg hia, if_pos hw] at hst'
        cases hst'
      · rw [if_neg hia, if_neg hw] at hst'
        exact h.returned_is_child i hst'
  · intro w
    show (if w = attWork a then WorkState.Succeeded else workState w) = WorkState.Succeeded ↔
      (if w = attWork a then some k else kind w) ≠ none
    by_cases hwa : w = attWork a
    · have e1 : (if w = attWork a then WorkState.Succeeded else workState w)
          = WorkState.Succeeded := if_pos hwa
      have e2 : (if w = attWork a then some k else kind w) = some k := if_pos hwa
      rw [e1, e2]
      exact ⟨fun _ hh => (by cases hh), fun _ => rfl⟩
    · have e1 : (if w = attWork a then WorkState.Succeeded else workState w) = workState w :=
        if_neg hwa
      have e2 : (if w = attWork a then some k else kind w) = kind w := if_neg hwa
      rw [e1, e2]
      exact h.kind_iff_succeeded w
  · intro w hk
    have hk' : (if w = attWork a then some k else kind w) ≠ none := hk
    show (if w = attWork a then some a else winner w) ≠ none
    by_cases hwa : w = attWork a
    · have e : (if w = attWork a then some a else winner w) = some a := if_pos hwa
      rw [e]
      intro hh
      cases hh
    · have e : (if w = attWork a then some a else winner w) = winner w := if_neg hwa
      rw [if_neg hwa] at hk'
      rw [e]
      exact h.kind_implies_winner w hk'
  · intro m hm
    show (if m.workId = attWork a then some k else kind m.workId)
      = some CompletionKind.VerifiedMerge
    rcases hlog m hm with hold | hnew
    · have hvm := h.merge_record_kind m hold
      by_cases hwid : m.workId = attWork a
      · have hk : kind (attWork a) ≠ none := by
          rw [← hwid, hvm]
          intro hh
          cases hh
        exact absurd hnoWin (h.kind_implies_winner (attWork a) hk)
      · have e : (if m.workId = attWork a then some k else kind m.workId) = kind m.workId :=
          if_neg hwid
        rw [e]
        exact hvm
    · have e : (if m.workId = attWork a then some k else kind m.workId) = some k :=
        if_pos hnew.1
      rw [e, hnew.2]

theorem init_satisfies_inv_v21 (s : KernelState) (h : Init s) : KernelInvV21 s := by
  rcases h with ⟨hws, hwin, hatt, _, _, _, _, _, _, _, _, _, hlog, _, _, hpar, hkind, _⟩
  show V21Core s.attState s.attParent s.attWork s.winner s.workState s.completionKind
    s.mergeLog s.attReturnEvidence
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro a hp
    exact absurd (hpar a) hp
  · intro w a hw
    rw [hwin w] at hw
    cases hw
  · intro c p hcp
    rw [hpar c] at hcp
    cases hcp
  · intro a hst
    rw [hatt a] at hst
    cases hst
  · intro w
    constructor
    · intro hs
      rcases hws w with hb | hb <;> (rw [hb] at hs; cases hs)
    · intro hk
      exact absurd (hkind w) hk
  · intro w hk
    exact absurd (hkind w) hk
  · intro m hm
    rw [hlog] at hm
    cases hm

theorem step_preserves_inv_v21 (s s' : KernelState) (hi : KernelInvV21 s) (hs : Step s s') :
    KernelInvV21 s' := by
  have hc : V21Core s.attState s.attParent s.attWork s.winner s.workState s.completionKind
      s.mergeLog s.attReturnEvidence := hi
  cases hs with
  | startAttempt a _ hqueued hdeps _ _ =>
    exact hc.set_state a AttemptState.Executing (fun _ => mergeFree_executing)
      (fun hh => by cases hh)
  | waitChildren a _ hexec =>
    exact hc.set_state a AttemptState.WaitingChildren (fun _ => mergeFree_waitingChildren)
      (fun hh => by cases hh)
  | verifyPassed a _ hver =>
    exact hc.set_state a AttemptState.ReadyToMerge
      (fun hp => absurd hver (hc.child_not_in_merge a hp).1)
      (fun hh => by cases hh)
  | verifyFlaky a _ hver =>
    exact hc.set_state a AttemptState.WaitingHuman (fun _ => mergeFree_waitingHuman)
      (fun hh => by cases hh)
  | submitCandidate a cand _ hexec hroot =>
    exact hc.set_state a AttemptState.Verifying (fun hp => absurd hroot hp)
      (fun hh => by cases hh)
  | resumeFromChildren p x _ hwait hkids hnoWriter hactive hdeps hrev hlease hnoWin hbud _ _ _ =>
    exact hc.set_state p AttemptState.Executing (fun _ => mergeFree_executing)
      (fun hh => by cases hh)
  | enterIntegrating a _ hready hpass hnoWin hroot =>
    exact hc.set_state a AttemptState.Integrating
      (fun hp => absurd hroot hp)
      (fun hh => by cases hh)
  | childReturn c p id v rec _ hexec hchild hart hlive _ =>
    exact hc.set_returned c p hchild
  | spawnWorker p c _ hexec hfresh horphan hne hsame hnoWin hbud =>
    have h1 := hc.set_state p AttemptState.WaitingChildren
      (fun _ => mergeFree_waitingChildren) (fun hh => by cases hh)
    have hfree : MergeFree
        ((fun i => if i = p then AttemptState.WaitingChildren else s.attState i) c) := by
      show MergeFree (if c = p then AttemptState.WaitingChildren else s.attState c)
      have e : (if c = p then AttemptState.WaitingChildren else s.attState c)
          = AttemptState.Queued := by
        rw [if_neg hne]
        exact hfresh
      rw [e]
      exact mergeFree_queued
    have hnw : ∀ w, s.winner w ≠ some c := by
      intro w hw
      have hcw : s.attWork c = w := (hc.winner_is_root w c hw).2
      rw [← hcw, hsame, hnoWin] at hw
      cases hw
    exact h1.set_parent c p hfree hsame hnw
  | mergeCas a _ hready hpass hnoWin hroot hhead htree =>
    exact hc.set_winner a CompletionKind.VerifiedMerge _ hroot hnoWin
      (fun m hm => by
        cases hm with
        | head => exact Or.inr ⟨rfl, rfl⟩
        | tail _ hmem => exact Or.inl hmem)
  | adoptNonCode a _ hstate hroot hnoWin hzero hnoCas =>
    exact hc.set_winner a CompletionKind.NonCodeDecision s.mergeLog hroot hnoWin
      (fun m hm => Or.inl hm)
  | _ => exact hc

/-- v2.1 主定理：任意可达状态满足 `V21Core`。 -/
theorem kernel_safety_v21 (s : KernelState) (hr : Reachable s) : KernelInvV21 s := by
  induction hr with
  | init s h => exact init_satisfies_inv_v21 s h
  | step _ _ _ hs ih => exact step_preserves_inv_v21 _ _ ih hs

theorem v21_core (s : KernelState) (hr : Reachable s) :
    V21Core s.attState s.attParent s.attWork s.winner s.workState s.completionKind
      s.mergeLog s.attReturnEvidence :=
  kernel_safety_v21 s hr

/-- T1.3（F06）：子尝试与父同工单、不进入合并管线、永不成为赢家。 -/
theorem t1_worker_never_winner (s : KernelState) (hr : Reachable s) (a p : Nat)
    (hchild : s.attParent a = some p) :
    s.attWork a = s.attWork p ∧
    (s.attState a ≠ AttemptState.Verifying ∧ s.attState a ≠ AttemptState.ReadyToMerge ∧
     s.attState a ≠ AttemptState.Integrating ∧ s.attState a ≠ AttemptState.Integrated) ∧
    s.winner (s.attWork a) ≠ some a := by
  have hc := v21_core s hr
  have hne : s.attParent a ≠ none := by
    rw [hchild]
    intro hh
    cases hh
  refine ⟨hc.child_same_work a p hchild, hc.child_not_in_merge a hne, ?_⟩
  intro hw
  exact hne (hc.winner_is_root (s.attWork a) a hw).1

/-- T1.3（F06）：`Returned` 只属于子尝试，并且必携返回证据。 -/
theorem t1_returned_is_child_with_evidence (s : KernelState) (hr : Reachable s) (a : Nat)
    (hst : s.attState a = AttemptState.Returned) :
    s.attParent a ≠ none ∧ s.attReturnEvidence a = true :=
  (v21_core s hr).returned_is_child a hst

/-- T1.4（E4）：`Succeeded ⇔ completion_kind ≠ None`。 -/
theorem t1_kind_iff_succeeded (s : KernelState) (hr : Reachable s) (w : Nat) :
    s.workState w = WorkState.Succeeded ↔ s.completionKind w ≠ none :=
  (v21_core s hr).kind_iff_succeeded w

/-- T7.3（F11）：任意一步跃迁若改动 `headOid` 或 `mergeLog`，该步必为验证合并步。 -/
theorem t7_step_ref_mutation_verified (s s' : KernelState) (hs : Step s s')
    (hmut : s'.headOid ≠ s.headOid ∨ s'.mergeLog ≠ s.mergeLog) :
    ∃ a, s.attState a = AttemptState.ReadyToMerge ∧
         s.attVerify a = VerifyOutcome.Passed ∧
         s.attParent a = none ∧
         s.headOid = s.attVerifiedBase a ∧
         s'.headOid = s.attVerifiedCand a ∧
         s.treeOf s'.headOid = s.attVerifiedTree a ∧
         s'.winner (s.attWork a) = some a ∧
         s'.completionKind (s.attWork a) = some CompletionKind.VerifiedMerge := by
  cases hs with
  | mergeCas a _ hready hpass hnoWin hroot hhead htree =>
    have hwin : (if s.attWork a = s.attWork a then some a else s.winner (s.attWork a))
        = some a := if_pos rfl
    have hkind : (if s.attWork a = s.attWork a then some CompletionKind.VerifiedMerge
        else s.completionKind (s.attWork a)) = some CompletionKind.VerifiedMerge := if_pos rfl
    exact ⟨a, hready, hpass, hroot, hhead, rfl, htree.symm, hwin, hkind⟩
  | _ => rcases hmut with hm | hm <;> exact (hm rfl).elim

/-- T7.4（F09/F11）：把某工单的完成种类置为 `NonCodeDecision` 的那一步，
不改 `headOid`，不改 `mergeLog`，并且赢家是 base/candidate 树哈希相等的根尝试。 -/
theorem t7_noncode_adoption_zero_merge (s s' : KernelState) (hs : Step s s') (w : Nat)
    (hpre : s.completionKind w ≠ some CompletionKind.NonCodeDecision)
    (hpost : s'.completionKind w = some CompletionKind.NonCodeDecision) :
    s'.headOid = s.headOid ∧ s'.mergeLog = s.mergeLog ∧
    ∃ a, s.attWork a = w ∧ s.attParent a = none ∧
         s.attCandTree a = s.attBaseTree a ∧ s'.winner w = some a := by
  cases hs with
  | adoptNonCode a _ hstate hroot hnoWin hzero hnoCas =>
    have hpost' : (if w = s.attWork a then some CompletionKind.NonCodeDecision
        else s.completionKind w) = some CompletionKind.NonCodeDecision := hpost
    by_cases hw : w = s.attWork a
    · have hwin : (if w = s.attWork a then some a else s.winner w) = some a := if_pos hw
      exact ⟨rfl, rfl, a, hw.symm, hroot, hzero, hwin⟩
    · rw [if_neg hw] at hpost'
      exact absurd hpost' hpre
  | mergeCas a _ hready hpass hnoWin hroot hhead htree =>
    have hpost' : (if w = s.attWork a then some CompletionKind.VerifiedMerge
        else s.completionKind w) = some CompletionKind.NonCodeDecision := hpost
    by_cases hw : w = s.attWork a
    · rw [if_pos hw] at hpost'
      cases hpost'
    · rw [if_neg hw] at hpost'
      exact absurd hpost' hpre
  | _ => exact absurd hpost hpre

/-- T7.4（可达层）：完成种类为 `NonCodeDecision` 的工单在合并日志里没有任何记录。 -/
theorem t7_noncode_work_has_no_merge_record (s : KernelState) (hr : Reachable s) (w : Nat)
    (hk : s.completionKind w = some CompletionKind.NonCodeDecision)
    (m : MergeRecord) (hm : m ∈ s.mergeLog) : m.workId ≠ w := by
  have hvm := (v21_core s hr).merge_record_kind m hm
  intro hw
  rw [hw, hk] at hvm
  cases hvm

/-- T1.4（E4）：依赖全部带完成种类（无论 `VerifiedMerge` 还是 `NonCodeDecision`）时，
下游 `Queued` 尝试可以启动。被采纳的非代码工单同样解除下游阻塞。 -/
theorem t1_adopted_dependency_unblocks (s : KernelState) (hr : Reachable s) (b : Nat)
    (hlive : s.crashed = false)
    (hq : s.attState b = AttemptState.Queued)
    (hcap : s.slotHolders.length < s.maxSlots)
    (hfree : b ∉ s.slotHolders)
    (hdeps : ∀ d, d ∈ s.deps (s.attWork b) →
      (s.completionKind d = some CompletionKind.NonCodeDecision ∨
       s.completionKind d = some CompletionKind.VerifiedMerge)) :
    ∃ s', Step s s' ∧ s'.attState b = AttemptState.Executing := by
  have hc := v21_core s hr
  have hsucc : ∀ d, d ∈ s.deps (s.attWork b) → s.workState d = WorkState.Succeeded := by
    intro d hd
    apply (hc.kind_iff_succeeded d).mpr
    rcases hdeps d hd with hk | hk <;> (rw [hk]; intro hh; cases hh)
  refine ⟨_, Step.startAttempt s b hlive hq hsucc hcap hfree, ?_⟩
  show (if b = b then AttemptState.Executing else s.attState b) = AttemptState.Executing
  exact if_pos rfl

/-! ## 正向可达性见证（A05：防止空洞通过） -/

/-- 见证用初态：工单 0 无依赖，工单 1 依赖工单 0；尝试 2 属于工单 1，其余尝试属于工单 0。 -/
def witnessInit : KernelState where
  dMax := 2
  maxSpawnBudget := 3
  workState := fun _ => WorkState.Runnable
  deps := fun w => if w = 1 then [0] else []
  winner := fun _ => none
  attWork := fun a => if a = 2 then 1 else 0
  attState := fun _ => AttemptState.Queued
  attDepth := fun _ => 0
  attVerify := fun _ => VerifyOutcome.None
  attBase := fun _ => 0
  attCand := fun _ => 0
  attVerifiedBase := fun _ => 0
  attVerifiedCand := fun _ => 0
  attHoldsSlot := fun _ => false
  treeState := fun _ => TreeState.Idle
  treeOwner := fun _ => none
  liveWriter := fun _ _ => False
  backupSnapshot := fun _ => false
  artifacts := fun _ _ => none
  tombstoneAudit := fun _ _ => False
  spawnUsed := 0
  tokIssued := fun _ => false
  tokSpentCount := fun _ => 0
  mergeLog := []
  effPhase := fun _ => EffectPhase.None
  effAuthTok := fun _ => none
  effScopedAllowed := fun _ => false
  externalExecCount := fun _ => 0
  crashed := false
  attParent := fun _ => none
  attChildGen := fun _ => 0
  delegGen := fun _ => 0
  attReturnEvidence := fun _ => false
  attSpecRev := fun _ => 1
  workAcceptedRev := fun _ => 1
  treeOf := fun oid => oid + 100
  attBaseTree := fun _ => 100
  attCandTree := fun _ => 100
  attVerifiedTree := fun _ => 0
  headOid := 10
  completionKind := fun _ => none
  actionCapPermitted := fun e => e = 0
  maxSlots := 2
  slotHolders := []

theorem witnessInit_init : Init witnessInit := by
  unfold Init
  exact ⟨fun _ => Or.inr rfl, fun _ => rfl, fun _ => rfl, fun _ => Nat.zero_le _,
         fun _ => rfl, fun _ => rfl, fun _ => rfl, fun _ => rfl, fun _ _ hh => hh,
         fun _ _ => rfl, rfl, fun _ => ⟨rfl, rfl⟩, rfl, fun _ => ⟨rfl, rfl, rfl, rfl⟩,
         rfl, fun _ => rfl, fun _ => rfl, fun _ => ⟨rfl, rfl⟩, rfl⟩

/-- 见证 1：验证合并赢家可达（`Queued → Executing → Verifying → ReadyToMerge → Integrated`）。 -/
theorem witness_verified_merge_winner_reachable :
    ∃ s, Reachable s ∧ s.winner 0 = some 0 ∧
      s.attState 0 = AttemptState.Integrated ∧
      s.workState 0 = WorkState.Succeeded ∧
      s.completionKind 0 = some CompletionKind.VerifiedMerge ∧
      s.headOid = 20 ∧ s.mergeLog.length = 1 := by
  have r0 : Reachable witnessInit := Reachable.init witnessInit witnessInit_init
  have r1 := Reachable.step _ _ r0
    (Step.startAttempt witnessInit 0 rfl rfl (by
      intro d hd
      have hd' : d ∈ ([] : List Nat) := hd
      cases hd') (by decide) (by decide))
  have r2 := Reachable.step _ _ r1 (Step.submitCandidate _ 0 20 rfl rfl rfl)
  have r3 := Reachable.step _ _ r2 (Step.verifyPassed _ 0 rfl rfl)
  have r4 := Reachable.step _ _ r3 (Step.mergeCas _ 0 rfl rfl rfl rfl rfl rfl rfl)
  exact ⟨_, r4, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- 见证 2：非代码采纳赢家可达；`headOid` 与 `mergeLog` 未变；下游工单 1 的尝试随后启动。 -/
theorem witness_noncode_adoption_winner_reachable :
    ∃ s, Reachable s ∧ s.winner 0 = some 0 ∧
      s.workState 0 = WorkState.Succeeded ∧
      s.completionKind 0 = some CompletionKind.NonCodeDecision ∧
      s.headOid = witnessInit.headOid ∧ s.mergeLog = [] ∧
      s.attState 2 = AttemptState.Executing := by
  have r0 : Reachable witnessInit := Reachable.init witnessInit witnessInit_init
  have r1 := Reachable.step _ _ r0
    (Step.startAttempt witnessInit 0 rfl rfl (by
      intro d hd
      have hd' : d ∈ ([] : List Nat) := hd
      cases hd') (by decide) (by decide))
  have r2 := Reachable.step _ _ r1
    (Step.adoptNonCode _ 0 rfl (Or.inl rfl) rfl rfl rfl
      (by
        intro i _ hst
        have hst' : (if i = 0 then AttemptState.Executing else AttemptState.Queued)
            = AttemptState.Integrating := hst
        by_cases hi0 : i = 0
        · rw [if_pos hi0] at hst'
          cases hst'
        · rw [if_neg hi0] at hst'
          cases hst'))
  have r3 := Reachable.step _ _ r2
    (Step.startAttempt _ 2 rfl rfl
      (by
        intro d hd
        have hd' : d ∈ [0] := hd
        have hd0 : d = 0 := by
          rcases List.mem_cons.mp hd' with hz | hz
          · exact hz
          · cases hz
        subst hd0
        rfl) (by decide) (by decide))
  exact ⟨_, r3, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- 见证 3：子尝试携返回证据进入 `Returned`，父尝试在完整 F04 守卫下被唤醒。 -/
theorem witness_returned_child_and_parent_wake_reachable :
    ∃ s, Reachable s ∧ s.attState 1 = AttemptState.Returned ∧
      s.attParent 1 = some 0 ∧ s.attReturnEvidence 1 = true ∧
      s.attState 0 = AttemptState.Executing ∧ s.attHoldsSlot 0 = true ∧
      s.winner 0 = none ∧ s.spawnUsed = 1 := by
  have r0 : Reachable witnessInit := Reachable.init witnessInit witnessInit_init
  have r1 := Reachable.step _ _ r0
    (Step.startAttempt witnessInit 0 rfl rfl (by
      intro d hd
      have hd' : d ∈ ([] : List Nat) := hd
      cases hd') (by decide) (by decide))
  have r2 := Reachable.step _ _ r1
    (Step.acquireTree _ 0 0 rfl rfl rfl (fun _ hh => hh))
  have r3 := Reachable.step _ _ r2
    (Step.spawnWorker _ 0 1 rfl rfl rfl rfl (by decide) rfl rfl
      (by first | decide | exact Nat.zero_lt_succ 2))
  have r4 := Reachable.step _ _ r3
    (Step.startAttempt _ 1 rfl rfl (by
      intro d hd
      have hd' : d ∈ ([] : List Nat) := hd
      cases hd') (by decide) (by decide))
  have r5 := Reachable.step _ _ r4 (Step.publishArtifact _ 1 7 1 42 rfl rfl)
  have r6 := Reachable.step _ _ r5
    (Step.childReturn _ 1 0 7 1
      { contentHash := 42, initialHash := 42, tombstoned := false, producer := 1 } rfl rfl rfl rfl rfl rfl)
  have r7 := Reachable.step _ _ r6
    (Step.resumeFromChildren _ 0 0 rfl rfl
      (by
        intro c hcp _
        have hcp' : (if c = 1 then some 0 else (none : Option Nat)) = some 0 := hcp
        by_cases hc1 : c = 1
        · rw [hc1]
          exact Or.inl rfl
        · rw [if_neg hc1] at hcp'
          cases hcp')
      (by
        intro c hcp y hw
        have hcp' : (if c = 1 then some 0 else (none : Option Nat)) = some 0 := hcp
        by_cases hc1 : c = 1
        · rw [hc1] at hw
          have hw' : (if y = 0 then (1 : Nat) = 0 else False) := hw
          by_cases hy : y = 0
          · rw [if_pos hy] at hw'
            exact absurd hw' (by decide)
          · rw [if_neg hy] at hw'
            exact hw'
        · rw [if_neg hc1] at hcp'
          cases hcp')
      (Or.inl rfl)
      (by
      intro d hd
      have hd' : d ∈ ([] : List Nat) := hd
      cases hd')
      rfl ⟨rfl, rfl⟩ rfl (by first | decide | exact Nat.zero_lt_succ 2)
      ⟨rfl, by
        intro c hcp
        have hcp' : (if c = 1 then some 0 else (none : Option Nat)) = some 0 := hcp
        by_cases hc1 : c = 1
        · rw [hc1]; rfl
        · rw [if_neg hc1] at hcp'; cases hcp'⟩ (by decide) (by decide))
  exact ⟨_, r7, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- v2.1 F07：任意可达状态中，通过 `ScopedGrant` 授权的效果必满足 `actionCapPermitted = true`。 -/
theorem t4_scoped_requires_cap (s : KernelState) (hr : Reachable s) :
    ∀ e, s.effScopedAllowed e = true → s.actionCapPermitted e = true := by
  induction hr with
  | init s h =>
    rcases h with ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, heff, _⟩
    intro e he
    rw [(heff e).2.2.1] at he
    cases he
  | step _ _ _ hs ih =>
    cases hs with
    | useScopedGrantAndIntent e _ _ hcap =>
      intro i hi
      by_cases hie : i = e
      · subst hie; exact hcap
      · simp [hie] at hi; exact ih i hi
    | _ => exact ih

/-- v2.1 F09：任意可达状态中，所有尝试的缓存树哈希严格等于真实 `treeOf`。 -/
theorem v21_tree_correspondence (s : KernelState) (hr : Reachable s) :
    ∀ a, s.attBaseTree a = s.treeOf (s.attBase a) ∧ s.attCandTree a = s.treeOf (s.attCand a) := by
  induction hr with
  | init s h =>
    rcases h with ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, htree, _⟩
    exact htree
  | step _ _ _ hs ih =>
    cases hs with
    | startAttempt a _ _ _ _ _ =>
      intro i
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia]; exact ih i
    | submitCandidate a cand _ _ _ =>
      intro i
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia]; exact ih i
    | _ => exact ih

/-- v2.1 F09：非代码采纳不仅满足缓存树相等，而且赢家尝试的真实 `treeOf (attCand a) = treeOf (attBase a)`。 -/
theorem t7_noncode_adoption_actual_trees_equal (s s' : KernelState) (hr : Reachable s)
    (hs : Step s s') (w : Nat)
    (hpre : s.completionKind w ≠ some CompletionKind.NonCodeDecision)
    (hpost : s'.completionKind w = some CompletionKind.NonCodeDecision) :
    ∃ a, s.attWork a = w ∧ s.attParent a = none ∧
      s.treeOf (s.attCand a) = s.treeOf (s.attBase a) ∧ s'.winner w = some a := by
  cases hs with
  | adoptNonCode a _ _ hroot _ hzero _ =>
    have hpost' : (if w = s.attWork a then some CompletionKind.NonCodeDecision
        else s.completionKind w) = some CompletionKind.NonCodeDecision := hpost
    by_cases hw : w = s.attWork a
    · have ⟨hb, hc⟩ := v21_tree_correspondence s hr a
      have hactual : s.treeOf (s.attCand a) = s.treeOf (s.attBase a) :=
        hc.symm.trans (hzero.trans hb)
      have hwin : (if w = s.attWork a then some a else s.winner w) = some a := if_pos hw
      exact ⟨a, hw.symm, hroot, hactual, hwin⟩
    · rw [if_neg hw] at hpost'
      exact absurd hpost' hpre
  | mergeCas a _ _ _ _ _ _ _ =>
    have hpost' : (if w = s.attWork a then some CompletionKind.VerifiedMerge
        else s.completionKind w) = some CompletionKind.NonCodeDecision := hpost
    by_cases hw : w = s.attWork a
    · rw [if_pos hw] at hpost'; cases hpost'
    · rw [if_neg hw] at hpost'; exact absurd hpost' hpre
  | _ => exact absurd hpost hpre

/-- v2.1 F10：存在可达状态进入 `Integrating` 临界窗口，且此时同工单的 `adoptNonCode` 被守卫阻断。 -/
theorem witness_integrating_blocks_adopt :
    ∃ s, Reachable s ∧ s.attState 0 = AttemptState.Integrating ∧
      ∀ s', Step s s' → ∀ w, w = s.attWork 0 →
        s'.completionKind w ≠ some CompletionKind.NonCodeDecision := by
  have r0 : Reachable witnessInit := Reachable.init witnessInit witnessInit_init
  have r1 := Reachable.step _ _ r0
    (Step.startAttempt witnessInit 0 rfl rfl (by intro d hd; cases hd) (by decide) (by decide))
  have r2 := Reachable.step _ _ r1 (Step.submitCandidate _ 0 20 rfl rfl rfl)
  have r3 := Reachable.step _ _ r2 (Step.verifyPassed _ 0 rfl rfl)
  have r4 := Reachable.step _ _ r3 (Step.enterIntegrating _ 0 rfl rfl rfl rfl rfl)
  refine ⟨_, r4, rfl, ?_⟩
  intro s' hs w hw hk
  cases hs with
  | adoptNonCode a _ _ _ _ _ hnoCas =>
    by_cases hwa : w = witnessInit.attWork a
    · exact absurd rfl (hnoCas 0 (hw.symm.trans hwa))
    · have hk' : (if w = witnessInit.attWork a then some CompletionKind.NonCodeDecision
          else witnessInit.completionKind w) = some CompletionKind.NonCodeDecision := hk
      rw [if_neg hwa] at hk'
      cases hk'
  | mergeCas a _ _ _ _ _ _ _ =>
    have hk' : (if w = witnessInit.attWork a then some CompletionKind.VerifiedMerge
        else witnessInit.completionKind w) = some CompletionKind.NonCodeDecision := hk
    split at hk' <;> cases hk'
  | _ => cases hk

/-- v2.1 F04：`slotHolders` 与 `attHoldsSlot = true` 严格双射、无重复且受 `maxSlots` 约束，
彻底杜绝“计数器数值 ≤ maxSlots 但实际持槽者超额”的伪证明。 -/
theorem t6_slot_holders_exact (s : KernelState) (hr : Reachable s) :
    s.slotHolders.Nodup ∧ s.slotHolders.length ≤ s.maxSlots ∧
    (∀ a, a ∈ s.slotHolders ↔ s.attHoldsSlot a = true) := by
  induction hr with
  | init s h =>
    rcases h with ⟨_, _, _, _, _, hslot, _, _, _, _, _, _, _, _, _, _, _, _, hsl⟩
    refine ⟨by rw [hsl]; exact List.nodup_nil, by rw [hsl]; exact Nat.zero_le _, ?_⟩
    intro a
    rw [hsl]
    simp [hslot a]
  | step s _ _ hs ih =>
    rcases ih with ⟨hnodup, hlen, hbij⟩
    cases hs with
    | startAttempt a _ _ _ hcap hfree =>
      refine ⟨List.nodup_cons.mpr ⟨hfree, hnodup⟩, Nat.succ_le_of_lt hcap, ?_⟩
      intro i
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia, hbij i]
    | resumeFromChildren p _ _ _ _ _ _ _ _ _ _ _ _ hcap hfree =>
      refine ⟨List.nodup_cons.mpr ⟨hfree, hnodup⟩, Nat.succ_le_of_lt hcap, ?_⟩
      intro i
      by_cases hip : i = p
      · subst hip; simp
      · simp [hip, hbij i]
    | waitChildren a _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia, hbij i]
    | verifyFlaky a _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hia : i = a
      · subst hia; simp
      · simp [hia, hbij i]
    | spawnWorker p _ _ _ _ _ _ _ _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hip : i = p
      · subst hip; simp
      · simp [hip, hbij i]
    | childReturn c _ _ _ _ _ _ _ _ _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hic : i = c
      · subst hic; simp
      · simp [hic, hbij i]
    | mergeCas a _ _ _ _ _ _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hcond : i = a ∨ s.attWork i = s.attWork a
      · rcases hcond with h1 | h2
        · subst h1; simp
        · simp [h2]
      · have h1 : i ≠ a := fun e => hcond (Or.inl e)
        have h2 : s.attWork i ≠ s.attWork a := fun e => hcond (Or.inr e)
        simp [h1, h2, hbij i]
    | adoptNonCode a _ _ _ _ _ _ =>
      refine ⟨hnodup.filter _, Nat.le_trans (List.length_filter_le _ _) hlen, ?_⟩
      intro i
      rw [List.mem_filter]
      by_cases hcond : i = a ∨ s.attWork i = s.attWork a
      · rcases hcond with h1 | h2
        · subst h1; simp
        · simp [h2]
      · have h1 : i ≠ a := fun e => hcond (Or.inl e)
        have h2 : s.attWork i ≠ s.attWork a := fun e => hcond (Or.inr e)
        simp [h1, h2, hbij i]
    | _ => exact ⟨hnodup, hlen, hbij⟩

/-- v2.1 F04 推论：当 `maxSlots = 1` 时，任意可达状态最多只有 1 个尝试实际持有执行槽位。 -/
theorem t6_max_one_slot_mutual_exclusion (s : KernelState) (hr : Reachable s)
    (h1 : s.maxSlots = 1) (a b : Nat)
    (ha : s.attHoldsSlot a = true) (hb : s.attHoldsSlot b = true) : a = b := by
  have ⟨_, hlen, hbij⟩ := t6_slot_holders_exact s hr
  have hma : a ∈ s.slotHolders := (hbij a).mpr ha
  have hmb : b ∈ s.slotHolders := (hbij b).mpr hb
  rw [h1] at hlen
  cases hL : s.slotHolders with
  | nil => rw [hL] at hma; cases hma
  | cons x xs =>
    rw [hL] at hlen hma hmb
    have hxs : xs = [] := by
      cases xs with
      | nil => rfl
      | cons y ys => simp at hlen
    subst hxs
    simp at hma hmb
    exact hma.trans hmb.symm

end ADE.CoreKernel
