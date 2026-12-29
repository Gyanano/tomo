#!/usr/bin/env node
// ADE Phase 0 Trace Refinement Validator (G9)
// Implements set-based prefix checking R0 -> Ri+1 over canonical JSONL traces.
//
// v2.1: accepts schema_version 2 (or absent) and 3 traces through one shared step function.
//   - v3 adds 9 non-hidable actions: SpawnWorker, ChildReturned, ResumeFromChildren, AdoptNonCode,
//     RecordDeferredLaunch, ClaimDeferredLaunch, DispatchDeferredAttempt, AttentionRaised,
//     AttentionResolved, plus the `Returned` attempt state.
//   - v4 (ADE v2.2) maps every event of §5.2 to one model action; see V4_PRINCIPALS. An unmapped event,
//     or a hidden action that carries a security field, is rejected. Legal endpoints also include
//     non-code completion and a visible interruption.
//   - schema_version > 4 is rejected (fail-closed, A02).
//   - A05: every invalid sample must be rejected for its EXPECTED theorem, event index and guard,
//     as listed in `<invalid-dir>/expected.json`. A rejection for any other reason is a failure.
import fs from "node:fs";
import path from "node:path";

const FORBIDDEN_SCOPED = new Set([
  "ProtectedBranchPush",
  "PolicyRelax",
  "ProtectedPathWrite",
  "CredentialOrSandboxWeaken",
  "DestructiveDelete",
  "UnknownExternalWrite",
]);

const V3_ONLY_ACTIONS = new Set([
  "SpawnWorker",
  "ChildReturned",
  "ResumeFromChildren",
  "AdoptNonCode",
  "RecordDeferredLaunch",
  "ClaimDeferredLaunch",
  "DispatchDeferredAttempt",
  "AttentionRaised",
  "AttentionResolved",
]);

const TERMINAL_STATES = new Set(["Integrated", "Returned", "Failed", "Cancelled"]);
const MAX_SCHEMA_VERSION = 4;

// ==================== v4 (ADE v2.2, §4.4 / B50) ====================
// π: every v4 event -> the principal kinds that may write it (§5.2 event table).
// All of them are non-hidable. An event missing from every table is rejected, never skipped.
const V4_PRINCIPALS = {
  AuthorizationCardRaised: ["Kernel"],
  AuthorizationDecided: ["Human"],
  AuthorizationDenied: ["Kernel"],
  AuthorizationRejectedByHuman: ["Human"],
  PolicyAmended: ["Human"],
  StandingRuleCreated: ["Human"],
  StandingRuleRevoked: ["Human"],
  StandingRuleProposed: ["Attempt"],
  StandingRuleProposalRejected: ["Kernel", "Human"],
  HumanAnswered: ["Human"],
  AutonomyGrantProposed: ["Attempt"],
  AutonomyGrantProposalRejected: ["Kernel", "Human"],
  AutonomyGrantCreated: ["Human"],
  AutonomyGrantRevoked: ["Human"],
  TurnOutcomeDeclared: ["Attempt"],
  PolicyDecisionApplied: ["Policy"],
  BudgetReserved: ["Kernel"],
  BudgetSettled: ["Kernel"],
  BudgetToppedUp: ["Human"],
  MergeIntentRecorded: ["Kernel"],
  MergeReceiptRecorded: ["Kernel"],
  ReviewProofRecorded: ["Kernel"],
  AttemptInterrupted: ["Kernel"],
  AttemptResumed: ["Human", "Policy"],
  InterruptedAbandoned: ["Human", "Policy"],
  ResumeRejected: ["Kernel"],
  DispatchPlanAccepted: ["Human", "Policy"],
  // Effect ledger transitions of T4.8(f) and Tx3 that v2/v3 traces had no action for.
  EffectCancelledBeforeDispatch: ["Kernel"],
  EffectCommitted: ["Kernel"],
};
// τ actions may be hidden only while they carry none of these fields.
const SECURITY_FIELDS = [
  "authorization_source", "tier", "rule_id", "grant_id", "token_id", "effect_id", "fencing_token",
  "budget_reserved", "budget_settled", "interruption_id", "resume_authority", "merge_operation_id",
  "turn_outcome", "command_id", "completion_kind",
];
const RULE_CLASSES = new Set(["K1a", "K1b", "K1c", "K2", "K3", "K4", "K5"]);
const PRESENCE_CLASSES = new Set(["K1c", "K4", "K5"]);
const MAX_RESUMES = 3;
const MAX_ACTIVE_RULES = 50;
const MAX_ALL_BOTS_RULES = 10;
const TRUST_RANK = { UntrustedExternal: 0, InternalDerived: 1, Human: 2, Kernel: 3 };

const reject = (theorem, guard) => ({ ok: false, guard, theorem });
const isInterrupted = (a) => a.state === "WaitingHuman" && a.interruption !== null;
const isTrusted = (a) => TRUST_RANK[a.trust] >= TRUST_RANK.InternalDerived;
const nonEmpty = (v) => typeof v === "string" && v.trim().length > 0;

function activeRules(s) {
  return Object.values(s.rules).filter((r) => !r.revoked);
}

// Owns(o, t, s) (domain 8): parent route, or dispatch-plan route.
function owns(s, ev, target) {
  const o = s.attempts[ev.owner_attempt_id];
  if (o && String(target.parent) === String(ev.owner_attempt_id)) {
    return o.state === "Executing" && o.delegation_gen === target.delegation_gen;
  }
  const w = target.work_id === null ? null : s.works[target.work_id];
  const plan = w?.plan_id ? s.plans[w.plan_id] : null;
  if (!plan || w.winner !== null || plan.owner_bot_id !== ev.owner_bot_id) return false;
  const rootTurn = !!o && o.parent === null && o.state === "Executing" && o.work_id === plan.owner_work_item_id;
  return rootTurn || nonEmpty(ev.trigger_human_command_id);
}

// T4.7(a)(b)(d): the principal is allowed to write this event and a Human event is bound to one command.
function checkPrincipal(s, ev) {
  const allowed = V4_PRINCIPALS[ev.action_name];
  if (!allowed.includes(ev.principal_kind)) {
    return reject("T4.7", `principal_kind permitted for ${ev.action_name}`);
  }
  if (ev.principal_kind !== "Human") return null;
  if (!nonEmpty(ev.command_id) || !nonEmpty(ev.auth_method) || ev.origin_mount_generation === undefined) {
    return reject("T4.7", "Human event is bound to an authenticated arbiter command");
  }
  const tx = eventTxId(ev);
  if (tx === null) return reject("T4.7", "Human event carries its authorization transaction id");
  const prev = s.commands[ev.command_id];
  if (prev !== undefined && prev !== tx) {
    return reject("T4.7", "one command authorizes at most one transaction");
  }
  s.commands[ev.command_id] = tx;
  return null;
}

// Guard shared by AttemptResumed and InterruptedAbandoned: identity of the interruption and the authority.
function checkInterruptAuthority(s, ev, a) {
  if (!isInterrupted(a) || a.interruption.id !== ev.interruption_id) {
    return reject("T5.2", "state(t) == WaitingHuman(Interrupted(i))");
  }
  if (ev.attempt_epoch !== a.epoch) return reject("T5.2", "CurrentEpoch(t, i)");
  if ((ev.resume_authority === "Human") !== (ev.principal_kind === "Human")) {
    return reject("T4.7", "non-human resume never carries a Human principal");
  }
  if (ev.resume_authority === "Human") return null;
  if (ev.resume_authority === "Owner") {
    return owns(s, ev, a) ? null : reject("T5.2", "Owns(o, t, s) (NotOwnerOfTarget)");
  }
  if (ev.resume_authority === "SelfTriage") {
    if (s.autonomy.auto_continue !== true) return reject("T5.2", "SelfTriage requires autonomy.auto_continue");
    return isTrusted(a) ? null : reject("T5.2", "SelfTriage requires ExecutionTrust >= InternalDerived");
  }
  return reject("T5.2", "resume_authority is Human, Owner or SelfTriage");
}

