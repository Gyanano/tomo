import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

const cliArgs = new Set(process.argv.slice(2));
const strictDistFresh = cliArgs.has("--strict") || cliArgs.has("--check-dist-fresh");

const errors = [];

function checkCrateBoundaries() {
  const cratesDir = path.join(repoRoot, "crates");
  if (!fs.existsSync(cratesDir)) {
    errors.push("[arch-crates] missing crates/ directory");
    return;
  }
  const actualCrates = fs
    .readdirSync(cratesDir, { withFileTypes: true })
    .filter((d) => d.isDirectory())
    .map((d) => d.name)
    .sort();
  const expectedCrates = [
    "ade-harness",
    "ade-kernel",
    "ade-policy",
    "ade-projector",
    "ade-proto",
    "ade-workspace",
  ];
  if (actualCrates.join(",") !== expectedCrates.join(",")) {
    errors.push(
      `[arch-crates] unexpected crates under crates/: [${actualCrates.join(", ")}] (expected strictly [${expectedCrates.join(", ")}])`,
    );
  }

  const checkToml = (crateName, forbiddenRe, msg) => {
    const tomlPath = path.join(cratesDir, crateName, "Cargo.toml");
    if (!fs.existsSync(tomlPath)) {
      errors.push(`[arch-dag] missing ${path.relative(repoRoot, tomlPath)}`);
      return;
    }
    const lines = fs
      .readFileSync(tomlPath, "utf8")
      .split(/\r?\n/)
      .filter((l) => !/^\s*name\s*=/.test(l) && !/^\s*#/.test(l));
    for (const line of lines) {
      if (forbiddenRe.test(line)) {
        errors.push(`[arch-dag] crates/${crateName}/Cargo.toml: ${msg} (${line.trim()})`);
      }
    }
  };

  checkToml(
    "ade-projector",
    /\bade-(kernel|policy|workspace|harness)\b/,
    "ade-projector must depend ONLY on ade-proto",
  );
  for (const c of ["ade-policy", "ade-workspace", "ade-harness"]) {
    checkToml(
      c,
      /\bade-(kernel|policy|workspace|harness|projector)\b/,
      `${c} must depend ONLY on ade-proto among workspace crates`,
    );
  }
}

function extractBalancedBlock(text, openBraceIdx) {
  let depth = 0;
  for (let i = openBraceIdx; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return { body: text.slice(openBraceIdx + 1, i), endIdx: i };
    }
  }
  return null;
}

