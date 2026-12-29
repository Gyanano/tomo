import ADEProofs.MigrationNoForge

/-! §4.1.2 T6.3、域 6 B11~B14。每个根的已结算余额与未结算预留分开计量。 -/
namespace ADE.AutonomyBudget
open MigrationNoForge

structure Budget where
  turns : Nat
  tokens : Nat
  wall : Nat
  spawns : Nat
  teammate : Nat
  deriving DecidableEq

abbrev Le (a b : Budget) := a.turns ≤ b.turns ∧ a.tokens ≤ b.tokens ∧
  a.wall ≤ b.wall ∧ a.spawns ≤ b.spawns ∧ a.teammate ≤ b.teammate

structure Cost where
  tokens : Nat
  wall : Nat
  deriving DecidableEq

structure Account where
  root : Nat
  balance : Budget
  reserved : Cost
  credited : List Nat
  deriving DecidableEq

def μ (s : Account) := s.balance
abbrev CanReserve (s : Account) (n : Cost) :=
  0 < s.balance.turns ∧ 0 < n.tokens ∧ 0 < n.wall ∧
  s.reserved.tokens + n.tokens ≤ s.balance.tokens ∧ s.reserved.wall + n.wall ≤ s.balance.wall

def reserve (s : Account) (n : Cost) : Account :=
  { s with balance := { s.balance with turns := s.balance.turns - 1 }
           reserved := ⟨s.reserved.tokens + n.tokens, s.reserved.wall + n.wall⟩ }

def settle (s : Account) (n : Cost) (report : Option Cost) : Account :=
  let used := report.getD n
  { s with balance := { s.balance with tokens := s.balance.tokens - used.tokens,
                                        wall := s.balance.wall - used.wall }
           reserved := ⟨s.reserved.tokens - n.tokens, s.reserved.wall - n.wall⟩ }

inductive Turn where
  | start | continueTurn | wakeParent | review | answer | resumeInterrupted
  deriving DecidableEq

inductive Event where
  | turn (kind : Turn) (n : Cost)
  | finish (n : Cost) (report : Option Cost)
  | spawn (k : Nat) | consult | wait

inductive NonHumanStep : Account → Event → Account → Prop where
  | turn (s k n) : CanReserve s n → NonHumanStep s (.turn k n) (reserve s n)
  | finish (s : Account) (n : Cost) (u : Option Cost) :
      n.tokens ≤ s.reserved.tokens → n.wall ≤ s.reserved.wall →
      (u.getD n).tokens ≤ n.tokens → (u.getD n).wall ≤ n.wall →
      NonHumanStep s (.finish n u) (settle s n u)
  | spawn (s : Account) (k : Nat) : 0 < k → k ≤ s.balance.spawns →
      NonHumanStep s (.spawn k) { s with balance := { s.balance with spawns := s.balance.spawns - k } }
  | consult (s : Account) : 0 < s.balance.teammate →
      NonHumanStep s .consult { s with balance := { s.balance with teammate := s.balance.teammate - 1 } }
  | wait (s) : NonHumanStep s .wait s

theorem t6_3_nonhuman_monotone {s e t} (h : NonHumanStep s e t) : Le (μ t) (μ s) := by
  cases h <;> simp [Le, μ, reserve, settle]

theorem t6_3_turn_admission {s k n t} (h : NonHumanStep s (.turn k n) t) :
    (μ t).turns = (μ s).turns - 1 ∧ (μ t).turns < (μ s).turns ∧
    t.reserved.tokens = s.reserved.tokens + n.tokens ∧ t.reserved.wall = s.reserved.wall + n.wall ∧
    t.reserved.tokens ≤ (μ t).tokens ∧ t.reserved.wall ≤ (μ t).wall := by
  cases h with
  | turn _ _ hg =>
    exact ⟨rfl, Nat.sub_lt hg.1 (by decide), rfl, rfl, hg.2.2.2⟩

-- 可插入任意数等待/结算步。只数实际准入，不声称等待本身必然停止。
def weight : Event → Nat | .turn _ _ => 1 | _ => 0

inductive Segment (s : Account) : Account → Nat → Prop where
  | nil : Segment s s 0
  | snoc {t u e n} : Segment s t n → NonHumanStep t e u → Segment s u (n + weight e)

theorem segment_turn_bound {s t n} (h : Segment s t n) :
    (μ t).turns + n ≤ (μ s).turns := by
  induction h with
  | nil => exact Nat.le_refl _
  | @snoc t u e n _ hs ih =>
    have le := (t6_3_nonhuman_monotone hs).1
    cases e with
    | turn k cost => have lt := (t6_3_turn_admission hs).2.1; simp only [weight]; omega
    | _ => simp only [weight]; omega