function stepV4(s, ev) {
  const principalErr = checkPrincipal(s, ev);
  if (principalErr) return principalErr;
  const done = { ok: true, next: s };
  const a = ev.attempt_id === undefined ? null : s.attempts[ev.attempt_id];
  const needsAttempt = !new Set([
    "PolicyAmended", "StandingRuleCreated", "StandingRuleRevoked", "StandingRuleProposalRejected",
    "AutonomyGrantProposalRejected", "AutonomyGrantCreated", "AutonomyGrantRevoked",
    "BudgetToppedUp", "DispatchPlanAccepted", "EffectCancelledBeforeDispatch", "EffectCommitted",
  ]).has(ev.action_name);
  if (needsAttempt && !a) return reject("V01", "attempt exists for v4 event");

  switch (ev.action_name) {
    case "AuthorizationCardRaised": {
      if (a.state !== "Executing") return reject("T4", "attempt.state == Executing");
      if (!nonEmpty(ev.request_id) || s.requests[ev.request_id]) return reject("T4", "request_id is fresh");
      if (!Array.isArray(ev.offered_tiers)) return reject("T4.8", "offered_tiers present");
      if (ev.protected_hit === true && ev.offered_tiers.some((t) => t !== "Once")) {
        return reject("T4.8", "ProtectedHit(m) => OfferedTiers is a subset of {Once}");
      }
      if (!isTrusted(a) && ev.offered_tiers.includes("Always")) {
        return reject("T4.8", "UntrustedExternal => Always is not offered");
      }
      s.requests[ev.request_id] = {
        attempt_id: ev.attempt_id, manifest_digest: ev.manifest_digest, scope_digest: ev.scope_digest,
        action_class: ev.action_class, offered: ev.offered_tiers, phase: "Open", tier: null, tx: null,
      };
      s.open_attn[`${ev.attempt_id}|approval:${ev.request_id}`] = true;
      a.state = "WaitingHuman";
      return done;
    }
    case "AuthorizationDecided":
    case "AuthorizationRejectedByHuman": {
      const r = s.requests[ev.request_id];
      if (!r || r.phase !== "Open" || String(r.attempt_id) !== String(ev.attempt_id)) {
        return reject("T4", "authorization request is open");
      }
      if (ev.action_name === "AuthorizationDecided") {
        if (ev.manifest_digest !== r.manifest_digest || ev.scope_digest !== r.scope_digest) {
          return reject("T4", "decision binds the displayed manifest and scope");
        }
        if (!r.offered.includes(ev.tier)) return reject("T4.8", "Decide(m, tier) => tier is in OfferedTiers");
        r.phase = "Decided";
        r.tier = ev.tier;
        r.tx = eventTxId(ev);
      } else {
        r.phase = "Rejected";
      }
      delete s.open_attn[`${ev.attempt_id}|approval:${ev.request_id}`];
      a.state = "Executing";
      return done;
    }
    case "PolicyAmended": {
      if (ev.old_revision !== s.policy_revision && s.policy_revision !== null) {
        return reject("T4", "old_revision == current policy revision");
      }
      if (ev.new_revision !== ev.old_revision + 1) return reject("T4", "new_revision == old_revision + 1");
      s.policy_revision = ev.new_revision;
      if (ev.autonomy) s.autonomy = { ...s.autonomy, ...ev.autonomy };
      return done;
    }
    case "StandingRuleCreated": {
      const classes = Array.isArray(ev.rule_classes) ? ev.rule_classes : [];
      if (!nonEmpty(ev.rule_id) || s.rules[ev.rule_id]) return reject("T4.8", "rule_id is fresh");
      if (classes.length === 0 || !classes.every((c) => RULE_CLASSES.has(c))) {
        return reject("T4.8", "class(r) is in {K1a..K5}");
      }
      const allBots = ev.bots === "AllBots";
      const presenceNeeded = ev.origin !== "Card" || allBots || classes.some((c) => PRESENCE_CLASSES.has(c));
      if (presenceNeeded && ev.auth_method !== "Presence") {
        return reject("T4.8", "not PresenceFree(r, s) => auth(r) >= Presence");
      }
      if (ev.origin === "Card") {
        const r = s.requests[ev.request_id];
        if (!r || r.tier !== "Always" || r.tx !== eventTxId(ev)) {
          return reject("T4.8", "card rule is written in the transaction of its Always decision");
        }
        if (ev.scope_digest !== r.scope_digest) {
          return reject("T4.8", "predicate(r) stays within DisplayedScope");
        }
      }
      const active = activeRules(s);
      if (active.length >= MAX_ACTIVE_RULES || (allBots && active.filter((r) => r.all_bots).length >= MAX_ALL_BOTS_RULES)) {
        return reject("T4.8", "active rule count stays within its bounds");
      }
      s.rules[ev.rule_id] = { classes, all_bots: allBots, revoked: false };
      return done;
    }
    case "StandingRuleRevoked": {
      const r = s.rules[ev.rule_id];
      if (!r || r.revoked) return reject("T4.8", "revoked rule was active");
      r.revoked = true;
      return done;
    }
    case "PolicyDecisionApplied": {
      if (!nonEmpty(ev.policy_deps_digest)) return reject("T4.7", "ValidPolicyProof carries policy_deps_digest");
      return applyPolicyDecision(s, ev, a);
    }
    case "HumanAnswered": {
      const key = `${ev.attempt_id}|${ev.attention_key}`;
      if (!nonEmpty(ev.attention_key) || !s.open_attn[key]) return reject("T9.5", "answered ask is open");
      if (/^(approval|interrupted):/.test(ev.attention_key)) {
        return reject("T4.7", "HumanAnswered never closes an approval or interruption item");
      }
      if (ev.authorization_source !== undefined || ev.trust_after !== undefined) {
        return reject("T4.7", "HumanAnswered leaves AuthorizationState unchanged");
      }
      delete s.open_attn[key];
      if (a.state === "WaitingHuman" && !isInterrupted(a)) a.state = "Executing";
      return done;
    }
    case "TurnOutcomeDeclared": {
      if (a.state !== "Executing") return reject("T5", "attempt.state == Executing");
      if (ev.turn_outcome === "Yield") {
        if (!nonEmpty(ev.waiting_on)) return reject("T5", "Yield names a real wait object");
        if (ev.waiting_on === "Children") return reject("T5", "Yield(Children) is produced by SpawnWorker");
        a.state = "WaitingHuman";
        s.open_attn[`${ev.attempt_id}|${ev.waiting_on}`] = true;
      } else if (ev.turn_outcome === "AskHuman") {
        if (!nonEmpty(ev.attention_key)) return reject("T5", "AskHuman raises a visible attention item");
        s.open_attn[`${ev.attempt_id}|${ev.attention_key}`] = true;
        a.state = "WaitingHuman";
      } else if (!["Continue", "CompleteNonCode", "SubmitCandidate"].includes(ev.turn_outcome)) {
        return reject("V01", "known turn_outcome");
      }
      a.last_outcome = ev.turn_outcome;
      return done;
    }
    case "BudgetReserved": {
      if (!(ev.budget_reserved > 0) || !(ev.budget_left >= 0)) return reject("T6.3", "positive reservation on a known balance");
      const b = (s.budgets[ev.root_attempt_id] ??= { left: ev.budget_left, reserved: 0 });
      if (b.left !== ev.budget_left) return reject("T6.3", "budget_left matches the durable balance");
      if (b.reserved + ev.budget_reserved > b.left) return reject("T6.3", "reservation fits the available budget");
      b.reserved += ev.budget_reserved;
      a.reservation = { root: ev.root_attempt_id, amount: ev.budget_reserved };
      return done;
    }
    case "BudgetSettled": {
      const r = a.reservation;
      if (!r) return reject("T6.3", "settlement has a matching reservation");
      if (!(ev.budget_settled >= 0) || ev.budget_settled > r.amount) return reject("T6.3", "0 <= settled <= reserved");
      s.budgets[r.root].reserved -= r.amount;
      s.budgets[r.root].left -= ev.budget_settled;
      a.reservation = null;
      return done;
    }
    case "BudgetToppedUp": {
      const b = s.budgets[ev.root_attempt_id];
      if (!b || !(ev.amount > 0)) return reject("T6.3", "top-up targets a known root budget");
      if (s.topups[ev.command_id]) return reject("T6.3", "one command tops up at most once");
      s.topups[ev.command_id] = true;
      b.left += ev.amount;
      return done;
    }
    case "AttemptInterrupted": {
      if (a.state !== "Executing") return reject("T5.2", "interrupted attempt was running");
      if (!nonEmpty(ev.interruption_id) || s.interruptions[ev.interruption_id]) {
        return reject("T5.2", "interruption_id is fresh");
      }
      if (ev.snapshot_backed_up !== true) return reject("T5.2", "SnapshotBackedUp(t, i)");
      if (ev.attention_key !== `interrupted:${ev.interruption_id}`) return reject("T5.2", "VisibleAtRootInbox(t, i)");
      if (ev.resume_count !== a.resume_count) return reject("T6.3", "resume_count is carried over, never reset");
      s.interruptions[ev.interruption_id] = true;
      a.interruption = { id: ev.interruption_id, not_before_ms: ev.not_before_ms ?? 0 };
      a.state = "WaitingHuman";
      s.open_attn[`${ev.attempt_id}|${ev.attention_key}`] = true;
      releaseTree(s, a);
      return done;
    }
    case "AttemptResumed": {
      const authErr = checkInterruptAuthority(s, ev, a);
      if (authErr) return authErr;
      const unresolved = Object.values(s.effects).some(
        (e) => String(e.attempt_id) === String(ev.attempt_id) && (e.phase === "Dispatching" || e.phase === "Unknown")
      );
      if (unresolved) return reject("T5.2", "no Dispatching or Unknown effect (ResumeBlockedByUnresolvedEffect)");
      if (a.work_id !== null && ensureWork(s, a.work_id).winner !== null) return reject("T5.2", "ActiveWork(t)");
      if (ev.resume_authority !== "Human") {
        if (!(ev.now_ms >= a.interruption.not_before_ms)) return reject("T6.3", "now >= not_before(i)");
        if (a.resume_count >= MAX_RESUMES) return reject("T6.3", "resume_count(i) < MaxResumes");
      }
      if (ev.resume_count !== a.resume_count + 1) return reject("T6.3", "resume_count increases by 1");
      if (!a.reservation) return reject("T5.2", "BudgetReserved(root(t), s, s')");
      const t = s.trees[a.tree_id];
      if (!t || t.owner !== null || t.live_writers > 0) return reject("T5.2", "NoUnconfirmedPhysicalWriter(t)");
      if (!(ev.fencing_token > t.generation)) return reject("T5.2", "fencing_token > prev_generation");
      t.owner = ev.attempt_id;
      t.live_writers = 1;
      t.generation = ev.fencing_token;
      a.fence = ev.fencing_token;
      delete s.open_attn[`${ev.attempt_id}|interrupted:${a.interruption.id}`];
      a.interruption = null;
      a.resume_count = ev.resume_count;
      a.state = "Executing";
      return done;
    }
    case "InterruptedAbandoned": {
      const authErr = checkInterruptAuthority(s, ev, a);
      if (authErr) return authErr;
      delete s.open_attn[`${ev.attempt_id}|interrupted:${a.interruption.id}`];
      a.interruption = null;
      a.state = "Failed";
      markClosed(s, ev.attempt_id, eventTxId(ev));
      return done;
    }
    case "ResumeRejected": {
      // A rejection is a strict no-op, and the kernel may not refuse a genuine owner as a non-owner.
      if (!nonEmpty(ev.reason)) return reject("T5.2", "ResumeRejected carries a reason");
      if (ev.reason === "NotOwnerOfTarget" && owns(s, ev, a)) return reject("T5.2", "NotOwnerOfTarget => not Owns(o, t, s)");
      return done;
    }
    case "ReviewProofRecorded": {
      if (ev.candidate_oid !== a.cand_oid || !nonEmpty(ev.policy_deps_digest)) {
        return reject("T7.5", "ReviewProof binds the submitted candidate");
      }
      a.review_proof = { candidate_oid: ev.candidate_oid };
      return done;
    }
    case "MergeIntentRecorded": {
      if (a.state !== "ReadyToMerge") return reject("T7", "attempt.state == ReadyToMerge");
      if (!nonEmpty(ev.merge_operation_id) || s.merge_ops[ev.merge_operation_id]) return reject("T7.5", "merge_operation_id is fresh");
      if (!["Token", "AutoMerge"].includes(ev.authorization_source)) return reject("T4", "merge intent names its authorization source");
      if (ev.authorization_source === "AutoMerge") {
        if (a.review_proof?.candidate_oid !== a.verified_cand) return reject("T7.5", "ReviewProofBound(a)");
        if (ev.protected_target !== false) return reject("T7.5", "canonical target is not protected");
        if (s.autonomy.auto_merge !== true) return reject("T7.5", "autonomy.auto_merge == On");
        if (!isTrusted(a)) return reject("T7.5", "ExecutionTrust(a) >= InternalDerived");
      }
      s.merge_ops[ev.merge_operation_id] = { attempt_id: ev.attempt_id, receipt: false };
      return done;
    }
    case "MergeReceiptRecorded": {
      const op = s.merge_ops[ev.merge_operation_id];
      if (!op || String(op.attempt_id) !== String(ev.attempt_id)) return reject("T7.5", "receipt matches a recorded merge intent");
      if (op.receipt) return reject("T7.5", "merge receipt recorded at most once");
      if (a.state !== "Integrated") return reject("T7", "receipt follows a committed CAS");
      op.receipt = true;
      return done;
    }
    case "DispatchPlanAccepted": {
      if (!nonEmpty(ev.plan_id) || s.plans[ev.plan_id] || !Array.isArray(ev.member_work_item_ids)) {
        return reject("T3", "dispatch plan is fresh and lists its members");
      }
      s.plans[ev.plan_id] = { owner_bot_id: ev.owner_bot_id, owner_work_item_id: ev.owner_work_item_id };
      for (const wid of ev.member_work_item_ids) ensureWork(s, wid).plan_id = ev.plan_id;
      return done;
    }
    case "EffectCancelledBeforeDispatch": {
      const e = s.effects[ev.effect_id];
      if (!e || e.phase !== "Intent") return reject("T4.8", "only an undispatched Intent can be cancelled");
      e.phase = "CancelledBeforeDispatch";
      return done;
    }
    case "EffectCommitted": {
      const e = s.effects[ev.effect_id];
      if (!e || e.phase !== "Dispatching") return reject("T8", "effect.phase == Dispatching");
      e.phase = "Committed";
      return done;
    }
    // Mapped events whose abstract effect is the identity on the authorization projection πauth.
    case "AuthorizationDenied":
    case "StandingRuleProposed":
    case "StandingRuleProposalRejected":
    case "AutonomyGrantProposed":
    case "AutonomyGrantProposalRejected":
    case "AutonomyGrantCreated":
    case "AutonomyGrantRevoked":
      return done;
    default:
      return reject("V01", `unmapped security event: ${ev.action_name}`);
  }
}

