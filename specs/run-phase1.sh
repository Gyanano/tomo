#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "============================================================"
echo "ADE Phase 1 Full-Closed-Loop Verification Gate"
echo "============================================================"

echo "[1/5] Phase 0 Tier-B Mathematical Proofs + 6-Crate Boundary Guard"
bash specs/run-phase0.sh

echo "[2/5] Dependency Isolation Check (ade-projector & default ade-kernel)"
PROJ_DEPS="$(cargo tree -p ade-projector --depth 1 --edges normal --color=never | grep 'ade-' | grep -v '^ade-projector ' || true)"
if [[ "$PROJ_DEPS" != *"ade-proto"* ]] || echo "$PROJ_DEPS" | grep -qE 'ade-(kernel|policy|workspace|harness)'; then
  echo "FAIL: ade-projector dependency violation: $PROJ_DEPS" >&2
  exit 1
fi
cargo check -p ade-kernel --lib --color=never
echo "  PASS: ade-projector isolated; ade-kernel --lib has zero projector dependency"

echo "[3/5] Kani Symbolic Model Checking on production crates/ade-policy"
cargo kani -p ade-policy 2>&1 | grep -E 'Checking harness|0 of [0-9]+ failed|VERIFICATION:- |Complete - '

echo "[4/5] Full Workspace Tests (--all-features: unit + proptest + trybuild + Git A3/A5 + macOS sandbox-exec + T8 recovery + server security + 5-ticket E2E & live trace validation)"
cargo test --workspace --all-features --color=never

echo "[5/5] Strict Clippy (-D warnings)"
cargo clippy --workspace --all-targets --all-features --color=never -- -D warnings

echo "============================================================"
echo "ADE PHASE 1 FULL VERIFICATION GATE: ALL 5 STAGES PASSED"
echo "============================================================"
