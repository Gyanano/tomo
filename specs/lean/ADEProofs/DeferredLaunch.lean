/-!
# ADE v2.1 延迟启动无界机器证明（Lean 4，覆盖 T8.3 与 T1.4 启动前置，零 Mathlib、零 sorry）

对应 `docs/ade-spec.md` 域 1 / 域 8（E1、F01~F03）：

1. `create_work_item_with_deferred_launch` 在 1 个事务里同时创建工单并记录延迟启动意图。
2. `claim_deferred_launch` 是逻辑认领：只在工单 `Runnable` 时发生，每个工单至多 1 次。
3. 物理派发分 2 步：先把租约意图落盘（`beginDispatch`），再启动进程（`spawn`）。
4. 崩溃清空全部易失状态（`inFlight`）。恢复之后，内核只对"无租约且无进程"的尝试重新派发。
   已有租约记录的尝试不会被自动重新派发。

本模型里每个工单的延迟启动对应 1 个尝试。任意崩溃与恢复序列下，认领次数与物理派发次数都 `≤ 1`。
-/

namespace ADE.DeferredLaunch

/-- 延迟启动阶段。`Absent` 表示工单不存在或没有延迟启动记录。 -/
inductive Phase where
  | Absent
  | Pending
  | Launched
  | Cancelled
  deriving DecidableEq, Repr

/-- 单个工单的延迟启动状态。 -/
structure WS where
  /-- 持久：延迟启动阶段 -/
  phase : Phase
  /-- 环境：上游依赖是否已全部 `Succeeded` -/
  runnable : Bool
  /-- 幽灵：逻辑认领次数 -/
  claimCount : Nat
  /-- 幽灵：认领瞬间的 `runnable` 取值 -/
  runnableAtClaim : Bool
  /-- 持久：尝试的租约意图是否已落盘 -/
  lease : Bool
  /-- 易失：派发流程是否正在进行（崩溃时清空） -/
  inFlight : Bool
  /-- 幽灵：物理派发次数 -/
  disp : Nat
  /-- 环境：进程是否存活 -/
  hasProc : Bool
  /-- 持久：工单是否已创建 -/
  created : Bool

structure DLState where
  ws : Nat → WS
  crashed : Bool

def ws0 : WS :=
  { phase := Phase.Absent, runnable := false, claimCount := 0, runnableAtClaim := false,
    lease := false, inFlight := false, disp := 0, hasProc := false, created := false }

def dlInit : DLState := { ws := fun _ => ws0, crashed := false }

/-- 把工单 `w` 的状态改写为 `v`，其余工单不变。 -/
def setW (s : DLState) (w : Nat) (v : WS) : DLState :=
  { ws := fun x => if x = w then v else s.ws x, crashed := s.crashed }

inductive Step : DLState → DLState → Prop where
  /-- F01：创建工单与记录延迟启动意图在同一步里完成。 -/
  | record (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).phase = Phase.Absent →
      Step s (setW s w { s.ws w with phase := Phase.Pending, created := true })
  /-- 环境：上游依赖全部成功。 -/
  | setRunnable (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).created = true →
      Step s (setW s w { s.ws w with runnable := true })
  /-- F02：逻辑认领。前置条件是 `Pending` 且 `Runnable`。 -/
  | claim (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).phase = Phase.Pending → (s.ws w).runnable = true →
      Step s (setW s w { s.ws w with
        phase := Phase.Launched,
        claimCount := (s.ws w).claimCount + 1,
        runnableAtClaim := (s.ws w).runnable })
  | cancel (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).phase = Phase.Pending →
      Step s (setW s w { s.ws w with phase := Phase.Cancelled })
  /-- 物理派发第 1 步：只对"已认领、无租约、无进程"的尝试落盘租约意图。 -/
  | beginDispatch (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).phase = Phase.Launched →
      (s.ws w).lease = false → (s.ws w).hasProc = false →
      Step s (setW s w { s.ws w with lease := true, inFlight := true })
  /-- 物理派发第 2 步：启动进程。 -/
  | spawn (s : DLState) (w : Nat) :
      s.crashed = false → (s.ws w).inFlight = true →
      Step s (setW s w { s.ws w with
        inFlight := false, disp := (s.ws w).disp + 1, hasProc := true })
  /-- 环境：进程退出（崩溃期间也可能发生）。 -/
  | procExit (s : DLState) (w : Nat) :
      (s.ws w).hasProc = true →
      Step s (setW s w { s.ws w with hasProc := false })
  /-- 崩溃：清空全部工单的易失状态。持久状态与进程存活情况不变。 -/
  | crash (s : DLState) :
      Step s { ws := fun x => { s.ws x with inFlight := false }, crashed := true }
  /-- 恢复：内核重新开始处理命令。 -/
  | recover (s : DLState) :
      s.crashed = true →
      Step s { ws := s.ws, crashed := false }

