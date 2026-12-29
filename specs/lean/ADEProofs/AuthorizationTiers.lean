import ADEProofs.TrustTaint
import ADEProofs.MigrationNoForge

/-! 域 5 B26~B33、域 8 B42。类集合用非空枚举表示，重复项不改变交集。
资源、入口和可执行对象均使用内核解析后的身份。 -/
namespace ADE.AuthorizationTiers
open PolicyDeps TrustTaint MigrationNoForge

inductive RuleClass where
  | K1a | K1b | K1c | K2 | K3 | K4 | K5
  deriving DecidableEq, Repr

inductive Class where
  | safe (c : RuleClass) | K6 | K7 | K8 | K9
  deriving DecidableEq, Repr

inductive Tier where
  | Once | Session | Always
  deriving DecidableEq

structure Isolation where
  tier : Nat
  networkDenied : Bool
  workspaceOnlyWrite : Bool
  gitDirReadonly : Bool
  botHomeReadonly : Bool

abbrev EnforcedIsolation (i : Isolation) := 1 ≤ i.tier ∧ i.networkDenied ∧
  i.workspaceOnlyWrite ∧ i.gitDirReadonly ∧ i.botHomeReadonly

structure Pattern where
  exe : Option Nat
  argv : List String
  cwd : Nat
  envPolicy : Nat
  path : Nat
  tool : Nat
  target : Nat
  closure : List (Nat × Nat)
  shimOrBatch : Bool
  deriving DecidableEq

structure Manifest where
  id : Nat
  first : Class
  rest : List Class
  exactFields : Pattern
  deps : Stamp

def classes (m : Manifest) := m.first :: m.rest

structure Predicate where
  first : RuleClass
  rest : List RuleClass
  fields : Pattern
  deriving DecidableEq

def Predicate.classes (p : Predicate) := (p.first :: p.rest).map Class.safe
def Predicate.denotes (p : Predicate) (m : Manifest) :=
  ADE.AuthorizationTiers.classes m = p.classes ∧ m.exactFields = p.fields

theorem k9_unexpressible (p : Predicate) : Class.K9 ∉ p.classes := by
  simp [Predicate.classes]

def narrow : Class → Option RuleClass
  | .safe c => some c
  | _ => none

def generalize (m : Manifest) : Option Predicate := do
  let .safe c := m.first | none
  let cs ← m.rest.mapM narrow
  return ⟨c,cs,m.exactFields⟩

def DisplayedScope (m x : Manifest) :=
  classes x = classes m ∧ x.exactFields = m.exactFields

theorem class_copy_exact (ks : List Class) (cs : List RuleClass)
    (h : ks.mapM narrow = some cs) :
    ks = cs.map Class.safe := by
  induction ks generalizing cs with
  | nil => simp at h; subst cs; rfl
  | cons k xs ih =>
    cases ht : xs.mapM narrow with
    | none => cases k <;> simp [List.mapM_cons, narrow, ht] at h
    | some ys =>
      cases k <;> simp [List.mapM_cons, narrow, ht] at h
      subst cs
      simp [ih _ ht]

theorem generalize_within_displayed_scope {m : Manifest} {p : Predicate} (h : generalize m = some p) :
    ∀ x, p.denotes x → DisplayedScope m x := by
  unfold generalize at h
  split at h
  · rename_i c hc
    cases hs : m.rest.mapM narrow with
    | none => simp [hs] at h
    | some cs =>
      simp [hs] at h
      subst p
      intro x hx
      exact ⟨hx.1.trans (by simp [Predicate.classes, classes, hc, class_copy_exact _ _ hs]), hx.2⟩
  · cases h

inductive Bots where
  | One (id : Nat) | All
  deriving DecidableEq
inductive Origin where
  | Card | Page
  deriving DecidableEq

structure Rule where
  id : Nat
  repo : Nat
  bots : Bots
  predicate : Predicate
  origin : Origin
  deriving DecidableEq

structure World where
  policy : Envelope
  attempt : Nat
  work : Nat
  ancestors : List Nat
  chain : Chain
  repo : Nat
  mount : Nat
  trust : Trust
  isolation : Isolation
  protectedPath : Nat → Bool
  protectedBranch : Nat → Bool
  effectiveCap : Pattern → Bool
  privateRecoverable : Nat → Bool
  active : List Rule
  executedDigest : Option Nat
  blobAt : Nat → Nat
  now : Nat
  terminal : Bool
  drift : Bool
  revokedGrant : Nat → Bool
  revokedToken : Nat → Bool
  denied : Bool

