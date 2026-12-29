/-! §4.1 T4/T7、域 5 B25。摘要抽象为带键的逐节值，缺节失败关闭。
历史序号不参与有效性比较。调用链与创建链均不限长。 -/
namespace ADE.PolicyDeps

inductive Key where
  | host | bot (id : Nat) | protectedSet | recipe (target : Nat) | autonomy | rule (id : Nat)
  deriving DecidableEq, Repr

structure Bot where
  id : Nat
  creators : List Nat
  deriving DecidableEq

structure Chain where
  caller : Bot
  ancestors : List Bot
  deriving DecidableEq

def CapChain (a : Chain) : List Nat :=
  (a.caller :: a.ancestors).flatMap fun b => b.id :: b.creators

theorem cap_chain_complete (a : Chain) (b : Nat) :
    b ∈ CapChain a ↔ ∃ x ∈ a.caller :: a.ancestors, b = x.id ∨ b ∈ x.creators := by
  rw [CapChain, List.mem_flatMap]
  simp only [List.mem_cons]

inductive Object where
  | manifest (a : Chain) | token (a : Chain) | card (a : Chain) | grant (a : Chain)
  | verified (target : Nat) | review (target : Nat)
  | executeRule (a : Chain) (id : Nat)
  | continueTurn | completeNonCode | resume (i : Nat) | autoMerge (target : Nat)
  deriving DecidableEq

def caps (a : Chain) : List Key := .host :: .protectedSet :: (CapChain a).map Key.bot

def DepKeys : Object → List Key
  | .manifest a | .token a | .card a | .grant a => caps a
  | .verified t | .review t => [.protectedSet, .recipe t]
  | .executeRule a r => .rule r :: caps a
  | .continueTurn | .completeNonCode | .resume _ => [.autonomy]
  | .autoMerge t => [.autonomy, .protectedSet, .recipe t]

structure Envelope where
  revision : Nat
  read : Key → Option Nat

-- 判定函数的输入与静态表分别定义，使漏列 Protected 或某一创建者可被检测。
def capInputs (P : Envelope) (a : Chain) : List (Option Nat) :=
  P.read .host :: P.read .protectedSet :: (CapChain a).map (fun b => P.read (.bot b))

def inputs (P : Envelope) : Object → List (Option Nat)
  | .manifest a | .token a | .card a | .grant a => capInputs P a
  | .verified t | .review t => [P.read .protectedSet, P.read (.recipe t)]
  | .executeRule a r => P.read (.rule r) :: capInputs P a
  | .continueTurn | .completeNonCode | .resume _ => [P.read .autonomy]
  | .autoMerge t => [P.read .autonomy, P.read .protectedSet, P.read (.recipe t)]

theorem inputs_match_table (P : Envelope) (o : Object) :
    inputs P o = (DepKeys o).map P.read := by
  cases o <;> simp [inputs, DepKeys, capInputs, caps, Function.comp_def]

theorem policy_deps_sound {X Y : Type} (o : Object) (P Q : Envelope)
    (D : List (Option Nat) → X → Y) (x : X)
    (h : ∀ k ∈ DepKeys o, P.read k = Q.read k) :
    D (inputs P o) x = D (inputs Q o) x := by
  rw [inputs_match_table, inputs_match_table, List.map_congr_left h]

structure Stamp where
  issuedAt : Nat
  digest : Key → Option Nat

def issue (P : Envelope) : Stamp := ⟨P.revision, P.read⟩

abbrev Valid (o : Object) (p : Stamp) (P : Envelope) : Prop :=
  ∀ k ∈ DepKeys o, p.digest k = P.read k ∧ P.read k ≠ none

def change (P : Envelope) (k : Key) (v : Nat) : Envelope :=
  ⟨P.revision + 1, fun j => if j = k then some v else P.read j⟩

theorem preserve_unrelated {P : Envelope} {o : Object} {p : Stamp} {k : Key}
    (h : Valid o p P) (hne : k ∉ DepKeys o) (v : Nat) : Valid o p (change P k v) := by
  intro j hj
  have hjk : j ≠ k := by rintro rfl; contradiction
  simp only [change, ite_eq_right hjk]
  exact h j hj

