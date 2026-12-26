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

end ADE.Projection