theorem autonomous_turns_wellFounded :
    WellFounded (fun t s => ∃ n, Segment s t n ∧ 0 < n) := by
  apply Subrelation.wf _ (measure (fun s => (μ s).turns)).wf
  rintro t s ⟨n,h,hpos⟩
  change (μ t).turns < (μ s).turns
  have := segment_turn_bound h
  omega

def credit (s : Account) (id : Nat) (d : Budget) : Account :=
  if s.credited.contains id then s else
  { s with credited := id :: s.credited
           balance := ⟨s.balance.turns+d.turns, s.balance.tokens+d.tokens, s.balance.wall+d.wall,
                       s.balance.spawns+d.spawns, s.balance.teammate+d.teammate⟩ }

-- payload 为经认证命令确定的不可变数据索引。
inductive Step (l : Ledger) (amount : Nat → Budget) : Account → Principal → Account → Prop where
  | normal {s e t actor} : NonHumanStep s e t → Step l amount s actor t
  | replenish (s : Account) (c : Command) (tx : Nat) :
      AuthorizedTransaction l c tx → c.kind = .replenish s.root →
      Step l amount s (.Human c.user) (credit s c.id (amount c.payload))

theorem t6_3_growth_only_human {l amount s actor t} (h : Step l amount s actor t)
    (inc : ¬Le (μ t) (μ s)) :
    ∃ c tx, AuthorizedTransaction l c tx ∧ c.kind = .replenish s.root ∧ actor = .Human c.user ∧
      c.id ∉ s.credited ∧ c.id ∈ t.credited ∧ t = credit s c.id (amount c.payload) := by
  cases h with
  | normal hn => exact (inc (t6_3_nonhuman_monotone hn)).elim
  | replenish c tx ha hk =>
    by_cases hc : c.id ∈ s.credited
    · simp [credit,hc,Le] at inc
    · exact ⟨c,tx,ha,hk,rfl,hc,by simp [credit,hc],rfl⟩

inductive Trace (l : Ledger) (amount : Nat → Budget) (s : Account) : Account → Prop where
  | nil : Trace l amount s s
  | snoc {t u a} : Trace l amount s t → Step l amount t a u → Trace l amount s u

theorem t6_3_no_recharge {l amount s t id} (h : Trace l amount s t) (d : Budget)
    (hi : id ∈ s.credited) : id ∈ t.credited ∧ credit t id d = t := by
  have ht : id ∈ t.credited := by
    induction h with
    | nil => exact hi
    | snoc _ hs ih =>
      cases hs with
      | normal hn => cases hn <;> exact ih
      | replenish => unfold credit; split <;> simp [ih]
  exact ⟨ht, by simp [credit, ht]⟩

def MaxResumes := 3
def Backoff (n : Nat) := min (30000 * 2^n) 1800000

-- 单个中断的无进展序列，last 是上一次准入的下界。
inductive Retries (first : Nat) : Nat → Nat → Prop where
  | init : Retries first 0 first
  | next {n last now} : Retries first n last → n < MaxResumes →
      last + Backoff n ≤ now → Retries first (n+1) now

theorem t6_3_resume_bound {first n last} (h : Retries first n last) :
    n ≤ MaxResumes ∧ (n > 0 → ∃ prev, Retries first (n-1) prev ∧ prev + Backoff (n-1) ≤ last) := by
  cases h with
  | init => exact ⟨Nat.zero_le _, by omega⟩
  | next hr hn hb => exact ⟨hn, fun _ => ⟨_,hr,hb⟩⟩

def initial : Account := ⟨0,⟨2,10,10,3,2⟩,⟨0,0⟩,[]⟩
def unitCost : Cost := ⟨1,1⟩
def exhausted := reserve (reserve initial unitCost) unitCost

theorem witness_w26_human_topup :
    let l := exampleLedger (.replenish 0)
    let d := initial.balance
    let t := credit exhausted 1 d
    Step l (fun _ => d) exhausted (.Human 2) t ∧ credit t 1 d = t ∧
    NonHumanStep t (.turn .continueTurn unitCost) (reserve t unitCost) :=
  ⟨.replenish _ (exampleCommand (.replenish 0)) 7 ⟨⟨rfl,rfl⟩,rfl⟩ rfl, rfl,
    .turn _ _ _ (by decide)⟩

end ADE.AutonomyBudget
