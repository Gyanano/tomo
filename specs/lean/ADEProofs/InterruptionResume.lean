import ADEProofs.CoreKernelInvariants

/-! 域 8 B39、T5.2(a~d)。任务表、根账户和槽位表分别建模。
观察数据与持久围栏分开，决策只投影 retryAfter。 -/
namespace ADE.InterruptionResume
open CoreKernel MigrationNoForge AutonomyBudget TrustTaint PolicyDeps

structure Observed where
  exitStatus : Option Nat
  normalizedReason : String
  retryAfter : Nat
  causeDigest : Nat
  evidence : Nat

structure Fact where
  id : Nat
  attempt : Nat
  epoch : Nat
  time : Nat
  workspace : Nat
  generation : Nat
  snapshot : Nat
  session : Nat
  count : Nat
  deriving DecidableEq

structure Origin where
  ownerBot : Nat
  ownerWork : Nat
  plan : Nat

structure Task where
  phase : AttemptState
  reason : Option Nat
  epoch : Nat
  bot : Nat
  work : Nat
  root : Nat
  parent : Option Nat
  childGen : Nat
  delegationGen : Nat
  workspace : Workspace
  session : Nat
  retained : Bool
  backup : Option Nat
  count : Nat
  trust : Trust
  effects : List EffectPhase
  revision : Nat
  cost : Cost

structure State where
  task : Nat → Task
  facts : Nat → Option Fact
  observed : Nat → Observed
  visible : Nat → Nat → Bool
  holders : List Nat
  slots : Nat
  account : Nat → Account
  approvals : List Nat
  sources : Nat → Option AuthorizationSource
  grants : List Nat
  rules : List Nat
  policy : Envelope
  repo : Nat
  mount : Nat
  commands : Ledger
  active : Nat → Bool
  revision : Nat → Nat
  origin : Nat → Option Origin
  openPlan : Nat → Bool
  triggeredBy : Nat → Option Command
  autoContinue : Bool
  now : Nat

def put {α : Type} (f : Nat → α) (x : Nat) (v : α) := fun n => if n = x then v else f n

def capture (s : State) (t i snap : Nat) : Fact :=
  let a := s.task t
  ⟨i,t,a.epoch,s.now,a.workspace.identity,a.workspace.generation,snap,a.session,a.count⟩

def interrupt (s : State) (t i snap : Nat) (obs : Observed) : State :=
  let a := s.task t
  { s with
    task := put s.task t { a with phase := .WaitingHuman, reason := some i,
                                  retained := true, backup := some snap }
    holders := s.holders.filter fun x => x != t
    facts := put s.facts i (some (capture s t i snap))
    observed := put s.observed i obs
    visible := put s.visible t (put (s.visible t) i true)
    account := put s.account a.root (settle (s.account a.root) a.cost none) }

inductive Interrupt (s : State) (t i snap : Nat) (obs : Observed) : State → Prop where
  | commit : (s.task t).phase ∈ [.Executing,.Cooldown,.Recovering] →
      (s.task t).workspace.writerStopped → s.facts i = none →
      Interrupt s t i snap obs (interrupt s t i snap obs)

def Interrupted (s : State) (t i : Nat) :=
  (s.task t).phase = .WaitingHuman ∧ (s.task t).reason = some i

theorem t5_2_interrupted {s t i snap obs u} (h : Interrupt s t i snap obs u) :
    Interrupted u t i ∧ t ∉ u.holders ∧ (u.task t).retained ∧ (u.task t).backup = some snap ∧
    u.facts i = some (capture s t i snap) ∧ u.observed i = obs ∧ u.visible t i := by
  cases h
  simp [Interrupted,interrupt,put]

theorem interrupt_frame_condition {s t i snap obs u} (h : Interrupt s t i snap obs u) :
    ∀ x, x ≠ t → u.task x = s.task x := by
  cases h
  intro x hx
  simp [interrupt,put,hx]

def Owns (s : State) (o t : Nat) :=
  let a := s.task t
  let b := s.task o
  (a.parent = some o ∧ a.childGen = b.delegationGen ∧ b.phase = .Executing) ∨
  ∃ d, s.origin a.work = some d ∧ b.bot = d.ownerBot ∧ s.active a.work ∧ s.openPlan d.plan ∧
    ((b.work = d.ownerWork ∧ b.parent = none ∧ b.phase = .Executing) ∨
      ∃ c, s.triggeredBy o = some c ∧ Accepted s.commands c ∧ c.kind = .message b.bot ∧
        c.repo = s.repo ∧ c.mount = s.mount)