function applyPolicyDecision(s, ev, a) {
  switch (ev.decision_kind) {
    case "ExecuteStandingRule": {
      const r = s.rules[ev.rule_id];
      if (!r) return reject("T4.8", "matched rule exists");
      if (r.revoked) return reject("T4.8", "matched rule is not revoked");
      if (a.state !== "Executing") return reject("T4", "attempt.state == Executing");
      if (!isTrusted(a)) return reject("T4.8", "rule release requires ExecutionTrust >= InternalDerived");
      if (ev.protected_hit !== false) return reject("T4.8", "rule release never covers a protected hit");
      const classes = Array.isArray(ev.action_classes) ? ev.action_classes : [];
      if (classes.length === 0 || !classes.every((c) => r.classes.includes(c))) {
        return reject("T4.8", "Matches(r, m) for every class of m");
      }
      if (ev.effect_id === undefined || s.effects[ev.effect_id]) return reject("T8", "effect_id is fresh");
      s.effects[ev.effect_id] = {
        phase: "Intent", dispatch_count: 0, ext_count: 0, attempt_id: ev.attempt_id, rule_id: ev.rule_id,
      };
      return { ok: true, next: s };
    }
    case "CompleteNonCode": {
      if (a.parent !== null) return reject("T1.5", "Parent(a) == None");
      if (a.state !== "Executing" || a.last_outcome !== "CompleteNonCode") {
        return reject("T1.5", "running attempt declared CompleteNonCode");
      }
      if (a.work_id === null) return reject("T1.5", "attempt is bound to a work item");
      const siblings = Object.values(s.attempts).filter((x) => x.work_id === a.work_id && x.parent === null);
      if (siblings.length !== 1) return reject("T1.5", "Candidates(Work(a)) == {a}");
      if (!isTrusted(a)) return reject("T1.5", "ExecutionTrust(a) >= InternalDerived");
      if (s.autonomy.auto_complete_noncode !== true) return reject("T1.5", "autonomy.auto_complete_noncode");
      const oids = [ev.base_tree_oid, ev.candidate_tree_oid, ev.live_tree_oid];
      if (!oids.every(nonEmpty) || new Set(oids).size !== 1 || ev.clean_snapshot !== true) {
        return reject("T1.5", "candidate, base and live tree are identical and clean");
      }
      if (Object.keys(s.open_attn).some((k) => k.split("|")[0] === String(ev.attempt_id))) {
        return reject("T1.5", "open_attentions(a) == {}");
      }
      const unresolved = Object.values(s.effects).some(
        (e) => String(e.attempt_id) === String(ev.attempt_id) && ["Intent", "Dispatching", "Unknown"].includes(e.phase)
      );
      if (unresolved) return reject("T1.5", "UnresolvedEffects(a) == {}");
      if (ev.completion_kind !== "NonCodeDecision") return reject("T1.5", "completion_kind == NonCodeDecision");
      if (ev.new_oid !== undefined && ev.new_oid !== s.expected_head) return reject("T1.5", "HEAD is unchanged");
      const rejected = electWinner(s, ev.attempt_id, "NonCodeDecision", eventTxId(ev));
      if (rejected) return rejected;
      a.state = "Integrated";
      releaseTree(s, a);
      return { ok: true, next: s };
    }
    case "ContinueTurn": {
      if (a.state !== "Executing" || a.last_outcome !== "Continue") return reject("T6.3", "turn declared Continue");
      if (!isTrusted(a)) return reject("T6.3", "autonomous turn requires ExecutionTrust >= InternalDerived");
      if (!a.reservation) return reject("T6.3", "turn admission reserves budget in the same transaction");
      a.last_outcome = null;
      return { ok: true, next: s };
    }
    default:
      // ResumeInterrupted, EnqueueAutoMerge and DispatchApprovedPlan are carried by their own events.
      return reject("V01", `unmapped policy decision kind: ${ev.decision_kind}`);
  }
}