theorem rule_create_preserves_unrelated {P : Envelope} {o : Object} {p : Stamp}
    (h : Valid o p P) (r v : Nat) (fresh : P.read (.rule r) = none) :
    Valid o p (change P (.rule r) v) :=
  preserve_unrelated h (fun hk => (h _ hk).2 fresh) v

theorem tighten_invalidates_dependents {P Q : Envelope} {o : Object} {p : Stamp} {k : Key}
    (h : Valid o p P) (hk : k ∈ DepKeys o) (hd : P.read k ≠ Q.read k) :
    ¬Valid o p Q := fun h' => hd ((h k hk).1.symm.trans (h' k hk).1)

-- Revoked 由 0 表示，活跃规则的节摘要使用 succ。
def revoke (P : Envelope) (r : Nat) := change P (.rule r) 0

theorem revoke_invalidates_dependents {P : Envelope} {o : Object} {p : Stamp} {r v : Nat}
    (h : Valid o p P) (hk : Key.rule r ∈ DepKeys o) (live : P.read (.rule r) = some (v+1)) :
    ¬Valid o p (revoke P r) := by
  apply tighten_invalidates_dependents h hk
  simp [live, revoke, change]

theorem ancestor_tightening_invalidates_grant {P Q : Envelope} {a : Chain} {b : Nat} {p : Stamp}
    (h : Valid (.grant a) p P) (hb : b ∈ CapChain a) (hd : P.read (.bot b) ≠ Q.read (.bot b)) :
    ¬Valid (.grant a) p Q :=
  tighten_invalidates_dependents h (by simp [DepKeys, caps, hb]) hd

structure Proof where
  kind : Object
  subject : Nat
  repo : Nat
  target : Nat
  input : Nat
  deps : Stamp

abbrev Bound (p : Proof) (o : Object) (a repo target input : Nat) (P : Envelope) :=
  p.kind = o ∧ p.subject = a ∧ p.repo = repo ∧ p.target = target ∧ p.input = input ∧ Valid o p.deps P

def sign (P : Envelope) (o : Object) (a repo target input : Nat) : Proof :=
  ⟨o, a, repo, target, input, issue P⟩

inductive AuthorizationSource where
  | Token (id : Nat) | Grant (id : Nat) | Rule (id : Nat) (p : Proof) | AutoMerge (p : Proof)

def sample : Envelope := ⟨1, fun k => match k with
  | .rule _ => none
  | _ => some 1⟩

def root (b : Nat) : Chain := ⟨⟨b, []⟩, []⟩

theorem witness_w18_reauthorize :
    let Q := change sample .protectedSet 2
    let o := Object.grant (root 1)
    Valid o (issue sample) sample ∧ ¬Valid o (issue sample) Q ∧ Valid o (issue Q) Q := by
  dsimp only
  have h : Valid (.grant (root 1)) (issue sample) sample := by
    simp [Valid, issue, sample, DepKeys, caps, CapChain, root]
  refine ⟨h, tighten_invalidates_dependents h (k := .protectedSet) (by simp [DepKeys,caps])
    (by simp [sample,change]), ?_⟩
  simp [Valid, issue, sample, DepKeys, caps, CapChain, root, change]

theorem witness_w27_eight_parallel :
    ∀ i : Nat, i < 8 →
    let Q := change sample (.rule 9) 1
    Valid (.card (root i)) (issue sample) Q ∧ Valid (.grant (root i)) (issue sample) Q ∧
    Valid (.verified i) (issue sample) Q := by
  intro i _
  refine ⟨rule_create_preserves_unrelated ?_ 9 1 rfl,
          rule_create_preserves_unrelated ?_ 9 1 rfl, rule_create_preserves_unrelated ?_ 9 1 rfl⟩ <;>
    simp [Valid, issue, sample, DepKeys, caps, CapChain, root]

end ADE.PolicyDeps