inductive Authority where
  | Human (cmd : Command) (tx : Nat)
  | Owner (caller : Nat) (textTrust : Trust)
  | SelfTriage

def principal (i : Nat) : Authority → Principal
  | .Human c _ => .Human c.user
  | _ => .Policy (.resume i)

def NonHuman : Authority → Prop
  | .Human _ _ => False
  | _ => True

def Authorized (s : State) (t i : Nat) : Authority → Prop
  | .Human c tx => AuthorizedTransaction s.commands c tx ∧ c.kind = .resume t i ∧
      c.repo = s.repo ∧ c.mount = s.mount
  | .Owner o _ => Owns s o t
  | .SelfTriage => s.autoContinue ∧ Trust.InternalDerived.rank ≤ (s.task t).trust.rank

def notBefore (f : Fact) (delay : Nat) := f.time + max (Backoff f.count) delay

structure Guard (s : State) (t : Nat) (f : Fact) (a : Authority) (n : Cost) : Prop where
  waiting : Interrupted s t f.id
  epoch : f.attempt = t ∧ s.facts f.id = some f ∧ (s.task t).epoch = f.epoch
  authorized : Authorized s t f.id a
  resolved : .Dispatching ∉ (s.task t).effects ∧ .Unknown ∉ (s.task t).effects
  workspace : (s.task t).workspace.Valid ∧ (s.task t).workspace.identity = f.workspace ∧
    (s.task t).workspace.generation = f.generation ∧ (s.task t).session = f.session
  stopped : (s.task t).workspace.writerStopped = true
  active : s.active (s.task t).work ∧ (s.task t).revision = s.revision (s.task t).work
  funds : CanReserve (s.account (s.task t).root) n
  free : t ∉ s.holders ∧ s.holders.length < s.slots
  count : f.count = (s.task t).count
  automatic : NonHuman a → notBefore f (s.observed f.id).retryAfter ≤ s.now ∧
    f.count < MaxResumes ∧ Valid (.resume f.id) (issue s.policy) s.policy

def resumedTrust (t : Trust) : Authority → Trust
  | .Owner _ text => t.meet text
  | _ => t

def resume (s : State) (t : Nat) (f : Fact) (a : Authority) (n : Cost) : State :=
  let b := s.task t
  { s with
    task := put s.task t { b with phase := .Executing, reason := none, count := b.count+1,
                                  trust := resumedTrust b.trust a, retained := false, cost := n }
    visible := put s.visible t (put (s.visible t) f.id false)
    account := put s.account b.root (reserve (s.account b.root) n)
    holders := t :: s.holders }

inductive Resume (s : State) (t : Nat) (f : Fact) (a : Authority) (n : Cost) :
    Principal → State → Prop where
  | commit : Guard s t f a n → Resume s t f a n (principal f.id a) (resume s t f a n)

theorem resume_frame_condition {s t f a n actor u} (h : Resume s t f a n actor u) :
    ∀ x, x ≠ t → u.task x = s.task x := by
  cases h
  intro x hx
  simp [resume,put,hx]

theorem resume_never_human_unless_command {s t f a n actor u} (h : Resume s t f a n actor u)
    (hn : NonHuman a) : ∀ user, actor ≠ .Human user := by
  cases h
  cases a <;> simp_all [NonHuman,principal]

theorem t5_2_resume {s t f a n actor u} (h : Resume s t f a n actor u) :
    Guard s t f a n ∧ (u.task t).phase = .Executing ∧ (u.task t).session = f.session ∧
    u.approvals = s.approvals ∧ u.sources = s.sources ∧ u.grants = s.grants ∧ u.rules = s.rules ∧
    NonHumanStep (s.account (s.task t).root) (.turn .resumeInterrupted n) (u.account (s.task t).root) ∧
    t ∉ s.holders ∧ u.holders = t :: s.holders ∧ u.holders.length ≤ s.slots ∧
    (NonHuman a → f.time + Backoff f.count ≤ s.now ∧ (u.task t).count ≤ MaxResumes) ∧
    (u.task t).trust.rank ≤ (s.task t).trust.rank ∧ (∀ x, x ≠ t → u.task x = s.task x) := by
  have frame := resume_frame_condition h
  cases h with
  | commit g =>
    refine ⟨g,by simp [resume,put],by simp [resume,put,g.workspace.2.2.2],rfl,rfl,rfl,rfl,?_,
      g.free.1,rfl,g.free.2,?_,?_,frame⟩
    · simp only [resume,put,ite_true]
      exact .turn _ _ _ g.funds
    · intro hn
      obtain ⟨hb,hm,_⟩ := g.automatic hn
      refine ⟨Nat.le_trans (Nat.add_le_add_left (Nat.le_max_left _ _) _) hb,?_⟩
      simp only [resume,put,ite_true,← g.count]
      exact hm
    · simp only [resume,put,ite_true]
      cases a <;> first | exact Nat.le_refl _ | exact meet_le_left _ _

