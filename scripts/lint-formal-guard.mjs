import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

const args = new Set(process.argv.slice(2));
const modeStamp = args.has("--stamp");
const modeRunIfStale = args.has("--run-if-stale");
const modeStrict = args.has("--strict");
const allowSpecEdit = args.has("--allow-spec-edit");
const envAllowSpecEdit = process.env.TOMO_ALLOW_SPEC_EDIT === "1";

const FORMAL_DIRS = [
  "specs/lean",
  "specs/quint",
  "specs/tla",
  "specs/rust-verify",
  "specs/traces",
  "specs/probes",
];

const KERNEL_INVARIANT_DIRS = [
  "crates/ade-proto/src",
  "crates/ade-policy/src",
  "crates/ade-workspace/src",
  "crates/ade-harness/src",
  "crates/ade-projector/src",
  "crates/ade-kernel/src/orchestrator",
];

const KERNEL_INVARIANT_FILES = [
  "crates/ade-kernel/src/orchestrator.rs",
  "crates/ade-kernel/src/budget.rs",
  "crates/ade-kernel/src/history.rs",
  "crates/ade-kernel/src/merge_queue.rs",
  "crates/ade-kernel/src/recovery.rs",
  "crates/ade-kernel/src/wal.rs",
  "crates/ade-kernel/src/verify.rs",
  "crates/ade-kernel/src/trace_emitter.rs",
  "crates/ade-kernel/src/credentials.rs",
];

const EXCLUDED_DIRS = new Set([".lake", "target", "node_modules", ".git"]);

function walkFiles(relDir, predicate, out = []) {
  const absDir = path.join(repoRoot, relDir);
  if (!fs.existsSync(absDir)) return out;
  for (const entry of fs.readdirSync(absDir, { withFileTypes: true })) {
    if (EXCLUDED_DIRS.has(entry.name)) continue;
    if (entry.name.includes("_TTrace_")) continue;
    const relPath = path.posix.join(relDir.replace(/\\/g, "/"), entry.name);
    if (entry.isDirectory()) {
      walkFiles(relPath, predicate, out);
    } else if (entry.isFile() && predicate(relPath, entry.name)) {
      out.push(relPath);
    }
  }
  return out;
}

function stripLeanComments(src) {
  let out = "";
  let i = 0;
  while (i < src.length) {
    if (src[i] === "/" && src[i + 1] === "-") {
      const end = src.indexOf("-/", i + 2);
      if (end === -1) break;
      const chunk = src.slice(i, end + 2);
      out += chunk.replace(/[^\n]/g, " ");
      i = end + 2;
      continue;
    }
    if (src[i] === "-" && src[i + 1] === "-") {
      const nl = src.indexOf("\n", i + 2);
      if (nl === -1) break;
      i = nl;
      continue;
    }
    out += src[i];
    i += 1;
  }
  return out;
}

function checkLeanIntegrity() {
  const leanFiles = walkFiles("specs/lean", (_rel, name) => name.endsWith(".lean")).sort();
  const violations = [];
  for (const rel of leanFiles) {
    const raw = fs.readFileSync(path.join(repoRoot, rel), "utf8");
    const stripped = stripLeanComments(raw);
    const lines = stripped.split(/\r?\n/);
    lines.forEach((line, idx) => {
      if (/\bsorry\b/.test(line)) {
        violations.push(`${rel}:${idx + 1}: forbidden 'sorry' in Lean 4 proof`);
      }
      if (/\badmit\b/.test(line)) {
        violations.push(`${rel}:${idx + 1}: forbidden 'admit' in Lean 4 proof`);
      }
      if (/^\s*axiom\s+/.test(line)) {
        violations.push(`${rel}:${idx + 1}: forbidden top-level 'axiom' in Lean 4 proof`);
      }
    });
  }
  return { count: leanFiles.length, violations };
}

function hashFileList(relFiles) {
  const uniqueSorted = Array.from(new Set(relFiles)).sort();
  const hash = crypto.createHash("sha256");
  for (const rel of uniqueSorted) {
    const full = path.join(repoRoot, rel);
    if (!fs.existsSync(full)) continue;
    hash.update(rel);
    hash.update("\0");
    hash.update(fs.readFileSync(full));
    hash.update("\0");
  }
  return { digest: hash.digest("hex"), files: uniqueSorted.length };
}

function computeHashes() {
  const formalFiles = [];
  if (fs.existsSync(path.join(repoRoot, "docs/ade-spec.md"))) {
    formalFiles.push("docs/ade-spec.md");
  }
  for (const d of FORMAL_DIRS) {
    walkFiles(d, () => true, formalFiles);
  }

  const kernelFiles = [];
  for (const d of KERNEL_INVARIANT_DIRS) {
    walkFiles(
      d,
      (_rel, name) => name.endsWith(".rs") || name === "Cargo.toml",
      kernelFiles,
    );
  }
  for (const f of KERNEL_INVARIANT_FILES) {
    if (fs.existsSync(path.join(repoRoot, f))) {
      kernelFiles.push(f);
    }
  }

  return {
    formal: hashFileList(formalFiles),
    kernel: hashFileList(kernelFiles),
  };
}

function gitOutput(gitArgs) {
  return execFileSync("git", gitArgs, {
    cwd: repoRoot,
    encoding: "utf8",
  }).trim();
}

function getStampPath() {
  const gitDir = gitOutput(["rev-parse", "--git-dir"]);
  return path.resolve(repoRoot, gitDir, "tomo-formal-gate.stamp");
}

