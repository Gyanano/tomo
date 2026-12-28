export interface ModelPreset {
  label: string;
  value: string;
  contextK?: number;
}

export const CUSTOM_MODEL_VALUE = "__custom__";
export const DEFAULT_MODEL_VALUE = "__default__";

export const DRIVER_MODEL_PRESETS: Record<string, ModelPreset[]> = {
  claude: [
    { label: "claude-opus-5-6", value: "claude-opus-5-6", contextK: 200 },
    { label: "claude-fable-5-2", value: "claude-fable-5-2", contextK: 200 },
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6", contextK: 200 },
    { label: "claude-haiku-4-5", value: "claude-haiku-4-5", contextK: 200 },
  ],
  codex: [
    { label: "gpt-6.3-astra", value: "gpt-6.3-astra", contextK: 200 },
    { label: "gpt-6.2-astra", value: "gpt-6.2-astra", contextK: 200 },
    { label: "gpt-5.4", value: "gpt-5.4", contextK: 200 },
    { label: "gpt-5.4-mini", value: "gpt-5.4-mini", contextK: 200 },
    { label: "o3", value: "o3", contextK: 200 },
  ],
  gemini: [
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro", contextK: 1000 },
    { label: "gemini-2.5-flash", value: "gemini-2.5-flash", contextK: 1000 },
    {
      label: "gemini-2.5-flash-lite",
      value: "gemini-2.5-flash-lite",
      contextK: 1000,
    },
  ],
  opencode: [
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6", contextK: 200 },
    { label: "gpt-5.4", value: "gpt-5.4", contextK: 200 },
    { label: "deepseek-chat", value: "deepseek-chat", contextK: 128 },
  ],
  pi: [
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6", contextK: 200 },
    { label: "gpt-5.4", value: "gpt-5.4", contextK: 200 },
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro", contextK: 1000 },
  ],
  cursor: [
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6", contextK: 200 },
    { label: "gpt-5.4", value: "gpt-5.4", contextK: 200 },
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro", contextK: 1000 },
  ],
  openai_api: [
    { label: "gpt-5.4", value: "gpt-5.4", contextK: 200 },
    { label: "gpt-5.4-mini", value: "gpt-5.4-mini", contextK: 200 },
    { label: "o3", value: "o3", contextK: 200 },
    { label: "o4-mini", value: "o4-mini", contextK: 200 },
    { label: "gpt-4.1", value: "gpt-4.1", contextK: 1000 },
  ],
  anthropic_api: [
    { label: "claude-opus-5-6", value: "claude-opus-5-6", contextK: 200 },
    { label: "claude-sonnet-4-6", value: "claude-sonnet-4-6", contextK: 200 },
    { label: "claude-haiku-4-5", value: "claude-haiku-4-5", contextK: 200 },
  ],
  gemini_api: [
    { label: "gemini-2.5-pro", value: "gemini-2.5-pro", contextK: 1000 },
    { label: "gemini-2.5-flash", value: "gemini-2.5-flash", contextK: 1000 },
    {
      label: "gemini-2.5-flash-lite",
      value: "gemini-2.5-flash-lite",
      contextK: 1000,
    },
  ],
  deepseek_api: [
    { label: "deepseek-reasoner", value: "deepseek-reasoner", contextK: 128 },
    { label: "deepseek-chat", value: "deepseek-chat", contextK: 128 },
  ],
};

export function getDriverModelPresets(driver: string): ModelPreset[] {
  return DRIVER_MODEL_PRESETS[driver.trim().toLowerCase()] ?? [];
}

/** Matches backend `model_context_window` so UI soft-budget options never exceed physical ceiling. */
export function resolveModelContextWindow(
  driver: string,
  model?: string | null,
): number {
  const d = driver.trim().toLowerCase();
  const m = (model ?? "").trim().toLowerCase();
  if (m.includes("gemini") || m.includes("gpt-4.1")) return 1_000_000;
  if (m.includes("deepseek")) return 128_000;
  if (
    m.includes("claude") ||
    m.includes("gpt-5") ||
    m.includes("gpt-6") ||
    m.includes("astra") ||
    m.includes("o3") ||
    m.includes("o4")
  ) {
    return 200_000;
  }
  if (d.includes("gemini")) return 1_000_000;
  if (d.includes("deepseek")) return 128_000;
  if (
    d.includes("claude") ||
    d.includes("anthropic") ||
    d.includes("codex") ||
    d.includes("openai")
  ) {
    return 200_000;
  }
  return 128_000;
}

export const SOFT_CONTEXT_BUDGET_OPTIONS = [
  32_000, 64_000, 128_000, 200_000,
] as const;

export function formatContextK(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
  }
  return `${Math.round(tokens / 1000)}k`;
}
