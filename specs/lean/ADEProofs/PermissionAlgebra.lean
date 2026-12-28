/-!
# ADE v2.0 权限代数与 L0 边界无界机器证明（Lean 4，零 Mathlib、零 sorry）

证明范围（覆盖定理 T4）：
1. 无界谓词权限格 `CapPred α := α → Prop` 的全部偏序与格公理。
2. 具体 64 位位集权限格 `Cap64 := BitVec 64`（与 Rust `CapSet(u64)` 严格同构）的偏序、交、并、吸收、单调棘轮与实时父子求交定理。
3. 任意长度委派链（`List Cap64`）上的归纳定理：任意深度后代的有效权限 `≤` 根权限。
4. `ScopedGrant` 对全部高危禁止类别的硬编码拒绝定理（对所有授权实例无界成立）。
-/

namespace ADE.PermissionAlgebra

/-- 无界谓词权限集合（任意能力原子类型 `α`）。 -/
def CapPred (α : Type) := α → Prop

def CapPred.le {α : Type} (a b : CapPred α) : Prop := ∀ x, a x → b x
def CapPred.meet {α : Type} (a b : CapPred α) : CapPred α := fun x => a x ∧ b x
def CapPred.join {α : Type} (a b : CapPred α) : CapPred α := fun x => a x ∨ b x
def CapPred.bot (α : Type) : CapPred α := fun _ => False
def CapPred.top (α : Type) : CapPred α := fun _ => True

theorem pred_le_refl {α : Type} (a : CapPred α) : CapPred.le a a :=
  fun _ h => h

theorem pred_le_trans {α : Type} (a b c : CapPred α)
    (hab : CapPred.le a b) (hbc : CapPred.le b c) : CapPred.le a c :=
  fun x hx => hbc x (hab x hx)

theorem pred_meet_le_left {α : Type} (a b : CapPred α) :
    CapPred.le (CapPred.meet a b) a :=
  fun _ h => h.1

theorem pred_meet_le_right {α : Type} (a b : CapPred α) :
    CapPred.le (CapPred.meet a b) b :=
  fun _ h => h.2

theorem pred_le_join_left {α : Type} (a b : CapPred α) :
    CapPred.le a (CapPred.join a b) :=
  fun _ h => Or.inl h

theorem pred_le_join_right {α : Type} (a b : CapPred α) :
    CapPred.le b (CapPred.join a b) :=
  fun _ h => Or.inr h

theorem pred_meet_comm {α : Type} (a b : CapPred α) :
    ∀ x, CapPred.meet a b x ↔ CapPred.meet b a x :=
  fun _ => ⟨fun h => ⟨h.2, h.1⟩, fun h => ⟨h.2, h.1⟩⟩

theorem pred_join_comm {α : Type} (a b : CapPred α) :
    ∀ x, CapPred.join a b x ↔ CapPred.join b a x :=
  fun _ => ⟨fun h => h.symm, fun h => h.symm⟩

theorem pred_absorb_meet_join {α : Type} (a b : CapPred α) :
    ∀ x, CapPred.meet a (CapPred.join a b) x ↔ a x :=
  fun _ => ⟨fun h => h.1, fun h => ⟨h, Or.inl h⟩⟩

theorem pred_absorb_join_meet {α : Type} (a b : CapPred α) :
    ∀ x, CapPred.join a (CapPred.meet a b) x ↔ a x :=
  fun _ => ⟨fun h => h.elim id (fun hm => hm.1), fun h => Or.inl h⟩

theorem pred_ratchet_mono {α : Type} (cap limit : CapPred α) :
    CapPred.le (CapPred.meet cap limit) cap :=
  pred_meet_le_left cap limit

/-- 具体 64 位能力格（与 Rust `CapSet(u64)` 严格同构）。 -/
abbrev Cap64 := BitVec 64

