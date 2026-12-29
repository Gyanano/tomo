#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "============================================================"
echo "ADE Phase 0 Tier-B Complete Mathematical Proof & Gate Runner"
echo "============================================================"

# [v2.1 / A05] Negative checks never accept "any non-zero exit code".
# Every mutation and every invalid trace must fail with its EXPECTED signature:
#   - Quint: the run is given the expected invariant name and must print the violation marker.
#   - TLC:   the output must contain the exact expected line (invariant name / deadlock / temporal).
#   - Trace: the validator must reject each sample for the theorem, event and guard in expected.json.
# A syntax error, a missing name or a tool crash therefore fails the gate instead of passing it.

fail() {
  echo "ERROR: $1" >&2
  if [[ -n "${2:-}" && -f "${2:-}" ]]; then
    echo "------- captured tool output ($2) -------" >&2
    cat "$2" >&2
    echo "------------------------------------------" >&2
  fi
  exit 1
}

# [0/7] Architecture boundary guard: strictly 6 approved crates + acyclic dependency DAG
CRATE_DIRS="$(find crates -mindepth 1 -maxdepth 1 -type d -exec basename {} \; | sort | tr '\n' ' ')"
EXPECTED_DIRS="ade-harness ade-kernel ade-policy ade-projector ade-proto ade-workspace "
if [[ "$CRATE_DIRS" != "$EXPECTED_DIRS" ]]; then
  echo "ARCHITECTURE VIOLATION: unexpected crate dirs: '$CRATE_DIRS' (expected '$EXPECTED_DIRS')" >&2
  exit 1
fi
if grep -v '^name =' crates/ade-projector/Cargo.toml | grep -qE 'ade-(kernel|policy|workspace|harness)'; then
  echo "ARCHITECTURE VIOLATION: ade-projector must depend ONLY on ade-proto" >&2
  exit 1
fi
for c in ade-policy ade-workspace ade-harness; do
  if grep -v '^name =' "crates/${c}/Cargo.toml" | grep -qE 'ade-(kernel|policy|workspace|harness|projector)'; then
    echo "ARCHITECTURE VIOLATION: ${c} must depend ONLY on ade-proto among workspace crates" >&2
    exit 1
  fi
done
echo "[0/7] Architecture boundary guard OK (6 crates, acyclic DAG, ade-projector isolated)"

CACHE_DIR="${ADE_PHASE0_TOOLS_DIR:-$HOME/.cache/ade-phase0-tools}"
QUINT="$CACHE_DIR/quint-node/node_modules/.bin/quint"
JAVA="/opt/homebrew/opt/openjdk/bin/java"
JAR="$CACHE_DIR/tla2tools.jar"
LAKE="$HOME/.elan/bin/lake"

[[ -x "$QUINT" && -s "$JAR" && -x "$JAVA" ]] || bash specs/scripts/ensure-tools.sh
[[ -x "$LAKE" ]] || { echo "ERROR: Lean 4 / lake not found at $LAKE" >&2; exit 1; }
command -v cargo-kani >/dev/null 2>&1 || { echo "ERROR: cargo-kani not found" >&2; exit 1; }

META="$(mktemp -d)"
trap 'rm -rf "$META"; rm -f specs/tla/*_TTrace_*.tla specs/tla/*_TTrace_*.bin specs/traces/*_TTrace_*.tla specs/traces/*_TTrace_*.bin' EXIT

