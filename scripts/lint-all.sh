#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

MODE="${1:-default}"

run_fast_checks() {
  echo "[1/5] UI & CSP guard (lint:shadcn)"
  pnpm --dir web run lint:shadcn

  echo "[2/5] zh-CN/en locale parity & reference guard (lint:i18n)"
  pnpm --dir web run lint:i18n

  echo "[3/5] Architecture, Rust<->TS contracts & Tauri CSP guard (lint:contracts)"
  node scripts/lint-contracts.mjs

  echo "[4/5] TypeScript strict check (typecheck)"
  pnpm --dir web run typecheck
}

case "$MODE" in
  --fast)
    run_fast_checks
    echo "[5/5] Lean 4 integrity, SSOT protection & formal stamp check"
    node scripts/lint-formal-guard.mjs --check
    ;;
  --strict)
    echo "[1/5] UI & CSP guard (lint:shadcn)"
    pnpm --dir web run lint:shadcn
    echo "[2/5] zh-CN/en locale parity & reference guard (lint:i18n)"
    pnpm --dir web run lint:i18n
    echo "[3/5] Architecture, Rust<->TS contracts, dist freshness & Tauri CSP guard (lint:contracts --strict)"
    node scripts/lint-contracts.mjs --strict
    echo "[4/5] TypeScript strict check (typecheck)"
    pnpm --dir web run typecheck
    echo "[5/5] Lean 4 integrity, SSOT protection & STRICT formal stamp check"
    node scripts/lint-formal-guard.mjs --check --strict
    ;;
  --full)
    run_fast_checks
    echo "[5/5] Full formal proofs, workspace tests, Clippy & Tauri desktop tests"
    bash specs/run-all-gates.sh
    cargo test --manifest-path desktop/src-tauri/Cargo.toml
    node scripts/lint-formal-guard.mjs --stamp
    ;;
  default|"")
    run_fast_checks
    echo "[5/5] Formal guard (reports a stale stamp; proofs run only with --full)"
    node scripts/lint-formal-guard.mjs --check
    ;;
  *)
    echo "Usage: bash scripts/lint-all.sh [--fast | --strict | --full]" >&2
    exit 2
    ;;
esac

echo "Tomo global lint ($MODE): PASSED"
