import { engineCatalog } from "./catalog";
import type { ReasoningEffort, UserSettings } from "./types";

export interface ModelPreset {
  label: string;
  value: string;
}

export const CUSTOM_MODEL_VALUE = "__custom__";
export const DEFAULT_MODEL_VALUE = "__default__";

/** The models that the engine offered, with a short name for people. */
export function getDriverModelPresets(driver: string): ModelPreset[] {
  return engineCatalog(driver).models.map((m) => ({
    value: m.id,
    label: m.name && m.name !== m.id ? m.name : modelName(m.id),
  }));
}

/** Name of a model for people. */
export function formatModelDisplayLabel(driver: string, model?: string | null): string {
  const id = model?.trim() ?? "";
  return getDriverModelPresets(driver).find((p) => p.value === id)?.label ?? modelName(id);
}

/** The model that the engine takes on its own, if it says so. */
export function engineOwnModel(driver: string): string {
  return engineCatalog(driver).models.find((m) => m.is_default)?.id ?? "";
}

const NAME_WORDS: Record<string, string> = {
  gpt: "GPT",
  deepseek: "DeepSeek",
};

/** Short name for people, e.g. `Opus 5.6` for `claude-opus-5-6`. */
export function modelName(id: string): string {
  const bare = id.slice(id.lastIndexOf("/") + 1);
  if (!/^(claude|gpt|gemini|deepseek)-/.test(bare)) return id;
  // `5-6` is a version, and Claude needs no family name.
  const words = bare
    .replace(/^claude-/, "")
    .replace(/(\d)-(?=\d)/g, "$1.")
    .split("-")
    .map((w) => NAME_WORDS[w] ?? w.charAt(0).toUpperCase() + w.slice(1));
  return words.join(" ").replace(/^GPT /, "GPT-");
}

type ModelSettings = Partial<Pick<UserSettings, "api_providers" | "engine_defaults">>;

/** Model that a Bot runs with. Empty when the engine decides. */
export function resolveBotModel(
  driver: string,
  override?: string,
  settings?: ModelSettings | null,
): string {
  if (override?.trim()) return override.trim();
  const own = settings?.engine_defaults?.[driver]?.model.trim();
  if (own) return own;
  switch (driver) {
    case "openai_api":
      return settings?.api_providers?.openai?.model ?? "";
    case "anthropic_api":
      return settings?.api_providers?.anthropic?.model ?? "";
    case "gemini_api":
      return settings?.api_providers?.gemini?.model ?? "";
    case "deepseek_api":
      return settings?.api_providers?.deepseek?.model ?? "";
    default:
      return "";
  }
}

export const EFFORT_LABELS = {
  off: "settings.apiThinkingOff",
  low: "settings.apiThinkingLow",
  medium: "settings.apiThinkingMedium",
  high: "settings.apiThinkingHigh",
  xhigh: "settings.apiThinkingXHigh",
} as const;

export function getSupportedReasoningEfforts(
  driver: string,
  model?: string | null,
): ReasoningEffort[] {
  const chosen = model?.trim() || engineOwnModel(driver);
  const offered = engineCatalog(driver).models.find((m) => m.id === chosen)?.efforts;
  if (offered?.length) return offered;
  // The engine says nothing about it.
  const id = chosen.toLowerCase();
  switch (driver.trim().toLowerCase()) {
    case "dsh":
      return ["off", "low", "high", "xhigh"];
    case "agy":
      if (id.startsWith("gemini-pro-orchestrator")) return [];
      if (id === "gemini-4-carbon") return ["off", "low", "medium", "high"];
      break;
    case "claude":
    case "codex":
    case "opencode":
      return ["low", "medium", "high", "xhigh"];
    case "openai_api":
      if (id && !/^(o1|o3|o4|gpt-5|gpt-6)/.test(id) && !id.includes("astra")) {
        return [];
      }
      break;
    case "pi":
    case "anthropic_api":
    case "gemini_api":
      break;
    default:
      return [];
  }
  return ["off", "low", "medium", "high", "xhigh"];
}

export function driverSupportsReasoningEffort(
  driver: string,
  model?: string | null,
): boolean {
  return getSupportedReasoningEfforts(driver, model).length > 0;
}

export function driverSupportsOffReasoning(
  driver: string,
  model?: string | null,
): boolean {
  return getSupportedReasoningEfforts(driver, model).includes("off");
}

export function normalizeBotEffort(
  driver: string,
  model: string,
  effort?: "" | ReasoningEffort,
): "" | ReasoningEffort {
  if (!effort) return "";
  const levels = getSupportedReasoningEfforts(driver, model);
  if (levels.includes(effort)) return effort;
  return effort === "xhigh" && levels.includes("high") ? "high" : "";
}

/** Matches backend `settings.rs` model_override validation (UTF-8 byte length <= 128) so invalid IDs never save silently. */
export function isValidModelIdInput(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return true;
  if (new TextEncoder().encode(trimmed).length > 128 || trimmed.startsWith("-")) {
    return false;
  }
  return !/[\s\p{Cc}]/u.test(trimmed);
}

/**
 * Context windows (in tokens) by model ID prefix; the first match wins.
 * Mirrors `MODEL_CONTEXT_PREFIXES` in `crates/ade-kernel/src/context_budget.rs`
 * row for row, enforced by `scripts/lint-contracts.mjs`.
 */
export const MODEL_CONTEXT_PREFIXES: readonly (readonly [string, number])[] = [
  ["claude-haiku-4", 200_000],
  ["claude-", 1_000_000],
  ["gpt-5.4-mini", 400_000],
  ["gpt-6", 1_000_000],
  ["gpt-5", 1_000_000],
  ["gpt-4.1", 1_000_000],
  ["astra", 1_000_000],
  ["o3", 200_000],
  ["o4", 200_000],
  ["gemini", 1_000_000],
  ["deepseek", 1_000_000],
];

/** Codex CLI default window; larger API windows are not reachable through the CLI. */
export const CODEX_CLI_CONTEXT_WINDOW = 272_000;

/** Matches backend `model_context_window` so UI context limits never exceed the physical ceiling. */
export function resolveModelContextWindow(
  driver: string,
  model?: string | null,
): number {
  const d = driver.trim().toLowerCase();
  const m = (model ?? "").trim().toLowerCase();
  // Strip any `vendor/` prefix, e.g. `anthropic/claude-sonnet-4-6`.
  const bare = m.slice(m.lastIndexOf("/") + 1);
  const isCodex = d.includes("codex");
  const known = MODEL_CONTEXT_PREFIXES.find(([prefix]) =>
    bare.startsWith(prefix),
  );
  if (known) {
    return isCodex ? Math.min(known[1], CODEX_CLI_CONTEXT_WINDOW) : known[1];
  }
  // Driver defaults apply when the model is empty or unrecognized.
  if (d === "agy" || d.includes("gemini") || d.includes("deepseek")) {
    return 1_000_000;
  }
  if (isCodex) return CODEX_CLI_CONTEXT_WINDOW;
  if (
    d.includes("claude") ||
    d.includes("anthropic") ||
    d.includes("openai")
  ) {
    return 200_000;
  }
  return 128_000;
}

export const SOFT_CONTEXT_BUDGET_OPTIONS = [
  64_000, 128_000, 200_000, 400_000,
] as const;

/** Token count for usage labels, e.g. `950` or `12.3k`. */
export function formatTokenCount(tokens: number): string {
  return tokens >= 1000 ? `${(tokens / 1000).toFixed(1)}k` : String(tokens);
}

export function formatContextK(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
  }
  return `${Math.round(tokens / 1000)}k`;
}