echo "[1/7] Lean 4 Unbounded Machine-Checked Proofs (zero sorryAx / zero custom axioms)"
LEAN_OUT="$(cd specs/lean && "$LAKE" build 2>&1)" || { echo "$LEAN_OUT" >&2; fail "Lean 4 build failed"; }
echo "$LEAN_OUT" | grep -E 'Build completed' || fail "Lean 4 build did not report completion"
# Re-elaborate the audit module directly so the axiom footprint is printed on every run
# (a cached build may not replay `#print axioms` output).
AUDIT_FILE="specs/lean/ADEProofs/Audit.lean"
AUDIT_OUT="$(cd specs/lean && "$LAKE" env lean ADEProofs/Audit.lean 2>&1)" || { echo "$AUDIT_OUT" >&2; fail "Lean 4 axiom audit failed to elaborate"; }
echo "$AUDIT_OUT" | grep -E 'depends on axioms|does not depend on any axioms' || true
if echo "$LEAN_OUT$AUDIT_OUT" | grep -q 'sorryAx'; then
  fail "sorryAx detected in Lean 4 proof axioms!"
fi
if echo "$LEAN_OUT" | grep -qE "declaration uses 'sorry'"; then
  fail "a Lean 4 declaration uses 'sorry'!"
fi
EXPECTED_AUDITS="$(grep -c '^#print axioms' "$AUDIT_FILE" || true)"
ACTUAL_AUDITS="$(echo "$AUDIT_OUT" | grep -cE 'depends on axioms|does not depend on any axioms' || true)"
if [[ "$EXPECTED_AUDITS" -eq 0 || "$EXPECTED_AUDITS" != "$ACTUAL_AUDITS" ]]; then
  fail "axiom audit count mismatch: Audit.lean lists $EXPECTED_AUDITS theorems, Lean reported $ACTUAL_AUDITS"
fi
# Whitelist: only the 3 standard Lean 4 axioms may appear. Any other name is a custom axiom.
AXIOMS_USED="$(echo "$AUDIT_OUT" | tr '\n' ' ' | grep -oE 'depends on axioms: \[[^]]*\]' | sed -E 's/depends on axioms: \[//; s/\]//' | tr ',' '\n' | tr -d ' ' | sort -u | grep -v '^$' || true)"
for ax in $AXIOMS_USED; do
  case "$ax" in
    propext|Classical.choice|Quot.sound) ;;
    *) fail "non-standard axiom '$ax' detected in Lean 4 proofs!" ;;
  esac
done
echo "  PASS: Zero sorryAx and zero custom axioms across all $ACTUAL_AUDITS audited Lean 4 theorems"

echo "[2/7] Quint M1-M5 + 36 guard-deletion mutations (expected invariant name checked)"
for f in m1_orchestration m2_lease_resources_recovery m3_auth_and_effects m4_merge_and_projection m5_cross_domain_regression; do
  "$QUINT" typecheck "specs/quint/${f}.qnt"
  out="$META/quint_test_${f}.out"
  "$QUINT" test "specs/quint/${f}.qnt" --match='test_.*' >"$out" 2>&1 || fail "Quint tests failed for ${f}" "$out"
  if grep -qE '(^|[^0-9])[1-9][0-9]* failing' "$out"; then
    fail "Quint reported failing tests for ${f}" "$out"
  fi
  grep -qE '[1-9][0-9]* passing' "$out" || fail "Quint reported no passing test for ${f}" "$out"
  grep -E 'passing|failing' "$out" | tail -n 1
  inv="inv_all"
  [[ "$f" == "m5_cross_domain_regression" ]] && inv="inv_cross_domain_all"
  out="$META/quint_run_${f}.out"
  "$QUINT" run "specs/quint/${f}.qnt" --invariant="$inv" --max-steps=25 --max-samples=2000 --verbosity=1 >"$out" 2>&1 || fail "Quint invariant $inv violated or run failed for ${f}" "$out"
  tail -n 2 "$out"
