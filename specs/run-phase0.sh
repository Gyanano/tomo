#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "=================================================="
echo "ADE Phase 0 Complete Formal Verification Runner"
echo "=================================================="

# Ensure crates/ remains strictly free of business source code
CRATES_FILES="$(find crates -type f | sort)"
if [[ "$CRATES_FILES" != "crates/README.md" ]]; then
  echo "SPEC-FIRST VIOLATION: unexpected files in crates/: $CRATES_FILES" >&2
  exit 1
fi
echo "[0/5] Spec-First guard OK (crates/ contains only README.md)"

CACHE_DIR="${ADE_PHASE0_TOOLS_DIR:-$HOME/.cache/ade-phase0-tools}"
QUINT="$CACHE_DIR/quint-node/node_modules/.bin/quint"
JAVA="/opt/homebrew/opt/openjdk/bin/java"
JAR="$CACHE_DIR/tla2tools.jar"

[[ -x "$QUINT" && -s "$JAR" && -x "$JAVA" ]] || bash specs/scripts/ensure-tools.sh

echo "[1/5] Quint M1-M5 + 8 negative mutations"
for f in m1_orchestration m2_lease_resources_recovery m3_auth_and_effects m4_merge_and_projection m5_cross_domain_regression; do
  "$QUINT" typecheck "specs/quint/${f}.qnt"
  "$QUINT" test "specs/quint/${f}.qnt" --match='test_.*'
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

echo "[2/5] TLC M1-M5 BFS + Weak-Fairness Liveness + 5 negative mutations"
META="$(mktemp -d)"
trap 'rm -rf "$META"; rm -f specs/tla/*_TTrace_*.tla specs/tla/*_TTrace_*.bin specs/traces/*_TTrace_*.tla specs/traces/*_TTrace_*.bin' EXIT
for pair in \
  "M1_Orchestration:M1_Orchestration.cfg" \
  "M2_Resources_Recovery:M2_Resources_Recovery.cfg" \
  "M3_Auth_Effects:M3_Auth_Effects.cfg" \
  "M4_Merge_Projection:M4_Merge_Projection.cfg" \
  "M5_CrossDomain:M5_CrossDomain.cfg"; do
  mod="${pair%%:*}"; cfg="${pair##*:}"
  "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -cleanup -metadir "$META/$mod" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" | grep -E 'Model checking completed|states generated' | tail -n 2
done
for pair in \
  "M2_Resources_Recovery:M2_Mut_ParentHoldsSlot.cfg" \
  "M2_Resources_Recovery:M2_Mut_ReverseLockOrder.cfg" \
  "M2_Resources_Recovery:M2_Mut_Infinite429.cfg" \
  "M3_Auth_Effects:M3_Mut_RetryUnknown.cfg" \
  "M4_Merge_Projection:M4_Mut_ZeroVerify.cfg"; do
  mod="${pair%%:*}"; cfg="${pair##*:}"
  if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/$cfg" -config "specs/tla/$cfg" "specs/tla/${mod}.tla" >/dev/null 2>&1; then
    echo "ERROR: TLC mutation $cfg unexpectedly passed!" >&2
    exit 1
  fi
  echo "  CAUGHT: $cfg"
done

echo "[3/5] Rust Verification Harness (exhaustive + proptest + 10 fault cutpoints + trybuild)"
RUST_TRACES="$META/rust-traces"
(cd specs/rust-verify && ADE_RUST_TRACE_OUT="$RUST_TRACES" cargo test --offline --color=never)

echo "[4/5] Trace Validation (Node set-based validator + TLC TraceCheck)"
node specs/traces/trace_validator.mjs specs/traces/samples/valid specs/traces/samples/invalid "$RUST_TRACES"
if "$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/tr_valid" -config specs/traces/TLA_TraceCheck_Valid.cfg specs/traces/TLA_TraceCheck.tla >/dev/null 2>&1; then
  echo "ERROR: TLC valid trace unexpectedly failed to reach cursor=Len(Trace)!" >&2
  exit 1
else
  echo "  PASS: TLC valid trace reached cursor=Len(Trace) (refinement witnessed)"
fi
"$JAVA" -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers 1 -cleanup -metadir "$META/tr_invalid" -config specs/traces/TLA_TraceCheck_Invalid.cfg specs/traces/TLA_TraceCheck.tla | grep -E 'Model checking completed|states generated' | tail -n 2
echo "  PASS: TLC invalid zero-verify trace blocked before completion"

echo "[5/5] Real Local Adversarial Probes (G10)"
bash specs/probes/run_probes.sh

echo "=================================================="
echo "PHASE 0 VERIFICATION SUITE: ALL CHECKS PASSED"
echo "=================================================="