abbrev Low (c : Class) := c ∈ [Class.safe .K1a,.safe .K1b,.safe .K2,.safe .K3]
abbrev Shell (cs : List Class) := Class.safe .K1b ∈ cs ∨ Class.safe .K2 ∈ cs
abbrev SafeShell (cs : List Class) (p : Pattern) :=
  Shell cs → p.exe ≠ none ∧ p.closure ≠ [] ∧ p.shimOrBatch = false
abbrev ProtectedHit (s : World) (p : Pattern) :=
  s.protectedPath p.path = true ∨ s.protectedBranch p.target = true
abbrev Trusted (s : World) := Trust.InternalDerived.rank ≤ s.trust.rank
abbrev Fresh (s : World) (m : Manifest) :=
  Valid (.manifest s.chain) m.deps s.policy ∧ s.effectiveCap m.exactFields ∧ s.denied = false

def BaseRow (k : Class) (t : Tier) : Prop :=
  match k with
  | .K9 => False
  | .K6 | .K7 | .K8 => t = .Once
  | .safe .K4 | .safe .K5 => t ≠ .Always
  | .safe _ => True

def Row (s : World) (m : Manifest) (k : Class) (t : Tier) : Prop :=
  BaseRow k t ∧ Fresh s m ∧ (ProtectedHit s m.exactFields → t = .Once) ∧
  (t = .Session → Trusted s ∨ (Low k ∧ EnforcedIsolation s.isolation)) ∧
  (t = .Always → Trusted s ∧ SafeShell (classes m) m.exactFields ∧ s.active.length < 50 ∧
    generalize m ≠ none)

def OfferedTiers (s : World) (m : Manifest) (t : Tier) :=
  Row s m m.first t ∧ ∀ k ∈ m.rest, Row s m k t

theorem t4_8_intersection (s m t) :
    OfferedTiers s m t ↔ ∀ k ∈ classes m, Row s m k t := by
  simp [classes, OfferedTiers]

def CardRaised (s : World) (m : Manifest) := Fresh s m
-- 同一张卡的旧档位快照没有表决权。裁决使用事务内的 s，按所有类别重算。
noncomputable def decideCard (s : World) (m : Manifest) (t : Tier) (auth : Auth) : Option Tier := by
  classical
  exact if (∀ k ∈ classes m, Row s m k t) ∧
    (t = .Always → s.isolation.tier = 0 → auth = .presence) then some t else none

def Decide (s : World) (m : Manifest) (t : Tier) (auth : Auth) :=
  decideCard s m t auth = some t

theorem decide_iff {s m t auth} :
    Decide s m t auth ↔ OfferedTiers s m t ∧
      (t = .Always → s.isolation.tier = 0 → auth = .presence) := by
  simp [Decide,decideCard,t4_8_intersection]

theorem t4_8_decide {s m t auth} (h : Decide s m t auth) :
    OfferedTiers s m t ∧ (t = .Always → s.isolation.tier = 0 → auth = .presence) :=
  decide_iff.mp h

theorem t4_8_deny {s : World} (m : Manifest) (h : s.denied = true) :
    ¬CardRaised s m ∧ ∀ t, ¬OfferedTiers s m t := by
  exact ⟨fun hc => Bool.false_ne_true (hc.2.2.symm.trans h),
    fun _ ht => Bool.false_ne_true (ht.1.2.1.2.2.symm.trans h)⟩

theorem t4_8_tier_caps {s m t} (h : OfferedTiers s m t) :
    (ProtectedHit s m.exactFields → t = .Once) ∧
    (s.trust = .UntrustedExternal → t ≠ .Always ∧
      (t = .Session → (∀ k ∈ classes m, Low k) ∧ EnforcedIsolation s.isolation)) := by
  refine ⟨h.1.2.2.1, fun hu => ?_⟩
  have nt : ¬Trusted s := by simp [Trusted, hu, Trust.rank]
  exact ⟨fun ha => nt (h.1.2.2.2.2 ha).1, fun ht =>
    ⟨fun k hk => (Or.resolve_left (((t4_8_intersection _ _ _).mp h k hk).2.2.2.1 ht) nt).1,
     (Or.resolve_left (h.1.2.2.2.1 ht) nt).2⟩⟩

