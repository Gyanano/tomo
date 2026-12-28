/-!
# ADE v2.0 只读投影与前缀游标确定性无界机器证明（Lean 4，覆盖 T9，零 sorry）
-/

namespace ADE.Projection

structure ProjState where
  cursor : Nat
  sum : Nat
  deriving DecidableEq, Repr

structure DeltaEvent where
  seq : Nat
  value : Option Nat
  deriving DecidableEq, Repr

def initProj : ProjState := { cursor := 0, sum := 0 }

def applyEvent (st : ProjState) (ev : DeltaEvent) : ProjState :=
  if ev.seq ≤ st.cursor then
    st -- 重复区间幂等跳过
  else
    { cursor := ev.seq, sum := st.sum + ev.value.getD 0 }

def foldEvents (st : ProjState) (evs : List DeltaEvent) : ProjState :=
  evs.foldl applyEvent st

/-- T9.1: 任意无界事件日志上的 Snapshot + Tail Delta 与全量折叠恒等。 -/
theorem t9_snapshot_delta_prefix_equivalence (log : List DeltaEvent) (k : Nat) :
    foldEvents (foldEvents initProj (log.take k)) (log.drop k) = foldEvents initProj log := by
  unfold foldEvents
  rw [← List.foldl_append, List.take_append_drop]

/-- T9.2: 任意重复游标事件（`ev.seq ≤ st.cursor`）幂等，不改变投影状态。 -/
theorem t9_duplicate_delta_idempotent (st : ProjState) (ev : DeltaEvent)
    (hdup : ev.seq ≤ st.cursor) :
    applyEvent st ev = st := by
  unfold applyEvent
  simp [hdup]

/-- T9.3: 游标单调不减。 -/
theorem t9_cursor_monotonic (st : ProjState) (ev : DeltaEvent) :
    st.cursor ≤ (applyEvent st ev).cursor := by
  unfold applyEvent
  split
  · exact Nat.le_refl _
  · rename_i h
    exact Nat.le_of_not_le h

/-- T9.4: 任意长度事件序列保持游标单调不减。 -/
theorem t9_fold_cursor_monotonic (st : ProjState) (evs : List DeltaEvent) :
    st.cursor ≤ (foldEvents st evs).cursor := by
  induction evs generalizing st with
  | nil => exact Nat.le_refl _
  | cons hd tl ih =>
    unfold foldEvents at ih ⊢
    simp only [List.foldl_cons]
    exact Nat.le_trans (t9_cursor_monotonic st hd) (ih (applyEvent st hd))

/-!
## v2.1 增量（T9.5：终态注意力闭环与索引等价，E5 / F12）

- 内核维护"未关闭注意力索引" `KIndex`（`open_attentions`）。
- `ArbiterInboxProjector` 折叠同一条事件日志，得到收件箱 `Inbox`。
- 两者在任意事件前缀上给出相同的未关闭集合。
-/

/-- 复合注意力键：`(attempt_id, dedupe_key)`，与 `m1_orchestration.qnt` 完全对齐（F12）。 -/
abbrev AttnKey := Nat × Nat

/-- 与注意力相关的事件。`other` 代表其余全部事件。 -/
inductive AttnEvent where
  | raised (key : AttnKey)
  | resolved (key : AttnKey)
  | other
  deriving DecidableEq, Repr

/-- 内核未关闭索引：`true` 表示该 `(attempt_id, dedupe_key)` 未关闭。 -/
abbrev KIndex := AttnKey → Bool

/-- 收件箱投影：`none` = 无此项；`some false` = 未关闭；`some true` = 已关闭。 -/
abbrev Inbox := AttnKey → Option Bool

def kInit : KIndex := fun _ => false
def inboxInit : Inbox := fun _ => none

/-- 收件箱对 `AttentionResolved` 的处理：已有项标记为已关闭；没有此项时不产生任何变化。 -/
def closeItem : Option Bool → Option Bool
  | some _ => some true
  | none => none

def kernelApply (ix : KIndex) (e : AttnEvent) (x : AttnKey) : Bool :=
  match e with
  | .raised k => if x = k then true else ix x
  | .resolved k => if x = k then false else ix x
  | .other => ix x

def inboxApply (ib : Inbox) (e : AttnEvent) (x : AttnKey) : Option Bool :=
  match e with
  | .raised k => if x = k then some false else ib x
  | .resolved k => if x = k then closeItem (ib x) else ib x
  | .other => ib x

def kernelFold (ix : KIndex) (evs : List AttnEvent) : KIndex :=
  evs.foldl kernelApply ix

def inboxFold (ib : Inbox) (evs : List AttnEvent) : Inbox :=
  evs.foldl inboxApply ib

theorem closeItem_ne_open (o : Option Bool) : closeItem o ≠ some false := by
  cases o with
  | none =>
    intro h
    have h' : (none : Option Bool) = some false := h
    cases h'
  | some b =>
    intro h
    have h' : some true = some false := h
    cases h'

