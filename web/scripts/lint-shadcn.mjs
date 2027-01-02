import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(__dirname, "..");
const srcRoot = path.join(webRoot, "src");
const uiDir = path.join(srcRoot, "components", "ui");

// Official slugs from https://ui.shadcn.com/docs/components
const OFFICIAL_SHADCN_UI_SLUGS = new Set([
  "accordion",
  "alert",
  "alert-dialog",
  "aspect-ratio",
  "avatar",
  "badge",
  "breadcrumb",
  "button",
  "button-group",
  "calendar",
  "card",
  "carousel",
  "chart",
  "checkbox",
  "collapsible",
  "combobox",
  "command",
  "context-menu",
  "data-table",
  "date-picker",
  "dialog",
  "drawer",
  "dropdown-menu",
  "empty",
  "field",
  "form",
  "hover-card",
  "input",
  "input-group",
  "input-otp",
  "item",
  "kbd",
  "label",
  "menubar",
  "native-select",
  "navigation-menu",
  "pagination",
  "popover",
  "progress",
  "radio-group",
  "resizable",
  "scroll-area",
  "select",
  "separator",
  "sheet",
  "sidebar",
  "skeleton",
  "slider",
  "sonner",
  "spinner",
  "switch",
  "table",
  "tabs",
  "textarea",
  "toast",
  "toggle",
  "toggle-group",
  "tooltip",
  "typography",
]);

const FORBIDDEN_TAG_RE =
  /<(button|input|textarea|select|dialog|progress|details|summary)(?=\s|>|\/|$)/g;
const DANGEROUS_HTML_RE = /\b(dangerouslySetInnerHTML|innerHTML|outerHTML)\b/;
const EXTERNAL_URL_RE = /https?:\/\/(?!127\.0\.0\.1|localhost|www\.w3\.org)/i;
const FORBIDDEN_BLOB_RE = /\bURL\.createObjectURL\b|["'`]blob:/;

const errors = [];

// 1. Validate web/src/components/ui/* strictly match official shadcn/ui slugs
if (fs.existsSync(uiDir)) {
  for (const entry of fs.readdirSync(uiDir)) {
    if (!entry.endsWith(".tsx")) continue;
    const slug = entry.slice(0, -4);
    if (!OFFICIAL_SHADCN_UI_SLUGS.has(slug)) {
      errors.push(
        `[ui-allowlist] src/components/ui/${entry}: '${slug}' is NOT an official https://ui.shadcn.com/docs/components slug`,
      );
    }
  }
}

// 2. Recursively scan src/**/*.{ts,tsx}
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

const files = walk(srcRoot);
for (const file of files) {
  const rel = path.relative(webRoot, file).replace(/\\/g, "/");
  const content = fs.readFileSync(file, "utf8");
  const lines = content.split(/\r?\n/);

  const isPrimitiveDir =
    rel.startsWith("src/components/ui/") ||
    rel.startsWith("src/components/ai/");
  const isLocaleFile = rel.startsWith("src/lib/locales/");

  lines.forEach((line, idx) => {
    const lineNo = idx + 1;

    // Dangerous DOM sinks forbidden everywhere
    if (DANGEROUS_HTML_RE.test(line)) {
      errors.push(`[csp] ${rel}:${lineNo}: forbidden DOM sink (${line.trim()})`);
    }

    // External URLs forbidden in CSS/JSX/TS (skip plain comments & locale text descriptions)
    const trimmed = line.trim();
    if (
      !trimmed.startsWith("//") &&
      !trimmed.startsWith("*") &&
      !trimmed.startsWith("/*") &&
      FORBIDDEN_BLOB_RE.test(line)
    ) {
      errors.push(
        `[csp-blob] ${rel}:${lineNo}: blob: URLs / URL.createObjectURL forbidden under strict CSP (${trimmed})`,
      );
    }

    if (
      !isLocaleFile &&
      !trimmed.startsWith("//") &&
      !trimmed.startsWith("*") &&
      !trimmed.startsWith("/*") &&
      EXTERNAL_URL_RE.test(line)
    ) {
      errors.push(
        `[external-url] ${rel}:${lineNo}: external URL forbidden under strict CSP (${trimmed})`,
      );
    }

    // Forbidden raw HTML interactive controls outside ui/ and ai/
    if (!isPrimitiveDir && rel.endsWith(".tsx")) {
      if (trimmed.startsWith("//") || trimmed.startsWith("*")) return;
      FORBIDDEN_TAG_RE.lastIndex = 0;
      let m;
      while ((m = FORBIDDEN_TAG_RE.exec(line)) !== null) {
        const tag = m[1];
        // Narrowly allow hidden <input type="file" ...> ONLY when explicitly annotated
        if (tag === "input") {
          const prevLine = idx > 0 ? lines[idx - 1] : "";
          const nearby = `${prevLine}\n${lines.slice(idx, Math.min(idx + 8, lines.length)).join("\n")}`;
          const isMarkedFileInput =
            nearby.includes("shadcn-file-input") &&
            /type\s*=\s*["']file["']/.test(nearby);
          if (isMarkedFileInput) continue;
        }
        errors.push(
          `[shadcn-only] ${rel}:${lineNo}: raw <${tag}> forbidden; use official shadcn/ui component from @/components/ui/*`,
        );
      }
    }
  });
}

// 3. Ensure only a single @radix-ui/react-dismissable-layer version exists in pnpm-lock.yaml
const lockPath = path.join(webRoot, "pnpm-lock.yaml");
if (fs.existsSync(lockPath)) {
  const lockContent = fs.readFileSync(lockPath, "utf8");
  const versions = new Set(
    [
      ...lockContent.matchAll(
        /['"]?@radix-ui\/react-dismissable-layer@(\d+\.\d+\.\d+)/g,
      ),
    ].map((m) => m[1]),
  );
  if (versions.size > 1) {
    errors.push(
      `[radix-dedupe] pnpm-lock.yaml contains multiple @radix-ui/react-dismissable-layer versions (${[...versions].join(", ")}); duplicate singletons leak body { pointer-events: none } and break mouse clicks`,
    );
  }
}

// 3. Pages of the plugins that come with Tomo run in a frame without these components. They keep
// the same line: no HTML from strings, no address outside.
const repoRoot = path.resolve(webRoot, "..");
const pageFiles = [];
function walkPages(dir) {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkPages(full);
    else if (/\.(html|css|m?js)$/.test(entry.name)) pageFiles.push(full);
  }
}
walkPages(path.join(repoRoot, "crates/ade-kernel/builtin-plugins"));
walkPages(path.join(repoRoot, "crates/ade-kernel/plugin-host"));
for (const file of pageFiles) {
  const rel = path.relative(repoRoot, file).replace(/\\/g, "/");
  fs.readFileSync(file, "utf8").split(/\r?\n/).forEach((line, idx) => {
    if (DANGEROUS_HTML_RE.test(line)) errors.push(`[csp] ${rel}:${idx + 1}: forbidden DOM sink (${line.trim()})`);
    if (EXTERNAL_URL_RE.test(line)) errors.push(`[external-url] ${rel}:${idx + 1}: external URL in a page of Tomo's own plugins (${line.trim()})`);
  });
}

if (errors.length > 0) {
  console.error(`lint:shadcn FAILED (${errors.length} violation(s)):`);
  for (const e of errors) console.error("  " + e);
  process.exit(1);
}

console.log(
  `lint:shadcn PASSED (${files.length + pageFiles.length} source files checked, 0 violations)`,
);