def PresenceFree (s : World) (m : Manifest) (r : Rule) :=
  r.origin = .Card ∧ r.bots = .One s.chain.caller.id ∧ 1 ≤ s.isolation.tier ∧
  (∀ c ∈ r.predicate.classes, Low c) ∧ generalize m = some r.predicate ∧
  (Shell r.predicate.classes → EnforcedIsolation s.isolation) ∧
  s.privateRecoverable r.predicate.fields.path = true ∧
  ¬∃ q ∈ s.active, q.bots ≠ r.bots ∧ q.predicate = r.predicate

def allCount (rs : List Rule) := (rs.filter (fun r => r.bots == .All)).length

def insert (s : World) (r : Rule) : World :=
  { s with active := r :: s.active, policy := change s.policy (.rule r.id) 1 }

structure CreateGuard (s : World) (m : Manifest) (r : Rule) (c : Command) : Prop where
  human : c.authenticated = true ∧ c.kind = .amend ∧ c.repo = s.repo ∧ c.mount = s.mount
  repo : r.repo = s.repo
  fresh : s.policy.read (.rule r.id) = none
  clear : ¬ProtectedHit s r.predicate.fields
  total : s.active.length < 50
  global : allCount s.active + (if r.bots = .All then 1 else 0) ≤ 10
  shell : SafeShell r.predicate.classes r.predicate.fields
  card : r.origin = .Card → r.bots = .One s.chain.caller.id ∧ generalize m = some r.predicate ∧
    Decide s m .Always c.method
  presence : PresenceFree s m r ∨ c.method = .presence

inductive RuleCreated (s : World) (m : Manifest) (r : Rule) (c : Command) :
    Principal → World → Prop where
  | commit : CreateGuard s m r c → RuleCreated s m r c (.Human c.user) (insert s r)

theorem t4_8_rule_created {s m r c actor t} (h : RuleCreated s m r c actor t) :
    actor = .Human c.user ∧ c.authenticated ∧ r ∈ t.active ∧
    (∀ k ∈ r.predicate.classes, ∃ rc, k = .safe rc) ∧ ¬ProtectedHit s r.predicate.fields ∧
    t.active.length ≤ 50 ∧ allCount t.active ≤ 10 ∧ SafeShell r.predicate.classes r.predicate.fields ∧
    (r.origin = .Card → ∀ x, r.predicate.denotes x → DisplayedScope m x) ∧
    (¬PresenceFree s m r → c.method = .presence) := by
  cases h with
  | commit hg =>
    refine ⟨rfl,hg.human.1,List.mem_cons_self,?_,hg.clear,hg.total,?_,hg.shell,
      fun hc => generalize_within_displayed_scope (hg.card hc).2.1,
      fun hn => hg.presence.resolve_left hn⟩
    · intro k hk
      obtain ⟨a,_,rfl⟩ := List.mem_map.mp hk
      exact ⟨_,rfl⟩
    · have := hg.global
      by_cases he : r.bots = .All <;> simpa [insert,allCount,List.filter_cons,he] using this

abbrev Matches (s : World) (m : Manifest) (r : Rule) :=
  r.repo = s.repo ∧ (r.bots = .All ∨ r.bots = .One s.chain.caller.id) ∧ r.predicate.denotes m

abbrev RuleProof (s : World) (m : Manifest) (r : Rule) (p : Proof) :=
  Bound p (.executeRule s.chain r.id) s.attempt s.repo m.exactFields.target m.id s.policy

structure AllowedByRule (s : World) (m : Manifest) (r : Rule) (p : Proof) : Prop where
  active : r ∈ s.active
  live : s.policy.read (.rule r.id) ≠ some 0
  matchesRule : Matches s m r
  clear : ¬ProtectedHit s m.exactFields
  trusted : Trusted s
  fresh : Fresh s m
  shell : Shell r.predicate.classes →
    SafeShell r.predicate.classes r.predicate.fields ∧ s.executedDigest = r.predicate.fields.exe ∧
    EnforcedIsolation s.isolation
  closure : ∀ x ∈ r.predicate.fields.closure, s.blobAt x.1 = x.2
  proof : RuleProof s m r p

theorem t4_8_rule_use {s m r p} (h : AllowedByRule s m r p) :
    r ∈ s.active ∧ s.policy.read (.rule r.id) ≠ some 0 ∧ Matches s m r ∧
    ¬ProtectedHit s m.exactFields ∧ Trusted s ∧ s.effectiveCap m.exactFields ∧
    (Shell r.predicate.classes → s.executedDigest = r.predicate.fields.exe ∧ EnforcedIsolation s.isolation) ∧
    (∀ x ∈ r.predicate.fields.closure, s.blobAt x.1 = x.2) ∧
    Valid (.executeRule s.chain r.id) p.deps s.policy ∧ Class.K9 ∉ classes m := by
  refine ⟨h.active,h.live,h.matchesRule,h.clear,h.trusted,h.fresh.2.1,
    fun hs => (h.shell hs).2,h.closure,h.proof.2.2.2.2.2,?_⟩
  rw [h.matchesRule.2.2.1]
  exact k9_unexpressible _

