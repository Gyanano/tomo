import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(__dirname, "..");
const srcRoot = path.join(webRoot, "src");
const localesDir = path.join(srcRoot, "lib", "locales");
const i18nFile = path.join(srcRoot, "lib", "i18n.tsx");

const REQUIRED_LOCALES = [
  "en",
  "zh-CN",
  "zh-TW",
  "ja",
  "ko",
  "es",
  "fr",
  "de",
];

const ENTRY_RE = /^\s*"([^"]+)"\s*:\s*"((?:\\.|[^"\\])*)"\s*,?\s*$/gm;
const PLACEHOLDER_RE = /\{([A-Za-z0-9_]+)\}/g;
const T_CALL_RE = /(?<![A-Za-z0-9_$.])t\(\s*"([A-Za-z0-9_.-]+)"/g;

const errors = [];

function parseLocaleEntries(filePath) {
  const text = fs.readFileSync(filePath, "utf8");
  const map = new Map();
  const duplicates = [];
  let match;
  ENTRY_RE.lastIndex = 0;
  while ((match = ENTRY_RE.exec(text)) !== null) {
    const [, key, value] = match;
    if (map.has(key)) {
      duplicates.push(key);
    } else {
      map.set(key, value);
    }
  }
  const emDashCount = (text.match(/—/g) ?? []).length;
  return { text, map, duplicates, emDashCount };
}

function placeholdersOf(str) {
  const out = new Set();
  PLACEHOLDER_RE.lastIndex = 0;
  let m;
  while ((m = PLACEHOLDER_RE.exec(str)) !== null) {
    out.add(m[1]);
  }
  return Array.from(out).sort();
}

function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walk(full, out);
    } else if (/\.(ts|tsx)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

// 1. Validate exact 8 locale files exist
if (!fs.existsSync(localesDir)) {
  console.error(`lint:i18n FAILED: missing locales directory ${localesDir}`);
  process.exit(1);
}

const actualFiles = fs
  .readdirSync(localesDir)
  .filter((f) => f.endsWith(".ts"))
  .map((f) => f.slice(0, -3))
  .sort();
const requiredSorted = [...REQUIRED_LOCALES].sort();

for (const code of requiredSorted) {
  if (!actualFiles.includes(code)) {
    errors.push(`[i18n-locale] missing required locale file: web/src/lib/locales/${code}.ts`);
  }
}
for (const code of actualFiles) {
  if (!requiredSorted.includes(code)) {
    errors.push(`[i18n-locale] unexpected locale file: web/src/lib/locales/${code}.ts (expected exact 8 locales)`);
  }
}

// 2. Ensure all 8 required locales are registered in SUPPORTED_LOCALES
if (fs.existsSync(i18nFile)) {
  const i18nSrc = fs.readFileSync(i18nFile, "utf8");
  const supportedMatch = i18nSrc.match(/SUPPORTED_LOCALES[\s\S]*?=\s*\[([\s\S]*?)\];/);
  if (!supportedMatch) {
    errors.push("[i18n-registry] could not locate SUPPORTED_LOCALES array in web/src/lib/i18n.tsx");
  } else {
    const block = supportedMatch[1];
    for (const code of REQUIRED_LOCALES) {
      const codeRe = new RegExp(`code\\s*:\\s*"${code}"`);
      if (!codeRe.test(block)) {
        errors.push(`[i18n-registry] locale '${code}' is not registered in SUPPORTED_LOCALES (web/src/lib/i18n.tsx)`);
      }
    }
  }
} else {
  errors.push("[i18n-registry] missing web/src/lib/i18n.tsx");
}

// 3. Parse and compare all locale dictionaries against en.ts
const parsed = new Map();
for (const code of REQUIRED_LOCALES) {
  const full = path.join(localesDir, `${code}.ts`);
  if (!fs.existsSync(full)) continue;
  parsed.set(code, parseLocaleEntries(full));
}

const en = parsed.get("en");
if (!en || en.map.size === 0) {
  errors.push("[i18n-parse] failed to parse translation entries from en.ts");
} else {
  for (const [code, data] of parsed.entries()) {
    const rel = `web/src/lib/locales/${code}.ts`;
    for (const dup of data.duplicates) {
      errors.push(`[i18n-dup] ${rel}: duplicate key "${dup}"`);
    }
    if (data.emDashCount > 0) {
      errors.push(`[i18n-style] ${rel}: contains ${data.emDashCount} forbidden em dash(es) (—)`);
    }
    for (const [key, val] of data.map.entries()) {
      if (val.trim().length === 0) {
        errors.push(`[i18n-empty] ${rel}: key "${key}" has empty translation`);
      }
      if (!en.map.has(key)) {
        errors.push(`[i18n-extra] ${rel}: extra key "${key}" not present in en.ts`);
      }
    }
    for (const [key, enVal] of en.map.entries()) {
      if (!data.map.has(key)) {
        errors.push(`[i18n-missing] ${rel}: missing key "${key}" (present in en.ts)`);
        continue;
      }
      const enPh = placeholdersOf(enVal);
      const locPh = placeholdersOf(data.map.get(key));
      if (enPh.join(",") !== locPh.join(",")) {
        errors.push(
          `[i18n-placeholder] ${rel}: key "${key}" placeholder mismatch (en: [${enPh.join(", ")}], ${code}: [${locPh.join(", ")}])`,
        );
      }
    }
  }

  // 4. Verify all literal t("...") calls reference existing keys in en.ts
  for (const file of walk(srcRoot)) {
    const rel = path.relative(webRoot, file).replace(/\\/g, "/");
    if (rel.startsWith("src/lib/locales/")) continue;
    const lines = fs.readFileSync(file, "utf8").split(/\r?\n/);
    lines.forEach((line, idx) => {
      const trimmed = line.trim();
      if (trimmed.startsWith("//") || trimmed.startsWith("*")) return;
      T_CALL_RE.lastIndex = 0;
      let m;
      while ((m = T_CALL_RE.exec(line)) !== null) {
        const key = m[1];
        if (!en.map.has(key)) {
          errors.push(`[i18n-ref] web/${rel}:${idx + 1}: unknown translation key "${key}"`);
        }
      }
    });
  }

  // 5. Flag hardcoded CJK text in JSX text nodes or visible JSX string attributes
  const CJK_CLASS = "[\\u4e00-\\u9fff\\u3040-\\u30ff\\uac00-\\ud7af]";
  const JSX_TEXT_CJK_RE = new RegExp(`>[^<{]*${CJK_CLASS}[^<{]*<`);
  const JSX_ATTR_CJK_RE = new RegExp(
    `\\b(?:title|placeholder|aria-label|label)\\s*=\\s*"[^"]*${CJK_CLASS}[^"]*"`,
  );
  for (const file of walk(srcRoot)) {
    const rel = path.relative(webRoot, file).replace(/\\/g, "/");
    if (!rel.endsWith(".tsx")) continue;
    if (rel !== "src/App.tsx" && !rel.startsWith("src/components/")) continue;
    if (rel.startsWith("src/components/ui/") || rel.startsWith("src/components/ai/")) {
      continue;
    }
    const lines = fs.readFileSync(file, "utf8").split(/\r?\n/);
    lines.forEach((line, idx) => {
      const trimmed = line.trim();
      if (trimmed.startsWith("//") || trimmed.startsWith("*") || trimmed.startsWith("/*")) {
        return;
      }
      if (JSX_TEXT_CJK_RE.test(line) || JSX_ATTR_CJK_RE.test(line)) {
        errors.push(`[i18n-hardcoded] web/${rel}:${idx + 1}: hardcoded CJK JSX text/attr (${trimmed.slice(0, 90)})`);
      }
    });
  }
}

if (errors.length > 0) {
  console.error(`lint:i18n FAILED (${errors.length} violation(s)):`);
  for (const e of errors) console.error("  " + e);
  process.exit(1);
}

console.log(
  `lint:i18n PASSED (8 locales, ${en.map.size} keys each, 0 violations)`,
);