inductive Reachable : DLState → Prop where
  | init : Reachable dlInit
  | step (s s' : DLState) : Reachable s → Step s s' → Reachable s'

/-- 单个工单的不变量（按分量参数化）。 -/
structure WOK (phase : Phase) (cc : Nat) (rac lease inf : Bool) (disp : Nat)
    (created : Bool) : Prop where
  launched_one : phase = Phase.Launched → cc = 1
  not_launched_zero : phase ≠ Phase.Launched → cc = 0
  launched_runnable : phase = Phase.Launched → rac = true
  lease_launched : lease = true → phase = Phase.Launched
  inflight_fresh : inf = true → disp = 0 ∧ lease = true
  disp_le : disp ≤ 1
  disp_lease : disp = 1 → lease = true
  created_phase : created = true → phase ≠ Phase.Absent
  phase_created : phase ≠ Phase.Absent → created = true

abbrev WOKs (v : WS) : Prop :=
  WOK v.phase v.claimCount v.runnableAtClaim v.lease v.inFlight v.disp v.created

abbrev Inv (s : DLState) : Prop := ∀ w, WOKs (s.ws w)

theorem wOKs_of_eq {a b : WS} (e : a = b) (h : WOKs b) : WOKs a := by
  subst e
  exact h

theorem wok_init : WOK Phase.Absent 0 false false false 0 false := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro h
    cases h
  · intro _
    rfl
  · intro h
    cases h
  · intro h
    exact absurd h (by decide)
  · intro h
    exact absurd h (by decide)
  · exact Nat.zero_le 1
  · intro h
    exact absurd h (by decide)
  · intro h
    exact absurd h (by decide)
  · intro hne
    exact absurd rfl hne

theorem wok_record {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool}
    (h : WOK phase cc rac lease inf disp created) (hp : phase = Phase.Absent) :
    WOK Phase.Pending cc rac lease inf disp true := by
  have hnl : phase ≠ Phase.Launched := by
    intro hl
    have hc : Phase.Absent = Phase.Launched := hp.symm.trans hl
    cases hc
  refine ⟨?_, ?_, ?_, ?_, h.inflight_fresh, h.disp_le, h.disp_lease, ?_, ?_⟩
  · intro hl
    cases hl
  · intro _
    exact h.not_launched_zero hnl
  · intro hl
    cases hl
  · intro hl
    exact absurd (h.lease_launched hl) hnl
  · intro _
    decide
  · intro _
    rfl

theorem wok_claim {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool} {runnable : Bool}
    (h : WOK phase cc rac lease inf disp created) (hp : phase = Phase.Pending)
    (hr : runnable = true) :
    WOK Phase.Launched (cc + 1) runnable lease inf disp created := by
  have hnl : phase ≠ Phase.Launched := by
    intro hl
    have hc : Phase.Pending = Phase.Launched := hp.symm.trans hl
    cases hc
  have hna : phase ≠ Phase.Absent := by
    intro ha
    have hc : Phase.Pending = Phase.Absent := hp.symm.trans ha
    cases hc
  have hz : cc = 0 := h.not_launched_zero hnl
  have hcr : created = true := h.phase_created hna
  refine ⟨?_, ?_, ?_, ?_, h.inflight_fresh, h.disp_le, h.disp_lease, ?_, ?_⟩
  · intro _
    omega
  · intro hne
    exact absurd rfl hne
  · intro _
    exact hr
  · intro _
    rfl
  · intro _
    decide
  · intro _
    exact hcr

theorem wok_cancel {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool}
    (h : WOK phase cc rac lease inf disp created) (hp : phase = Phase.Pending) :
    WOK Phase.Cancelled cc rac lease inf disp created := by
  have hnl : phase ≠ Phase.Launched := by
    intro hl
    have hc : Phase.Pending = Phase.Launched := hp.symm.trans hl
    cases hc
  have hna : phase ≠ Phase.Absent := by
    intro ha
    have hc : Phase.Pending = Phase.Absent := hp.symm.trans ha
    cases hc
  have hz : cc = 0 := h.not_launched_zero hnl
  have hcr : created = true := h.phase_created hna
  refine ⟨?_, ?_, ?_, ?_, h.inflight_fresh, h.disp_le, h.disp_lease, ?_, ?_⟩
  · intro hl
    cases hl
  · intro _
    exact hz
  · intro hl
    cases hl
  · intro hl
    exact absurd (h.lease_launched hl) hnl
  · intro _
    decide
  · intro _
    exact hcr

theorem wok_begin {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool}
    (h : WOK phase cc rac lease inf disp created) (hp : phase = Phase.Launched)
    (hl : lease = false) :
    WOK phase cc rac true true disp created := by
  have hne1 : disp ≠ 1 := fun h1 => Bool.false_ne_true (hl.symm.trans (h.disp_lease h1))
  have hle : disp ≤ 1 := h.disp_le
  have hd : disp = 0 := by omega
  exact ⟨h.launched_one, h.not_launched_zero, h.launched_runnable, fun _ => hp,
    fun _ => ⟨hd, rfl⟩, h.disp_le, fun _ => rfl, h.created_phase, h.phase_created⟩

theorem wok_spawn {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool}
    (h : WOK phase cc rac lease inf disp created) (hi : inf = true) :
    WOK phase cc rac lease false (disp + 1) created := by
  have hf : disp = 0 ∧ lease = true := h.inflight_fresh hi
  have hd0 : disp = 0 := hf.1
  refine ⟨h.launched_one, h.not_launched_zero, h.launched_runnable, h.lease_launched,
    ?_, ?_, ?_, h.created_phase, h.phase_created⟩
  · intro hc
    exact absurd hc (by decide)
  · omega
  · intro _
    exact hf.2

theorem wok_clear_inflight {phase : Phase} {cc : Nat} {rac lease inf : Bool} {disp : Nat}
    {created : Bool}
    (h : WOK phase cc rac lease inf disp created) :
    WOK phase cc rac lease false disp created :=
  ⟨h.launched_one, h.not_launched_zero, h.launched_runnable, h.lease_launched,
    fun hc => absurd hc (by decide), h.disp_le, h.disp_lease, h.created_phase,
    h.phase_created⟩

theorem inv_setW (s : DLState) (w : Nat) (v : WS) (hinv : Inv s) (hv : WOKs v) :
    Inv (setW s w v) := by
  show ∀ x, WOKs ((setW s w v).ws x)
  intro x
  by_cases hx : x = w
  · have e : (setW s w v).ws x = v := if_pos hx
    exact wOKs_of_eq e hv
  · have e : (setW s w v).ws x = s.ws x := if_neg hx
    exact wOKs_of_eq e (hinv x)

theorem init_inv : Inv dlInit := by
  show ∀ x, WOKs (dlInit.ws x)
  intro x
  exact wok_init

theorem step_preserves_inv (s s' : DLState) (hinv : Inv s) (hstep : Step s s') : Inv s' := by
  cases hstep with
  | record w _ hp =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv (wok_record hw hp)
  | setRunnable w _ _ =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv hw
  | claim w _ hp hr =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv (wok_claim hw hp hr)
  | cancel w _ hp =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv (wok_cancel hw hp)
  | beginDispatch w _ hp hl _ =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv (wok_begin hw hp hl)
  | spawn w _ hi =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv (wok_spawn hw hi)
  | procExit w _ =>
    have hw : WOKs (s.ws w) := hinv w
    exact inv_setW s w _ hinv hw
  | crash =>
    intro x
    have hw : WOKs (s.ws x) := hinv x
    exact wok_clear_inflight hw
  | recover _ =>
    intro x
    exact hinv x

theorem reachable_inv (s : DLState) (hr : Reachable s) : Inv s := by
  induction hr with
  | init => exact init_inv
  | step s s' _ hstep ih => exact step_preserves_inv s s' ih hstep

/-- T8.3：任意崩溃与恢复序列下，每个工单的延迟启动至多被认领 1 次，
对应尝试至多被物理派发 1 次。 -/
theorem t8_deferred_launch_at_most_once (s : DLState) (hr : Reachable s) (w : Nat) :
    (s.ws w).claimCount ≤ 1 ∧ (s.ws w).disp ≤ 1 := by
  have hw : WOKs (s.ws w) := reachable_inv s hr w
  refine ⟨?_, hw.disp_le⟩
  by_cases hl : (s.ws w).phase = Phase.Launched
  · exact Nat.le_of_eq (hw.launched_one hl)
  · have hz : (s.ws w).claimCount = 0 := hw.not_launched_zero hl
    exact Nat.le_trans (Nat.le_of_eq hz) (Nat.zero_le 1)

/-- T8.3（派发前置）：发生过物理派发的尝试，必然已认领并且租约意图已落盘。
派发流程进行期间，派发计数为 0。 -/
theorem t8_dispatch_requires_claim_and_lease (s : DLState) (hr : Reachable s) (w : Nat) :
    ((s.ws w).disp = 1 → (s.ws w).lease = true ∧ (s.ws w).phase = Phase.Launched) ∧
    ((s.ws w).inFlight = true → (s.ws w).disp = 0) := by
  have hw : WOKs (s.ws w) := reachable_inv s hr w
  constructor
  · intro hd
    have hlease : (s.ws w).lease = true := hw.disp_lease hd
    exact ⟨hlease, hw.lease_launched hlease⟩
  · intro hi
    exact (hw.inflight_fresh hi).1

/-- T1.4（启动前置）：延迟启动被认领的瞬间，工单 `Runnable` 成立。 -/
theorem t1_deferred_launch_requires_runnable (s : DLState) (hr : Reachable s) (w : Nat)
    (hl : (s.ws w).phase = Phase.Launched) :
    (s.ws w).runnableAtClaim = true ∧ (s.ws w).claimCount = 1 := by
  have hw : WOKs (s.ws w) := reachable_inv s hr w
  exact ⟨hw.launched_runnable hl, hw.launched_one hl⟩

/-- F01：工单存在当且仅当它有延迟启动记录（创建与记录原子完成，没有中间状态）。 -/
theorem t8_created_iff_has_launch_record (s : DLState) (hr : Reachable s) (w : Nat) :
    (s.ws w).created = true ↔ (s.ws w).phase ≠ Phase.Absent := by
  have hw : WOKs (s.ws w) := reachable_inv s hr w
  exact ⟨hw.created_phase, hw.phase_created⟩

/-! ## 正向可达性见证（防止空洞成立） -/

/-- 见证 4：存在执行序列
`record → setRunnable → claim → crash → recover → beginDispatch → spawn`。
崩溃发生在逻辑认领之后、物理派发之前。恢复之后尝试"无租约且无进程"，内核重新派发。
结束时认领计数与派发计数都是 1。 -/
theorem witness_deferred_launch_crash_recover_dispatch :
    ∃ s, Reachable s ∧ (s.ws 0).phase = Phase.Launched ∧ (s.ws 0).claimCount = 1 ∧
      (s.ws 0).disp = 1 ∧ (s.ws 0).hasProc = true ∧ s.crashed = false := by
  have r0 : Reachable dlInit := Reachable.init
  have r1 := Reachable.step _ _ r0 (Step.record dlInit 0 rfl rfl)
  have r2 := Reachable.step _ _ r1 (Step.setRunnable _ 0 rfl rfl)
  have r3 := Reachable.step _ _ r2 (Step.claim _ 0 rfl rfl rfl)
  have r4 := Reachable.step _ _ r3 (Step.crash _)
  have r5 := Reachable.step _ _ r4 (Step.recover _ rfl)
  have r6 := Reachable.step _ _ r5 (Step.beginDispatch _ 0 rfl rfl rfl rfl)
  have r7 := Reachable.step _ _ r6 (Step.spawn _ 0 rfl rfl)
  exact ⟨_, r7, rfl, rfl, rfl, rfl, rfl⟩

/-- 见证：崩溃发生在"租约意图已落盘、进程尚未启动"之间时，状态可达，
并且恢复之后派发计数保持为 0（内核不自动重新派发已有租约记录的尝试）。 -/
theorem witness_crash_after_lease_not_redispatched :
    ∃ s, Reachable s ∧ (s.ws 0).lease = true ∧ (s.ws 0).inFlight = false ∧
      (s.ws 0).disp = 0 ∧ s.crashed = false := by
  have r0 : Reachable dlInit := Reachable.init
  have r1 := Reachable.step _ _ r0 (Step.record dlInit 0 rfl rfl)
  have r2 := Reachable.step _ _ r1 (Step.setRunnable _ 0 rfl rfl)
  have r3 := Reachable.step _ _ r2 (Step.claim _ 0 rfl rfl rfl)
  have r4 := Reachable.step _ _ r3 (Step.beginDispatch _ 0 rfl rfl rfl rfl)
  have r5 := Reachable.step _ _ r4 (Step.crash _)
  have r6 := Reachable.step _ _ r5 (Step.recover _ rfl)
  exact ⟨_, r6, rfl, rfl, rfl, rfl⟩

/-- 见证：取消路径可达（`Pending → Cancelled`，认领计数为 0）。 -/
theorem witness_deferred_launch_cancelled :
    ∃ s, Reachable s ∧ (s.ws 0).phase = Phase.Cancelled ∧ (s.ws 0).claimCount = 0 := by
  have r0 : Reachable dlInit := Reachable.init
  have r1 := Reachable.step _ _ r0 (Step.record dlInit 0 rfl rfl)
  have r2 := Reachable.step _ _ r1 (Step.cancel _ 0 rfl rfl)
  exact ⟨_, r2, rfl, rfl⟩

end ADE.DeferredLaunch