structure Grant where
  id : Nat
  work : Nat
  root : Nat
  pattern : Predicate
  uses : Nat
  expires : Nat
  mount : Nat
  taintAck : Bool
  stamp : Stamp

abbrev InScope (s : World) (g : Grant) :=
  s.work = g.work ∧ (s.attempt = g.root ∨ g.root ∈ s.ancestors)

structure GrantLive (s : World) (m : Manifest) (g : Grant) : Prop where
  scope : InScope s g
  matched : g.pattern.denotes m
  fresh : Fresh s m
  expiry : s.now < g.expires
  active : s.revokedGrant g.id = false ∧ s.terminal = false ∧ s.drift = false
  mounted : g.mount = s.mount
  valid : Valid (.grant s.chain) g.stamp s.policy
  clear : ¬ProtectedHit s m.exactFields
  trust : Trusted s ∨ (g.taintAck ∧ (∀ c ∈ classes m, Low c) ∧ EnforcedIsolation s.isolation)

inductive GrantDeducted (s : World) (m : Manifest) (g : Grant) : Grant → Prop where
  | commit : GrantLive s m g → 0 < g.uses → GrantDeducted s m g { g with uses := g.uses - 1 }

theorem t4_8_grant_deducted {s m g g'} (h : GrantDeducted s m g g') :
    InScope s g ∧ 0 < g.uses ∧ g'.uses = g.uses - 1 ∧ g'.uses < g.uses ∧
    s.now < g.expires ∧ s.revokedGrant g.id = false ∧ s.terminal = false ∧ s.drift = false ∧
    g.mount = s.mount ∧ Valid (.grant s.chain) g.stamp s.policy ∧ ¬ProtectedHit s m.exactFields ∧
    (Trusted s ∨ (g.taintAck ∧ (∀ c ∈ classes m, Low c) ∧ EnforcedIsolation s.isolation)) := by
  cases h with
  | commit hg hp => exact ⟨hg.scope,hp,rfl,Nat.sub_lt hp (by decide),hg.expiry,hg.active.1,
      hg.active.2.1,hg.active.2.2,hg.mounted,hg.valid,hg.clear,hg.trust⟩

/-! T4.8(f)。Tx1 保存扣减前后的记录。Tx2 不二次扣减，最后一次使用也能分发。
AutoMerge 只走域 7 的 CAS，不能进入普通外部动作的发射器。 -/
structure Token where
  id : Nat
  request : Nat
  attempt : Nat
  stamp : Stamp

abbrev TokenLive (s : World) (m : Manifest) (t : Token) :=
  t.request = m.id ∧ t.attempt = s.attempt ∧ s.revokedToken t.id = false ∧
  Fresh s m ∧ Valid (.token s.chain) t.stamp s.policy

inductive Receipt where
  | token (t : Token) | grant (before after : Grant) | rule (r : Rule) (p : Proof)

def source : Receipt → AuthorizationSource
  | .token t => .Token t.id
  | .grant g _ => .Grant g.id
  | .rule r p => .Rule r.id p

def Tx1 (s : World) (m : Manifest) : Receipt → Prop
  | .token t => TokenLive s m t
  | .grant g g' => GrantDeducted s m g g'
  | .rule r p => AllowedByRule s m r p

def SourceStillValid (s : World) (m : Manifest) : Receipt → Prop
  | .token t => TokenLive s m t
  | .grant g _ => GrantLive s m g
  | .rule r p => AllowedByRule s m r p

inductive Phase where
  | Intent | Dispatching | CancelledBeforeDispatch | Committed
  deriving DecidableEq

noncomputable def tx2 (s : World) (m : Manifest) (r : Receipt) : Phase := by
  classical
  exact if SourceStillValid s m r then .Dispatching else .CancelledBeforeDispatch

theorem t4_8_dispatch (s m r) :
    (tx2 s m r = .Dispatching ↔ SourceStillValid s m r) ∧
    (¬SourceStillValid s m r → tx2 s m r = .CancelledBeforeDispatch) := by
  unfold tx2
  split <;> simp_all