theorem closeItem_idem (o : Option Bool) : closeItem (closeItem o) = closeItem o := by
  cases o with
  | none => rfl
  | some b => rfl

/-- 单步保持"内核索引未关闭 ⇔ 收件箱项未关闭"。 -/
theorem attn_rel_step (ix : KIndex) (ib : Inbox) (e : AttnEvent)
    (h : ∀ x, ix x = true ↔ ib x = some false) :
    ∀ x, kernelApply ix e x = true ↔ inboxApply ib e x = some false := by
  intro x
  cases e with
  | raised k =>
    by_cases hx : x = k
    · have e1 : kernelApply ix (.raised k) x = true := if_pos hx
      have e2 : inboxApply ib (.raised k) x = some false := if_pos hx
      exact ⟨fun _ => e2, fun _ => e1⟩
    · have e1 : kernelApply ix (.raised k) x = ix x := if_neg hx
      have e2 : inboxApply ib (.raised k) x = ib x := if_neg hx
      exact ⟨fun hk => e2.trans ((h x).mp (e1.symm.trans hk)),
             fun hi => e1.trans ((h x).mpr (e2.symm.trans hi))⟩
  | resolved k =>
    by_cases hx : x = k
    · have e1 : kernelApply ix (.resolved k) x = false := if_pos hx
      have e2 : inboxApply ib (.resolved k) x = closeItem (ib x) := if_pos hx
      exact ⟨fun hk => absurd (e1.symm.trans hk) Bool.false_ne_true,
             fun hi => absurd (e2.symm.trans hi) (closeItem_ne_open (ib x))⟩
    · have e1 : kernelApply ix (.resolved k) x = ix x := if_neg hx
      have e2 : inboxApply ib (.resolved k) x = ib x := if_neg hx
      exact ⟨fun hk => e2.trans ((h x).mp (e1.symm.trans hk)),
             fun hi => e1.trans ((h x).mpr (e2.symm.trans hi))⟩
  | other =>
    have e1 : kernelApply ix .other x = ix x := rfl
    have e2 : inboxApply ib .other x = ib x := rfl
    exact ⟨fun hk => e2.trans ((h x).mp (e1.symm.trans hk)),
           fun hi => e1.trans ((h x).mpr (e2.symm.trans hi))⟩

theorem attn_rel_fold (evs : List AttnEvent) :
    ∀ (ix : KIndex) (ib : Inbox),
      (∀ x, ix x = true ↔ ib x = some false) →
      ∀ x, kernelFold ix evs x = true ↔ inboxFold ib evs x = some false := by
  induction evs with
  | nil =>
    intro ix ib h x
    exact h x
  | cons e tl ih =>
    intro ix ib h x
    exact ih (kernelApply ix e) (inboxApply ib e) (attn_rel_step ix ib e h) x

theorem attn_rel_init : ∀ x, kInit x = true ↔ inboxInit x = some false := by
  intro x
  constructor
  · intro h
    have h' : false = true := h
    cases h'
  · intro h
    have h' : (none : Option Bool) = some false := h
    cases h'

/-- T9.5-c：对任意事件日志，内核未关闭索引等于 `ArbiterInboxProjector` 折叠结果的未关闭集合。 -/
theorem t9_kernel_index_eq_inbox_fold (evs : List AttnEvent) (x : AttnKey) :
    kernelFold kInit evs x = true ↔ inboxFold inboxInit evs x = some false :=
  attn_rel_fold evs kInit inboxInit attn_rel_init x

/-- T9.5-a：`AttentionResolved` 之后，该键在内核索引和收件箱里都不再是未关闭。 -/
theorem t9_attention_resolved_closes (ix : KIndex) (ib : Inbox) (k : AttnKey) :
    kernelApply ix (.resolved k) k = false ∧
    inboxApply ib (.resolved k) k ≠ some false := by
  have e1 : kernelApply ix (.resolved k) k = false := if_pos rfl
  have e2 : inboxApply ib (.resolved k) k = closeItem (ib k) := if_pos rfl
  refine ⟨e1, ?_⟩
  intro hi
  exact closeItem_ne_open (ib k) (e2.symm.trans hi)

/-- `AttentionResolved` 不改变其他键。 -/
theorem t9_attention_resolved_preserves_others (ix : KIndex) (ib : Inbox) (k x : AttnKey)
    (hx : x ≠ k) :
    kernelApply ix (.resolved k) x = ix x ∧ inboxApply ib (.resolved k) x = ib x := by
  have e1 : kernelApply ix (.resolved k) x = ix x := if_neg hx
  have e2 : inboxApply ib (.resolved k) x = ib x := if_neg hx
  exact ⟨e1, e2⟩

