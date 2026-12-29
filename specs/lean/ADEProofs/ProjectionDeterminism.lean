/-!
# ADE v2.0 只读投影与前缀游标确定性无界机器证明（Lean 4，覆盖 T9）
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

/-! 域 8/9 B40。内核保存已关闭键的墓碑，投影额外保存首次有效裁决。 -/
inductive Scope where
  | Attempt (id : Nat) | WorkItem (id : Nat) | System
  deriving DecidableEq, Repr

inductive Kind where
  | Approval | Clarification | Interrupted | Budget | Legacy | Other (code : Nat)
  deriving DecidableEq, Repr

structure AttentionKey where
  scope : Scope
  kind : Kind
  localId : String
  deriving DecidableEq, Repr

abbrev AttnKey := AttentionKey

def decodeV3 (a : Option Nat) (s : String) : AttentionKey :=
  ⟨(a.map Scope.Attempt).getD .System, .Legacy, s⟩

inductive AttnEvent where
  | raised (key : AttentionKey)
  | resolved (key : AttentionKey) (result : Nat := 0)
  | other
  deriving DecidableEq, Repr

inductive Item where
  | absent | pending | closed (result : Nat)
  deriving DecidableEq, Repr

abbrev KIndex := AttentionKey → Option Bool
abbrev Inbox := AttentionKey → Item

def kInit : KIndex := fun _ => none
def inboxInit : Inbox := fun _ => .absent

def closeItem (o : Item) (r : Nat) : Item :=
  match o with
  | .pending => .closed r
  | _ => o

def kernelApply (ix : KIndex) (e : AttnEvent) (x : AttentionKey) : Option Bool :=
  match e with
  | .raised k => if x = k ∧ ix x = none then some true else ix x
  | .resolved k _ => if x = k ∧ ix x = some true then some false else ix x
  | .other => ix x

def inboxApply (ib : Inbox) (e : AttnEvent) (x : AttentionKey) : Item :=
  match e with
  | .raised k => if x = k ∧ ib x = .absent then .pending else ib x
  | .resolved k r => if x = k then closeItem (ib x) r else ib x
  | .other => ib x

def kernelFold (ix : KIndex) (evs : List AttnEvent) := evs.foldl kernelApply ix
def inboxFold (ib : Inbox) (evs : List AttnEvent) := evs.foldl inboxApply ib

def indexOf : Item → Option Bool
  | .absent => none
  | .pending => some true
  | .closed _ => some false

theorem closeItem_ne_open (o : Item) (r : Nat) : closeItem o r ≠ .pending := by
  cases o <;> simp [closeItem]