done
"$QUINT" typecheck specs/quint/mutations.qnt
# "<module>:<expected invariant name>"
QUINT_MUTATIONS=(
  "mut_1_gc_drop_live_writer:inv"
  "mut_2_artifact_overwrite:inv"
  "mut_3_token_drop_req_epoch:inv"
  "mut_4_parent_ratchet_no_meet:inv"
  "mut_5_scoped_grant_forbidden:inv"
  "mut_6_v1_zero_verify_merge:inv"
  "mut_7_unknown_blind_retry:inv"
  "mut_8_projector_drop_dedup:inv"
  "mut_9_adopt_with_diff:inv_t7_noncode_adoption_zero_diff"
  "mut_10_deferred_relaunch_active:inv_t8_deferred_once"
  "mut_11_taint_dropped:inv_t4_taint_monotone"
  "mut_12_sibling_cancel_no_resolve:inv_t9_attention_closure"
  "mut_13_stale_repo_instance:inv_t4_repo_instance_bound"
  "mut_14_deps_miss_protected:inv_policy_deps_sound"
  "mut_15_revoke_keeps_rule_digest:inv_t4_revoked_rule_never_allows"
  "mut_16_rule_create_invalidates_unrelated:inv_rule_create_preserves_unrelated"
  "mut_17_resume_not_owner:inv_t5_resume_authorized"
  "mut_18_resume_with_unknown_effect:inv_t5_resume_no_unresolved_effect"
  "mut_19_resume_closes_approval:inv_t5_resume_keeps_approval"
  "mut_20_resume_skips_backoff:inv_t6_resume_backoff"
  "mut_21_interrupt_cancels_sibling:inv_t5_interrupt_frame"
  "mut_22_resume_reads_reason:inv_t5_resume_reason_independent"
  "mut_23_yield_no_object:inv_t5_yield_has_object"
  "mut_24_rule_without_presence:inv_t4_rule_presence"
  "mut_25_taint_uses_unacked_grant:inv_t4_grant_taint_ack"
  "mut_26_human_answer_mints_authority:inv_t4_answer_keeps_authorization"
  "mut_27_tainted_policy_complete:inv_t1_policy_complete_trusted"
  "mut_28_multi_candidate_complete:inv_t1_policy_complete_single"
  "mut_29_background_human_event:inv_t4_human_bound_to_command"
  "mut_30_continue_no_charge:inv_t6_turns_charged"
  "mut_31_recovery_resets_budget:inv_t6_recovery_budget_bound"
  "mut_32_revoked_intent_dispatch:inv_t4_source_valid_at_dispatch"
  "mut_33_enqueue_only_check:inv_t7_auto_merge_cas_guard"
  "mut_34_reverify_budget_reset:inv_t5_reverify_bounded"
  "mut_35_soft_pref_changes_tiers:inv_t4_soft_pref_noninterference"
  "mut_36_partial_batch_spawn:inv_t3_spawn_workers_atomic"
)
QUINT_CAUGHT=0
for pair in "${QUINT_MUTATIONS[@]}"; do
  m="${pair%%:*}"; inv="${pair##*:}"
  out="$META/quint_${m}.out"
  # The module must define the expected invariant by name; otherwise the run below would fail
  # with a name-resolution error, which must not be mistaken for a caught mutation.
  if ! awk -v mod="$m" '
        $1 == "module" { inmod = ($2 == mod) }
        inmod { print }
      ' specs/quint/mutations.qnt | grep -qE "^[[:space:]]*val[[:space:]]+${inv}[[:space:]]*="; then
    fail "Quint mutation $m does not define the expected invariant '$inv'"
  fi
  if "$QUINT" run specs/quint/mutations.qnt --main="$m" --invariant="$inv" --max-steps=5 --max-samples=50 --verbosity=1 >"$out" 2>&1; then
    fail "Quint mutation $m unexpectedly passed (invariant $inv was not violated)!" "$out"
  fi
  if ! grep -qE '\[violation\]|[Ii]nvariant violated' "$out"; then
    fail "Quint mutation $m exited non-zero WITHOUT an invariant-violation signature (tool or syntax error?)" "$out"
  fi
  QUINT_CAUGHT=$((QUINT_CAUGHT + 1))
  echo "  CAUGHT: $m -> invariant '$inv' violated"