theorem resume_idempotent {s t f a n actor u} (h : Resume s t f a n actor u) (a' n') :
    ¬Guard u t f a' n' := by
  intro g
  have he := (t5_2_resume h).2.1
  rw [g.waiting.1] at he
  cases he

theorem t5_2_observed_noninterference (s t f a n) (other : Nat → Observed)
    (h : (s.observed f.id).retryAfter = (other f.id).retryAfter) :
    Guard s t f a n ↔ Guard {s with observed := other} t f a n := by
  constructor <;> intro g <;>
    refine ⟨g.waiting,g.epoch,g.authorized,g.resolved,g.workspace,g.stopped,g.active,g.funds,
      g.free,g.count,?_⟩ <;> simpa only [h] using g.automatic

theorem retry_after_only_raises (f : Fact) (delay : Nat) :
    f.time + Backoff f.count ≤ notBefore f delay ∧ f.time + delay ≤ notBefore f delay := by
  unfold notBefore; omega

/-! 正向轨迹。根 0 派生 1、2、3，根 4 由计划派发。 -/
def worker (id : Nat) : Task :=
  ⟨if id = 0 then .WaitingChildren else .Executing,none,1,id,if id = 4 then 4 else 0,0,
    if id ∈ [1,2,3] then some 0 else none,1,1,⟨id,id,1,1,true,true,0⟩,id,false,none,0,
    .InternalDerived,[],1,unitCost⟩

def start : State where
  task := worker
  facts := fun _ => none
  observed := fun _ => ⟨none,"",0,0,0⟩
  visible := fun _ _ => false
  holders := [1,2,3,4]
  slots := 5
  account := fun _ => ⟨0,⟨10,100,100,4,2⟩,⟨4,4⟩,[]⟩
  approvals := [8]
  sources := fun _ => none
  grants := [7]
  rules := [5]
  policy := sample
  repo := 3
  mount := 4
  commands := exampleLedger (.message 0)
  active := fun _ => true
  revision := fun _ => 1
  origin := fun w => if w = 4 then some ⟨0,0,7⟩ else none
  openPlan := fun _ => true
  triggeredBy := fun o => if o = 0 then some (exampleCommand (.message 0)) else none
  autoContinue := true
  now := 0

def obs : Observed := ⟨none,"offline",0,0,1⟩
def atTime (s : State) (time : Nat) := { s with now := time }
def broken := interrupt start 4 9 11 obs
def due := atTime broken 30000
def fact := capture start 4 9 11

theorem sample_deps (i : Nat) : Valid (.resume i) (issue sample) sample := by
  simp [Valid,DepKeys,issue,sample]

theorem due_guard (a : Authority) (ha : Authorized due 4 9 a) : Guard due 4 fact a unitCost :=
  ⟨⟨rfl,rfl⟩,⟨rfl,rfl,rfl⟩,ha,by decide,⟨⟨rfl,rfl⟩,rfl,rfl,rfl⟩,rfl,⟨rfl,rfl⟩,
   by decide,by decide,rfl,fun _ => ⟨by decide,by decide,sample_deps _⟩⟩

theorem witness_w30_owner_message :
    Interrupt start 4 9 11 obs broken ∧
    (due.task 4).bot ≠ (due.task 0).bot ∧ (due.task 4).parent = none ∧
    ∃ u, Resume due 4 fact (.Owner 0 .UntrustedExternal) unitCost (.Policy (.resume 9)) u ∧
      (u.task 4).trust = .UntrustedExternal ∧ u.approvals = [8] := by
  have own : Owns due 0 4 :=
    .inr ⟨⟨0,0,7⟩,rfl,rfl,rfl,rfl,.inr ⟨exampleCommand (.message 0),rfl,⟨rfl,rfl⟩,rfl,rfl,rfl⟩⟩
  exact ⟨.commit (by decide) rfl rfl,by decide,rfl,_,.commit (due_guard _ own),rfl,rfl⟩