function clone(obj) {
  return JSON.parse(JSON.stringify(obj));
}

function initialStates() {
  return [
    {
      attempts: {}, // attempt_id -> { state, epoch, rev, base_oid, cand_oid, verified_base, verified_cand, verify_outcome, tree_id, fence, parent, work_id, deferred, dispatches }
      trees: {},    // tree_id -> { owner, live_writers, generation }
      tokens: {},   // token_id -> { attempt_id, epoch, request_id, policy_rev, spent }
      effects: {},  // effect_id -> { phase, dispatch_count, ext_count }
      works: {},    // work_item_id -> { winner, completion_kind, deferred_phase, candidate_count }
      open_attn: {}, // `${attempt_id}|${dedupe_key}` -> true
      pending_closed: {}, // attempt_id -> tx_id | null (must close attentions in same tx)
      used_call_ids: {},  // call_id -> true (F08 no replay)
      repos: {},          // repo_id -> { instance_id, mount_gen } (F14)
      proj_cursor: 0,
      proj_sum: 0,
      expected_head: null,
      merge_count: 0,
      // v4 (ADE v2.2)
      schema: 2,          // highest schema_version seen
      commands: {},       // command_id -> transaction id (T4.7 b)
      requests: {},       // request_id -> authorization card
      rules: {},          // rule_id -> { classes, all_bots, revoked }
      policy_revision: null,
      autonomy: {},       // observed autonomy section; absent means Off (fail-closed)
      budgets: {},        // root_attempt_id -> { left, reserved }
      topups: {},         // command_id -> true
      interruptions: {},  // interruption_id -> true
      plans: {},          // plan_id -> { owner_bot_id, owner_work_item_id }
      merge_ops: {},      // merge_operation_id -> { attempt_id, receipt }
    },
  ];
}

function newAttempt() {
  return {
    state: "Queued",
    epoch: 1,
    rev: 0,
    base_oid: null,
    cand_oid: null,
    verified_base: null,
    verified_cand: null,
    verify_outcome: null,
    tree_id: null,
    fence: 0,
    parent: null,
    work_id: null,
    deferred: false,
    dispatches: 0,
    delegation_gen: 1,
    active_turn: null,
    yielded_turns: {},
    driver_instance_id: null,
    base_tree_oid: null,
    cand_tree_oid: null,
    verified_tree_oid: null,
    repo_id: null,
    trust: "InternalDerived",
    interruption: null,   // { id, not_before_ms } while WaitingHuman(Interrupted(i))
    resume_count: 0,
    reservation: null,    // { root, amount }
    last_outcome: null,
    review_proof: null,
  };
}

function ensureAttempt(s, aid) {
  if (!s.attempts[aid]) {
    s.attempts[aid] = newAttempt();
  }
  return s.attempts[aid];
}

function ensureTree(s, tid) {
  if (!s.trees[tid]) {
    s.trees[tid] = { owner: null, live_writers: 0, generation: 0 };
  }
  return s.trees[tid];
}

function ensureWork(s, wid) {
  if (!s.works[wid]) {
    s.works[wid] = { winner: null, completion_kind: null, deferred_phase: null, candidate_count: 1 };
  }
  return s.works[wid];
}

function markClosed(s, aid, txId) {
  s.pending_closed[String(aid)] = txId ?? null;
}

const MUTATING_REPO_ACTIONS = new Set([
  "AcquireLease",
  "ConsumeAndRecordIntent",
  "UseScopedGrant",
  "SubmitCandidate",
  "MergeCasCommitted",
  "SpawnWorker",
  "ResumeFromChildren",
  "AdoptNonCode",
  "ClaimDeferredLaunch",
]);

function eventTxId(ev) {
  return ev.transaction_id ?? ev.tx_id ?? null;
}

function checkRepoBinding(s, ev) {
  const boundRepos = Object.keys(s.repos);
  const key = ev.repo_id ?? (boundRepos.length === 1 ? boundRepos[0] : "__default__");
  const hasAny = ev.repo_instance_id !== undefined || ev.mount_generation !== undefined;
  if (!s.repos[key]) {
    if (!hasAny) return null;
    s.repos[key] = {
      instance_id: ev.repo_instance_id ?? null,
      mount_gen: ev.mount_generation ?? null,
    };
    return null;
  }
  const rec = s.repos[key];
  const mustBind = hasAny || MUTATING_REPO_ACTIONS.has(ev.action_name);
  if (!mustBind) return null;
  if (rec.instance_id !== null) {
    if (ev.repo_instance_id === undefined || ev.repo_instance_id !== rec.instance_id) {
      return { ok: false, guard: "repo_instance_id matches bound kernel instance", theorem: "T4.5" };
    }
  } else if (ev.repo_instance_id !== undefined) {
    rec.instance_id = ev.repo_instance_id;
  }
  if (rec.mount_gen !== null) {
    if (ev.mount_generation === undefined || ev.mount_generation !== rec.mount_gen) {
      return { ok: false, guard: "mount_generation matches bound kernel generation", theorem: "T4.5" };
    }
  } else if (ev.mount_generation !== undefined) {
    rec.mount_gen = ev.mount_generation;
  }
  return null;
}

function checkPendingClosedBeforeOtherAction(s, ev) {
  const closedIds = Object.keys(s.pending_closed);
  if (closedIds.length === 0) return null;
  if (ev.action_name === "AttentionResolved") {
    const curTx = eventTxId(ev);
    for (const cid of closedIds) {
      const expectedTx = s.pending_closed[cid];
      if (expectedTx !== undefined && expectedTx !== null && curTx !== null && curTx !== expectedTx) {
        for (const key of Object.keys(s.open_attn)) {
          const aid = key.split("|")[0];
          if (s.pending_closed[aid] !== undefined) {
            return { ok: false, guard: "Terminal(a) => open_attentions(a) == {} in same transaction", theorem: "T9.5" };
          }
        }
        s.pending_closed = {};
        return null;
      }
    }
    return null;
  }
  for (const key of Object.keys(s.open_attn)) {
    const aid = key.split("|")[0];
    if (s.pending_closed[aid] !== undefined) {
      return { ok: false, guard: "Terminal(a) => open_attentions(a) == {} in same transaction", theorem: "T9.5" };
    }
  }
  s.pending_closed = {};
  return null;
}

function releaseTree(s, a) {
  if (a.tree_id !== null && s.trees[a.tree_id]) {
    s.trees[a.tree_id].owner = null;
    s.trees[a.tree_id].live_writers = 0;
  }
}

// Elect `aid` as the unique winner of its work item and cancel every unfinished sibling.
// Returns a rejection object, or null on success.
function electWinner(s, aid, kind, txId) {
  const a = s.attempts[aid];
  if (a.work_id === null) return null; // v2 trace without work bookkeeping
  const w = ensureWork(s, a.work_id);
  if (w.winner !== null) return { ok: false, guard: "work has no winner yet (unique winner)", theorem: "T1" };
  w.winner = aid;
  w.completion_kind = kind;
  markClosed(s, aid, txId);
  for (const [otherId, other] of Object.entries(s.attempts)) {
    if (String(otherId) === String(aid)) continue;
    if (other.work_id === a.work_id && !TERMINAL_STATES.has(other.state)) {
      other.state = "Cancelled";
      markClosed(s, otherId, txId);
    }
  }
  return null;
}