function readStamp(stampPath) {
  if (!fs.existsSync(stampPath)) return null;
  try {
    return JSON.parse(fs.readFileSync(stampPath, "utf8"));
  } catch {
    return null;
  }
}

function writeStamp(stampPath, hashes) {
  let head = "unknown";
  try {
    head = gitOutput(["rev-parse", "--short", "HEAD"]);
  } catch {
    // Ignore if repository has no commits yet.
  }
  const payload = {
    formal_spec_hash: hashes.formal.digest,
    kernel_invariant_hash: hashes.kernel.digest,
    verified_at: new Date().toISOString(),
    head,
  };
  fs.mkdirSync(path.dirname(stampPath), { recursive: true });
  fs.writeFileSync(stampPath, JSON.stringify(payload, null, 2) + "\n", "utf8");
  return payload;
}

function checkSsotProtection() {
  const status = gitOutput(["status", "--porcelain", "--", "docs/ade-spec.md", "specs/"]);
  if (!status) return { specDirty: false, specsDirty: false };
  const lines = status.split(/\r?\n/).filter(Boolean);
  const specDirty = lines.some((l) => l.slice(3) === "docs/ade-spec.md");
  const specsDirty = lines.some((l) => l.slice(3).startsWith("specs/"));
  return { specDirty, specsDirty };
}

// 1. Always enforce static Lean 4 proof integrity
const lean = checkLeanIntegrity();
if (lean.violations.length > 0) {
  console.error(`lint:formal FAILED (${lean.violations.length} Lean 4 integrity violation(s)):`);
  for (const v of lean.violations) console.error("  " + v);
  process.exit(1);
}

// 2. Compute hashes & compare against verification stamp
const hashes = computeHashes();
const stampPath = getStampPath();

if (modeStamp) {
  const ssotForStamp = checkSsotProtection();
  if (ssotForStamp.specDirty && !allowSpecEdit) {
    console.error(
      "lint:formal FAILED: docs/ade-spec.md has uncommitted modifications.",
    );
    console.error(
      "  Per AGENTS.md Iron Law #1, docs/ade-spec.md may only change after dual-model blind review + reviews/synthesis.md confirmation.",
    );
    console.error("  Re-run with --allow-spec-edit only when authorized.");
    process.exit(1);
  }
  const written = writeStamp(stampPath, hashes);
  console.log(
    `lint:formal STAMPED (${lean.count} Lean files clean, formal=${hashes.formal.digest.slice(0, 12)} [${hashes.formal.files} files], kernel=${hashes.kernel.digest.slice(0, 12)} [${hashes.kernel.files} files], head=${written.head})`,
  );
  process.exit(0);
}

const stamp = readStamp(stampPath);
const reasons = [];
if (!stamp) {
  reasons.push("no verification stamp found");
} else {
  if (stamp.formal_spec_hash !== hashes.formal.digest) {
    reasons.push("formal_spec changed (docs/ade-spec.md or specs/*)");
  }
  if (stamp.kernel_invariant_hash !== hashes.kernel.digest) {
    reasons.push("kernel_invariant changed (crates/* core invariant files)");
  }
}

// 3. Enforce SSOT protection on docs/ade-spec.md.
// `TOMO_ALLOW_SPEC_EDIT=1` is honored ONLY when a synthesis doc exists AND the formal verification stamp is up to date.
const ssot = checkSsotProtection();
if (ssot.specDirty && !allowSpecEdit) {
  const reviewsDir = path.join(repoRoot, "reviews");
  const hasSynthesis =
    fs.existsSync(reviewsDir) &&
    fs.readdirSync(reviewsDir).some((n) => /synthesis.*\.md$/i.test(n));
  if (!(envAllowSpecEdit && hasSynthesis && reasons.length === 0)) {
    console.error(
      "lint:formal FAILED: docs/ade-spec.md has uncommitted modifications.",
    );
    console.error(
      "  Per AGENTS.md Iron Law #1, docs/ade-spec.md may only change after dual-model blind review + reviews/synthesis.md confirmation.",
    );
    console.error(
      "  Re-run with --allow-spec-edit (or TOMO_ALLOW_SPEC_EDIT=1 with synthesis doc + valid formal stamp) only when authorized.",
    );
    process.exit(1);
  }
  console.log(
    "lint:formal SSOT-AUTHORIZED (synthesis doc present and formal verification stamp is UP-TO-DATE)",
  );
}

if (reasons.length === 0) {
  console.log(
    `lint:formal UP-TO-DATE (${lean.count} Lean files clean, formal proofs & kernel invariants unchanged since ${stamp.verified_at})`,
  );
  process.exit(0);
}

if (modeRunIfStale) {
  console.log(`lint:formal STALE (${reasons.join("; ")}) -> running bash specs/run-all-gates.sh`);
  const res = spawnSync("bash", ["specs/run-all-gates.sh"], {
    cwd: repoRoot,
    stdio: "inherit",
  });
  if (res.status !== 0) {
    process.exit(res.status ?? 1);
  }
  const written = writeStamp(stampPath, hashes);
  console.log(`lint:formal VERIFIED & STAMPED at ${written.verified_at} (head=${written.head})`);
  process.exit(0);
}

const msg = `lint:formal STALE (${reasons.join("; ")}) — run: bash scripts/lint-all.sh --full`;
if (modeStrict) {
  console.error(`FAIL: ${msg}`);
  process.exit(1);
} else {
  console.warn(`WARN: ${msg} (${lean.count} Lean files clean)`);
  process.exit(0);
}
