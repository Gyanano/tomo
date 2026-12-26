#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "============================================================"
echo "TOMO / ADE Full Multi-Phase Verification Gate (All 5 Gates)"
echo "============================================================"

echo "[1/5] Phase 0 Tier-B Mathematical Proofs + 6-Crate Boundary Guard"
bash specs/run-phase0.sh

echo "[2/5] Dependency Isolation Check (ade-projector ONLY ade-proto & default ade-kernel --lib ZERO ade-projector)"
PROJ_DEPS="$(cargo tree -p ade-projector --depth 1 --edges normal --color=never | grep 'ade-' | grep -v '^ade-projector ' || true)"
if [[ "$PROJ_DEPS" != *"ade-proto"* ]] || echo "$PROJ_DEPS" | grep -qE 'ade-(kernel|policy|workspace|harness)'; then
  echo "FAIL: ade-projector dependency violation: $PROJ_DEPS" >&2
  exit 1
fi
KERNEL_DEFAULT_DEPS="$(cargo tree -p ade-kernel --no-default-features --edges normal --color=never || true)"
if echo "$KERNEL_DEFAULT_DEPS" | grep -q 'ade-projector'; then
  echo "FAIL: default ade-kernel --lib MUST NOT depend on ade-projector" >&2
  exit 1
fi
cargo check -p ade-kernel --lib --color=never
echo "  PASS: ade-projector isolated; default ade-kernel --lib has zero ade-projector dependency"

echo "[3/5] Kani Symbolic Model Checking on crates/ade-policy"
cargo kani -p ade-policy 2>&1 | grep -E 'Checking harness|0 of [0-9]+ failed|VERIFICATION:- |Complete - '

echo "[4/5] Full Workspace Tests (--all-features: Phase 1 + Phase 2 parallel collab + Phase 3 ecosystem + server/UI + live trace validation)"
cargo test --workspace --all-features --color=never

echo "[5/5] Strict Clippy (-D warnings)"
cargo clippy --workspace --all-targets --all-features --color=never -- -D warnings

echo "============================================================"
echo "TOMO / ADE FULL VERIFICATION GATE: ALL 5 STAGES PASSED"
echo "============================================================"