def capLe (a b : Cap64) : Bool := (a &&& ~~~b) == 0#64
def capMeet (a b : Cap64) : Cap64 := a &&& b
def capJoin (a b : Cap64) : Cap64 := a ||| b
def capBot : Cap64 := 0#64
def capTop : Cap64 := BitVec.allOnes 64

def capRatchet (cap limit : Cap64) : Cap64 := capMeet cap limit

def effectiveChild (localCap parentEff resourceBound : Cap64) : Cap64 :=
  capMeet (capMeet localCap parentEff) resourceBound

theorem capLe_iff_getLsbD (a b : Cap64) :
    capLe a b = true ↔ ∀ i : Nat, i < 64 → a.getLsbD i = true → b.getLsbD i = true := by
  constructor
  · intro h i hi ha
    have heq : (a &&& ~~~b) = 0#64 := eq_of_beq h
    have hb := congrArg (fun v : BitVec 64 => v.getLsbD i) heq
    have hnb : (a &&& ~~~b).getLsbD i = (a.getLsbD i && !b.getLsbD i) := by
      simp [hi]
    rw [hnb, ha] at hb
    simpa using hb
  · intro h
    apply beq_iff_eq.mpr
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have hnb : (a &&& ~~~b).getLsbD i = (a.getLsbD i && !b.getLsbD i) := by
      simp [hi]
    rw [hnb]
    cases ha : a.getLsbD i with
    | false => simp
    | true => simp [h i hi ha]

theorem capLe_refl (a : Cap64) : capLe a a = true := by
  rw [capLe_iff_getLsbD]
  intro _ _ h; exact h

theorem capLe_antisymm (a b : Cap64) (hab : capLe a b = true) (hba : capLe b a = true) :
    a = b := by
  rw [capLe_iff_getLsbD] at hab hba
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  cases ha : a.getLsbD i <;> cases hb : b.getLsbD i
  · rfl
  · exact (Bool.false_ne_true (ha ▸ hba i hi hb)).elim
  · exact (Bool.false_ne_true (hb ▸ hab i hi ha)).elim
  · rfl

theorem capLe_trans (a b c : Cap64) (hab : capLe a b = true) (hbc : capLe b c = true) :
    capLe a c = true := by
  rw [capLe_iff_getLsbD] at hab hbc ⊢
  intro i hi ha
  exact hbc i hi (hab i hi ha)

theorem capMeet_idem (a : Cap64) : capMeet a a = a := by
  unfold capMeet; exact BitVec.and_self

theorem capJoin_idem (a : Cap64) : capJoin a a = a := by
  unfold capJoin; exact BitVec.or_self

theorem capMeet_comm (a b : Cap64) : capMeet a b = capMeet b a := by
  unfold capMeet; exact BitVec.and_comm a b

theorem capJoin_comm (a b : Cap64) : capJoin a b = capJoin b a := by
  unfold capJoin; exact BitVec.or_comm a b

theorem capMeet_assoc (a b c : Cap64) :
    capMeet (capMeet a b) c = capMeet a (capMeet b c) := by
  unfold capMeet; exact BitVec.and_assoc a b c

theorem capJoin_assoc (a b c : Cap64) :
    capJoin (capJoin a b) c = capJoin a (capJoin b c) := by
  unfold capJoin; exact BitVec.or_assoc a b c

theorem capAbsorb_meet_join (a b : Cap64) :
    capMeet a (capJoin a b) = a := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  have h1 : (a &&& (a ||| b)).getLsbD i = (a.getLsbD i && (a.getLsbD i || b.getLsbD i)) := by simp [hi]
  rw [capMeet, capJoin, h1]
  cases a.getLsbD i <;> simp

theorem capAbsorb_join_meet (a b : Cap64) :
    capJoin a (capMeet a b) = a := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  have h1 : (a ||| (a &&& b)).getLsbD i = (a.getLsbD i || (a.getLsbD i && b.getLsbD i)) := by simp [hi]
  rw [capMeet, capJoin, h1]
  cases a.getLsbD i <;> simp

