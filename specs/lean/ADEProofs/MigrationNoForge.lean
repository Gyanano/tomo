import ADEProofs.PolicyDeps

/-! §4.1.2 T4.7、域 8 B34/B43。按命令 ID 索引受理记录和唯一事务，
同一事务可产生多个事件。v3 审计事实不进入认证通道。 -/
namespace ADE.MigrationNoForge
open PolicyDeps

inductive Auth where
  | channel | presence
  deriving DecidableEq

inductive Action where
  | approve | amend | answer | resume (attempt interruption : Nat)
  | replenish (root : Nat) | preference | message (bot : Nat)
  deriving DecidableEq

structure Command where
  id : Nat
  user : Nat
  repo : Nat
  mount : Nat
  method : Auth
  kind : Action
  payload : Nat
  authenticated : Bool
  deriving DecidableEq

structure Ledger where
  accepted : Nat → Option Command
  transaction : Nat → Option Nat

def Accepted (l : Ledger) (c : Command) :=
  l.accepted c.id = some c ∧ c.authenticated = true

def AuthorizedTransaction (l : Ledger) (c : Command) (tx : Nat) :=
  Accepted l c ∧ l.transaction c.id = some tx

inductive PolicyDecisionKind where
  | continueTurn | completeNonCode | resume (id : Nat)
  | executeRule (r : Nat) | enqueueAutoMerge | dispatchApprovedPlan (plan : Nat)
  deriving DecidableEq

inductive Principal where
  | Human (user : Nat) | Policy (kind : PolicyDecisionKind) | Kernel | Attempt (id : Nat)
  deriving DecidableEq

structure Event where
  principal : Principal
  commandId : Nat
  repo : Nat
  originMount : Nat
  auth : Auth
  kind : Action
  payload : Nat
  tx : Nat

def emit (c : Command) (tx : Nat) : Event :=
  ⟨.Human c.user, c.id, c.repo, c.mount, c.method, c.kind, c.payload, tx⟩

inductive CommittedV4 (l : Ledger) : Event → Prop where
  | human (c : Command) (tx : Nat) : AuthorizedTransaction l c tx → CommittedV4 l (emit c tx)
  | background (e : Event) : (∀ u, e.principal ≠ .Human u) → CommittedV4 l e

def Binds (l : Ledger) (c : Command) (e : Event) (u : Nat) :=
  AuthorizedTransaction l c e.tx ∧ c.id = e.commandId ∧ c.user = u ∧
  c.repo = e.repo ∧ c.mount = e.originMount ∧ c.method = e.auth ∧
  c.payload = e.payload ∧ c.kind = e.kind

theorem t4_7_human_unique {l e u} (h : CommittedV4 l e) (hu : e.principal = .Human u) :
    ∃ c, Binds l c e u ∧ ∀ d, Binds l d e u → d = c := by
  cases h with
  | background _ hn => exact (hn u hu).elim
  | human c t ht =>
    have he : c.user = u := Principal.Human.inj hu
    refine ⟨c, ⟨ht,rfl,he,rfl,rfl,rfl,rfl,rfl⟩, ?_⟩
    intro d hd
    have eq : d.id = c.id := hd.2.1
    have a := hd.1.1.1
    rw [eq, ht.1.1] at a
    exact (Option.some.inj a).symm

theorem t4_7_one_transaction {l c i j} (hi : AuthorizedTransaction l c i)
    (hj : AuthorizedTransaction l c j) : i = j :=
  Option.some.inj (hi.2.symm.trans hj.2)

-- 历史身份只能显示。不同版本的授权 ID 不共享命名空间。
inductive History where
  | humanV3 (user : Nat) | grantV3 (id : Nat) | v4 (e : Event) | grantV4 (id : Nat)

def authenticated (l : Ledger) (h : History) (c : Command) : Prop :=
  match h with
  | .v4 e => CommittedV4 l e ∧ e.principal = .Human c.user ∧ Binds l c e c.user
  | _ => False

def CanMintAuthority (l : Ledger) (h : History) :=
  ∃ c, authenticated l h c ∧ c.kind = .approve
def CanServeAsPresenceEvidence (l : Ledger) (h : History) :=
  ∃ c, authenticated l h c ∧ c.method = .presence
def CanAuthorizeNewRule (l : Ledger) (h : History) :=
  ∃ c, authenticated l h c ∧ c.kind = .amend

theorem t4_7_historical_human_no_forge (l : Ledger) (u : Nat) :
    ¬CanMintAuthority l (.humanV3 u) ∧ ¬CanServeAsPresenceEvidence l (.humanV3 u) ∧
    ¬CanAuthorizeNewRule l (.humanV3 u) := by
  simp [CanMintAuthority, CanServeAsPresenceEvidence, CanAuthorizeNewRule, authenticated]

structure Replay where
  auditLength : Nat
  active : List Nat
  invalidated : List Nat
  deriving DecidableEq

def replay (s : Replay) (e : History) : Replay :=
  let next := { s with auditLength := s.auditLength + 1 }
  match e with
  | .grantV3 i => { next with invalidated := i :: s.invalidated }
  | .grantV4 i => { next with active := i :: s.active }
  | _ => next

theorem v3_scoped_grants_invalidated (log : List History) (s : Replay) :
    (log.foldl replay s).active =
      (log.filterMap fun e => match e with | .grantV4 i => some i | _ => none).reverse ++ s.active ∧
    (log.foldl replay s).invalidated =
      (log.filterMap fun e => match e with | .grantV3 i => some i | _ => none).reverse ++ s.invalidated := by
  induction log generalizing s with
  | nil => simp
  | cons e es ih =>
    rw [List.foldl_cons]
    specialize ih (replay s e)
    cases e <;> simp_all [replay]

theorem witness_w22_mixed_history :
    [History.humanV3 1, .grantV3 2, .grantV4 3, .grantV3 4].foldl replay ⟨0,[],[]⟩ =
      ⟨4,[3],[4,2]⟩ := rfl

def exampleCommand (a : Action) : Command := ⟨1,2,3,4,.presence,a,5,true⟩
def exampleLedger (a : Action) : Ledger :=
  ⟨fun i => if i = 1 then some (exampleCommand a) else none,
   fun i => if i = 1 then some 7 else none⟩

theorem witness_human_v4 (a : Action) :
    CommittedV4 (exampleLedger a) (emit (exampleCommand a) 7) :=
  .human _ _ ⟨⟨rfl,rfl⟩,rfl⟩

end ADE.MigrationNoForge
