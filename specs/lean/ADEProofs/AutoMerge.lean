import ADEProofs.TrustTaint
import ADEProofs.MigrationNoForge

/-! §4.1 T7、T7.2、§4.1.2 T7.5、域 7 B20~B23。模型按规范化目标逐队列参数化。
OID、目标身份与配方是不可变对象的标识。 -/
namespace ADE.AutoMerge
open PolicyDeps TrustTaint MigrationNoForge

structure Branches where
  defaultBranch : String
  extra : List String

def protectedBranches (b : Branches) := "main" :: "master" :: b.defaultBranch :: b.extra
def amend (b : Branches) (xs : List String) := { b with extra := xs }

theorem t7_5_protected_floor (b : Branches) (xs : List String) :
    ∀ x ∈ ["main","master",b.defaultBranch],
      x ∈ protectedBranches b ∧ x ∈ protectedBranches (amend b xs) := by
  intro x hx
  simp only [List.mem_cons,List.not_mem_nil,or_false] at hx
  rcases hx with rfl | rfl | rfl <;> simp [protectedBranches,amend]

structure Oids where
  base : Nat
  candidate : Nat
  tree : Nat
  deriving DecidableEq

structure Recipe where
  digest : Nat
  closure : List (Nat × Nat)
  deriving DecidableEq

structure VerifiedCandidate where
  attempt : Nat
  oids : Oids
  passed : Bool
  deps : Stamp
  recipe : Recipe

structure ReviewProof where
  oids : Oids
  reviewer : Nat
  session : Nat
  readOnly : Bool
  accepted : Bool
  family : Option Nat
  deps : Stamp

structure Intent where
  op : Nat
  repo : Nat
  target : Nat
  canonical : String
  work : Nat
  attempt : Nat
  epoch : Nat
  verified : VerifiedCandidate
  review : ReviewProof
  proof : Proof

def src (i : Intent) := AuthorizationSource.AutoMerge i.proof

structure State where
  policy : Envelope
  repo : Nat
  target : Nat
  resolve : Nat → Option String
  branches : Branches
  head : Nat
  treeOf : Nat → Nat
  recipeAt : Nat → Recipe
  work : Nat
  epoch : Nat
  parent : Option Nat
  candidates : List Nat
  winner : Option Nat
  current : Oids
  authorSession : Nat
  authorFamily : Option Nat
  protectedHits : List Nat
  touched : List Nat
  testsBefore : Nat
  testsAfter : Nat
  addedSkips : Nat
  configChanged : Bool
  creation : Trust
  execution : Trust
  enabled : Bool
  matchesTarget : String → Bool
  queue : List Intent
  log : List (Nat × Oids)
  rechecks : Nat
  inbox : Bool

abbrev ReadyToMerge (s : State) (i : Intent) :=
  i.verified.passed ∧ i.verified.attempt = i.attempt ∧ i.verified.oids = s.current ∧
  Valid (.verified s.target) i.verified.deps s.policy

abbrev ReviewProofBound (s : State) (i : Intent) :=
  i.review.oids = i.verified.oids ∧ i.review.reviewer ≠ i.attempt ∧
  i.review.session ≠ s.authorSession ∧ i.review.readOnly ∧ i.review.accepted

abbrev AntiTamperClean (s : State) (i : Intent) :=
  (∀ entry ∈ i.verified.recipe.closure, entry.1 ∉ s.touched) ∧
  s.testsBefore ≤ s.testsAfter ∧ s.addedSkips = 0 ∧ s.configChanged = false