theorem capMeet_top (a : Cap64) : capMeet a capTop = a := by
  unfold capMeet capTop
  exact BitVec.and_allOnes

theorem capJoin_bot (a : Cap64) : capJoin a capBot = a := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  rw [capJoin, capBot]
  simp [hi]

theorem capMeet_le_left (a b : Cap64) : capLe (capMeet a b) a = true := by
  rw [capLe_iff_getLsbD]
  intro i _ h
  simp [capMeet, BitVec.getLsbD_and] at h
  exact h.1

theorem capMeet_le_right (a b : Cap64) : capLe (capMeet a b) b = true := by
  rw [capLe_iff_getLsbD]
  intro i _ h
  simp [capMeet, BitVec.getLsbD_and] at h
  exact h.2

theorem capLe_join_left (a b : Cap64) : capLe a (capJoin a b) = true := by
  rw [capLe_iff_getLsbD]
  intro i _ h
  simp [capJoin, BitVec.getLsbD_or, h]

theorem capLe_join_right (a b : Cap64) : capLe b (capJoin a b) = true := by
  rw [capLe_iff_getLsbD]
  intro i _ h
  simp [capJoin, BitVec.getLsbD_or, h]

/-- 核心定理 T4-Ratchet：父权限收紧后，子权限通过实时求交恒满足 `nextChild ≤ nextParent`。 -/
theorem ratchet_preserves_parent_child_order
    (parent child pLimit cLimit resourceBound : Cap64) :
    capLe (capRatchet parent pLimit) parent = true ∧
    capLe (effectiveChild (capRatchet child cLimit) (capRatchet parent pLimit) resourceBound)
          (capRatchet parent pLimit) = true := by
  constructor
  · exact capMeet_le_left parent pLimit
  · unfold effectiveChild
    exact capLe_trans _ (capMeet (capRatchet child cLimit) (capRatchet parent pLimit)) _
      (capMeet_le_left _ _)
      (capMeet_le_right _ _)

/-- 任意长度委派链上的有效权限计算。 -/
def chainEffective (root : Cap64) : List Cap64 → Cap64
  | [] => root
  | localCap :: rest => chainEffective (capMeet localCap root) rest

/-- 无界归纳定理：对任意深度的父子委派链，后代有效权限恒 `≤` 根权限。 -/
theorem delegation_chain_bounded_by_root (root : Cap64) (chain : List Cap64) :
    capLe (chainEffective root chain) root = true := by
  induction chain generalizing root with
  | nil => exact capLe_refl root
  | cons localCap rest ih =>
    simp only [chainEffective]
    exact capLe_trans _ (capMeet localCap root) _ (ih (capMeet localCap root)) (capMeet_le_right localCap root)

/-- 与 Rust `ActionClass` 一致的动作分类。 -/
inductive ActionClass where
  | TicketWriteback
  | NonProtectedBranchPush
  | ProtectedBranchPush
  | PolicyRelax
  | ProtectedPathWrite
  | CredentialOrSandboxWeaken
  | DestructiveDelete
  | UnknownExternalWrite
  deriving DecidableEq, Repr

def isScopedGrantAllowed : ActionClass → Bool
  | .TicketWriteback => true
  | .NonProtectedBranchPush => true
  | .ProtectedBranchPush => false
  | .PolicyRelax => false
  | .ProtectedPathWrite => false
  | .CredentialOrSandboxWeaken => false
  | .DestructiveDelete => false
  | .UnknownExternalWrite => false

structure ScopedGrant where
  grantId : Nat
  allowedClass : ActionClass
  remainingUses : Nat
  expiresAtMs : Nat
  policyRev : Nat