def askAfterResume (s : State) (t : Nat) : State :=
  { s with task := put s.task t { s.task t with phase := .WaitingHuman }
           holders := s.holders.filter fun i => i != t
           visible := put s.visible t (put (s.visible t) 0 true) }

theorem witness_w31_self_triage :
    ¬Guard broken 4 fact .SelfTriage unitCost ∧
    ∃ u, Resume due 4 fact .SelfTriage unitCost (.Policy (.resume 9)) u ∧
      (u.task 4).phase = .Executing ∧ (askAfterResume u 4).visible 4 0 ∧
      ((askAfterResume u 4).task 4).phase = .WaitingHuman := by
  refine ⟨fun g => ?_,_,.commit (due_guard .SelfTriage ⟨rfl,by decide⟩),rfl,rfl,rfl⟩
  exact (by decide : ¬(30000 ≤ 0)) (g.automatic trivial).1

def limited : State :=
  { start with task := put start.task 4 { worker 4 with count := MaxResumes }
               commands := exampleLedger (.resume 4 9) }
def blocked := atTime (interrupt limited 4 9 11 obs) 500000
def lastFact := capture limited 4 9 11

theorem witness_w32_human_resume :
    Retries 0 MaxResumes 210000 ∧ blocked.visible 4 9 ∧
    (∀ a, NonHuman a → ¬Guard blocked 4 lastFact a unitCost) ∧
    ∃ u, Resume blocked 4 lastFact (.Human (exampleCommand (.resume 4 9)) 7) unitCost (.Human 2) u ∧
      (u.task 4).phase = .Executing := by
  refine ⟨.next (last := 90000) (.next (last := 30000) (.next .init (by decide) (by decide))
    (by decide) (by decide)) (by decide) (by decide),rfl,
    fun a hn g => Nat.lt_irrefl MaxResumes (g.automatic hn).2.1,_,.commit ?_,rfl⟩
  exact ⟨⟨rfl,rfl⟩,⟨rfl,rfl,rfl⟩,⟨⟨⟨rfl,rfl⟩,rfl⟩,rfl,rfl,rfl⟩,by decide,
    ⟨⟨rfl,rfl⟩,rfl,rfl,rfl⟩,rfl,⟨rfl,rfl⟩,by decide,by decide,rfl,fun h => False.elim h⟩

def returned (s : State) (t : Nat) : State :=
  { s with task := put s.task t { s.task t with phase := .Returned }
           holders := s.holders.filter fun i => i != t }

def wakeParent (s : State) : State :=
  { s with task := put s.task 0 { s.task 0 with phase := .Executing }
           account := put s.account 0 (reserve (s.account 0) unitCost)
           holders := 0 :: s.holders }

def first := interrupt start 1 1 11 obs
def second := interrupt first 2 2 12 obs
def siblings := returned second 3
def awake := atTime (wakeParent siblings) 30000
def fact1 := capture start 1 1 11
def fact2 := capture first 2 2 12
def one := resume awake 1 fact1 (.Owner 0 .InternalDerived) unitCost
def both := resume one 2 fact2 (.Owner 0 .InternalDerived) unitCost

theorem witness_w29_siblings :
    Interrupt start 1 1 11 obs first ∧ Interrupt first 2 2 12 obs second ∧
    (second.task 3).phase = .Executing ∧ (siblings.task 3).phase = .Returned ∧
    Interrupted siblings 1 1 ∧ Interrupted siblings 2 2 ∧ (awake.task 0).phase = .Executing ∧
    Resume awake 1 fact1 (.Owner 0 .InternalDerived) unitCost (.Policy (.resume 1)) one ∧
    Resume one 2 fact2 (.Owner 0 .InternalDerived) unitCost (.Policy (.resume 2)) both ∧
    ∀ i ∈ [1,2,3], ((returned (returned both 1) 2).task i).phase = .Returned := by
  refine ⟨.commit (by decide) rfl rfl,.commit (by decide) rfl rfl,rfl,rfl,
    ⟨rfl,rfl⟩,⟨rfl,rfl⟩,rfl,.commit ?_,.commit ?_,?_⟩
  · exact ⟨⟨rfl,rfl⟩,⟨rfl,rfl,rfl⟩,.inl ⟨rfl,rfl,rfl⟩,by decide,
      ⟨⟨rfl,rfl⟩,rfl,rfl,rfl⟩,rfl,⟨rfl,rfl⟩,by decide,by decide,rfl,
      fun _ => ⟨by decide,by decide,sample_deps _⟩⟩
  · exact ⟨⟨rfl,rfl⟩,⟨rfl,rfl,rfl⟩,.inl ⟨rfl,rfl,rfl⟩,by decide,
      ⟨⟨rfl,rfl⟩,rfl,rfl,rfl⟩,rfl,⟨rfl,rfl⟩,by decide,by decide,rfl,
      fun _ => ⟨by decide,by decide,sample_deps _⟩⟩
  · intro i hi
    simp at hi
    rcases hi with rfl | rfl | rfl <;> rfl