structure Checks (s : State) (i : Intent) : Prop where
  identity : i.repo = s.repo ∧ i.work = s.work ∧ i.epoch = s.epoch ∧ i.target = s.target
  root : s.parent = none
  single : s.candidates = [i.attempt]
  openWork : s.winner = none
  verified : ReadyToMerge s i
  reviewed : Valid (.review s.target) i.review.deps s.policy
  independent : ReviewProofBound s i
  canonical : s.resolve s.target = some i.canonical
  unprotected : i.canonical ∉ protectedBranches s.branches
  clean : s.protectedHits = []
  tamper : AntiTamperClean s i
  recipe : i.verified.recipe = s.recipeAt s.head
  trusted : Trust.InternalDerived.rank ≤ min s.creation.rank s.execution.rank
  enabled : s.enabled = true
  pattern : s.matchesTarget i.canonical = true
  base : i.verified.oids.base = s.head
  tree : i.verified.oids.tree = s.treeOf i.verified.oids.candidate
  authorization : Bound i.proof (.autoMerge s.target) i.attempt s.repo s.target i.op s.policy

def EligibleAtEnqueue (s : State) (i : Intent) :=
  Checks s i ∧ ∃ a r, s.authorFamily = some a ∧ i.review.family = some r ∧ a ≠ r

def enqueue (s : State) (i : Intent) := { s with queue := s.queue ++ [i] }

inductive AutoMergeEnqueue (s : State) (i : Intent) : State → Prop where
  | commit (guards : Checks s i) (a r : Nat) :
      s.authorFamily = some a → i.review.family = some r → a ≠ r →
      AutoMergeEnqueue s i (enqueue s i)

theorem t7_5_enqueue {s i t} (h : AutoMergeEnqueue s i t) :
    EligibleAtEnqueue s i ∧ t.queue = s.queue ++ [i] := by
  cases h with
  | commit g a r ha hr hn => exact ⟨⟨g,a,r,ha,hr,hn⟩,rfl⟩

-- 持久队首保存整个意图。CAS 先写权威引用和操作日志，回执另行幂等提交。
def advance (s : State) (i : Intent) : State :=
  { s with head := i.verified.oids.candidate, log := (i.op,i.verified.oids) :: s.log }

inductive AutoMergeCAS (s : State) (i : Intent) : State → Prop where
  | commit : s.queue.head? = some i → Checks s i → (i.op,i.verified.oids) ∉ s.log →
      AutoMergeCAS s i (advance s i)

def T7 (s : State) (i : Intent) (t : State) :=
  ∃ old new, t.log = (i.op,⟨old,new,s.treeOf new⟩) :: s.log ∧
    old = s.head ∧ new = i.verified.oids.candidate ∧ i.verified.oids.base = old ∧
    i.verified.oids.tree = s.treeOf new ∧ i.verified.passed ∧
    Valid (.verified s.target) i.verified.deps s.policy ∧ t.head = new

theorem t7_5_cas {s i t} (h : AutoMergeCAS s i t) :
    s.queue.head? = some i ∧ s.parent = none ∧ s.candidates = [i.attempt] ∧ s.winner = none ∧
    Valid (.verified s.target) i.verified.deps s.policy ∧ Valid (.review s.target) i.review.deps s.policy ∧
    ReviewProofBound s i ∧ s.resolve s.target = some i.canonical ∧
    i.canonical ∉ protectedBranches s.branches ∧ s.protectedHits = [] ∧ AntiTamperClean s i ∧
    i.verified.recipe = s.recipeAt s.head ∧ Trust.InternalDerived.rank ≤ min s.creation.rank s.execution.rank ∧
    s.enabled ∧ s.matchesTarget i.canonical ∧ T7 s i t ∧
    src i = .AutoMerge i.proof ∧ Bound i.proof (.autoMerge s.target) i.attempt s.repo s.target i.op s.policy := by
  cases h with
  | commit hq g _ =>
    refine ⟨hq,g.root,g.single,g.openWork,g.verified.2.2.2,g.reviewed,g.independent,g.canonical,
      g.unprotected,g.clean,g.tamper,g.recipe,g.trusted,g.enabled,g.pattern,?_,rfl,g.authorization⟩
    refine ⟨_,_,?_,rfl,rfl,g.base,g.tree,g.verified.1,g.verified.2.2.2,rfl⟩
    rw [← g.base, ← g.tree]
    rfl