def removeRule (s : World) (id : Nat) : World :=
  { s with policy := revoke s.policy id, active := s.active.filter fun r => r.id != id }

theorem revoke_cancels_intent (s m r p) :
    tx2 (removeRule s r.id) m (.rule r p) = .CancelledBeforeDispatch := by
  apply (t4_8_dispatch ..).2
  intro h
  have hr : r ∈ (removeRule s r.id).active := (show AllowedByRule _ _ _ _ from h).active
  simp [removeRule] at hr

/-! T4(3)(4) B33。指称的主体与动作组成一对。新建和扩大既有规则分开判定。 -/
abbrev Atom := Nat × Class
structure Policy where
  revision : Nat
  cap : Atom → Prop
  automatic : Atom → Prop
  rules : Nat → Atom → Prop
  existsRule : Nat → Prop
  protectedSet : Nat → Prop
  recipe : Nat → Nat
  defaultBudget : Nat → Nat

def Auto (P : Policy) (x : Atom) :=
  P.automatic x ∨ ∃ i, P.existsRule i ∧ P.rules i x
def ΔAuto (P Q : Policy) (x : Atom) := Auto Q x ∧ ¬Auto P x
def ΔCap (P Q : Policy) (x : Atom) := Q.cap x ∧ ¬P.cap x
def HardProhibited (x : Atom) := x.2 ∈ [Class.K6,.K7,.K8,.K9]

def PresenceRequired (P Q : Policy) (free : Nat → Prop) :=
  (∃ x, ΔCap P Q x) ∨ (∃ i, Q.existsRule i ∧ ¬P.existsRule i ∧ ¬free i) ∨
  (∃ x, Q.automatic x ∧ ¬P.automatic x) ∨ (∃ i, P.defaultBudget i < Q.defaultBudget i) ∨
  (∃ k, P.protectedSet k ∧ ¬Q.protectedSet k) ∨ P.recipe ≠ Q.recipe ∨
  ∃ i x, P.existsRule i ∧ Q.existsRule i ∧ Q.rules i x ∧ ¬P.rules i x

structure Amendment where
  old : Nat
  cmd : Command
  confirmedCap : Atom → Prop
  confirmedAuto : Atom → Prop

structure AmendPolicy (P Q : Policy) (a : Amendment) (host : Atom → Prop) (free : Nat → Prop) : Prop where
  human : a.cmd.authenticated ∧ a.cmd.kind = .amend
  checked : a.old = P.revision
  commit : Q.revision = a.old + 1
  confirmCap : ∀ x, a.confirmedCap x ↔ ΔCap P Q x
  confirmAuto : ∀ x, a.confirmedAuto x ↔ ΔAuto P Q x
  ceiling : ∀ x, Q.cap x → host x
  hard : ∀ x, HardProhibited x → Auto Q x → Auto P x
  presence : PresenceRequired P Q free → a.cmd.method = .presence

theorem t4_amend_delta_auto {P Q a host free} (h : AmendPolicy P Q a host free) :
    a.cmd.authenticated ∧ a.cmd.kind = .amend ∧ a.old = P.revision ∧ Q.revision = P.revision+1 ∧
    a.confirmedCap = ΔCap P Q ∧ a.confirmedAuto = ΔAuto P Q ∧
    (∀ x, Q.cap x → host x) ∧ (∀ x, ΔAuto P Q x → ¬HardProhibited x) ∧
    ((∃ x, ΔCap P Q x) → a.cmd.method = .presence) ∧
    (PresenceRequired P Q free → a.cmd.method = .presence) :=
  ⟨h.human.1,h.human.2,h.checked,h.commit.trans (by rw [h.checked]),
   funext fun x => propext (h.confirmCap x), funext fun x => propext (h.confirmAuto x),
   h.ceiling, fun x hx hp => hx.2 (h.hard x hp hx.1), fun hc => h.presence (.inl hc), h.presence⟩

/-! §4.1.2 W06~W10、W12、W13、W16、W17、W20、W21、W28。 -/
def base : World where
  policy := sample
  attempt := 1
  work := 2
  ancestors := []
  chain := root 3
  repo := 3
  mount := 4
  trust := .InternalDerived
  isolation := ⟨1,true,true,true,true⟩
  protectedPath := fun _ => false
  protectedBranch := fun _ => false
  effectiveCap := fun _ => true
  privateRecoverable := fun _ => true
  active := []
  executedDigest := none
  blobAt := fun _ => 0
  now := 5
  terminal := false
  drift := false
  revokedGrant := fun _ => false
  revokedToken := fun _ => false
  denied := false

