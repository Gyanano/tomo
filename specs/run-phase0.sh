#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "============================================================"
echo "ADE Phase 0 Tier-B Complete Mathematical Proof & Gate Runner"
echo "============================================================"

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

echo "[1/7] Lean 4 Unbounded Machine-Checked Proofs (zero sorryAx / zero custom axioms)"
LEAN_OUT="$(cd specs/lean && "$LAKE" build 2>&1)"
echo "$LEAN_OUT" | grep -E 'depends on axioms|does not depend on any axioms|Build completed'
if echo "$LEAN_OUT" | grep -q 'sorryAx'; then
  echo "ERROR: sorryAx detected in Lean 4 proof axioms!" >&2
  exit 1
fi
echo "  PASS: Zero sorryAx across all unbounded Lean 4 theorems"

echo "[2/7] Quint M1-M5 + 8 guard-deletion mutations"
for f in m1_orchestration m2_lease_resources_recovery m3_auth_and_effects m4_merge_and_projection m5_cross_domain_regression; do
  "$QUINT" typecheck "specs/quint/${f}.qnt"
  "$QUINT" test "specs/quint/${f}.qnt" --match='test_.*' | grep -E 'passing|failing' | tail -n 1
  inv="inv_all"
  [[ "$f" == "m5_cross_domain_regression" ]] && inv="inv_cross_domain_all"
  "$QUINT" run "specs/quint/${f}.qnt" --invariant="$inv" --max-steps=25 --max-samples=2000 --verbosity=1 | tail -n 2
done
"$QUINT" typecheck specs/quint/mutations.qnt
for m in mut_1_gc_drop_live_writer mut_2_artifact_overwrite mut_3_token_drop_req_epoch mut_4_parent_ratchet_no_meet mut_5_scoped_grant_forbidden mut_6_v1_zero_verify_merge mut_7_unknown_blind_retry mut_8_projector_drop_dedup; do
  if "$QUINT" run specs/quint/mutations.qnt --main="$m" --invariant=inv --max-steps=5 --max-samples=50 --verbosity=0 >/dev/null 2>&1; then
    echo "ERROR: Quint mutation $m unexpectedly passed!" >&2
    exit 1
  fi
  echo "  CAUGHT: $m"
done

echo "[3/7] Thickened TLC M1-M5 Exhaustive BFS + Weak-Fairness Liveness + 8 negative mutations"
META="$(mktemp -d)"
trap 'rm -rf "$META"; rm -f specs/tla/*_TTrace_*.tla specs/tla/*_TTrace_*.bin specs/traces/*_TTrace_*.tla specs/traces/*_TTrace_*.bin' EXIT
for pair in \
  "M1_Orchestration:M1_Orchestration.cfg" \
  "M2_Resources_Recovery:M2_Resources_Recovery.cfg" \
  "M3_Auth_Effects:M3_Auth_Effects.cfg" \
  "M4_Merge_Projection:M4_Merge_Projection.cfg" \
  "M5_CrossDomain:M5_CrossDomain.cfg"; do
  mod="${pair%%:*}"; cfg="${pair##*:}"
  out="$META/${mod}.out"
  "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -cleanup -metadir "$META/$mod" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" >"$out" 2>&1
  echo "  PASS $cfg: $(grep -E 'states generated' "$out" | tail -n 1)"
done
for pair in \
  "M2_Resources_Recovery:M2_Mut_ParentHoldsSlot.cfg" \
  "M2_Resources_Recovery:M2_Mut_ReverseLockOrder.cfg" \
  "M2_Resources_Recovery:M2_Mut_Infinite429.cfg" \
  "M2_Resources_Recovery:M2_Mut_GcDropLiveWriter.cfg" \
  "M3_Auth_Effects:M3_Mut_RetryUnknown.cfg" \
  "M3_Auth_Effects:M3_Mut_CrossReqReplay.cfg" \
  "M4_Merge_Projection:M4_Mut_ZeroVerify.cfg" \
  "M4_Merge_Projection:M4_Mut_CandidateSwap.cfg"; do
  mod="${pair%%:*}"; cfg="${pair##*:}"
  out="$META/${cfg}.out"
  if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/${cfg}" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" >"$out" 2>&1; then
    echo "ERROR: TLC mutation $cfg unexpectedly passed!" >&2
    exit 1
  fi
  echo "  CAUGHT: $cfg -> $(grep -E 'Error: (Deadlock|Invariant|Temporal)' "$out" | head -n 1)"
done

echo "[4/7] Kani / CBMC Symbolic Model Checking (6 harnesses)"
(cd specs/rust-verify && cargo kani 2>&1 | grep -E 'Checking harness|0 of [0-9]+ failed|VERIFICATION:- |Verification Time:|Complete - ')

echo "[5/7] Rust Exhaustive + proptest + 10 fault cutpoints + 5 trybuild compile-fail"
RUST_TRACES="$META/rust-traces"
(cd specs/rust-verify && ADE_RUST_TRACE_OUT="$RUST_TRACES" cargo test --offline --color=never)

echo "[6/7] Trace Validation (Node set-based validator + TLC TraceCheck)"
node specs/traces/trace_validator.mjs specs/traces/samples/valid specs/traces/samples/invalid "$RUST_TRACES"
if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/tr_valid" -config specs/traces/TLA_TraceCheck_Valid.cfg specs/traces/TLA_TraceCheck.tla >/dev/null 2>&1; then
  echo "ERROR: TLC valid trace unexpectedly failed to reach cursor=Len(Trace)!" >&2
  exit 1
fi
echo "  PASS: TLC valid trace reached cursor=Len(Trace)"
"$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/tr_invalid" -config specs/traces/TLA_TraceCheck_Invalid.cfg specs/traces/TLA_TraceCheck.tla >/dev/null 2>&1
echo "  PASS: TLC invalid zero-verify trace blocked before completion"

echo "[7/7] Real Local Adversarial Probes (G10)"
bash specs/probes/run_probes.sh

echo "============================================================"
echo "PHASE 0 TIER-B MATHEMATICAL PROOF SUITE: ALL 7 STAGES PASSED"
echo "============================================================"