theorem protected_after_enqueue_blocks_cas {s i} (h : i.canonical ∈ protectedBranches s.branches) :
    ¬∃ t, AutoMergeCAS s i t := by
  rintro ⟨_,hc⟩
  cases hc with
  | commit _ g _ => exact g.unprotected h

def receipt (s : State) (i : Intent) : State :=
  if s.winner = none ∧ (i.op,i.verified.oids) ∈ s.log then
    { s with winner := some i.attempt, queue := s.queue.tail }
  else s

theorem receipt_idempotent (s i) : receipt (receipt s i) i = receipt s i := by
  unfold receipt
  split <;> simp_all

def invalidate (s : State) (P : Envelope) : State :=
  { s with policy := P, rechecks := s.rechecks - 1, inbox := s.inbox || s.rechecks ≤ 1 }

theorem recheck_no_reset (s P) :
    (invalidate s P).rechecks ≤ s.rechecks ∧ (s.rechecks ≤ 1 → (invalidate s P).inbox) := by
  simp [invalidate]; grind

def recipe : Recipe := ⟨7,[(5,11)]⟩
def candidate : Oids := ⟨10,20,120⟩
def intent : Intent :=
  ⟨9,3,4,"integration",2,1,0,⟨1,candidate,true,issue sample,recipe⟩,
    ⟨candidate,8,42,true,true,some 2,issue sample⟩,sign sample (.autoMerge 4) 1 3 4 9⟩
def initial : State where
  policy := sample
  repo := 3
  target := 4
  resolve := fun _ => some "integration"
  branches := ⟨"stable",[]⟩
  head := 10
  treeOf := fun x => x+100
  recipeAt := fun _ => recipe
  work := 2
  epoch := 0
  parent := none
  candidates := [1]
  winner := none
  current := candidate
  authorSession := 41
  authorFamily := some 1
  protectedHits := []
  touched := [6]
  testsBefore := 1
  testsAfter := 2
  addedSkips := 0
  configChanged := false
  creation := .HumanAuthored
  execution := .InternalDerived
  enabled := true
  matchesTarget := fun x => x == "integration"
  queue := []
  log := []
  rechecks := 2
  inbox := false

theorem sample_checks : Checks initial intent := by
  constructor <;> simp [initial,intent,ReadyToMerge,ReviewProofBound,Valid,issue,sample,DepKeys,
    AntiTamperClean,protectedBranches,recipe,Trust.rank,candidate,Bound,sign]

def queued := enqueue initial intent
def advanced := advance queued intent

theorem witness_w02_auto_merge :
    AutoMergeEnqueue initial intent queued ∧ AutoMergeCAS queued intent advanced ∧
    advanced.head = 20 ∧ advanced.head ≠ initial.head ∧ src intent = .AutoMerge intent.proof ∧
    T7 queued intent advanced := by
  have g : Checks queued intent := by
    have h := sample_checks
    cases h; constructor <;> assumption
  have hc : AutoMergeCAS queued intent advanced := .commit rfl g (by simp [queued,enqueue,initial])
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,ht,_⟩ := t7_5_cas hc
  exact ⟨.commit sample_checks 1 2 rfl rfl (by decide),hc,rfl,by decide,rfl,ht⟩

theorem witness_w19_rechecks_exhausted :
    let s := invalidate queued (change sample .protectedSet 2)
    let t := invalidate s (change s.policy .protectedSet 3)
    t.rechecks = 0 ∧ t.inbox ∧ ¬Valid (.verified 4) intent.verified.deps t.policy := by
  refine ⟨rfl,rfl,?_⟩
  simp [Valid,DepKeys,issue,intent,invalidate,change,sample]

theorem witness_w23_recovery :
    AutoMergeCAS queued intent advanced ∧ advanced.winner = none ∧
    (receipt advanced intent).winner = some 1 ∧
    receipt (receipt advanced intent) intent = receipt advanced intent ∧
    (receipt advanced intent).log.length = 1 :=
  ⟨witness_w02_auto_merge.2.1,rfl,rfl,receipt_idempotent ..,rfl⟩

end ADE.AutoMerge