def fields : Pattern := ⟨none,[],0,1,2,3,4,[],false⟩
def request (k : RuleClass) (id : Nat := 1) : Manifest := ⟨id,.safe k,[],fields,issue sample⟩
def rule (k : RuleClass) (id : Nat := 1) (o : Origin := .Card) : Rule :=
  ⟨id,3,.One 3,⟨k,[],fields⟩,o⟩
def proofFor (s : World) (r : Rule) (m : Manifest) :=
  sign s.policy (.executeRule s.chain r.id) s.attempt s.repo m.exactFields.target m.id

def session (n : Nat) : Grant := ⟨1,2,1,⟨.K1a,[],fields⟩,n,50,4,true,issue sample⟩
def tainted := { base with trust := Trust.UntrustedExternal }
def channel := { exampleCommand .amend with method := Auth.channel }

theorem sample_fresh (k : RuleClass) (id : Nat) : Fresh base (request k id) := by
  simp [Fresh, Valid, base, request, issue, sample, DepKeys, caps, CapChain, root]

theorem sample_grant_live (t : Trust) (n i : Nat) :
    GrantLive { base with trust := t } (request .K1a i) (session n) := by
  refine ⟨⟨rfl,.inl rfl⟩,⟨rfl,rfl⟩,sample_fresh _ _,by change 5 < 50; decide,⟨rfl,rfl,rfl⟩,rfl,?_,
    by simp [ProtectedHit,base],.inr ⟨rfl,?_,by change EnforcedIsolation base.isolation; decide⟩⟩
  · simp [Valid, session, base, issue, sample, DepKeys, caps, CapChain, root]
  · simp [classes,request,Low]

theorem sample_card_creation : CreateGuard base (request .K1a) (rule .K1a) channel := by
  refine ⟨⟨rfl,rfl,rfl,rfl⟩,rfl,rfl,by simp [ProtectedHit,base],by decide,by decide,
    by simp [SafeShell,Shell,Predicate.classes,rule],?_,.inl ?_⟩
  · intro _
    refine ⟨rfl,rfl,decide_iff.mpr ⟨⟨⟨trivial,sample_fresh _ _,?_,?_,?_⟩,?_⟩,?_⟩⟩
    · simp [ProtectedHit,base]
    · simp
    · exact fun _ => ⟨by decide, by simp [SafeShell,Shell,classes,request],by decide,by decide⟩
    · simp [request]
    · simp [base]
  · simp [PresenceFree,base,rule,Predicate.classes,Low,Shell]
    exact ⟨rfl,rfl⟩

theorem sample_allowed (k : RuleClass) (o : Origin) (work : Nat)
    (ns : ¬Shell (rule k 1 o).predicate.classes) :
    let s := insert {base with work := work} (rule k 1 o)
    AllowedByRule s (request k) (rule k 1 o) (proofFor s (rule k 1 o) (request k)) := by
  refine ⟨List.mem_cons_self,by simp [insert,change],⟨rfl,.inr rfl,rfl,rfl⟩,
    by simp [ProtectedHit,insert,base],by change Trusted base; decide,?_,fun hs => (ns hs).elim,
    by simp [rule,fields],⟨rfl,rfl,rfl,rfl,rfl,?_⟩⟩
  · exact ⟨rule_create_preserves_unrelated (sample_fresh k 1).1 1 1 rfl,rfl,rfl⟩
  · simp [Valid,proofFor,sign,issue,insert,change,base,sample,DepKeys,caps,CapChain,root]

theorem witness_w07_session :
    Decide base (request .K1a) .Session .channel ∧
    GrantDeducted base (request .K1a) (session 2) (session 1) ∧
    GrantDeducted base (request .K1a 2) (session 1) (session 0) ∧
    tx2 base (request .K1a 2) (.grant (session 1) (session 0)) = .Dispatching := by
  refine ⟨decide_iff.mpr ⟨⟨⟨trivial,sample_fresh _ _,by simp [ProtectedHit,base],fun _ => .inl (by decide),
    by simp⟩,by simp [request]⟩,by simp⟩,.commit (sample_grant_live _ _ _) (by decide),
    .commit (sample_grant_live _ _ _) (by decide), (t4_8_dispatch ..).1.mpr (sample_grant_live _ _ _)⟩