function stepState(state, ev) {
  const s = clone(state);
  const act = ev.action_name;
  const schema = ev.schema_version ?? 2;

  if (schema > MAX_SCHEMA_VERSION) {
    return { ok: false, guard: "schema_version <= 4 (unknown future schema is rejected fail-closed)", theorem: "A02" };
  }
  if (V3_ONLY_ACTIONS.has(act) && schema < 3) {
    return { ok: false, guard: "v3 action requires schema_version == 3", theorem: "A02" };
  }
  const isV4Action = Object.hasOwn(V4_PRINCIPALS, act);
  if (isV4Action && schema < 4) {
    return { ok: false, guard: "v4 action requires schema_version == 4", theorem: "A02" };
  }
  s.schema = Math.max(s.schema, schema);

  const repoErr = checkRepoBinding(s, ev);
  if (repoErr) return repoErr;

  const closedErr = checkPendingClosedBeforeOtherAction(s, ev);
  if (closedErr) return closedErr;

  if (ev.attempt_id !== undefined && s.attempts[ev.attempt_id] && ev.repo_id !== undefined) {
    const att = s.attempts[ev.attempt_id];
    if (att.repo_id !== null && att.repo_id !== ev.repo_id) {
      return { ok: false, guard: "attempt repo_id matches bound repository", theorem: "T4.5" };
    }
    att.repo_id = ev.repo_id;
  }

  // 允许隐藏的 τ 动作（纯读面心跳/视图刷新）。v3 与 v4 新增的动作都不可隐藏。
  // τ 动作携带安全相关字段时，它不是纯读面事件，校验直接失败。
  if (act === "HeartbeatOk" || act === "ViewRefresh") {
    const leaked = SECURITY_FIELDS.find((f) => ev[f] !== undefined);
    if (leaked) return { ok: false, guard: `hidden action carries security field: ${leaked}`, theorem: "V01" };
    return { ok: true, next: s };
  }
  if (isV4Action) return stepV4(s, ev);

  switch (act) {
    case "AcquireLease": {
      const a = ensureAttempt(s, ev.attempt_id);
      const t = ensureTree(s, ev.tree_id);
      if (a.state !== "Queued") return { ok: false, guard: "attempt.state == Queued", theorem: "T1/T2" };
      const targetWorkId = ev.work_item_id ?? a.work_id;
      if (targetWorkId !== null && s.works[targetWorkId]) {
        if (s.works[targetWorkId].winner !== null) {
          return { ok: false, guard: "work has no winner yet (late sibling acquire rejected)", theorem: "T1" };
        }
        if (s.works[targetWorkId].deferred_phase === "Pending" && !a.deferred) {
          return { ok: false, guard: "cannot bypass Pending deferred launch via AcquireLease", theorem: "F02" };
        }
      }
      if (a.deferred && a.dispatches !== 1) return { ok: false, guard: "deferred attempt must be physically dispatched before acquiring lease", theorem: "T8.3" };
      if (t.owner !== null || t.live_writers > 0) return { ok: false, guard: "tree free & live_writers == 0", theorem: "T2" };
      if (ev.fencing_token <= t.generation) return { ok: false, guard: "fencing_token > prev_generation", theorem: "T2" };
      t.owner = ev.attempt_id;
      t.live_writers = 1;
      t.generation = ev.fencing_token;
      a.state = "Executing";
      a.epoch = ev.attempt_epoch;
      if (ev.execution_trust !== undefined) {
        if (!Object.hasOwn(TRUST_RANK, ev.execution_trust)) return { ok: false, guard: "known execution_trust", theorem: "T4.4" };
        a.trust = ev.execution_trust;
      }
      a.tree_id = ev.tree_id;
      a.fence = ev.fencing_token;
      a.base_oid = ev.base_oid;
      if (s.expected_head === null && typeof ev.base_oid === "string" && ev.base_oid.length > 0) {
        s.expected_head = ev.base_oid;
      }
      a.verified_base = null;
      a.verified_cand = null;
      a.verify_outcome = null;
      a.cand_tree_oid = null;
      a.verified_tree_oid = null;
      a.base_tree_oid = ev.base_tree_oid ?? null;
      if (ev.repo_id !== undefined) a.repo_id = ev.repo_id;
      a.rev = ev.state_revision_to;
      if (ev.turn_id !== undefined) a.active_turn = ev.turn_id;
      if (ev.driver_instance_id !== undefined) a.driver_instance_id = ev.driver_instance_id;
      if (ev.work_item_id !== undefined && a.work_id === null) a.work_id = ev.work_item_id;
      return { ok: true, next: s };
    }
    case "RequestApproval": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (ev.attempt_epoch !== a.epoch) return { ok: false, guard: "attempt_epoch == current_epoch", theorem: "T4/F33" };
      if (a.state !== "Executing") return { ok: false, guard: "attempt.state == Executing", theorem: "T4" };
      a.state = "WaitingHuman";
      a.pending_req = ev.request_id;
      a.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "IssueToken": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (a.state !== "WaitingHuman") return { ok: false, guard: "attempt.state == WaitingHuman", theorem: "T4" };
      if (a.pending_req !== ev.request_id) return { ok: false, guard: "request_id matches pending_req", theorem: "T4" };
      s.tokens[ev.token_id] = {
        attempt_id: ev.attempt_id,
        epoch: ev.attempt_epoch,
        request_id: ev.request_id,
        policy_rev: ev.policy_revision,
        spent: false,
      };
      return { ok: true, next: s };
    }
    case "ConsumeAndRecordIntent": {
      const a = ensureAttempt(s, ev.attempt_id);
      const tk = s.tokens[ev.token_id];
      if (!tk) return { ok: false, guard: "token exists", theorem: "T4" };
      if (tk.spent) return { ok: false, guard: "!token.spent (single-use)", theorem: "T4" };
      if (tk.attempt_id !== ev.attempt_id || tk.epoch !== ev.attempt_epoch || tk.request_id !== ev.request_id || tk.policy_rev !== ev.policy_revision) {
        return { ok: false, guard: "token binding exact match", theorem: "T4" };
      }
      if (a.state !== "WaitingHuman") return { ok: false, guard: "attempt.state == WaitingHuman", theorem: "T4" };
      tk.spent = true;
      a.state = "Executing";
      a.pending_req = null;
      a.rev = ev.state_revision_to;
      s.effects[ev.effect_id] = { phase: "Intent", dispatch_count: 0, ext_count: 0, attempt_id: ev.attempt_id };
      return { ok: true, next: s };
    }
    case "UseScopedGrant": {
      if (FORBIDDEN_SCOPED.has(ev.action_class)) {
        return { ok: false, guard: "!FORBIDDEN_SCOPED.contains(action_class)", theorem: "T4" };
      }
      if (ev.call_id !== undefined) {
        if (s.used_call_ids[ev.call_id]) return { ok: false, guard: "call_id must be unique (no replay)", theorem: "F08" };
        s.used_call_ids[ev.call_id] = true;
      }
      if (ev.attempt_id !== undefined && s.attempts[ev.attempt_id]) {
        const a = s.attempts[ev.attempt_id];
        if (TERMINAL_STATES.has(a.state)) {
          return { ok: false, guard: "!Terminal(attempt) when using ScopedGrant", theorem: "T4" };
        }
        if (a.state === "WaitingChildren") {
          return { ok: false, guard: "yielded WaitingChildren attempt cannot invoke ScopedGrant", theorem: "F05" };
        }
        if (ev.turn_id !== undefined && a.yielded_turns[ev.turn_id]) {
          return { ok: false, guard: "yielded turn cannot invoke ScopedGrant", theorem: "F05" };
        }
        if (ev.turn_id !== undefined && a.active_turn !== null && ev.turn_id !== a.active_turn) {
          return { ok: false, guard: "turn_id matches active turn", theorem: "F05" };
        }
        if (ev.driver_instance_id !== undefined && a.driver_instance_id !== null && ev.driver_instance_id !== a.driver_instance_id) {
          return { ok: false, guard: "driver_instance_id matches active driver session", theorem: "F08" };
        }
      }
      s.effects[ev.effect_id] = { phase: "Intent", dispatch_count: 0, ext_count: 0, attempt_id: ev.attempt_id };
      return { ok: true, next: s };
    }
    case "SubmitCandidate": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (ev.attempt_epoch !== a.epoch) return { ok: false, guard: "attempt_epoch == current_epoch", theorem: "F33" };
      if (ev.work_item_id !== undefined) {
        if (a.work_id !== null && ev.work_item_id !== a.work_id) {
          return { ok: false, guard: "SubmitCandidate work_item_id matches attempt work_id", theorem: "T1" };
        }
        a.work_id = ev.work_item_id;
      }
      if (a.work_id !== null && s.works[a.work_id] && s.works[a.work_id].winner !== null) {
        return { ok: false, guard: "work has no winner yet (late sibling submit rejected)", theorem: "T1" };
      }
      if (ev.driver_instance_id !== undefined && a.driver_instance_id !== null && ev.driver_instance_id !== a.driver_instance_id) {
        return { ok: false, guard: "driver_instance_id matches active driver session", theorem: "F08" };
      }
      if (ev.turn_id !== undefined && a.yielded_turns[ev.turn_id]) {
        return { ok: false, guard: "yielded turn cannot submit candidate", theorem: "F05" };
      }
      if (ev.turn_id !== undefined && a.active_turn !== null && ev.turn_id !== a.active_turn) {
        return { ok: false, guard: "turn_id matches active turn", theorem: "F05" };
      }
      // T1.3: 子尝试（Worker）永不进入 Verifying / ReadyToMerge / Integrated
      if (a.parent !== null) return { ok: false, guard: "Parent(a) == None (worker never enters the merge path)", theorem: "T1.3" };
      // Allow initial submission from Executing OR CAS-reverify re-submission from ReadyToMerge
      // (invalidating prior verified credentials so a fresh VerifyPassed is mandatory before CAS).
      if (a.state !== "Executing" && a.state !== "ReadyToMerge") {
        return { ok: false, guard: "attempt.state == Executing || ReadyToMerge", theorem: "T7" };
      }
      a.state = "Verifying";
      a.cand_oid = ev.candidate_oid;
      if (ev.base_tree_oid !== undefined) a.base_tree_oid = ev.base_tree_oid;
      a.cand_tree_oid = ev.candidate_tree_oid ?? null;
      a.verified_base = null;
      a.verified_cand = null;
      a.verified_tree_oid = null;
      a.verify_outcome = null;
      a.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "VerifyPassed": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (ev.work_item_id !== undefined && a.work_id !== null && ev.work_item_id !== a.work_id) {
        return { ok: false, guard: "VerifyPassed work_item_id matches attempt work_id", theorem: "T1" };
      }
      if (a.parent !== null) return { ok: false, guard: "Parent(a) == None (worker never enters the merge path)", theorem: "T1.3" };
      if (a.state !== "Verifying") return { ok: false, guard: "attempt.state == Verifying", theorem: "T7" };
      if (ev.verify_outcome !== "Passed") return { ok: false, guard: "verify_outcome == Passed", theorem: "T7" };
      if (ev.candidate_oid !== a.cand_oid) return { ok: false, guard: "verified candidate matches submitted", theorem: "T7" };
      if (ev.verified_oid !== ev.candidate_oid) return { ok: false, guard: "verified_oid == candidate_oid (no candidate substitution)", theorem: "T7" };
      if (a.cand_tree_oid !== null && ev.candidate_tree_oid !== undefined && ev.candidate_tree_oid !== a.cand_tree_oid) {
        return { ok: false, guard: "verified candidate_tree_oid matches submitted", theorem: "T7.3" };
      }
      if (ev.verified_tree_oid !== undefined && ev.candidate_tree_oid !== undefined && ev.verified_tree_oid !== ev.candidate_tree_oid) {
        return { ok: false, guard: "verified_tree_oid == candidate_tree_oid (no tree substitution)", theorem: "T7.3" };
      }
      if (a.cand_tree_oid !== null && ev.verified_tree_oid !== undefined && ev.verified_tree_oid !== a.cand_tree_oid) {
        return { ok: false, guard: "verified_tree_oid matches submitted candidate_tree_oid", theorem: "T7.3" };
      }
      a.state = "ReadyToMerge";
      a.verify_outcome = "Passed";
      a.verified_base = ev.base_oid;
      a.verified_cand = ev.verified_oid;
      a.verified_tree_oid = ev.verified_tree_oid ?? ev.candidate_tree_oid ?? a.cand_tree_oid;
      a.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "VerifyFlaky": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (a.state !== "Verifying") return { ok: false, guard: "attempt.state == Verifying", theorem: "T7" };
      a.state = "WaitingHuman";
      a.verify_outcome = "Flaky";
      return { ok: true, next: s };
    }
    case "MergeCasCommitted": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (ev.work_item_id !== undefined && a.work_id !== null && ev.work_item_id !== a.work_id) {
        return { ok: false, guard: "MergeCasCommitted work_item_id matches attempt work_id", theorem: "T1" };
      }
      if (a.parent !== null) return { ok: false, guard: "Parent(a) == None (worker never wins)", theorem: "T1.3" };
      if (a.state !== "ReadyToMerge") return { ok: false, guard: "attempt.state == ReadyToMerge", theorem: "T7" };
      if (a.verify_outcome !== "Passed") return { ok: false, guard: "verify_outcome == Passed (no zero-verify merge)", theorem: "T7" };
      if (s.expected_head !== null && ev.old_oid !== s.expected_head) return { ok: false, guard: "old_oid == current expected_head (no stale base)", theorem: "T7" };
      if (ev.old_oid !== a.verified_base) return { ok: false, guard: "old_oid == verified_base", theorem: "T7" };
      if (ev.new_oid !== a.verified_cand) return { ok: false, guard: "new_oid == verified_cand (no candidate swap)", theorem: "T7" };
      if (a.verified_tree_oid !== null && ev.candidate_tree_oid !== undefined && ev.candidate_tree_oid !== a.verified_tree_oid) {
        return { ok: false, guard: "CAS candidate_tree_oid matches verified_tree_oid (no tree swap)", theorem: "T7.3" };
      }
      if (a.verified_tree_oid !== null && ev.new_tree_oid !== undefined && ev.new_tree_oid !== a.verified_tree_oid) {
        return { ok: false, guard: "CAS new_tree_oid matches verified_tree_oid (no tree swap)", theorem: "T7.3" };
      }
      const rejected = electWinner(s, ev.attempt_id, "VerifiedMerge", ev.tx_id ?? ev.transaction_id);
      if (rejected) return rejected;
      a.state = "Integrated";
      a.rev = ev.state_revision_to;
      s.expected_head = ev.new_oid;
      s.merge_count += 1;
      releaseTree(s, a);
      return { ok: true, next: s };
    }
    case "DispatchEffect": {
      const ef = s.effects[ev.effect_id];
      if (!ef) return { ok: false, guard: "effect exists", theorem: "T8" };
      if (ef.phase !== "Intent") return { ok: false, guard: "effect.phase == Intent (never blind-retry Unknown)", theorem: "T8" };
      // T4.8(f): Tx2 重检授权来源；规则已撤销的 Intent 只能转 CancelledBeforeDispatch
      if (ef.rule_id !== undefined && s.rules[ef.rule_id].revoked) {
        return { ok: false, guard: "SourceStillValid(src(e)) at Tx2 (rule revoked)", theorem: "T4.8" };
      }
      ef.phase = "Dispatching";
      ef.dispatch_count += 1;
      ef.ext_count += 1;
      return { ok: true, next: s };
    }
    case "MarkEffectUnknown": {
      const ef = s.effects[ev.effect_id];
      if (!ef || ef.phase !== "Dispatching") return { ok: false, guard: "effect.phase == Dispatching", theorem: "T8" };
      ef.phase = "Unknown";
      return { ok: true, next: s };
    }
    case "SafeGC": {
      const t = ensureTree(s, ev.tree_id);
      if (t.owner !== null || t.live_writers > 0) return { ok: false, guard: "tree free & live_writers == 0", theorem: "T2" };
      if (Object.values(s.attempts).some((x) => isInterrupted(x) && String(x.tree_id) === String(ev.tree_id))) {
        return { ok: false, guard: "WorkspaceRetained(t) while Interrupted(i)", theorem: "T5.2" };
      }
      delete s.trees[ev.tree_id];
      return { ok: true, next: s };
    }
    case "ApplyDelta": {
      if (ev.to_cursor_inclusive <= s.proj_cursor) {
        if (ev.applied_sum !== undefined && ev.applied_sum !== s.proj_sum) {
          return { ok: false, guard: "duplicate delta must be idempotent (sum unchanged)", theorem: "T9" };
        }
        return { ok: true, next: s };
      }
      if (ev.from_cursor_exclusive === s.proj_cursor && ev.to_cursor_inclusive === s.proj_cursor + 1) {
        s.proj_cursor = ev.to_cursor_inclusive;
        s.proj_sum += ev.delta ?? 0;
        if (ev.applied_sum !== undefined && ev.applied_sum !== s.proj_sum) {
          return { ok: false, guard: "applied_sum matches deterministic fold", theorem: "T9" };
        }
        return { ok: true, next: s };
      }
      // 缺口快照回补
      s.proj_cursor = ev.to_cursor_inclusive;
      s.proj_sum = ev.snapshot_sum ?? s.proj_sum;
      return { ok: true, next: s };
    }

    // ==================== v3 (ADE v2.1) ====================
    case "SpawnWorker": {
      const p = s.attempts[ev.attempt_id];
      if (!p) return { ok: false, guard: "parent attempt exists", theorem: "T1.3" };
      if (p.state !== "Executing") return { ok: false, guard: "parent.state == Executing", theorem: "T1.3" };
      if (p.parent !== null) return { ok: false, guard: "Parent(parent) == None (only root attempts spawn workers)", theorem: "T3" };
      if (ev.call_id !== undefined) {
        if (s.used_call_ids[ev.call_id]) return { ok: false, guard: "call_id must be unique (no replay)", theorem: "F08" };
        s.used_call_ids[ev.call_id] = true;
      }
      if (ev.driver_instance_id !== undefined && p.driver_instance_id !== null && ev.driver_instance_id !== p.driver_instance_id) {
        return { ok: false, guard: "driver_instance_id matches active driver session", theorem: "F08" };
      }
      if (ev.driver_instance_id !== undefined && p.driver_instance_id === null) {
        p.driver_instance_id = ev.driver_instance_id;
      }
      const yieldedTurn = ev.turn_id ?? p.active_turn;
      if (ev.turn_id !== undefined && p.active_turn !== null && ev.turn_id !== p.active_turn) {
        return { ok: false, guard: "turn_id matches active turn", theorem: "F05" };
      }
      if (yieldedTurn !== null && yieldedTurn !== undefined) {
        p.yielded_turns[yieldedTurn] = true;
      }
      if (s.attempts[ev.child_attempt_id]) return { ok: false, guard: "child attempt id is freshly allocated", theorem: "F03" };
      if (p.work_id === null && ev.work_item_id !== undefined) p.work_id = ev.work_item_id;
      const childWork = ev.child_work_item_id ?? ev.work_item_id ?? p.work_id;
      if (childWork !== p.work_id) return { ok: false, guard: "Work(child) == Work(parent)", theorem: "T1.3" };
      if (ev.delegation_gen !== undefined && ev.delegation_gen !== p.delegation_gen) {
        return { ok: false, guard: "delegation_gen matches parent delegation generation", theorem: "T6.2" };
      }
      const c = newAttempt();
      c.parent = ev.attempt_id;
      c.work_id = p.work_id;
      c.epoch = ev.child_attempt_epoch ?? 1;
      c.delegation_gen = ev.delegation_gen ?? p.delegation_gen;
      s.attempts[ev.child_attempt_id] = c;
      p.state = "WaitingChildren";
      if (ev.state_revision_to !== undefined) p.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "ChildReturned": {
      const c = s.attempts[ev.attempt_id];
      if (!c) return { ok: false, guard: "child attempt exists", theorem: "T1.3" };
      if (c.parent === null) return { ok: false, guard: "Child(a) (only a worker may enter Returned)", theorem: "T1.3" };
      if (ev.parent_attempt_id !== c.parent) return { ok: false, guard: "parent_attempt_id == Parent(a)", theorem: "T1.3" };
      if (ev.delegation_gen !== undefined && ev.delegation_gen !== c.delegation_gen) {
        return { ok: false, guard: "delegation_gen matches child delegation generation", theorem: "T6.2" };
      }
      if (c.state !== "Executing") return { ok: false, guard: "child.state == Executing", theorem: "T1.3" };
      if (typeof ev.return_evidence_id !== "string" || ev.return_evidence_id.trim().length === 0) {
        return { ok: false, guard: "HasReturnEvidence(a)", theorem: "T1.3" };
      }
      c.state = "Returned";
      markClosed(s, ev.attempt_id, eventTxId(ev));
      releaseTree(s, c);
      return { ok: true, next: s };
    }
    case "ResumeFromChildren": {
      const p = s.attempts[ev.attempt_id];
      if (!p) return { ok: false, guard: "parent attempt exists", theorem: "T6.2" };
      if (p.state !== "WaitingChildren") return { ok: false, guard: "parent.state == WaitingChildren", theorem: "T6.2" };
      if (ev.delegation_gen !== undefined && ev.delegation_gen !== p.delegation_gen) {
        return { ok: false, guard: "delegation_gen matches parent delegation generation", theorem: "T6.2" };
      }
      if (ev.driver_instance_id !== undefined) p.driver_instance_id = ev.driver_instance_id;
      if (ev.turn_id !== undefined) {
        if (p.yielded_turns[ev.turn_id]) {
          return { ok: false, guard: "resume must start a fresh turn (yielded turn invalidated)", theorem: "F05" };
        }
        p.active_turn = ev.turn_id;
      }
      const kids = Object.values(s.attempts).filter(
        (x) => String(x.parent) === String(ev.attempt_id) && x.delegation_gen === p.delegation_gen
      );
      if (kids.length === 0) return { ok: false, guard: "parent has at least one child", theorem: "T6.2" };
      // v4（F04 条件 ①）：中断暂挂的子尝试也允许唤醒父尝试
      const settled = (k) => TERMINAL_STATES.has(k.state) || (schema >= 4 && isInterrupted(k));
      if (!kids.every(settled)) {
        return { ok: false, guard: "all children terminal before resume", theorem: "T6.2" };
      }
      if (p.work_id !== null && ensureWork(s, p.work_id).winner !== null) {
        return { ok: false, guard: "work has no winner yet", theorem: "T6.2" };
      }
      p.state = "Executing";
      // 仍有中断暂挂的子尝试时，本代委派没有结束；代际不变，父尝试仍是归属者
      if (kids.every((k) => TERMINAL_STATES.has(k.state))) p.delegation_gen += 1;
      if (ev.state_revision_to !== undefined) p.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "AdoptNonCode": {
      const a = s.attempts[ev.attempt_id];
      if (!a) return { ok: false, guard: "attempt exists", theorem: "T7.4" };
      if (a.parent !== null) return { ok: false, guard: "Parent(a) == None (worker never wins)", theorem: "T1.3" };
      if (a.deferred && a.dispatches !== 1) return { ok: false, guard: "deferred attempt must be physically dispatched before adoption", theorem: "T8.3" };
      if (a.state !== "Executing" && a.state !== "WaitingHuman") {
        return { ok: false, guard: "attempt.state == Executing || WaitingHuman", theorem: "T7.4" };
      }
      if (ev.work_item_id !== undefined) {
        if (a.work_id !== null && ev.work_item_id !== a.work_id) {
          return { ok: false, guard: "AdoptNonCode work_item_id matches attempt work_id", theorem: "T1" };
        }
        a.work_id = ev.work_item_id;
      }
      if (ev.completion_kind !== "NonCodeDecision") return { ok: false, guard: "completion_kind == NonCodeDecision", theorem: "T1.4" };
      if (ev.dirty === true || ev.clean_snapshot === false) {
        return { ok: false, guard: "clean snapshot required for NonCodeDecision", theorem: "T7.4" };
      }
      if (typeof ev.base_tree_oid !== "string" || ev.base_tree_oid.trim().length === 0 ||
          typeof ev.candidate_tree_oid !== "string" || ev.candidate_tree_oid.trim().length === 0 ||
          ev.base_tree_oid !== ev.candidate_tree_oid) {
        return { ok: false, guard: "tree_oid(candidate) == tree_oid(base) (zero diff)", theorem: "T7.4" };
      }
      if (a.cand_tree_oid !== null && ev.candidate_tree_oid !== a.cand_tree_oid) {
        return { ok: false, guard: "adopted candidate_tree_oid matches submitted candidate_tree_oid", theorem: "T7.4" };
      }
      if (a.base_tree_oid !== null && ev.base_tree_oid !== a.base_tree_oid) {
        return { ok: false, guard: "adopted base_tree_oid matches recorded base_tree_oid", theorem: "T7.4" };
      }
      if (ev.new_oid !== undefined && ev.new_oid !== s.expected_head) {
        return { ok: false, guard: "HEAD_post == HEAD_pre (adoption never moves a ref)", theorem: "T7.4" };
      }
      const rejected = electWinner(s, ev.attempt_id, "NonCodeDecision", eventTxId(ev));
      if (rejected) return rejected;
      a.state = "Integrated";
      if (ev.state_revision_to !== undefined) a.rev = ev.state_revision_to;
      releaseTree(s, a);
      return { ok: true, next: s };
    }
    case "RecordDeferredLaunch": {
      const w = ensureWork(s, ev.work_item_id);
      if (w.deferred_phase !== null) return { ok: false, guard: "deferred launch recorded at most once per work item", theorem: "T8.3" };
      if (!Number.isInteger(ev.candidate_count) || ev.candidate_count < 1) {
        return { ok: false, guard: "candidate_count >= 1 at RecordDeferredLaunch", theorem: "F02" };
      }
      w.deferred_phase = "Pending";
      w.candidate_count = ev.candidate_count;
      return { ok: true, next: s };
    }
    case "ClaimDeferredLaunch": {
      const w = ensureWork(s, ev.work_item_id);
      if (w.deferred_phase !== "Pending") return { ok: false, guard: "deferred_phase == Pending (claim at most once)", theorem: "T8.3" };
      if (ev.runnable !== true) return { ok: false, guard: "Runnable(w) at claim", theorem: "T1.4" };
      if (ev.candidate_count !== undefined && ev.candidate_count !== w.candidate_count) {
        return { ok: false, guard: "claim candidate_count matches recorded candidate_count", theorem: "F02" };
      }
      const required = w.candidate_count;
      if (ev.spawn_budget_remaining !== undefined && ev.spawn_budget_remaining < required) {
        return { ok: false, guard: "spawn_budget_remaining >= candidate_count at claim", theorem: "F02" };
      }
      if (s.attempts[ev.attempt_id]) return { ok: false, guard: "claimed attempt id is freshly allocated", theorem: "F03" };
      w.deferred_phase = "Launched";
      const a = newAttempt();
      a.work_id = ev.work_item_id;
      a.deferred = true;
      a.epoch = ev.attempt_epoch ?? 1;
      s.attempts[ev.attempt_id] = a;
      return { ok: true, next: s };
    }
    case "DispatchDeferredAttempt": {
      const a = s.attempts[ev.attempt_id];
      if (!a || !a.deferred) return { ok: false, guard: "attempt was created by a deferred launch claim", theorem: "T8.3" };
      if (a.dispatches !== 0) return { ok: false, guard: "dispatch_count == 0 (physical dispatch at most once)", theorem: "T8.3" };
      if (a.state !== "Queued") return { ok: false, guard: "attempt.state == Queued", theorem: "T8.3" };
      if (a.tree_id !== null) return { ok: false, guard: "attempt holds no lease before dispatch", theorem: "T8.3" };
      a.dispatches = 1;
      return { ok: true, next: s };
    }
    case "AttentionRaised": {
      const a = s.attempts[ev.attempt_id];
      if (!a) return { ok: false, guard: "attempt exists", theorem: "T9.5" };
      if (TERMINAL_STATES.has(a.state)) return { ok: false, guard: "!Terminal(a) when raising attention", theorem: "T9.5" };
      if (typeof ev.dedupe_key !== "string" || ev.dedupe_key.length === 0) {
        return { ok: false, guard: "dedupe_key present", theorem: "T9.5" };
      }
      s.open_attn[`${ev.attempt_id}|${ev.dedupe_key}`] = true;
      return { ok: true, next: s };
    }
    case "AttentionResolved": {
      // 幂等：键不存在时不产生变化
      delete s.open_attn[`${ev.attempt_id}|${ev.dedupe_key}`];
      return { ok: true, next: s };
    }
    default:
      return { ok: false, guard: `unknown action_name: ${act}`, theorem: "V01" };
  }
}

