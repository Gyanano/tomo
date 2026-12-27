import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function basename(p: string): string {
  if (!p) return "repository";
  const clean = p.replace(/[/\\]+$/, "");
  const parts = clean.split(/[/\\]/);
  return parts[parts.length - 1] || clean;
}

export function shortRef(ref: string): string {
  return ref.replace(/^refs\/heads\//, "").replace(/^refs\/remotes\//, "");
}

export function deriveTitle(prompt: string): string {
  const firstLine = prompt
    .split(/\r?\n/)
    .map((l) => l.trim())
    .find((l) => l.length > 0);
  if (!firstLine) return "Untitled task";
  const clean = firstLine.replace(/\s+/g, " ");
  return clean.length > 64 ? clean.slice(0, 61) + "..." : clean;
}

export function formatElapsed(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  const totalSec = Math.floor(ms / 1000);
  if (totalSec < 60) return `${totalSec}s`;
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  if (m < 60) return `${m}m ${s}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}

export function formatClock(tsMs: number): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return "";
  try {
    return new Date(tsMs).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return "";
  }
}

export function parseArgs(raw: string): string[] {
  const out: string[] = [];
  let cur = "";
  let quote: "'" | '"' | null = null;
  let escaping = false;

  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (escaping) {
      cur += ch;
      escaping = false;
      continue;
    }
    if (ch === "\\" && quote !== "'") {
      escaping = true;
      continue;
    }
    if (quote) {
      if (ch === quote) {
        quote = null;
      } else {
        cur += ch;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (cur.length > 0) {
        out.push(cur);
        cur = "";
      }
      continue;
    }
    cur += ch;
  }
  if (cur.length > 0) {
    out.push(cur);
  }
  return out;
}

export function formatArgs(args: string[]): string {
  return args
    .map((arg) => {
      if (!arg) return '""';
      if (/[\s"'\\]/.test(arg)) {
        return `"${arg.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
      }
      return arg;
    })
    .join(" ");
}

export function stateTone(
  state: string,
): "ok" | "warn" | "danger" | "info" | "neutral" {
  const s = state.toLowerCase();
  if (
    s.includes("integrated") ||
    s.includes("passed") ||
    s.includes("complete") ||
    s.includes("verified") ||
    s.includes("done")
  ) {
    return "ok";
  }
  if (
    s.includes("wait") ||
    s.includes("block") ||
    s.includes("quarantin") ||
    s.includes("pending") ||
    s.includes("flaky") ||
    s.includes("attention")
  ) {
    return "warn";
  }
  if (
    s.includes("fail") ||
    s.includes("cancel") ||
    s.includes("abort") ||
    s.includes("reject") ||
    s.includes("error")
  ) {
    return "danger";
  }
  if (
    s.includes("run") ||
    s.includes("verify") ||
    s.includes("ready") ||
    s.includes("active")
  ) {
    return "info";
  }
  return "neutral";
}

export function driverLabel(driver: string): string {
  const d = driver.toLowerCase();
  if (d === "claude") return "Claude Code";
  if (d === "codex") return "Codex";
  if (d === "gemini") return "Gemini CLI";
  if (d === "opencode") return "OpenCode";
  if (d === "pi") return "Pi";
  if (d === "cursor") return "Cursor Agent";
  if (d === "mock") return "Mock";
  return driver || "Unknown";
}

export function extractAttemptDriverFromLogs(logs: string[]): string | null {
  for (const line of logs) {
    const m = line.match(/driver[=:\s]+(claude|codex|mock)/i);
    if (m) return m[1].toLowerCase();
  }
  return null;
}

export function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    return navigator.clipboard
      .writeText(text)
      .then(() => true)
      .catch(() => fallbackCopy(text));
  }
  return Promise.resolve(fallbackCopy(text));
}

function fallbackCopy(text: string): boolean {
  try {
    const el = document.createElement("textarea");
    el.value = text;
    el.setAttribute("readonly", "");
    el.style.position = "fixed";
    el.style.opacity = "0";
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}

export const READONLY_TOOLTIP =
  "Open console URL with #token=... to unlock actions";
