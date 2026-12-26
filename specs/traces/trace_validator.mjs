#!/usr/bin/env node
// ADE Phase 0 Trace Refinement Validator (G9)
// Implements set-based prefix checking R0 -> Ri+1 over canonical JSONL traces.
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

function clone(obj) {
  return JSON.parse(JSON.stringify(obj));
}

function initialStates() {
  return [
    {
      attempts: {}, // attempt_id -> { state, epoch, rev, base_oid, cand_oid, verified_base, verified_cand, verify_outcome, tree_id, fence }
      trees: {},    // tree_id -> { owner, live_writers, generation }
      tokens: {},   // token_id -> { attempt_id, epoch, request_id, policy_rev, spent }
      effects: {},  // effect_id -> { phase, dispatch_count, ext_count }
      proj_cursor: 0,
      proj_sum: 0,
      expected_head: "h0",
    },
  ];
}

function ensureAttempt(s, aid) {
  if (!s.attempts[aid]) {
    s.attempts[aid] = {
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
    };
  }
  return s.attempts[aid];
}

function ensureTree(s, tid) {
  if (!s.trees[tid]) {
    s.trees[tid] = { owner: null, live_writers: 0, generation: 0 };
  }
  return s.trees[tid];
}

function stepState(state, ev) {
  const s = clone(state);
  const act = ev.action_name;

  // 允许隐藏的 τ 动作（纯读面心跳/视图刷新）
  if (act === "HeartbeatOk" || act === "ViewRefresh") {
    return { ok: true, next: s };
  }

  switch (act) {
    case "AcquireLease": {
      const a = ensureAttempt(s, ev.attempt_id);
      const t = ensureTree(s, ev.tree_id);
      if (a.state !== "Queued") return { ok: false, guard: "attempt.state == Queued", theorem: "T1/T2" };
      if (t.owner !== null || t.live_writers > 0) return { ok: false, guard: "tree free & live_writers == 0", theorem: "T2" };
      if (ev.fencing_token <= t.generation) return { ok: false, guard: "fencing_token > prev_generation", theorem: "T2" };
      t.owner = ev.attempt_id;
      t.live_writers = 1;
      t.generation = ev.fencing_token;
      a.state = "Executing";
      a.epoch = ev.attempt_epoch;
      a.tree_id = ev.tree_id;
      a.fence = ev.fencing_token;
      a.base_oid = ev.base_oid;
      a.verified_base = null;
      a.verified_cand = null;
      a.verify_outcome = null;
      a.rev = ev.state_revision_to;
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
      s.effects[ev.effect_id] = { phase: "Intent", dispatch_count: 0, ext_count: 0 };
      return { ok: true, next: s };
    }
    case "UseScopedGrant": {
      if (FORBIDDEN_SCOPED.has(ev.action_class)) {
        return { ok: false, guard: "!FORBIDDEN_SCOPED.contains(action_class)", theorem: "T4" };
      }
      s.effects[ev.effect_id] = { phase: "Intent", dispatch_count: 0, ext_count: 0 };
      return { ok: true, next: s };
    }
    case "SubmitCandidate": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (ev.attempt_epoch !== a.epoch) return { ok: false, guard: "attempt_epoch == current_epoch", theorem: "F33" };
      // Allow initial submission from Executing OR CAS-reverify re-submission from ReadyToMerge
      // (invalidating prior verified credentials so a fresh VerifyPassed is mandatory before CAS).
      if (a.state !== "Executing" && a.state !== "ReadyToMerge") {
        return { ok: false, guard: "attempt.state == Executing || ReadyToMerge", theorem: "T7" };
      }
      a.state = "Verifying";
      a.cand_oid = ev.candidate_oid;
      a.verified_base = null;
      a.verified_cand = null;
      a.verify_outcome = null;
      a.rev = ev.state_revision_to;
      return { ok: true, next: s };
    }
    case "VerifyPassed": {
      const a = ensureAttempt(s, ev.attempt_id);
      if (a.state !== "Verifying") return { ok: false, guard: "attempt.state == Verifying", theorem: "T7" };
      if (ev.verify_outcome !== "Passed") return { ok: false, guard: "verify_outcome == Passed", theorem: "T7" };
      if (ev.candidate_oid !== a.cand_oid) return { ok: false, guard: "verified candidate matches submitted", theorem: "T7" };
      a.state = "ReadyToMerge";
      a.verify_outcome = "Passed";
      a.verified_base = ev.base_oid;
      a.verified_cand = ev.verified_oid;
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
      if (a.state !== "ReadyToMerge") return { ok: false, guard: "attempt.state == ReadyToMerge", theorem: "T7" };
      if (a.verify_outcome !== "Passed") return { ok: false, guard: "verify_outcome == Passed (no zero-verify merge)", theorem: "T7" };
      if (ev.old_oid !== a.verified_base) return { ok: false, guard: "old_oid == verified_base", theorem: "T7" };
      if (ev.new_oid !== a.verified_cand) return { ok: false, guard: "new_oid == verified_cand (no candidate swap)", theorem: "T7" };
      a.state = "Integrated";
      a.rev = ev.state_revision_to;
      s.expected_head = ev.new_oid;
      if (a.tree_id !== null && s.trees[a.tree_id]) {
        s.trees[a.tree_id].owner = null;
        s.trees[a.tree_id].live_writers = 0;
      }
      return { ok: true, next: s };
    }
    case "DispatchEffect": {
      const ef = s.effects[ev.effect_id];
      if (!ef) return { ok: false, guard: "effect exists", theorem: "T8" };
      if (ef.phase !== "Intent") return { ok: false, guard: "effect.phase == Intent (never blind-retry Unknown)", theorem: "T8" };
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
    default:
      return { ok: false, guard: `unknown action_name: ${act}`, theorem: "V01" };
  }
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
  return { valid: true, file: path.basename(filePath), events: events.length };
}

function collectJsonl(dir) {
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir).filter((f) => f.endsWith(".jsonl")).sort().map((f) => path.join(dir, f));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const validDirs = [process.argv[2], process.argv[4]].filter(Boolean);
  const invalidDir = process.argv[3];
  let failed = false;

  for (const d of validDirs) {
    for (const f of collectJsonl(d)) {
      const r = validateTraceFile(f);
      if (!r.valid) {
        console.error("FAIL [expected VALID]:", JSON.stringify(r));
        failed = true;
      } else {
        console.log("PASS [valid]:", r.file, `(${r.events} events)`);
      }
    }
  }
  if (invalidDir) {
    for (const f of collectJsonl(invalidDir)) {
      const r = validateTraceFile(f);
      if (r.valid) {
        console.error("FAIL [expected INVALID]:", r.file);
        failed = true;
      } else {
        console.log("CAUGHT [expected invalid]:", r.file, `-> event#${r.first_invalid_event} (${r.observed_action}) [${r.related_theorem_id}] ${r.failed_guard}`);
      }
    }
  }
  process.exit(failed ? 1 : 0);
}