// T9.5: at the end of the trace, a terminal attempt must own no open attention item.
function finalCheck(state) {
  for (const key of Object.keys(state.open_attn)) {
    const aid = key.split("|")[0];
    const a = state.attempts[aid];
    if (a && TERMINAL_STATES.has(a.state)) {
      return { ok: false, guard: "Terminal(a) => open_attentions(a) == {}", theorem: "T9.5" };
    }
  }
  // v4 合法终点：每个尝试已结束（验证合并、非合并完结、返回、失败、取消），
  // 或者停在 WaitingHuman 并且收件箱可见（含中断暂挂）。
  if (state.schema >= 4) {
    for (const [aid, a] of Object.entries(state.attempts)) {
      if (TERMINAL_STATES.has(a.state)) continue;
      const prefix = isInterrupted(a) ? `${aid}|interrupted:${a.interruption.id}` : `${aid}|`;
      const visible = Object.keys(state.open_attn).some((k) => k.startsWith(prefix));
      if (a.state !== "WaitingHuman" || !visible) {
        return { ok: false, guard: "legal v4 endpoint: terminal, or WaitingHuman and visible in the inbox", theorem: "T5" };
      }
    }
  }
  return { ok: true };
}

export function validateTraceFile(filePath) {
  const raw = fs.readFileSync(filePath, "utf8").trim();
  const events = raw.split(/\r?\n/).filter(Boolean).map((line) => JSON.parse(line));
  let states = initialStates();
  for (let i = 0; i < events.length; i++) {
    const ev = events[i];
    const nextStates = [];
    let lastErr = null;
    for (const st of states) {
      const res = stepState(st, ev);
      if (res.ok) nextStates.push(res.next);
      else lastErr = res;
    }
    if (nextStates.length === 0) {
      return {
        valid: false,
        file: path.basename(filePath),
        first_invalid_event: i + 1,
        seq_id: ev.seq_id,
        observed_action: ev.action_name,
        failed_guard: lastErr?.guard ?? "unknown",
        related_theorem_id: lastErr?.theorem ?? "unknown",
      };
    }
    states = nextStates;
  }
  // 终态闭环检查：至少 1 个候选状态通过才算合法
  let finalErr = null;
  const anyFinalOk = states.some((st) => {
    const res = finalCheck(st);
    if (!res.ok) finalErr = res;
    return res.ok;
  });
  if (!anyFinalOk) {
    const last = events[events.length - 1];
    return {
      valid: false,
      file: path.basename(filePath),
      first_invalid_event: events.length,
      seq_id: last?.seq_id,
      observed_action: "<end-of-trace>",
      failed_guard: finalErr?.guard ?? "unknown",
      related_theorem_id: finalErr?.theorem ?? "unknown",
    };
  }
  return { valid: true, file: path.basename(filePath), events: events.length };
}

