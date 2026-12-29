/-!
# ADE v2.1 信任污点无界机器证明（Lean 4，覆盖 T4.4，零 Mathlib）

对应 `docs/ade-spec.md` 域 4 / 域 5（E6、F13）：

1. `Trust` 是 4 元全序，`UntrustedExternal` 最低。
2. 工单创建时，内核把 `creation_trust` 定为"声明信任与全部上游 `creation_trust` 的最小值"。
3. `creation_trust` 写入后不变。
4. 运行期 `ExecutionTrust` 从 `creation_trust` 出发，只降不升。
5. `ExecutionTrust = UntrustedExternal` 时，`AutoAllow` 恒为假。

工单编号按创建顺序分配（`0 .. n-1`），依赖只能指向已存在的工单，所以依赖图天然无环。
-/

namespace ADE.TrustTaint

/-- 信任级别（与 Rust `TrustLevel` 一致）。 -/
inductive Trust where
  | UntrustedExternal
  | InternalDerived
  | HumanAuthored
  | TrustedKernel
  deriving DecidableEq, Repr

def Trust.rank : Trust → Nat
  | .UntrustedExternal => 0
  | .InternalDerived => 1
  | .HumanAuthored => 2
  | .TrustedKernel => 3

/-- 两个信任级别取较低者。 -/
def Trust.meet (a b : Trust) : Trust :=
  if a.rank ≤ b.rank then a else b

theorem meet_le_left (a b : Trust) : (Trust.meet a b).rank ≤ a.rank := by
  cases a <;> cases b <;> decide

theorem meet_le_right (a b : Trust) : (Trust.meet a b).rank ≤ b.rank := by
  cases a <;> cases b <;> decide

theorem meet_eq_or (a b : Trust) : Trust.meet a b = a ∨ Trust.meet a b = b := by
  cases a <;> cases b <;> decide

theorem eq_untrusted_of_rank_le_zero (t : Trust) (h : t.rank ≤ 0) :
    t = Trust.UntrustedExternal := by
  cases t with
  | UntrustedExternal => rfl
  | InternalDerived => exact absurd h (by decide)
  | HumanAuthored => exact absurd h (by decide)
  | TrustedKernel => exact absurd h (by decide)

theorem rank_le_of_eq_le_eq {a b c d : Trust}
    (h1 : a = b) (h : b.rank ≤ c.rank) (h2 : d = c) : a.rank ≤ d.rank := by
  subst h1
  subst h2
  exact h

theorem mem_of_list_eq {x : Nat} {l1 l2 : List Nat} (e : l1 = l2) (h : x ∈ l1) : x ∈ l2 := by
  subst e
  exact h

/-- 把声明信任与依赖列表里每个上游的 `creation_trust` 逐个取较低者。 -/
def foldTrust (trust : Nat → Trust) (init : Trust) : List Nat → Trust
  | [] => init
  | d :: rest => foldTrust trust (Trust.meet init (trust d)) rest

theorem foldTrust_le_init (trust : Nat → Trust) (ds : List Nat) :
    ∀ (init : Trust), (foldTrust trust init ds).rank ≤ init.rank := by
  induction ds with
  | nil =>
    intro init
    exact Nat.le_refl init.rank
  | cons d rest ih =>
    intro init
    have h1 : (foldTrust trust (Trust.meet init (trust d)) rest).rank
        ≤ (Trust.meet init (trust d)).rank := ih (Trust.meet init (trust d))
    have h2 : (foldTrust trust init (d :: rest)).rank
        ≤ (Trust.meet init (trust d)).rank := h1
    exact Nat.le_trans h2 (meet_le_left init (trust d))