def tryDeduct (g : ScopedGrant) (reqClass : ActionClass) (curRev nowMs : Nat) : Option ScopedGrant :=
  if isScopedGrantAllowed reqClass && (reqClass == g.allowedClass)
     && (curRev == g.policyRev) && (g.remainingUses > 0) && (nowMs < g.expiresAtMs) then
    some { g with remainingUses := g.remainingUses - 1 }
  else
    none

/-- 无界安全定理：任何情况下 `ScopedGrant` 都绝不会放行任何高危禁止类别。 -/
theorem scoped_grant_blocks_all_forbidden
    (g : ScopedGrant) (reqClass : ActionClass) (curRev nowMs : Nat)
    (hforb : isScopedGrantAllowed reqClass = false) :
    tryDeduct g reqClass curRev nowMs = none := by
  unfold tryDeduct
  simp [hforb]

/-- 无界单调定理：`ScopedGrant` 每次扣减严格减少剩余次数 1。 -/
theorem scoped_grant_deduct_strictly_decreases
    (g g' : ScopedGrant) (reqClass : ActionClass) (curRev nowMs : Nat)
    (h : tryDeduct g reqClass curRev nowMs = some g') :
    g'.remainingUses + 1 = g.remainingUses := by
  unfold tryDeduct at h
  split at h
  · injection h with heq
    subst heq
    rename_i hcond
    have hpos : g.remainingUses > 0 := by
      simp [Bool.and_eq_true] at hcond
      exact hcond.1.2
    dsimp
    omega
  · cases h

/-!
## v2.1 增量（T4.3 / T4.5）

- E3 / F07：专精 Bot 有效权限 = `Requested ⊓ SettingsFloor ⊓ EffectiveCap(creator) ⊓ ResourceBound`。
- E3 / F08：沙箱档位取 3 个输入的最大值。
- E7 / F14：仓库实例绑定不匹配时，请求是严格 no-op。
-/

/-- F07：4 个操作数全部参与求交（与 Rust `CapSet::effective_specialist` 同构）。 -/
def specialistEffective (requested settingsFloor creatorEff resourceBound : Cap64) : Cap64 :=
  capMeet (capMeet (capMeet requested settingsFloor) creatorEff) resourceBound

/-- T4.3-a：专精 Bot 有效权限 `≤` 4 个操作数中的每一个。 -/
theorem t4_specialist_no_escalation (requested settingsFloor creatorEff resourceBound : Cap64) :
    capLe (specialistEffective requested settingsFloor creatorEff resourceBound) requested = true ∧
    capLe (specialistEffective requested settingsFloor creatorEff resourceBound) settingsFloor = true ∧
    capLe (specialistEffective requested settingsFloor creatorEff resourceBound) creatorEff = true ∧
    capLe (specialistEffective requested settingsFloor creatorEff resourceBound) resourceBound = true := by
  have h3 : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      (capMeet (capMeet requested settingsFloor) creatorEff) = true :=
    capMeet_le_left (capMeet (capMeet requested settingsFloor) creatorEff) resourceBound
  have h2 : capLe (capMeet (capMeet requested settingsFloor) creatorEff)
      (capMeet requested settingsFloor) = true :=
    capMeet_le_left (capMeet requested settingsFloor) creatorEff
  have h32 : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      (capMeet requested settingsFloor) = true :=
    capLe_trans _ (capMeet (capMeet requested settingsFloor) creatorEff) _ h3 h2
  have hr : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      requested = true :=
    capLe_trans _ (capMeet requested settingsFloor) _ h32 (capMeet_le_left requested settingsFloor)
  have hf : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      settingsFloor = true :=
    capLe_trans _ (capMeet requested settingsFloor) _ h32 (capMeet_le_right requested settingsFloor)
  have hc : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      creatorEff = true :=
    capLe_trans _ (capMeet (capMeet requested settingsFloor) creatorEff) _ h3
      (capMeet_le_right (capMeet requested settingsFloor) creatorEff)
  have hb : capLe (specialistEffective requested settingsFloor creatorEff resourceBound)
      resourceBound = true :=
    capMeet_le_right (capMeet (capMeet requested settingsFloor) creatorEff) resourceBound
  exact ⟨hr, hf, hc, hb⟩

/-- 专精创建链上的一个环节：每个环节各带请求权限、设置下限、资源上界。 -/
structure SpecialistSpec where
  requested : Cap64
  settingsFloor : Cap64
  resourceBound : Cap64

/-- 任意长度专精创建链上的有效权限（上一环节的有效权限是下一环节的创建者权限）。 -/
def specialistChainEffective (root : Cap64) : List SpecialistSpec → Cap64
  | [] => root
  | s :: rest =>
    specialistChainEffective
      (specialistEffective s.requested s.settingsFloor root s.resourceBound) rest

/-- T4.3-b：任意长度的专精创建链上，后代有效权限恒 `≤` 根权限。 -/
theorem t4_specialist_chain_bounded_by_root (root : Cap64) (chain : List SpecialistSpec) :
    capLe (specialistChainEffective root chain) root = true := by
  induction chain generalizing root with
  | nil => exact capLe_refl root
  | cons s rest ih =>
    simp only [specialistChainEffective]
    exact capLe_trans _
      (specialistEffective s.requested s.settingsFloor root s.resourceBound) _
      (ih (specialistEffective s.requested s.settingsFloor root s.resourceBound))
      (t4_specialist_no_escalation s.requested s.settingsFloor root s.resourceBound).2.2.1

/-- 正向见证：存在非空权限的专精 Bot（求交结果不恒为空，定理不是空洞成立）。 -/
theorem witness_specialist_nonempty_cap :
    specialistEffective capTop capTop capTop capTop = capTop := by
  have e : capMeet capTop capTop = capTop := capMeet_top capTop
  show capMeet (capMeet (capMeet capTop capTop) capTop) capTop = capTop
  simp only [e]

/-- 沙箱档位（与 Rust `SandboxTier` 一致；`rank` 越大隔离越强）。 -/
inductive SandboxTier where
  | LocalTrusted
  | NativeLightweight
  | ContainerOrRemote
  deriving DecidableEq, Repr

def SandboxTier.rank : SandboxTier → Nat
  | .LocalTrusted => 0
  | .NativeLightweight => 1
  | .ContainerOrRemote => 2

def tierMax (a b : SandboxTier) : SandboxTier :=
  if a.rank ≤ b.rank then b else a

/-- F08：专精 Bot 档位 = 创建者档位、设置默认档位、请求档位三者的最大值。 -/
def specialistTier (creator settingsDefault requested : SandboxTier) : SandboxTier :=
  tierMax (tierMax creator settingsDefault) requested

/-- T4.3-c：专精 Bot 档位不低于 3 个输入中的任何一个。 -/
theorem t4_specialist_tier_floor (creator settingsDefault requested : SandboxTier) :
    creator.rank ≤ (specialistTier creator settingsDefault requested).rank ∧
    settingsDefault.rank ≤ (specialistTier creator settingsDefault requested).rank ∧
    requested.rank ≤ (specialistTier creator settingsDefault requested).rank := by
  cases creator <;> cases settingsDefault <;> cases requested <;> decide

/-- 正向见证：请求更强隔离时，档位确实被抬高。 -/
theorem witness_specialist_tier_raised :
    specialistTier .LocalTrusted .NativeLightweight .ContainerOrRemote = .ContainerOrRemote := by
  decide

/-- 内核侧的仓库实例绑定与受保护状态（F14）。 -/
structure RepoKernel where
  repoInstanceId : Nat
  mountGeneration : Nat
  revision : Nat
  protectedState : Nat
  deriving DecidableEq, Repr

/-- 变更型 Arbiter 请求携带的四层绑定与负载。 -/
structure ArbiterRequest where
  repoInstanceId : Nat
  mountGeneration : Nat
  expectedRevision : Nat
  authenticated : Bool
  payload : Nat
  deriving DecidableEq, Repr

/-- 四层绑定全部匹配。 -/
abbrev RequestMatches (k : RepoKernel) (r : ArbiterRequest) : Prop :=
  r.repoInstanceId = k.repoInstanceId ∧ r.mountGeneration = k.mountGeneration ∧
  r.expectedRevision = k.revision ∧ r.authenticated = true

/-- 变更型请求的内核处理：四层绑定全部匹配才改写受保护状态，否则原样返回。 -/
def applyRequest (k : RepoKernel) (r : ArbiterRequest) : RepoKernel :=
  if r.repoInstanceId = k.repoInstanceId ∧ r.mountGeneration = k.mountGeneration ∧
     r.expectedRevision = k.revision ∧ r.authenticated = true then
    { k with revision := k.revision + 1, protectedState := r.payload }
  else
    k

/-- 任一层绑定不匹配时，请求是严格 no-op（整个内核状态不变）。 -/
theorem t4_binding_mismatch_noop (k : RepoKernel) (r : ArbiterRequest)
    (hmis : ¬ RequestMatches k r) :
    applyRequest k r = k := by
  have hmis' : ¬ (r.repoInstanceId = k.repoInstanceId ∧ r.mountGeneration = k.mountGeneration ∧
      r.expectedRevision = k.revision ∧ r.authenticated = true) := hmis
  unfold applyRequest
  exact if_neg hmis'

/-- T4.5：`repo_instance_id` 或 `mount_generation` 不匹配时，受保护状态在请求前后相等。
本定理不假设 `repo_instance_id` 单调。 -/
theorem t4_repo_instance_mismatch_noop (k : RepoKernel) (r : ArbiterRequest)
    (hmis : r.repoInstanceId ≠ k.repoInstanceId ∨ r.mountGeneration ≠ k.mountGeneration) :
    applyRequest k r = k ∧ (applyRequest k r).protectedState = k.protectedState := by
  have hno : ¬ RequestMatches k r := by
    intro hm
    have hm' : r.repoInstanceId = k.repoInstanceId ∧ r.mountGeneration = k.mountGeneration ∧
        r.expectedRevision = k.revision ∧ r.authenticated = true := hm
    cases hmis with
    | inl h1 => exact h1 hm'.1
    | inr h2 => exact h2 hm'.2.1
  have e : applyRequest k r = k := t4_binding_mismatch_noop k r hno
  exact ⟨e, congrArg RepoKernel.protectedState e⟩

/-- 正向见证：四层绑定全部匹配的请求确实改写受保护状态（守卫可满足，no-op 定理不是空洞成立）。 -/
theorem witness_matching_request_applies (k : RepoKernel) (r : ArbiterRequest)
    (hm : RequestMatches k r) :
    (applyRequest k r).protectedState = r.payload ∧
    (applyRequest k r).revision = k.revision + 1 := by
  have hm' : r.repoInstanceId = k.repoInstanceId ∧ r.mountGeneration = k.mountGeneration ∧
      r.expectedRevision = k.revision ∧ r.authenticated = true := hm
  have e : applyRequest k r =
      { k with revision := k.revision + 1, protectedState := r.payload } := by
    unfold applyRequest
    exact if_pos hm'
  exact ⟨congrArg RepoKernel.protectedState e, congrArg RepoKernel.revision e⟩

/-- 正向见证：存在一个旧仓库实例的请求被拒绝，同时存在一个匹配请求被接受。 -/
theorem witness_stale_repo_rejected_and_fresh_accepted :
    (applyRequest ⟨7, 2, 5, 40⟩ ⟨6, 2, 5, true, 99⟩).protectedState = 40 ∧
    (applyRequest ⟨7, 2, 5, 40⟩ ⟨7, 2, 5, true, 99⟩).protectedState = 99 := by
  decide

end ADE.PermissionAlgebra