/-- T9.5-b：`AttentionResolved` 幂等（内核索引与收件箱都成立）。 -/
theorem t9_attention_resolved_idempotent (ix : KIndex) (ib : Inbox) (k : AttnKey) :
    kernelApply (kernelApply ix (.resolved k)) (.resolved k) = kernelApply ix (.resolved k) ∧
    inboxApply (inboxApply ib (.resolved k)) (.resolved k) = inboxApply ib (.resolved k) := by
  constructor
  · funext x
    by_cases hx : x = k
    · have e1 : kernelApply (kernelApply ix (.resolved k)) (.resolved k) x = false := if_pos hx
      have e2 : kernelApply ix (.resolved k) x = false := if_pos hx
      exact e1.trans e2.symm
    · have e1 : kernelApply (kernelApply ix (.resolved k)) (.resolved k) x
          = kernelApply ix (.resolved k) x := if_neg hx
      exact e1
  · funext x
    by_cases hx : x = k
    · have e1 : inboxApply (inboxApply ib (.resolved k)) (.resolved k) x
          = closeItem (inboxApply ib (.resolved k) x) := if_pos hx
      have e2 : inboxApply ib (.resolved k) x = closeItem (ib x) := if_pos hx
      exact e1.trans ((congrArg closeItem e2).trans ((closeItem_idem (ib x)).trans e2.symm))
    · have e1 : inboxApply (inboxApply ib (.resolved k)) (.resolved k) x
          = inboxApply ib (.resolved k) x := if_neg hx
      exact e1

theorem kernel_resolved_step_keeps_closed (ix : KIndex) (k x : AttnKey) (h : ix x = false) :
    kernelApply ix (.resolved k) x = false := by
  by_cases hx : x = k
  · have e : kernelApply ix (.resolved k) x = false := if_pos hx
    exact e
  · have e : kernelApply ix (.resolved k) x = ix x := if_neg hx
    exact e.trans h

theorem kernel_resolved_fold_keeps_closed (keys : List AttnKey) :
    ∀ (ix : KIndex) (x : AttnKey), ix x = false →
      kernelFold ix (keys.map AttnEvent.resolved) x = false := by
  induction keys with
  | nil =>
    intro ix x h
    exact h
  | cons k tl ih =>
    intro ix x h
    exact ih (kernelApply ix (.resolved k)) x (kernel_resolved_step_keeps_closed ix k x h)

/-- T9.5（终态闭环）：尝试进入终态时，内核为它名下的每个未关闭键各发 1 条 `AttentionResolved`。
发完之后，这些键全部关闭：`Terminal(a) ⇒ open_attentions(a) = ∅`。 -/
theorem t9_terminal_closes_all (keys : List AttnKey) :
    ∀ (ix : KIndex) (x : AttnKey), x ∈ keys →
      kernelFold ix (keys.map AttnEvent.resolved) x = false := by
  induction keys with
  | nil =>
    intro ix x hx
    cases hx
  | cons k tl ih =>
    intro ix x hx
    have hx' : x = k ∨ x ∈ tl := List.mem_cons.mp hx
    cases hx' with
    | inl hk =>
      have e : kernelApply ix (.resolved k) x = false := if_pos hk
      exact kernel_resolved_fold_keeps_closed tl (kernelApply ix (.resolved k)) x e
    | inr ht =>
      exact ih (kernelApply ix (.resolved k)) x ht

/-- 终态闭环之后，收件箱投影里这些键也全部不是未关闭（由索引等价推出）。 -/
theorem t9_terminal_closes_all_in_inbox (evs : List AttnEvent) (keys : List AttnKey) (x : AttnKey)
    (hx : x ∈ keys) :
    inboxFold (inboxFold inboxInit evs) (keys.map AttnEvent.resolved) x ≠ some false := by
  intro hi
  have hrel := attn_rel_fold (keys.map AttnEvent.resolved)
    (kernelFold kInit evs) (inboxFold inboxInit evs)
    (fun y => t9_kernel_index_eq_inbox_fold evs y) x
  have hk : kernelFold (kernelFold kInit evs) (keys.map AttnEvent.resolved) x = true :=
    hrel.mpr hi
  have hf := t9_terminal_closes_all keys (kernelFold kInit evs) x hx
  exact absurd (hf.symm.trans hk) Bool.false_ne_true

/-- 正向见证：不同 `attempt_id` 使用相同 `dedupe_key` 时，关闭 `(1, 10)` 不会误关 `(2, 10)`。 -/
theorem witness_attention_open_and_closed :
    kernelFold kInit [.raised (1, 10), .raised (2, 10), .resolved (1, 10)] (2, 10) = true ∧
    kernelFold kInit [.raised (1, 10), .raised (2, 10), .resolved (1, 10)] (1, 10) = false ∧
    inboxFold inboxInit [.raised (1, 10), .raised (2, 10), .resolved (1, 10)] (2, 10) = some false ∧
    inboxFold inboxInit [.raised (1, 10), .raised (2, 10), .resolved (1, 10)] (1, 10) = some true := by
  decide

end ADE.Projection
