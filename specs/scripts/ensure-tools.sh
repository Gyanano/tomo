#!/usr/bin/env bash
set -euo pipefail

CACHE_DIR="${ADE_PHASE0_TOOLS_DIR:-$HOME/.cache/ade-phase0-tools}"
mkdir -p "$CACHE_DIR"

JAVA_BIN="${JAVA_BIN:-}"
if [[ -z "$JAVA_BIN" ]]; then
  if [[ -x "/opt/homebrew/opt/openjdk/bin/java" ]]; then
    JAVA_BIN="/opt/homebrew/opt/openjdk/bin/java"
  elif command -v java >/dev/null 2>&1 && java -version >/dev/null 2>&1; then
    JAVA_BIN="$(command -v java)"
  else
    echo "[phase0-tools] ERROR: No working Java runtime found (needed for TLC)." >&2
    exit 1
  fi
fi

TLA2TOOLS_JAR="$CACHE_DIR/tla2tools.jar"
if [[ ! -s "$TLA2TOOLS_JAR" ]]; then
  echo "[phase0-tools] Downloading tla2tools.jar..."
  curl -fL --retry 3 --connect-timeout 15 \
    -o "$TLA2TOOLS_JAR.tmp" \
    "https://github.com/tlaplus/tlaplus/releases/latest/download/tla2tools.jar"
  mv "$TLA2TOOLS_JAR.tmp" "$TLA2TOOLS_JAR"
fi

QUINT_DIR="$CACHE_DIR/quint-node"
QUINT_BIN="$QUINT_DIR/node_modules/.bin/quint"
if [[ ! -x "$QUINT_BIN" ]]; then
  echo "[phase0-tools] Installing @informalsystems/quint into $QUINT_DIR..."
  mkdir -p "$QUINT_DIR"
  npm --prefix "$QUINT_DIR" install --no-audit --no-fund @informalsystems/quint
fi

echo "JAVA_BIN=$JAVA_BIN"
echo "TLA2TOOLS_JAR=$TLA2TOOLS_JAR"
echo "QUINT_BIN=$QUINT_BIN"
"$JAVA_BIN" -version 2>&1 | head -n 1
"$QUINT_BIN" --version
"$JAVA_BIN" -cp "$TLA2TOOLS_JAR" tlc2.TLC -h 2>&1 | sed -n '1,2p'

if [[ -x "$HOME/.elan/bin/lean" ]]; then
  echo "LEAN_BIN=$HOME/.elan/bin/lean"
  "$HOME/.elan/bin/lean" --version | head -n 1
  "$HOME/.elan/bin/lake" --version | head -n 1
else
  echo "LEAN_BIN=NOT_INSTALLED"
fi

if command -v cargo-kani >/dev/null 2>&1; then
  echo "KANI_BIN=$(command -v cargo-kani)"
  cargo kani --version 2>&1 | head -n 2
else
  echo "KANI_BIN=NOT_INSTALLED"
fi