function parseRustKernelCommands(eventsPath) {
  const src = fs.readFileSync(eventsPath, "utf8");
  const enumMatch = src.match(/pub\s+enum\s+KernelCommand\s*\{/);
  if (!enumMatch || enumMatch.index === undefined) {
    errors.push("[contract-parse] could not locate pub enum KernelCommand in crates/ade-proto/src/events.rs");
    return null;
  }
  const openIdx = enumMatch.index + enumMatch[0].length - 1;
  const block = extractBalancedBlock(src, openIdx);
  if (!block) {
    errors.push("[contract-parse] unbalanced braces in KernelCommand enum");
    return null;
  }

  const variants = new Map();
  let i = 0;
  const body = block.body;
  while (i < body.length) {
    const sub = body.slice(i);
    const vm = sub.match(/\b([A-Z][A-Za-z0-9_]*)\s*\{/);
    if (!vm || vm.index === undefined) break;
    const vName = vm[1];
    const vOpen = i + vm.index + vm[0].length - 1;
    const vBlock = extractBalancedBlock(body, vOpen);
    if (!vBlock) {
      errors.push(`[contract-parse] unbalanced braces in KernelCommand::${vName}`);
      return null;
    }
    const fields = new Map();
    let pendingDefault = false;
    for (const rawLine of vBlock.body.split(/\r?\n/)) {
      const line = rawLine.replace(/\/\/.*$/, "").trim();
      if (!line) continue;
      if (line.startsWith("#[")) {
        if (/serde\([^)]*\bdefault\b/.test(line)) pendingDefault = true;
        continue;
      }
      const fm = line.match(/^([a-z_][a-z0-9_]*)\s*:\s*([^,]+),?$/);
      if (fm) {
        const [, fName, fType] = fm;
        const isOptional = pendingDefault || /\bOption\s*</.test(fType);
        fields.set(fName, { optional: isOptional, type: fType.trim() });
        pendingDefault = false;
      }
    }
    variants.set(vName, fields);
    i = vBlock.endIdx + 1;
  }
  return variants;
}

function parseTsArbiterCommands(typesPath) {
  const src = fs.readFileSync(typesPath, "utf8");
  const typeMatch = src.match(/export\s+type\s+ArbiterCommandBody\s*=/);
  if (!typeMatch || typeMatch.index === undefined) {
    errors.push("[contract-parse] could not locate export type ArbiterCommandBody in web/src/lib/types.ts");
    return null;
  }
  const startIdx = typeMatch.index + typeMatch[0].length;
  let depth = 0;
  let endIdx = -1;
  for (let k = startIdx; k < src.length; k += 1) {
    const ch = src[k];
    if (ch === "{") depth += 1;
    else if (ch === "}") depth = Math.max(0, depth - 1);
    else if (ch === ";" && depth === 0) {
      endIdx = k;
      break;
    }
  }
  if (endIdx === -1) {
    errors.push("[contract-parse] could not find terminating semicolon for ArbiterCommandBody");
    return null;
  }
  const unionText = src.slice(startIdx, endIdx);
  const variants = new Map();
  let i = 0;
  while (i < unionText.length) {
    const braceIdx = unionText.indexOf("{", i);
    if (braceIdx === -1) break;
    const block = extractBalancedBlock(unionText, braceIdx);
    if (!block) {
      errors.push("[contract-parse] unbalanced braces in ArbiterCommandBody");
      return null;
    }
    const kindMatch = block.body.match(/\bkind\s*:\s*"([A-Za-z0-9_]+)"/);
    if (kindMatch) {
      const vName = kindMatch[1];
      const fields = new Map();
      for (const rawLine of block.body.split(/\r?\n/)) {
        const line = rawLine.replace(/\/\/.*$/, "").trim();
        if (!line) continue;
        const fm = line.match(/^([a-z_][a-z0-9_]*)(\?)?\s*:\s*([^;]+);?$/);
        if (fm) {
          const [, fName, optMark, fType] = fm;
          if (fName === "kind") continue;
          fields.set(fName, { optional: Boolean(optMark), type: fType.trim() });
        }
      }
      variants.set(vName, fields);
    }
    i = block.endIdx + 1;
  }
  return variants;
}

function checkProtocolContracts() {
  const eventsPath = path.join(repoRoot, "crates/ade-proto/src/events.rs");
  const typesPath = path.join(repoRoot, "web/src/lib/types.ts");
  if (!fs.existsSync(eventsPath) || !fs.existsSync(typesPath)) {
    errors.push("[contract-files] missing events.rs or types.ts");
    return 0;
  }
  const rustVariants = parseRustKernelCommands(eventsPath);
  const tsVariants = parseTsArbiterCommands(typesPath);
  if (!rustVariants || !tsVariants) return 0;

  if (rustVariants.size === 0 || tsVariants.size === 0) {
    errors.push(
      `[contract-parse] parsed empty variant set (rust=${rustVariants.size}, ts=${tsVariants.size})`,
    );
    return 0;
  }

  for (const [vName, tsFields] of tsVariants.entries()) {
    const rustFields = rustVariants.get(vName);
    if (!rustFields) {
      errors.push(`[contract-drift] TS ArbiterCommandBody variant "${vName}" does not exist in Rust KernelCommand`);
      continue;
    }
    for (const [fName, rMeta] of rustFields.entries()) {
      const tMeta = tsFields.get(fName);
      if (!rMeta.optional && !tMeta) {
        errors.push(`[contract-drift] KernelCommand::${vName}.${fName} is required in Rust but missing in TS ArbiterCommandBody`);
      } else if (!rMeta.optional && tMeta && tMeta.optional) {
        errors.push(`[contract-drift] KernelCommand::${vName}.${fName} is required in Rust but marked optional (?) in TS ArbiterCommandBody`);
      }
    }
    for (const fName of tsFields.keys()) {
      if (!rustFields.has(fName)) {
        errors.push(`[contract-drift] ArbiterCommandBody "${vName}.${fName}" does not exist in Rust KernelCommand::${vName}`);
      }
    }
  }
  return tsVariants.size;
}

function parseContextPrefixes(relPath, declRe, rowRe) {
  const full = path.join(repoRoot, relPath);
  if (!fs.existsSync(full)) {
    errors.push(`[context-prefixes] missing ${relPath}`);
    return null;
  }
  const src = fs.readFileSync(full, "utf8");
  const decl = declRe.exec(src);
  const endIdx = decl ? src.indexOf("];", decl.index + decl[0].length) : -1;
  if (!decl || endIdx === -1) {
    errors.push(`[context-prefixes] could not locate MODEL_CONTEXT_PREFIXES in ${relPath}`);
    return null;
  }
  const body = src
    .slice(decl.index + decl[0].length, endIdx)
    .replace(/\/\/.*$/gm, "");
  const rows = [...body.matchAll(rowRe)].map(
    (m) => `"${m[1]}" = ${Number(m[2].replaceAll("_", ""))}`,
  );
  // A row the pattern cannot read must fail instead of dropping out of the comparison.
  const quotedCount = (body.match(/"/g) ?? []).length / 2;
  if (rows.length === 0 || rows.length !== quotedCount) {
    errors.push(
      `[context-prefixes] parsed ${rows.length} of ${quotedCount} MODEL_CONTEXT_PREFIXES rows in ${relPath}`,
    );
    return null;
  }
  return rows;
}

function checkModelContextPrefixes() {
  const rustRel = "crates/ade-kernel/src/context_budget.rs";
  const tsRel = "web/src/lib/models.ts";
  const rust = parseContextPrefixes(
    rustRel,
    /pub\s+const\s+MODEL_CONTEXT_PREFIXES\s*:[^=]*=\s*&\[/,
    /\(\s*"([^"]+)"\s*,\s*([\d_]+)\s*,?\s*\)/g,
  );
  const ts = parseContextPrefixes(
    tsRel,
    /export\s+const\s+MODEL_CONTEXT_PREFIXES\s*:[^=]*=\s*\[/,
    /\[\s*"([^"]+)"\s*,\s*([\d_]+)\s*,?\s*\]/g,
  );
  if (!rust || !ts) return 0;
  for (let i = 0; i < Math.max(rust.length, ts.length); i += 1) {
    if (rust[i] !== ts[i]) {
      errors.push(
        `[context-prefixes] row ${i + 1} differs: ${rustRel} has ${rust[i] ?? "(no row)"}, ${tsRel} has ${ts[i] ?? "(no row)"}`,
      );
    }
  }
  return rust.length;
}

/** Both apps show a local page only. */
function checkTauriCsp() {
  for (const rel of ["desktop/src-tauri/tauri.conf.json", "mobile/src-tauri/tauri.conf.json"]) {
    const problem = (words) => errors.push(`[csp] ${rel}: ${words}`);
    let conf;
    try {
      conf = JSON.parse(fs.readFileSync(path.join(repoRoot, rel), "utf8"));
    } catch (err) {
      problem(`missing or invalid JSON: ${err.message}`);
      continue;
    }
    const csp = conf?.app?.security?.csp;
    if (typeof csp !== "string" || csp.trim().length === 0) {
      problem("app.security.csp is missing or empty");
      continue;
    }
    if (!csp.includes("default-src 'none'")) problem("app.security.csp must include \"default-src 'none'\"");
    if (!csp.includes("frame-ancestors 'none'")) problem("app.security.csp must include \"frame-ancestors 'none'\"");
    if (csp.includes("'unsafe-eval'")) problem("app.security.csp must NOT include 'unsafe-eval'");
    if (/\bblob:/.test(csp)) problem("app.security.csp must NOT include blob:");
    const frames = /frame-src ([^;]*)/.exec(csp)?.[1].trim();
    if (frames !== undefined && frames !== "http://127.0.0.1:*") problem("app.security.csp may only frame pages of this computer");
    if (/https:\/\//i.test(csp)) problem("app.security.csp must NOT include https:// origins");
  }
}

/** The phone app is released together with the rest. */
function checkPhoneVersion() {
  const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), "utf8");
  const wanted = /\[workspace\.package\]\s*\nversion = "([^"]+)"/.exec(read("Cargo.toml"))?.[1];
  const found = {
    "mobile/package.json": JSON.parse(read("mobile/package.json")).version,
    "mobile/src-tauri/tauri.conf.json": JSON.parse(read("mobile/src-tauri/tauri.conf.json")).version,
    "mobile/src-tauri/Cargo.toml": /\nversion = "([^"]+)"/.exec(read("mobile/src-tauri/Cargo.toml"))?.[1],
  };
  for (const [rel, version] of Object.entries(found)) {
    if (version !== wanted) errors.push(`[version] ${rel} has ${version}, Cargo.toml has ${wanted}`);
  }
}