theorem foldTrust_le_dep (trust : Nat → Trust) (ds : List Nat) :
    ∀ (init : Trust) (x : Nat), x ∈ ds → (foldTrust trust init ds).rank ≤ (trust x).rank := by
  induction ds with
  | nil =>
    intro init x hx
    cases hx
  | cons d rest ih =>
    intro init x hx
    have hx' : x = d ∨ x ∈ rest := List.mem_cons.mp hx
    cases hx' with
    | inl hk =>
      have h1 : (foldTrust trust (Trust.meet init (trust d)) rest).rank
          ≤ (Trust.meet init (trust d)).rank :=
        foldTrust_le_init trust rest (Trust.meet init (trust d))
      have h2 : (foldTrust trust init (d :: rest)).rank
          ≤ (Trust.meet init (trust d)).rank := h1
      have h3 : (foldTrust trust init (d :: rest)).rank ≤ (trust d).rank :=
        Nat.le_trans h2 (meet_le_right init (trust d))
      have e : trust x = trust d := congrArg trust hk
      exact rank_le_of_eq_le_eq rfl h3 e
    | inr ht =>
      have h1 : (foldTrust trust (Trust.meet init (trust d)) rest).rank ≤ (trust x).rank :=
        ih (Trust.meet init (trust d)) x ht
      have h2 : (foldTrust trust init (d :: rest)).rank ≤ (trust x).rank := h1
      exact h2

/-- 工单创建 DAG。工单编号是 `0 .. n-1`。 -/
structure Dag where
  n : Nat
  declared : Nat → Trust
  deps : Nat → List Nat
  trust : Nat → Trust

def Dag.empty : Dag :=
  { n := 0,
    declared := fun _ => Trust.TrustedKernel,
    deps := fun _ => [],
    trust := fun _ => Trust.TrustedKernel }

/-- 创建 1 个新工单：编号取 `g.n`，`creation_trust` 取声明信任与全部上游的最小值。 -/
def Dag.create (g : Dag) (decl : Trust) (ds : List Nat) : Dag :=
  { n := g.n + 1,
    declared := fun w => if w = g.n then decl else g.declared w,
    deps := fun w => if w = g.n then ds else g.deps w,
    trust := fun w => if w = g.n then foldTrust g.trust decl ds else g.trust w }

/-- 可达 DAG：从空图出发，每次创建的依赖都指向已存在的工单。 -/
inductive DagReachable : Dag → Prop where
  | empty : DagReachable Dag.empty
  | create (g : Dag) (decl : Trust) (ds : List Nat) :
      DagReachable g → (∀ d, d ∈ ds → d < g.n) → DagReachable (Dag.create g decl ds)

structure DagInv (g : Dag) : Prop where
  le_declared : ∀ w, w < g.n → (g.trust w).rank ≤ (g.declared w).rank
  deps_precede : ∀ w, w < g.n → ∀ d, d ∈ g.deps w → d < w
  le_deps : ∀ w, w < g.n → ∀ d, d ∈ g.deps w → (g.trust w).rank ≤ (g.trust d).rank

theorem empty_inv : DagInv Dag.empty := by
  refine ⟨?_, ?_, ?_⟩
  · intro w hw
    exact absurd hw (Nat.not_lt_zero w)
  · intro w hw
    exact absurd hw (Nat.not_lt_zero w)
  · intro w hw
    exact absurd hw (Nat.not_lt_zero w)