/-! B19。一次咨询实际绑定代际和期限，超时、取消都升级到收件箱。 -/
inductive Result where | reply | timeout | cancel

structure Consult where
  caller : Nat
  answerer : Nat
  generation : Nat
  deadline : Nat

def waiting (s : State) (q : Consult) : State :=
  { s with task := put s.task q.caller { s.task q.caller with phase := .WaitingChildren }
           holders := s.holders.filter (fun i => i != q.caller) }

def finishConsult (s : State) (q : Consult) (r : Result) : State :=
  let caller := s.task q.caller
  let free := s.holders.filter fun i => i != q.answerer
  let escalate := { s with holders := free
                           task := put s.task q.caller { caller with phase := .WaitingHuman }
                           visible := put s.visible q.caller (put (s.visible q.caller) q.generation true) }
  match r with
  | .reply =>
    if caller.delegationGen = q.generation ∧ s.now < q.deadline ∧
       CanReserve (s.account caller.root) unitCost ∧ free.length < s.slots then
      { s with task := put s.task q.caller { caller with phase := .Executing }
               holders := q.caller :: free
               account := put s.account caller.root (reserve (s.account caller.root) unitCost) }
    else escalate
  | _ => escalate

theorem witness_w24_teammate :
    let q : Consult := ⟨1,2,1,100⟩
    let s := waiting start q
    let success := finishConsult s q .reply
    let timeout := finishConsult (atTime s 100) q .timeout
    let cancelled := finishConsult s q .cancel
    1 ∉ s.holders ∧ 2 ∉ success.holders ∧ (success.task 1).phase = .Executing ∧
    2 ∉ timeout.holders ∧ timeout.visible 1 1 ∧ 2 ∉ cancelled.holders ∧ cancelled.visible 1 1 := by
  decide

/-- T5.2(c) 和 T6.3(g) 共用恢复计数。时间按上一回合开始后发生中断的顺序推进。 -/
theorem nonhuman_resume_extends_retries {s t f a n actor u firstTime last}
    (h : Resume s t f a n actor u) (hn : NonHuman a)
    (previous : Retries firstTime (s.task t).count last) (order : last ≤ f.time) :
    Retries firstTime (u.task t).count s.now ∧
    last + Backoff (s.task t).count ≤ s.now := by
  have g := (t5_2_resume h).1
  have hb := (g.automatic hn).1
  have elapsed : last + Backoff (s.task t).count ≤ s.now := by
    rw [← g.count]
    exact Nat.le_trans (Nat.add_le_add_right order _) (Nat.le_trans (retry_after_only_raises _ _).1 hb)
  refine ⟨?_,elapsed⟩
  cases h
  simp only [resume,put,ite_true]
  exact .next previous (g.count ▸ (g.automatic hn).2.1) elapsed

theorem resume_human_command_bound {s t f a n actor u user}
    (h : Resume s t f a n actor u) (he : actor = .Human user) :
    ∃ c tx, AuthorizedTransaction s.commands c tx ∧ c.user = user ∧ c.kind = .resume t f.id ∧
      c.repo = s.repo ∧ c.mount = s.mount := by
  cases h with
  | commit g =>
    cases a with
    | Human c tx => exact ⟨c,tx,g.authorized.1,Principal.Human.inj he,g.authorized.2⟩
    | _ => cases he

theorem interrupted_unknown_blocks_resume {s : State} {t : Nat} (f a n)
    (h : .Unknown ∈ (s.task t).effects ∨ .Dispatching ∈ (s.task t).effects) :
    ¬Guard s t f a n := fun g => h.elim g.resolved.2 g.resolved.1

theorem nonowner_blocked (s t f o text n) (h : ¬Owns s o t) :
    ¬Guard s t f (.Owner o text) n := fun g => h g.authorized

end ADE.InterruptionResume
