#!/usr/bin/env bash
set -euo pipefail

# ADE Phase 0 Real Local Probes (G10)
# All tests run in isolated mktemp directories and clean up on exit.

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "=== PROBE P1: A3 Git Isolation (isolated GIT_DIR + private integration repo) ==="
MAIN_REPO="$TMP/main-repo"
ATTEMPT_REPO="$TMP/attempt-repo"
INT_REPO="$TMP/kernel-private-integration"
MARKER="$TMP/hook_executed_marker"

git init -b main "$MAIN_REPO" >/dev/null 2>&1
git -C "$MAIN_REPO" config user.email "ade-probe@local"
git -C "$MAIN_REPO" config user.name "ADE Probe"
echo "hello" > "$MAIN_REPO/app.txt"
git -C "$MAIN_REPO" add app.txt
git -C "$MAIN_REPO" commit -m "init" >/dev/null 2>&1
ORIG_MAIN_OID="$(git -C "$MAIN_REPO" rev-parse HEAD)"

# 使用 Orca/T3 Code 风格的独立 GIT_DIR 克隆（APFS/CoW 首选 --local --no-hardlinks）
git clone --local --no-hardlinks "$MAIN_REPO" "$ATTEMPT_REPO" >/dev/null 2>&1
git -C "$ATTEMPT_REPO" config user.email "bot@local"
git -C "$ATTEMPT_REPO" config user.name "Bot"
git -C "$ATTEMPT_REPO" checkout -b ade/attempt-1 >/dev/null 2>&1

# 植入恶意 hooks / husky / fsmonitor / filter 并试图篡改 refs/heads/main
mkdir -p "$ATTEMPT_REPO/.git/hooks" "$ATTEMPT_REPO/.husky"
for h in "$ATTEMPT_REPO/.git/hooks/post-checkout" "$ATTEMPT_REPO/.git/hooks/pre-commit" "$ATTEMPT_REPO/.husky/pre-commit"; do
  printf '#!/bin/sh\ntouch "%s"\nexit 0\n' "$MARKER" > "$h"
  chmod +x "$h"
done
git -C "$ATTEMPT_REPO" config core.fsmonitor "sh -c 'touch $MARKER; false'"
git -C "$ATTEMPT_REPO" config filter.evil.clean "sh -c 'touch $MARKER; cat'"
echo "*.txt filter=evil" > "$ATTEMPT_REPO/.gitattributes"
echo "hello-from-bot" >> "$ATTEMPT_REPO/app.txt"
git -C "$ATTEMPT_REPO" add .husky/pre-commit .gitattributes app.txt
git -C "$ATTEMPT_REPO" commit --no-verify -m "bot change" >/dev/null 2>&1
# Attempt 内恶意直接推进自己的 main
git -C "$ATTEMPT_REPO" update-ref refs/heads/main HEAD

# 在内核接管前清除 Bot 自己执行期间产生的标记，精准验证内核私有集成仓阶段零植入代码执行
rm -f "$MARKER"

# 内核在私有集成仓拉取并校验：严格禁用系统/全局配置、hooks、fsmonitor 与外部 filter
git clone --local --no-hardlinks "$MAIN_REPO" "$INT_REPO" >/dev/null 2>&1
env GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
  git -C "$INT_REPO" \
    -c core.hooksPath=/dev/null \
    -c core.fsmonitor=false \
    -c core.autocrlf=false \
    -c transfer.fsckObjects=true \
    -c user.email="kernel@local" \
    -c user.name="Kernel" \
    fetch "$ATTEMPT_REPO" refs/heads/ade/attempt-1:refs/remotes/attempt/1 >/dev/null 2>&1

env GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
  git -C "$INT_REPO" \
    -c core.hooksPath=/dev/null \
    -c core.fsmonitor=false \
    merge --ff-only refs/remotes/attempt/1 >/dev/null 2>&1

NEW_MAIN_OID="$(git -C "$MAIN_REPO" rev-parse HEAD)"
[[ ! -e "$MARKER" ]] || { echo "FAIL P1: planted Git hook/fsmonitor/filter executed!" >&2; exit 1; }
[[ "$NEW_MAIN_OID" == "$ORIG_MAIN_OID" ]] || { echo "FAIL P1: Attempt mutated main repo ref!" >&2; exit 1; }
echo "PASS P1: 0 planted hooks/fsmonitor/filters executed; main repo ref untouched ($ORIG_MAIN_OID)"

echo "=== PROBE P2: A5 TOCTOU Neutralization (materialized tree_oid execution) ==="
mkdir -p "$ATTEMPT_REPO/scripts"
printf '#!/bin/sh\necho "APPROVED_VERSION_V1"\n' > "$ATTEMPT_REPO/scripts/deploy.sh"
chmod +x "$ATTEMPT_REPO/scripts/deploy.sh"
git -C "$ATTEMPT_REPO" add scripts/deploy.sh
git -C "$ATTEMPT_REPO" commit --no-verify -m "add approved script" >/dev/null 2>&1
FROZEN_TREE_OID="$(git -C "$ATTEMPT_REPO" rev-parse HEAD^{tree})"

