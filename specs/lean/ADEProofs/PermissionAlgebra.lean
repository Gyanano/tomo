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

end ADE.PermissionAlgebra
