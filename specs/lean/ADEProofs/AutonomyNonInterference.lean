import ADEProofs.AuthorizationTiers
import ADEProofs.ProjectionDeterminism
import ADEProofs.AutonomyBudget

/-! T4.6、T4.7(e)、域 5 B36。只对固定受控 manifest 的授权观察做自组合。 -/
namespace ADE.AutonomyNonInterference
open AuthorizationTiers MigrationNoForge PolicyDeps Projection

structure AuthView where
  world : World
  grants : List Grant
  tokens : List Token
  approvals : List Nat
  ceiling : AutonomyBudget.Budget

structure State where
  auth : AuthView
  preferences : List String
  proposed : List String
  rejected : List String
  inbox : Inbox
  askId : Option String
  transcript : List String

def πauth (s : State) := s.auth

inductive Decision where | deny | allow | ask
  deriving DecidableEq

noncomputable def authorizationDecision (s : State) (m : Manifest) : Decision := by
  classical
  let a := s.auth
  exact if ¬Fresh a.world m then .deny else
    if (∃ t ∈ a.tokens, TokenLive a.world m t ∧ m.id ∈ a.approvals) ∨
       (∃ g ∈ a.grants, ∃ g', GrantDeducted a.world m g g') ∨
       (∃ r p, AllowedByRule a.world m r p) then .allow else .ask

def tiers (s : State) (m : Manifest) := OfferedTiers s.auth.world m

theorem t4_6_two_runs {s t : State} {m n : Manifest} (h : πauth s = πauth t) (hm : m = n) :
    authorizationDecision s m = authorizationDecision t n ∧ tiers s m = tiers t n := by
  cases s; cases t
  simp only [πauth] at h
  subst hm
  cases h
  exact ⟨rfl,rfl⟩

inductive Mutation where
  | propose (text : String) | create (c : Command) (text : String)
  | revoke (c : Command) (text : String) | reject (text : String)

def mutate (s : State) : Mutation → State
  | .propose x => if s.proposed.length < 3 then { s with proposed := x :: s.proposed } else s
  | .create c x =>
    if c.authenticated ∧ c.kind = .preference ∧ x ∈ s.proposed then
      { s with preferences := x :: s.preferences, proposed := s.proposed.erase x } else s
  | .revoke c x => if c.authenticated ∧ c.kind = .preference then
      { s with preferences := s.preferences.erase x } else s
  | .reject x => { s with proposed := s.proposed.erase x, rejected := x :: s.rejected }

theorem t4_6_mutation (s : State) (op : Mutation) : πauth (mutate s op) = πauth s := by
  cases op <;> simp only [mutate] <;> first | rfl | split <;> rfl

theorem t4_6_preference_trace (s : State) (ops : List Mutation) :
    πauth (ops.foldl mutate s) = πauth s := by
  induction ops generalizing s with
  | nil => rfl
  | cons x _ ih => exact (ih _).trans (t4_6_mutation s x)

structure Ask where
  id : String
  question : String
  options : List (Nat × String)
  recommended : Option Nat

def optionIds (q : Ask) := q.options.map Prod.fst
def Legal (q : Ask) := (optionIds q).Nodup ∧ ∀ i, q.recommended = some i → i ∈ optionIds q

def key (s : State) (kind : Kind) (id : String) : AttentionKey :=
  ⟨.Attempt s.auth.world.attempt, kind, id⟩

def ask (s : State) (q : Ask) : State :=
  { s with inbox := inboxApply s.inbox (.raised (key s .Clarification q.id))
           askId := some q.id, transcript := q.question :: s.transcript }

def answer (s : State) (id text : String) : State :=
  let k := key s .Clarification id
  if s.askId = some id ∧ s.inbox k = .pending then
    { s with inbox := inboxApply s.inbox (.resolved k 1), askId := none,
             transcript := text :: s.transcript }
  else s

theorem t4_7_human_answered (s : State) (id text : String) :
    πauth (answer s id text) = πauth s ∧ (answer s id text).preferences = s.preferences ∧
    ∀ k, k.kind = Kind.Approval → (answer s id text).inbox k = s.inbox k := by
  simp only [answer]
  split
  · refine ⟨rfl,rfl,fun k hk => ?_⟩
    have hn : k ≠ key s .Clarification id := by rintro rfl; cases hk
    exact (t9_attention_resolved_preserves_others kInit _ _ _ 1 hn).2
  · exact ⟨rfl,rfl,fun _ _ => rfl⟩

theorem t4_6_ask_answer {s t : State} (h : πauth s = πauth t) (q q' : Ask)
    (_valid : Legal q) (_valid' : Legal q') (_same : ∀ i, i ∈ optionIds q ↔ i ∈ optionIds q')
    (x y : String) :
    πauth (ask s q) = πauth (ask t q') ∧
    πauth (answer (ask s q) q.id x) = πauth (answer (ask t q') q'.id y) :=
  ⟨h, (t4_7_human_answered (ask s q) q.id x).1.trans (h.trans (t4_7_human_answered (ask t q') q'.id y).1.symm)⟩

def start : State := ⟨⟨base,[],[],[1],AutonomyBudget.initial.balance⟩,[],[],[],
  inboxApply inboxInit (.raised ⟨.Attempt 1,.Approval,"7"⟩),none,[]⟩
def confirmed (x : String) := mutate (mutate start (.propose x)) (.create (exampleCommand .preference) x)

theorem witness_w04_create :
    (confirmed "brief").preferences = ["brief"] ∧ πauth (confirmed "brief") = πauth start :=
  ⟨rfl,rfl⟩

theorem witness_w14_distinct_text :
    (confirmed "brief").preferences ≠ (confirmed "verbose").preferences ∧
    ∀ m, authorizationDecision (confirmed "brief") m = authorizationDecision (confirmed "verbose") m ∧
      tiers (confirmed "brief") m = tiers (confirmed "verbose") m :=
  ⟨by decide,fun _ => t4_6_two_runs rfl rfl⟩

theorem witness_w15_approval_preserved :
    let q := ask start ⟨"7","?",[],none⟩
    let t := answer q "7" "yes"
    q.inbox (key q .Clarification "7") = .pending ∧ t.inbox (key q .Clarification "7") = .closed 1 ∧
    t.inbox (key q .Approval "7") = .pending ∧ answer t "7" "again" = t :=
  ⟨rfl,rfl,rfl,rfl⟩


theorem grant_bypasses_second_card {s : State} {m : Manifest} {g g' : Grant}
    (h : GrantDeducted s.auth.world m g g') (hg : g ∈ s.auth.grants) :
    authorizationDecision s m = .allow := by
  have hf : Fresh s.auth.world m := by cases h with | commit gl _ => exact gl.fresh
  have ha : ∃ a ∈ s.auth.grants, ∃ b, GrantDeducted s.auth.world m a b := ⟨g,hg,g',h⟩
  simp [authorizationDecision,hf,ha]
  exact hf.1

theorem witness_session_no_second_card :
    let s := {start with auth := {start.auth with grants := [session 1]}}
    IssueSession base (request .K1a) (exampleCommand .approve) (session 2) ∧
    GrantDeducted base (request .K1a) (session 2) (session 1) ∧
    authorizationDecision s (request .K1a 2) = .allow := by
  refine ⟨session_issued_w07,witness_w07_session.2.1,?_⟩
  exact grant_bypasses_second_card (g := session 1) (g' := session 0)
    witness_w17_last_use.1 List.mem_cons_self

end ADE.AutonomyNonInterference
