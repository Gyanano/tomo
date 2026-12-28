export interface ModelPreset {
  label: string;
  value: string;
}

export const CUSTOM_MODEL_VALUE = "__custom__";
export const DEFAULT_MODEL_VALUE = "__default__";

export const DRIVER_MODEL_PRESETS: Record<string, ModelPreset[]> = {
  claude: [
    { label: "claude-opus-5-6", value: "claude-opus-5-6" },
    { label: "claude-fable-5-2", value: "claude-fable-5-2" },
    { label: "claude-sonnet-5-6", value: "claude-sonnet-5-6" },
    { label: "claude-haiku-5-5", value: "claude-haiku-5-5" },
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6" },
    { label: "claude-haiku-4-5", value: "claude-haiku-4-5" },
  ],
  codex: [
    { label: "gpt-6.3-astra", value: "gpt-6.3-astra" },
    { label: "gpt-6.2-astra", value: "gpt-6.2-astra" },
    { label: "gpt-5.4", value: "gpt-5.4" },
    { label: "gpt-5.4-mini", value: "gpt-5.4-mini" },
    { label: "o3", value: "o3" },
  ],
  agy: [
    { label: "gemini-4-neon-high", value: "gemini-4-neon-high" },
    { label: "gemini-4-carbon-high", value: "gemini-4-carbon-high" },
    { label: "gemini-helium-high", value: "gemini-helium-high" },
    { label: "gemini-4-neon-medium", value: "gemini-4-neon-medium" },
    { label: "gemini-helium-medium", value: "gemini-helium-medium" },
  ],
  opencode: [
    {
      label: "anthropic/claude-sonnet-4-6",
      value: "anthropic/claude-sonnet-4-6",
    },
    { label: "openai/gpt-5.4", value: "openai/gpt-5.4" },
    { label: "deepseek/deepseek-chat", value: "deepseek/deepseek-chat" },
  ],
  pi: [
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6" },
    { label: "gpt-5.4", value: "gpt-5.4" },
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro" },
  ],
  openai_api: [
    { label: "gpt-5.4", value: "gpt-5.4" },
    { label: "gpt-5.4-mini", value: "gpt-5.4-mini" },
    { label: "o3", value: "o3" },
    { label: "o4-mini", value: "o4-mini" },
    { label: "gpt-4.1", value: "gpt-4.1" },
  ],
  anthropic_api: [
    { label: "claude-opus-5-6", value: "claude-opus-5-6" },
    { label: "claude-sonnet-5-6", value: "claude-sonnet-5-6" },
    { label: "claude-haiku-5-5", value: "claude-haiku-5-5" },
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6" },
    { label: "claude-haiku-4-5", value: "claude-haiku-4-5" },
  ],
  gemini_api: [
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro" },
    { label: "gemini-2.5-flash", value: "gemini-2.5-flash" },
    { label: "gemini-2.5-flash-lite", value: "gemini-2.5-flash-lite" },
  ],
  deepseek_api: [
    { label: "deepseek-v4-flash", value: "deepseek-v4-flash" },
    { label: "deepseek-reasoner", value: "deepseek-reasoner" },
    { label: "deepseek-chat", value: "deepseek-chat" },
  ],
};

export function getDriverModelPresets(driver: string): ModelPreset[] {
  return DRIVER_MODEL_PRESETS[driver.trim().toLowerCase()] ?? [];
}

/** True only for drivers whose CLI/API adapter consumes `reasoning_effort` (R1-09). */
export function driverSupportsReasoningEffort(driver: string): boolean {
  const d = driver.trim().toLowerCase();
  return (
    d === "claude" ||
    d === "codex" ||
    d === "agy" ||
    d === "openai_api" ||
    d === "anthropic_api" ||
    d === "gemini_api"
  );
}

/** True only for adapters that accept `off` (`agy` and Direct APIs); Claude/Codex CLIs accept low/medium/high only. */
export function driverSupportsOffReasoning(driver: string): boolean {
  const d = driver.trim().toLowerCase();
  return (
    d === "agy" ||
    d === "openai_api" ||
    d === "anthropic_api" ||
    d === "gemini_api"
  );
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

export function formatContextK(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
  }
  return `${Math.round(tokens / 1000)}k`;
}