theorem witness_w17_last_use :
    GrantDeducted base (request .K1a 2) (session 1) (session 0) ∧
    ¬∃ g, GrantDeducted base (request .K1a 3) (session 0) g := by
  refine ⟨witness_w07_session.2.2.1, ?_⟩
  rintro ⟨g,h⟩
  exact Nat.lt_irrefl 0 (t4_8_grant_deducted h).2.1

theorem witness_w10_taint_ack :
    GrantDeducted tainted (request .K1a) (session 1) (session 0) ∧
    tx2 tainted (request .K1a) (.grant (session 1) (session 0)) = .Dispatching ∧
    tainted.trust = .UntrustedExternal :=
  ⟨.commit (sample_grant_live _ _ _) (by decide),
   (t4_8_dispatch ..).1.mpr (sample_grant_live _ _ _),rfl⟩

def approved := insert base (rule .K1a)
def receipt := Receipt.rule (rule .K1a) (proofFor approved (rule .K1a) (request .K1a))

theorem witness_w08_always :
    RuleCreated base (request .K1a) (rule .K1a) channel (.Human 2) approved ∧
    Tx1 { approved with work := 99 } (request .K1a) receipt ∧
    source receipt = .Rule 1 (proofFor approved (rule .K1a) (request .K1a)) :=
  ⟨.commit sample_card_creation,sample_allowed .K1a .Card 99 (by decide),rfl⟩

theorem witness_w09_revocation :
    let s := removeRule approved 1
    s.active = [] ∧ CardRaised s (request .K1a) := by
  refine ⟨rfl,?_,rfl,rfl⟩
  simp [Valid,removeRule,revoke,approved,insert,change,base,request,sample,issue,DepKeys,caps,CapChain,root]

theorem witness_w12_presence_page (k : RuleClass) (hk : k = .K4 ∨ k = .K5) :
    let r := rule k 1 .Page
    let s := insert base r
    RuleCreated base (request k) r (exampleCommand .amend) (.Human 2) s ∧
    AllowedByRule s (request k) r (proofFor s r (request k)) := by
  rcases hk with rfl | rfl <;>
    exact ⟨.commit ⟨⟨rfl,rfl,rfl,rfl⟩,rfl,rfl,by simp [ProtectedHit,base],by decide,by decide,
      by simp [SafeShell,Shell,Predicate.classes,rule],by simp [rule],.inr rfl⟩,
      sample_allowed _ _ 2 (by decide)⟩

theorem witness_w13_no_presence :
    CreateGuard base (request .K1a) (rule .K1a) channel ∧
    ¬CreateGuard base (request .K4) (rule .K4 1 .Page) channel := by
  refine ⟨sample_card_creation,fun h => ?_⟩
  rcases h.presence with hp | hp
  · cases hp.1
  · cases hp

theorem witness_w20_cancelled :
    Tx1 approved (request .K1a) receipt ∧
    tx2 (removeRule approved 1) (request .K1a) receipt = .CancelledBeforeDispatch :=
  ⟨sample_allowed .K1a .Card 2 (by decide),revoke_cancels_intent _ _ (rule .K1a) (proofFor approved (rule .K1a) (request .K1a))⟩

def reconcile (ph : Phase) (confirmed : Bool) : Phase :=
  if ph = .Dispatching ∧ confirmed then .Committed else ph

theorem witness_w21_reconcile :
    tx2 approved (request .K1a) receipt = .Dispatching ∧
    (removeRule approved 1).active = [] ∧ reconcile .Dispatching true = .Committed :=
  ⟨(t4_8_dispatch ..).1.mpr (sample_allowed .K1a .Card 2 (by decide)),rfl,rfl⟩

theorem witness_w28_selective_revoke :
    let s := insert approved (rule .K1a 2)
    let p := proofFor s (rule .K1a 2) (request .K1a)
    tx2 (removeRule s 1) (request .K1a) receipt = .CancelledBeforeDispatch ∧
    tx2 (removeRule s 1) (request .K1a) (.rule (rule .K1a 2) p) = .Dispatching := by
  refine ⟨revoke_cancels_intent _ _ (rule .K1a) (proofFor approved (rule .K1a) (request .K1a)), (t4_8_dispatch ..).1.mpr ?_⟩
  refine ⟨List.mem_cons_self,by decide,⟨rfl,.inr rfl,rfl,rfl⟩,
    by simp [ProtectedHit,removeRule,insert,approved,base],by decide,⟨?_,rfl,rfl⟩,
    by simp [Shell,Predicate.classes,rule],by simp [rule,fields],⟨rfl,rfl,rfl,rfl,rfl,?_⟩⟩ <;>
    simp [Valid,proofFor,sign,issue,removeRule,revoke,insert,approved,change,base,sample,
      DepKeys,caps,CapChain,root,request,rule]