function latestMtimeMs(targetPath) {
  if (!fs.existsSync(targetPath)) return 0;
  const st = fs.statSync(targetPath);
  if (!st.isDirectory()) return st.mtimeMs;
  let max = 0;
  for (const entry of fs.readdirSync(targetPath, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name === ".git") continue;
    const child = latestMtimeMs(path.join(targetPath, entry.name));
    if (child > max) max = child;
  }
  return max;
}

function checkEmbeddedAssets() {
  for (const rel of [
    "crates/ade-kernel/assets/dist/index.html",
    "desktop/dist/index.html",
  ]) {
    const full = path.join(repoRoot, rel);
    if (!fs.existsSync(full)) {
      errors.push(`[assets] missing built frontend asset: ${rel}`);
    }
  }

  let latestSrc = latestMtimeMs(path.join(repoRoot, "web/src"));
  for (const f of ["web/index.html", "web/vite.config.ts", "web/vite.config.mjs", "web/tailwind.config.js", "web/tailwind.config.ts"]) {
    const m = latestMtimeMs(path.join(repoRoot, f));
    if (m > latestSrc) latestSrc = m;
  }
  const toleranceMs = 1500;
  for (const rel of [
    "crates/ade-kernel/assets/dist/app.js",
    "desktop/dist/assets/app.js",
  ]) {
    const full = path.join(repoRoot, rel);
    if (!fs.existsSync(full)) {
      errors.push(`[assets] missing built frontend bundle: ${rel}`);
      continue;
    }
    const bundleMtime = fs.statSync(full).mtimeMs;
    if (latestSrc > bundleMtime + toleranceMs) {
      const msg = `[assets-stale] web/src is newer than ${rel}; run: pnpm --dir web run build && pnpm --dir web run build:desktop`;
      if (strictDistFresh) {
        errors.push(msg);
      } else {
        console.warn(`WARN: ${msg}`);
      }
    }
  }
}

checkCrateBoundaries();
const checkedVariants = checkProtocolContracts();
const checkedPrefixes = checkModelContextPrefixes();
checkTauriCsp();
checkPhoneVersion();
checkEmbeddedAssets();

if (errors.length > 0) {
  console.error(`lint:contracts FAILED (${errors.length} violation(s)):`);
  for (const e of errors) console.error("  " + e);
  process.exit(1);
}

console.log(
  `lint:contracts PASSED (6 crates acyclic, ${checkedVariants} KernelCommand TS variants synced, ${checkedPrefixes} model context prefixes synced, CSP strict, dist assets present)`,
);