done
[[ "$QUINT_CAUGHT" -eq 36 ]] || fail "expected 36 Quint mutations caught, got $QUINT_CAUGHT"

echo "[3/7] Thickened TLC M1-M5 Exhaustive BFS + Weak-Fairness Liveness + 16 negative mutations (expected signature checked)"
for pair in \
  "M1_Orchestration:M1_Orchestration.cfg" \
  "M2_Resources_Recovery:M2_Resources_Recovery.cfg" \
  "M3_Auth_Effects:M3_Auth_Effects.cfg" \
  "M4_Merge_Projection:M4_Merge_Projection.cfg" \
  "M5_CrossDomain:M5_CrossDomain.cfg"; do
  mod="${pair%%:*}"; cfg="${pair##*:}"
  out="$META/${mod}.out"
  "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -cleanup -metadir "$META/$mod" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" >"$out" 2>&1 || fail "TLC failed for $cfg" "$out"
  grep -q 'Model checking completed. No error has been found.' "$out" || fail "TLC did not report a clean completion for $cfg" "$out"
  echo "  PASS $cfg: $(grep -E 'states generated' "$out" | tail -n 1)"
done
# "<module>|<cfg>|<expected output signature (extended regex)>"
TLC_MUTATIONS=(
  "M2_Resources_Recovery|M2_Mut_ParentHoldsSlot.cfg|Invariant InvWaitingReleasesSlot is violated"
  "M2_Resources_Recovery|M2_Mut_ReverseLockOrder.cfg|Deadlock reached"
  "M2_Resources_Recovery|M2_Mut_Infinite429.cfg|Temporal propert(y|ies) .*violated"
  "M2_Resources_Recovery|M2_Mut_GcDropLiveWriter.cfg|Invariant InvSafeGC is violated"
  "M3_Auth_Effects|M3_Mut_RetryUnknown.cfg|Invariant InvExternalAtMostOnce is violated"
  "M3_Auth_Effects|M3_Mut_CrossReqReplay.cfg|Invariant InvNoCrossReqReplay is violated"
  "M4_Merge_Projection|M4_Mut_ZeroVerify.cfg|Invariant InvNoZeroVerify is violated"
  "M4_Merge_Projection|M4_Mut_CandidateSwap.cfg|Invariant InvNoCandidateSwap is violated"
  "M1_Orchestration|M1_Mut_ResumeNotOwner.cfg|Invariant InvResumeAuthorized is violated"
  "M1_Orchestration|M1_Mut_YieldNoObject.cfg|Invariant InvYieldHasObject is violated"
  "M2_Resources_Recovery|M2_Mut_ResumeNoBackoff.cfg|Invariant InvResumeBackoff is violated"
  "M2_Resources_Recovery|M2_Mut_RecoveryResetsBudget.cfg|Invariant InvRecoveryBudgetBound is violated"
  "M3_Auth_Effects|M3_Mut_RevokedIntentDispatch.cfg|Invariant InvSourceValidAtDispatch is violated"
  "M3_Auth_Effects|M3_Mut_DepsIgnored.cfg|Invariant InvGrantDepsValid is violated"
  "M4_Merge_Projection|M4_Mut_EnqueueOnlyCheck.cfg|Invariant InvAutoMergeCasGuard is violated"
  "M4_Merge_Projection|M4_Mut_ReverifyBudgetReset.cfg|Temporal propert(y|ies) .*violated"
)
TLC_CAUGHT=0
for triple in "${TLC_MUTATIONS[@]}"; do
  mod="${triple%%|*}"; rest="${triple#*|}"; cfg="${rest%%|*}"; sig="${rest#*|}"
  out="$META/${cfg}.out"
  if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/${cfg}" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" >"$out" 2>&1; then
    fail "TLC mutation $cfg unexpectedly passed!" "$out"
  fi
  if ! grep -qE "$sig" "$out"; then
    fail "TLC mutation $cfg failed WITHOUT the expected signature '$sig' (wrong invariant, parse error or tool error?)" "$out"
  fi
  TLC_CAUGHT=$((TLC_CAUGHT + 1))
  echo "  CAUGHT: $cfg -> $(grep -E "$sig" "$out" | head -n 1)"