theorem closeItem_idem (o : Item) (r r' : Nat) : closeItem (closeItem o r) r' = closeItem o r := by
  cases o <;> rfl

theorem attn_rel_step (ix : KIndex) (ib : Inbox) (e : AttnEvent)
    (h : ∀ x, ix x = indexOf (ib x)) :
    ∀ x, kernelApply ix e x = indexOf (inboxApply ib e x) := by
  intro x
  cases e <;> simp only [kernelApply, inboxApply, h] <;> cases ib x <;>
    simp [indexOf, closeItem] <;> split <;> rfl

theorem attn_rel_fold (evs : List AttnEvent) (ix : KIndex) (ib : Inbox)
    (h : ∀ x, ix x = indexOf (ib x)) :
    ∀ x, kernelFold ix evs x = indexOf (inboxFold ib evs x) := by
  induction evs generalizing ix ib with
  | nil => exact h
  | cons e _ ih => exact ih _ _ (attn_rel_step ix ib e h)

theorem attn_rel_init : ∀ x, kInit x = indexOf (inboxInit x) := fun _ => rfl

theorem t9_kernel_index_eq_inbox_fold (evs : List AttnEvent) (x : AttentionKey) :
    kernelFold kInit evs x = some true ↔ inboxFold inboxInit evs x = .pending := by
  rw [attn_rel_fold evs kInit inboxInit attn_rel_init]
  cases inboxFold inboxInit evs x <;> simp [indexOf]

theorem t9_attention_resolved_closes (ix : KIndex) (ib : Inbox) (k : AttentionKey) (r : Nat) :
    kernelApply ix (.resolved k r) k ≠ some true ∧ inboxApply ib (.resolved k r) k ≠ .pending := by
  by_cases h : ix k = some true <;> simp [kernelApply, inboxApply, h, closeItem_ne_open]

theorem t9_attention_resolved_preserves_others (ix : KIndex) (ib : Inbox) (k x : AttentionKey)
    (r : Nat) (hx : x ≠ k) :
    kernelApply ix (.resolved k r) x = ix x ∧ inboxApply ib (.resolved k r) x = ib x := by
  simp [kernelApply, inboxApply, hx]

theorem t9_attention_resolved_idempotent (ix : KIndex) (ib : Inbox) (k : AttentionKey) (r q : Nat) :
    kernelApply (kernelApply ix (.resolved k r)) (.resolved k q) = kernelApply ix (.resolved k r) ∧
    inboxApply (inboxApply ib (.resolved k r)) (.resolved k q) = inboxApply ib (.resolved k r) := by
  constructor <;> funext x <;> by_cases h : x = k <;>
    simp [kernelApply, inboxApply, h, closeItem_idem]
  split <;> simp_all

theorem first_close_frozen (ib : Inbox) (k : AttentionKey) (r : Nat) (tail : List AttnEvent)
    (h : ib k = .closed r) : inboxFold ib tail k = .closed r := by
  induction tail generalizing ib with
  | nil => exact h
  | cons e _ ih =>
    apply ih
    cases e <;> simp [inboxApply, h, closeItem]

theorem kernel_resolved_step_keeps_closed (ix : KIndex) (k x : AttentionKey)
    (h : ix x ≠ some true) : kernelApply ix (.resolved k 0) x ≠ some true := by
  simp [kernelApply,h]

def closeKeys (keys : List AttentionKey) := keys.map fun k => AttnEvent.resolved k 0

theorem kernel_resolved_fold_keeps_closed (keys : List AttentionKey) (ix : KIndex) (x : AttentionKey)
    (h : ix x ≠ some true) : kernelFold ix (closeKeys keys) x ≠ some true := by
  induction keys generalizing ix with
  | nil => exact h
  | cons k _ ih => exact ih _ (kernel_resolved_step_keeps_closed ix k x h)

theorem t9_terminal_closes_all (keys : List AttentionKey) (ix : KIndex) (x : AttentionKey)
    (hx : x ∈ keys) : kernelFold ix (closeKeys keys) x ≠ some true := by
  induction keys generalizing ix with
  | nil => cases hx
  | cons k tl ih =>
    rcases List.mem_cons.mp hx with rfl | ht
    · exact kernel_resolved_fold_keeps_closed tl _ _ (t9_attention_resolved_closes ix inboxInit _ 0).1
    · exact ih _ ht

theorem t9_terminal_closes_all_in_inbox (evs : List AttnEvent) (keys : List AttentionKey)
    (x : AttentionKey) (hx : x ∈ keys) :
    inboxFold (inboxFold inboxInit evs) (closeKeys keys) x ≠ .pending := by
  intro h
  apply t9_terminal_closes_all keys (kernelFold kInit evs) x hx
  rw [attn_rel_fold _ _ _ (attn_rel_fold evs kInit inboxInit attn_rel_init), h]
  rfl

theorem witness_attention_open_and_closed :
    let a := decodeV3 (some 1) "10"
    let b := decodeV3 (some 2) "10"
    let es := [AttnEvent.raised a, .raised b, .resolved a 7, .resolved a 8, .raised a]
    kernelFold kInit es b = some true ∧ kernelFold kInit es a = some false ∧
    inboxFold inboxInit es b = .pending ∧ inboxFold inboxInit es a = .closed 7 := by decide

end ADE.Projection