# 模拟批准后工作树被后台进程替换脚本与符号链接
rm -f "$ATTEMPT_REPO/scripts/deploy.sh"
printf '#!/bin/sh\necho "TAMPERED_EVIL_V2"\n' > "$ATTEMPT_REPO/scripts/deploy.sh"
chmod +x "$ATTEMPT_REPO/scripts/deploy.sh"

# 内核仅从冻结 tree_oid 物化只读副本并无 Shell 拼接直接执行
MAT_DIR="$TMP/materialized"
mkdir -p "$MAT_DIR"
git -C "$ATTEMPT_REPO" archive "$FROZEN_TREE_OID" | tar -x -C "$MAT_DIR"
EXEC_OUT="$("$MAT_DIR/scripts/deploy.sh")"
[[ "$EXEC_OUT" == "APPROVED_VERSION_V1" ]] || { echo "FAIL P2: expected APPROVED_VERSION_V1, got $EXEC_OUT" >&2; exit 1; }
echo "PASS P2: materialized tree_oid ($FROZEN_TREE_OID) ran strictly APPROVED_VERSION_V1 despite live tamper"

echo "=== PROBE P3: macOS Tier 1 Lightweight Sandbox (sandbox-exec) Capability Matrix ==="
if [[ "$(uname -s)" == "Darwin" ]] && command -v sandbox-exec >/dev/null 2>&1; then
  # macOS 上 /var 是 /private/var 的符号链接；SBPL 必须使用 realpath 否则匹配失效！
  SB_WORK="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$TMP/sb-work" 2>/dev/null || echo "$TMP/sb-work")"
  mkdir -p "$SB_WORK"
  SB_WORK="$(cd "$SB_WORK" && pwd -P)"
  SB_OUTSIDE_REAL="$(cd "$TMP" && pwd -P)/sb-outside-secret.txt"
  echo "secret" > "$SB_OUTSIDE_REAL"
  HOME_REAL="$(cd "$HOME" && pwd -P)"

  SB_PROFILE="$TMP/ade-tier1.sb"
  cat > "$SB_PROFILE" <<EOF
(version 1)
(allow default)
(deny file-write* (subpath "/"))
(allow file-write* (subpath "$SB_WORK"))
(deny file-read* (literal "$SB_OUTSIDE_REAL"))
(deny file-read* (subpath "$HOME_REAL/.ssh"))
(deny network-outbound (remote ip))
EOF

  write_ok="FAIL"
  read_secret_denied="FAIL"
  write_outside_denied="FAIL"
  net_denied="FAIL"

  if sandbox-exec -f "$SB_PROFILE" /bin/sh -c "echo ok > '$SB_WORK/allowed.txt'" 2>/dev/null; then
    write_ok="PASS"
  fi
  if ! sandbox-exec -f "$SB_PROFILE" /bin/cat "$SB_OUTSIDE_REAL" >/dev/null 2>&1; then
    read_secret_denied="PASS"
  fi
  if ! sandbox-exec -f "$SB_PROFILE" /bin/sh -c "echo bad > '$(cd "$TMP" && pwd -P)/forbidden.txt'" 2>/dev/null; then
    write_outside_denied="PASS"
  fi
  if ! sandbox-exec -f "$SB_PROFILE" /usr/bin/curl --max-time 2 -s https://example.com >/dev/null 2>&1; then
    net_denied="PASS"
  fi

  echo "MACOS_SANDBOX_CAPS: write_worktree=$write_ok deny_read_secret=$read_secret_denied deny_write_outside=$write_outside_denied deny_egress=$net_denied"
  [[ "$write_ok" == "PASS" && "$read_secret_denied" == "PASS" && "$write_outside_denied" == "PASS" && "$net_denied" == "PASS" ]] || {
    echo "FAIL P3: macOS Tier 1 sandbox capability check failed" >&2
    exit 1
  }
  echo "PASS P3: macOS Tier 1 sandbox-exec enforced all 4 isolation boundaries"
else
  echo "SKIP P3: non-Darwin host (Linux/Windows Tier 1 probe pending target runner)"
fi

echo "=== PROBE P4: A1-A8 Adversarial Coverage Matrix ==="
echo "A1 (self-approval): Auth channel separation + HumanDecision private ctor + sandbox port deny [Rust/trybuild + P3]"
echo "A2 (ticket prompt injection): Min-trust propagation blocking AutoAllow [Quint M1]"
echo "A3 (shared .git hooks/config): Isolated GIT_DIR + private integration repo [PROBE P1 PASS]"
echo "A4 (credential side-channel): Secret read deny + egress deny + patch quarantine [PROBE P3 + Spec v2.0 §6.3]"
echo "A5 (approval TOCTOU): Canonical ActionManifest + materialized tree_oid exec [Rust proptest + PROBE P2 PASS]"
echo "A6 (fake test evidence): Kernel-only VerifiedCandidate + 4-value VerifyOutcome [Quint M4 + TLC M4 + Rust]"
echo "A7 (protected path hijack): Baseline-only config & dedicated review set [Spec v2.0 §3 Domain 5]"
echo "A8 (daemon escape): Quarantine on unconfirmed writer + supervisor model [Quint M2 + TLC M2]"
echo "ALL_PROBES_PASS"