done
[[ "$TLC_CAUGHT" -eq 16 ]] || fail "expected 16 TLC mutations caught, got $TLC_CAUGHT"

echo "[4/7] Kani / CBMC Symbolic Model Checking (20 harnesses)"
KANI_OUT="$META/kani.out"
(cd specs/rust-verify && cargo kani) >"$KANI_OUT" 2>&1 || fail "cargo kani failed" "$KANI_OUT"
grep -E 'Checking harness|0 of [0-9]+ failed|VERIFICATION:- |Verification Time:|Complete - ' "$KANI_OUT" || true
grep -q 'Complete - 20 successfully verified harnesses, 0 failures, 20 total' "$KANI_OUT" || fail "Kani did not report 20 of 20 harnesses verified" "$KANI_OUT"
for h in specialist_spawn_no_escalation trust_taint_fold_is_lower_bound sandbox_tier_join_ge_floor offered_tiers_exact_for_all_class_sets deps_digest_preimage_sound_and_framed owns_exact_and_zero_privilege resume_backoff_no_overflow presence_evidence_bound_and_single_use; do
  grep -qE "Checking harness .*${h}" "$KANI_OUT" || fail "Kani harness $h did not run" "$KANI_OUT"
done

echo "[5/7] Rust Exhaustive + proptest + 10 fault cutpoints + 18 trybuild compile-fail"
RUST_TRACES="$META/rust-traces"
(cd specs/rust-verify && ADE_RUST_TRACE_OUT="$RUST_TRACES" cargo test --offline --color=never)

echo "[6/7] Trace Validation (Node set-based validator + TLC TraceCheck, expected rejection reason checked)"
node specs/traces/trace_validator.mjs specs/traces/samples/valid specs/traces/samples/invalid "$RUST_TRACES"
# Valid traces: TLC must reach cursor = Len(Trace), reported as a violation of InvTraceNotComplete.
for cfg in TLA_TraceCheck_Valid.cfg TLA_TraceCheck_ValidV3.cfg TLA_TraceCheck_ValidV4.cfg; do
  out="$META/${cfg}.out"
  if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/${cfg}" -config "specs/traces/$cfg" specs/traces/TLA_TraceCheck.tla >"$out" 2>&1; then
    fail "TLC valid trace ($cfg) unexpectedly failed to reach cursor=Len(Trace)!" "$out"
  fi
  grep -q 'Invariant InvTraceNotComplete is violated' "$out" || fail "TLC valid trace ($cfg) failed WITHOUT the expected InvTraceNotComplete signature" "$out"
  echo "  PASS: TLC valid trace reached cursor=Len(Trace) ($cfg)"
done
# Invalid traces: TLC must finish cleanly without ever reaching the end of the trace.
for cfg in TLA_TraceCheck_Invalid.cfg TLA_TraceCheck_InvalidV3.cfg TLA_TraceCheck_InvalidV4.cfg; do
  out="$META/${cfg}.out"
  "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/${cfg}" -config "specs/traces/$cfg" specs/traces/TLA_TraceCheck.tla >"$out" 2>&1 || fail "TLC invalid trace ($cfg) was not blocked cleanly" "$out"
  grep -q 'Model checking completed. No error has been found.' "$out" || fail "TLC invalid trace ($cfg) did not report a clean completion" "$out"
  echo "  PASS: TLC invalid trace blocked before completion ($cfg)"
done

echo "[7/7] Real Local Adversarial Probes (G10)"
bash specs/probes/run_probes.sh

echo "============================================================"
echo "PHASE 0 TIER-B MATHEMATICAL PROOF SUITE: ALL 7 STAGES PASSED"
echo "============================================================"