/-! B30/B32。指认历史动作仅创建规则。新请求的复合事务额外写入本次意图。 -/
structure HistoryState where
  world : World
  executed : Nat → Nat
  approvedByHuman : Nat → Bool
  author : Nat → Nat
  intents : List Nat

inductive ConfirmHistorical (s : HistoryState) (m : Manifest) (r : Rule) (c : Command) :
    HistoryState → Prop where
  | commit (t : World) : s.approvedByHuman m.id → s.author m.id = s.world.attempt →
      generalize m = some r.predicate → RuleCreated s.world m r c (.Human c.user) t →
      ConfirmHistorical s m r c { s with world := t }

theorem historical_no_replay {s m r c t} (h : ConfirmHistorical s m r c t) :
    t.executed = s.executed ∧ t.intents = s.intents := by cases h; exact ⟨rfl,rfl⟩

theorem witness_w16_history_confirmation :
    let s : HistoryState := ⟨base,fun _ => 1,fun _ => true,fun _ => 1,[]⟩
    ∃ t, ConfirmHistorical s (request .K1a) (rule .K1a) channel t ∧
      t.executed 1 = 1 ∧ t.intents = [] ∧ rule .K1a ∈ t.world.active :=
  ⟨_,.commit approved rfl rfl rfl (.commit sample_card_creation),rfl,rfl,List.mem_cons_self⟩

inductive IssueSession (s : World) (m : Manifest) (c : Command) (g : Grant) : Prop where
  | commit : c.authenticated → c.kind = .approve → c.repo = s.repo → c.mount = s.mount →
      Decide s m .Session c.method → GrantLive s m g → 1 ≤ g.uses → g.uses ≤ 50 →
      g.expires ≤ s.now + 86400000 → (g.taintAck → g.uses ≤ 10 ∧ g.expires ≤ s.now + 3600000) →
      IssueSession s m c g

theorem session_issued_w07 :
    IssueSession base (request .K1a) (exampleCommand .approve) (session 2) :=
  .commit rfl rfl rfl rfl (decide_iff.mpr ⟨(decide_iff.mp witness_w07_session.1).1,by simp⟩) (sample_grant_live _ _ _)
    (by decide) (by decide) (by decide) (by decide)

theorem session_issued_w10 :
    IssueSession tainted (request .K1a) (exampleCommand .approve) (session 1) := by
  refine .commit rfl rfl rfl rfl ?_ (sample_grant_live _ _ _) (by decide) (by decide)
    (by decide) (by decide)
  exact decide_iff.mpr ⟨⟨⟨trivial,sample_fresh _ _,by simp [ProtectedHit,tainted,base],
    fun _ => .inr ⟨by decide,by decide⟩, by simp⟩,by simp [request]⟩,by simp⟩


theorem decide_requires_fresh_deps {s m t auth} (h : Decide s m t auth) :
    Valid (.manifest s.chain) m.deps s.policy :=
  (t4_8_decide h).1.1.2.1.1

theorem stale_card_rejected_after_tightening {s m t auth} (h : Decide s m t auth)
    (P : Envelope) (hchange : s.policy.read .protectedSet ≠ P.read .protectedSet) :
    ¬Decide { s with policy := P } m t auth := by
  intro h'
  exact tighten_invalidates_dependents (decide_requires_fresh_deps h)
    (by simp [DepKeys,caps]) hchange (decide_requires_fresh_deps h')

theorem k9_no_tier {s m t} (hk : Class.K9 ∈ classes m) : ¬OfferedTiers s m t := by
  intro h
  exact ((t4_8_intersection s m t).mp h .K9 hk).1

theorem k9_no_grant {s m g g'} (h : GrantDeducted s m g g') : Class.K9 ∉ classes m := by
  cases h with
  | commit live _ => rw [live.matched.1]; exact k9_unexpressible _

theorem t4_8_rule_count_serialized {s m r c actor t m' r' c' actor' u}
    (h : RuleCreated s m r c actor t) (h' : RuleCreated t m' r' c' actor' u) :
    s.active.length + 2 ≤ 50 ∧ allCount u.active ≤ 10 := by
  have ⟨_,_,_,_,_,ht,hg,_⟩ := t4_8_rule_created h'
  cases h; cases h'
  exact ⟨ht,hg⟩

end ADE.AuthorizationTiers