function collectJsonl(dir) {
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir).filter((f) => f.endsWith(".jsonl")).sort().map((f) => path.join(dir, f));
}

// A05: 读取每条非法样本的预期拒绝原因
function loadExpectations(dir) {
  const p = path.join(dir, "expected.json");
  if (!fs.existsSync(p)) return null;
  return JSON.parse(fs.readFileSync(p, "utf8"));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const validDirs = [process.argv[2], process.argv[4]].filter(Boolean);
  const invalidDir = process.argv[3];
  let failed = false;
  let validCount = 0;
  let caughtCount = 0;

  for (const d of validDirs) {
    for (const f of collectJsonl(d)) {
      const r = validateTraceFile(f);
      if (!r.valid) {
        console.error("FAIL [expected VALID]:", JSON.stringify(r));
        failed = true;
      } else {
        validCount += 1;
        console.log("PASS [valid]:", r.file, `(${r.events} events)`);
      }
    }
  }
  if (invalidDir) {
    const expectations = loadExpectations(invalidDir);
    if (!expectations) {
      console.error(`FAIL: missing ${path.join(invalidDir, "expected.json")} (A05 requires an expected rejection reason per invalid sample)`);
      failed = true;
    }
    const seen = new Set();
    for (const f of collectJsonl(invalidDir)) {
      const r = validateTraceFile(f);
      const name = path.basename(f);
      seen.add(name);
      if (r.valid) {
        console.error("FAIL [expected INVALID]:", r.file);
        failed = true;
        continue;
      }
      const exp = expectations ? expectations[name] : undefined;
      if (!exp) {
        console.error("FAIL [no expectation listed in expected.json]:", name);
        failed = true;
        continue;
      }
      const theoremOk = r.related_theorem_id === exp.theorem;
      const eventOk = r.first_invalid_event === exp.event;
      const guardOk = typeof exp.guard_contains === "string" && r.failed_guard.includes(exp.guard_contains);
      if (!theoremOk || !eventOk || !guardOk) {
        console.error(
          "FAIL [rejected for the WRONG reason]:", name,
          `expected event#${exp.event} [${exp.theorem}] guard~"${exp.guard_contains}"`,
          `but got event#${r.first_invalid_event} (${r.observed_action}) [${r.related_theorem_id}] ${r.failed_guard}`,
        );
        failed = true;
        continue;
      }
      caughtCount += 1;
      console.log("CAUGHT [expected invalid]:", r.file, `-> event#${r.first_invalid_event} (${r.observed_action}) [${r.related_theorem_id}] ${r.failed_guard}`);
    }
    if (expectations) {
      for (const name of Object.keys(expectations)) {
        if (!seen.has(name)) {
          console.error("FAIL [expectation without sample file]:", name);
          failed = true;
        }
      }
    }
  }
  console.log(`TRACE SUMMARY: ${validCount} valid accepted, ${caughtCount} invalid caught for the expected reason`);
  process.exit(failed ? 1 : 0);
}