theorem create_preserves_inv (g : Dag) (decl : Trust) (ds : List Nat)
    (hinv : DagInv g) (hds : ∀ d, d ∈ ds → d < g.n) :
    DagInv (Dag.create g decl ds) := by
  have tNew : (Dag.create g decl ds).trust g.n = foldTrust g.trust decl ds := ite_eq_left rfl
  have dNew : (Dag.create g decl ds).declared g.n = decl := ite_eq_left rfl
  have depsNew : (Dag.create g decl ds).deps g.n = ds := ite_eq_left rfl
  have tOld : ∀ w, w ≠ g.n → (Dag.create g decl ds).trust w = g.trust w :=
    fun w hw => ite_eq_right hw
  have dOld : ∀ w, w ≠ g.n → (Dag.create g decl ds).declared w = g.declared w :=
    fun w hw => ite_eq_right hw
  have depsOld : ∀ w, w ≠ g.n → (Dag.create g decl ds).deps w = g.deps w :=
    fun w hw => ite_eq_right hw
  have ltOld : ∀ w, w < (Dag.create g decl ds).n → w ≠ g.n → w < g.n := by
    intro w hw hne
    have hw' : w < g.n + 1 := hw
    exact Nat.lt_of_le_of_ne (Nat.le_of_lt_succ hw') hne
  refine ⟨?_, ?_, ?_⟩
  · intro w hw
    by_cases hwn : w = g.n
    · have tAt : (Dag.create g decl ds).trust w = foldTrust g.trust decl ds :=
        (congrArg (Dag.create g decl ds).trust hwn).trans tNew
      have dAt : (Dag.create g decl ds).declared w = decl :=
        (congrArg (Dag.create g decl ds).declared hwn).trans dNew
      exact rank_le_of_eq_le_eq tAt (foldTrust_le_init g.trust ds decl) dAt
    · exact rank_le_of_eq_le_eq (tOld w hwn) (hinv.le_declared w (ltOld w hw hwn)) (dOld w hwn)
  · intro w hw d hd
    by_cases hwn : w = g.n
    · have depsAt : (Dag.create g decl ds).deps w = ds :=
        (congrArg (Dag.create g decl ds).deps hwn).trans depsNew
      have hd' : d ∈ ds := mem_of_list_eq depsAt hd
      have hlt : d < g.n := hds d hd'
      exact Nat.lt_of_lt_of_le hlt (Nat.le_of_eq hwn.symm)
    · have hd' : d ∈ g.deps w := mem_of_list_eq (depsOld w hwn) hd
      exact hinv.deps_precede w (ltOld w hw hwn) d hd'
  · intro w hw d hd
    by_cases hwn : w = g.n
    · have tAt : (Dag.create g decl ds).trust w = foldTrust g.trust decl ds :=
        (congrArg (Dag.create g decl ds).trust hwn).trans tNew
      have depsAt : (Dag.create g decl ds).deps w = ds :=
        (congrArg (Dag.create g decl ds).deps hwn).trans depsNew
      have hd' : d ∈ ds := mem_of_list_eq depsAt hd
      have hdn : d ≠ g.n := Nat.ne_of_lt (hds d hd')
      exact rank_le_of_eq_le_eq tAt (foldTrust_le_dep g.trust ds decl d hd') (tOld d hdn)
    · have hlt : w < g.n := ltOld w hw hwn
      have hd' : d ∈ g.deps w := mem_of_list_eq (depsOld w hwn) hd
      have hdw : d < w := hinv.deps_precede w hlt d hd'
      have hdn : d ≠ g.n := Nat.ne_of_lt (Nat.lt_trans hdw hlt)
      exact rank_le_of_eq_le_eq (tOld w hwn) (hinv.le_deps w hlt d hd') (tOld d hdn)

theorem reachable_inv (g : Dag) (hr : DagReachable g) : DagInv g := by
  induction hr with
  | empty => exact empty_inv
  | create g decl ds _ hds ih => exact create_preserves_inv g decl ds ih hds

/-- T4.4-a：任意可达 DAG 上，`creation_trust(w) ≤ declared_trust(w)`。 -/
theorem t4_taint_le_declared (g : Dag) (hr : DagReachable g) (w : Nat) (hw : w < g.n) :
    (g.trust w).rank ≤ (g.declared w).rank :=
  (reachable_inv g hr).le_declared w hw

/-- 依赖严格先于被依赖者创建（依赖图无环）。 -/
theorem t4_deps_precede (g : Dag) (hr : DagReachable g) (w : Nat) (hw : w < g.n)
    (d : Nat) (hd : d ∈ g.deps w) : d < w :=
  (reachable_inv g hr).deps_precede w hw d hd

/-- 传递上游关系：`Upstream g w u` 表示 `u` 是 `w` 的直接或间接依赖。 -/
inductive Upstream (g : Dag) : Nat → Nat → Prop where
  | direct (w d : Nat) : d ∈ g.deps w → Upstream g w d
  | step (w d u : Nat) : d ∈ g.deps w → Upstream g d u → Upstream g w u

/-- T4.4-b：任意可达 DAG 上，工单的 `creation_trust` 不高于它的任何直接上游。 -/
theorem t4_taint_no_upstream_escalation (g : Dag) (hr : DagReachable g) (w : Nat)
    (hw : w < g.n) (d : Nat) (hd : d ∈ g.deps w) :
    (g.trust w).rank ≤ (g.trust d).rank :=
  (reachable_inv g hr).le_deps w hw d hd

/-- T4.4-b（传递版）：工单的 `creation_trust` 不高于它的任何直接或间接上游。 -/
theorem t4_taint_no_upstream_escalation_trans (g : Dag) (hr : DagReachable g)
    (w u : Nat) (hup : Upstream g w u) :
    w < g.n → (g.trust w).rank ≤ (g.trust u).rank := by
  have hinv := reachable_inv g hr
  induction hup with
  | direct w d hd =>
    intro hw
    exact hinv.le_deps w hw d hd
  | step w d u hd _ ih =>
    intro hw
    have hdw : d < w := hinv.deps_precede w hw d hd
    exact Nat.le_trans (hinv.le_deps w hw d hd) (ih (Nat.lt_trans hdw hw))

/-- DAG 扩展关系：`g'` 由 `g` 经过 0 次或多次创建得到。 -/
inductive DagExt (g : Dag) : Dag → Prop where
  | refl : DagExt g g
  | create (g' : Dag) (decl : Trust) (ds : List Nat) :
      DagExt g g' → DagExt g (Dag.create g' decl ds)

/-- T4.4-c：`creation_trust` 写入后不变。后续任意多次创建都不改写已有工单的信任、声明与依赖。 -/
theorem t4_taint_immutable (g g' : Dag) (hext : DagExt g g') :
    g.n ≤ g'.n ∧
    ∀ w, w < g.n →
      g'.trust w = g.trust w ∧ g'.declared w = g.declared w ∧ g'.deps w = g.deps w := by
  induction hext with
  | refl => exact ⟨Nat.le_refl g.n, fun _ _ => ⟨rfl, rfl, rfl⟩⟩
  | create g' decl ds _ ih =>
    have hn : g.n ≤ (Dag.create g' decl ds).n := Nat.le_trans ih.1 (Nat.le_succ g'.n)
    refine ⟨hn, ?_⟩
    intro w hw
    have hne : w ≠ g'.n := Nat.ne_of_lt (Nat.lt_of_lt_of_le hw ih.1)
    have e1 : (Dag.create g' decl ds).trust w = g'.trust w := ite_eq_right hne
    have e2 : (Dag.create g' decl ds).declared w = g'.declared w := ite_eq_right hne
    have e3 : (Dag.create g' decl ds).deps w = g'.deps w := ite_eq_right hne
    have old := ih.2 w hw
    exact ⟨e1.trans old.1, e2.trans old.2.1, e3.trans old.2.2⟩

/-! ## 运行期 `ExecutionTrust`：从 `creation_trust` 出发，只降不升 -/

structure ExecState where
  current : Trust
  consumed : Nat

def ExecState.start (creation : Trust) : ExecState :=
  { current := creation, consumed := 0 }

/-- 尝试读入 1 份材料（子尝试交接、专精 Bot 输出、外部内容）：`ExecutionTrust` 取较低者。 -/
def ExecState.consume (s : ExecState) (input : Trust) : ExecState :=
  { current := Trust.meet s.current input, consumed := s.consumed + 1 }

inductive ExecReachable (creation : Trust) : ExecState → Prop where
  | start : ExecReachable creation (ExecState.start creation)
  | consume (s : ExecState) (input : Trust) :
      ExecReachable creation s → ExecReachable creation (ExecState.consume s input)

/-- T4.4-d：`ExecutionTrust(a, t+1) ≤ ExecutionTrust(a, t)`，并且不高于刚读入的材料。 -/
theorem t4_exec_trust_monotone (s : ExecState) (input : Trust) :
    (ExecState.consume s input).current.rank ≤ s.current.rank ∧
    (ExecState.consume s input).current.rank ≤ input.rank :=
  ⟨meet_le_left s.current input, meet_le_right s.current input⟩

theorem exec_le_creation (creation : Trust) (s : ExecState)
    (hs : ExecReachable creation s) : s.current.rank ≤ creation.rank := by
  induction hs with
  | start => exact Nat.le_refl creation.rank
  | consume s input _ ih =>
    have h1 : (ExecState.consume s input).current.rank ≤ s.current.rank :=
      meet_le_left s.current input
    exact Nat.le_trans h1 ih

/-- `AutoAllow` 判定：`ExecutionTrust = UntrustedExternal` 时恒为假；其余情况由策略决定。 -/
def autoAllow (policyAllows : Bool) (t : Trust) : Bool :=
  match t with
  | .UntrustedExternal => false
  | _ => policyAllows

theorem autoAllow_untrusted (policyAllows : Bool) :
    autoAllow policyAllows Trust.UntrustedExternal = false := rfl

/-- T4.4-e：只要工单有 1 个直接或间接上游的 `creation_trust` 是 `UntrustedExternal`，
该工单名下任意尝试在任意时刻的 `AutoAllow` 都为假（与策略取值无关）。 -/
theorem t4_untrusted_upstream_blocks_auto_allow (g : Dag) (hr : DagReachable g)
    (w u : Nat) (hw : w < g.n) (hup : Upstream g w u)
    (hu : g.trust u = Trust.UntrustedExternal)
    (s : ExecState) (hs : ExecReachable (g.trust w) s) (policyAllows : Bool) :
    autoAllow policyAllows s.current = false := by
  have h1 : (g.trust w).rank ≤ (g.trust u).rank :=
    t4_taint_no_upstream_escalation_trans g hr w u hup hw
  have h2 : (g.trust u).rank = 0 := congrArg Trust.rank hu
  have h3 : s.current.rank ≤ 0 :=
    Nat.le_trans (exec_le_creation (g.trust w) s hs) (Nat.le_trans h1 (Nat.le_of_eq h2))
  have h4 : s.current = Trust.UntrustedExternal := eq_untrusted_of_rank_le_zero s.current h3
  exact (congrArg (autoAllow policyAllows) h4).trans (autoAllow_untrusted policyAllows)

/-- 运行期读入不可信材料之后，`AutoAllow` 立即为假。 -/
theorem t4_untrusted_input_blocks_auto_allow (s : ExecState) (policyAllows : Bool) :
    autoAllow policyAllows (ExecState.consume s Trust.UntrustedExternal).current = false := by
  have h3 : (ExecState.consume s Trust.UntrustedExternal).current.rank ≤ 0 :=
    meet_le_right s.current Trust.UntrustedExternal
  have h4 := eq_untrusted_of_rank_le_zero _ h3
  exact (congrArg (autoAllow policyAllows) h4).trans (autoAllow_untrusted policyAllows)

/-! ## 正向可达性见证（防止空洞成立） -/

/-- 工单 0：外部不可信材料，无依赖。 -/
def dag1 : Dag := Dag.create Dag.empty Trust.UntrustedExternal []

/-- 工单 1：人类声明为 `HumanAuthored`，但依赖工单 0。 -/
def witnessDag : Dag := Dag.create dag1 Trust.HumanAuthored [0]

theorem dag1_reachable : DagReachable dag1 :=
  DagReachable.create Dag.empty Trust.UntrustedExternal [] DagReachable.empty
    (by
      intro d hd
      cases hd)

theorem witnessDag_reachable : DagReachable witnessDag :=
  DagReachable.create dag1 Trust.HumanAuthored [0] dag1_reachable
    (by
      intro d hd
      have h0 : d = 0 := List.mem_singleton.mp hd
      have h1 : 0 < dag1.n := by decide
      exact Nat.lt_of_le_of_lt (Nat.le_of_eq h0) h1)

/-- 见证 5：存在可达 DAG 与工单，其 `creation_trust` 严格低于 `declared_trust`，
并且该工单确有 1 个上游。 -/
theorem witness_taint_lowered_reachable :
    ∃ g w, DagReachable g ∧ w < g.n ∧
      (g.trust w).rank < (g.declared w).rank ∧
      g.trust w = Trust.UntrustedExternal ∧
      g.declared w = Trust.HumanAuthored ∧
      Upstream g w 0 :=
  ⟨witnessDag, 1, witnessDag_reachable, by decide, by decide, by decide, by decide,
    Upstream.direct 1 0 (by decide)⟩

/-- 见证：信任足够时 `AutoAllow` 可以为真（T4.4-e 的结论不是因为 `autoAllow` 恒假）。 -/
theorem witness_auto_allow_possible :
    ∃ s, ExecReachable Trust.HumanAuthored s ∧ autoAllow true s.current = true :=
  ⟨ExecState.start Trust.HumanAuthored, ExecReachable.start, rfl⟩

/-- 见证：运行期降级可达（尝试从 `HumanAuthored` 降到 `UntrustedExternal`）。 -/
theorem witness_exec_trust_lowered :
    ∃ s, ExecReachable Trust.HumanAuthored s ∧ s.current = Trust.UntrustedExternal :=
  ⟨ExecState.consume (ExecState.start Trust.HumanAuthored) Trust.UntrustedExternal,
    ExecReachable.consume _ _ ExecReachable.start, by decide⟩

/-! 域 4 B18、域 8 B38。应答回合只读，缺来源或评级的历史记忆失败关闭。 -/
structure Memory where
  source : Option Nat
  trust : Option Trust

def Memory.read (m : Memory) : Trust :=
  match m.source, m.trust with
  | some _, some t => t
  | _, _ => .UntrustedExternal

def writeMemory (id : Nat) (s : ExecState) (answering : Bool) (t : Trust) : Option Memory :=
  if answering || s.current == .UntrustedExternal then none
  else some ⟨some id, some (s.current.meet t)⟩

theorem memory_write_bound {id s answering t m} (h : writeMemory id s answering t = some m) :
    answering = false ∧ s.current ≠ .UntrustedExternal ∧ m.source = some id ∧
    m.read.rank ≤ s.current.rank := by
  simp [writeMemory] at h
  rcases h with ⟨⟨ha, ht⟩, rfl⟩
  exact ⟨ha, ht, rfl, meet_le_left _ _⟩

def teammateReply (asker : ExecState) (materials : Nat → Trust) (ids : List Nat) :=
  foldTrust materials asker.current ids

theorem teammate_reply_bound (s : ExecState) (f : Nat → Trust) (ids : List Nat) :
    (teammateReply s f ids).rank ≤ s.current.rank ∧
    ∀ i ∈ ids, (teammateReply s f ids).rank ≤ (f i).rank :=
  ⟨foldTrust_le_init f ids _, foldTrust_le_dep f ids _⟩

inductive Material where
  | memory (m : Memory)
  | response (materials : Nat → Trust) (ids : List Nat)
  | ownerText (t : Trust)
  | humanAnswered (optionSelected : Bool)

def rating (s : ExecState) : Material → Trust
  | .memory m => m.read
  | .response f ids => teammateReply s f ids
  | .ownerText t => t
  | .humanAnswered true => Trust.HumanAuthored.meet s.current
  | .humanAnswered false => .HumanAuthored

def ingest (s : ExecState) (x : Material) := s.consume (rating s x)

theorem trust_fold_monotone (xs : List Material) (s : ExecState) :
    (xs.foldl ingest s).current.rank ≤ s.current.rank := by
  induction xs generalizing s with
  | nil => exact Nat.le_refl _
  | cons x xs ih => exact Nat.le_trans (ih (ingest s x)) (meet_le_left _ _)

theorem human_answered_no_laundering (s : ExecState) (choice : Bool) :
    (ingest s (.humanAnswered choice)).current.rank ≤ s.current.rank ∧
    (s.current = .UntrustedExternal →
      (ingest s (.humanAnswered choice)).current = .UntrustedExternal) :=
  ⟨meet_le_left _ _, fun h => eq_untrusted_of_rank_le_zero _
    (Nat.le_trans (meet_le_left _ _) (Nat.le_of_eq (congrArg Trust.rank h)))⟩

theorem witness_w11_tainted_answer :
    let s := ExecState.start .HumanAuthored
    let t := ingest (ingest s (.memory ⟨some 7, some .InternalDerived⟩))
      (.response (fun _ => .UntrustedExternal) [5])
    t.current = .UntrustedExternal ∧ (ingest t (.humanAnswered false)).current = .UntrustedExternal ∧
    (ingest t (.humanAnswered true)).current = .UntrustedExternal := by decide

end ADE.TrustTaint
