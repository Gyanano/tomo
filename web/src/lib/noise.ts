/** Harness lifecycle lines that older kernels logged as status events. */
const HARNESS_NOISE_RE =
  /^(?:\[status\]\s*)?(?:task_started|task_progress|task_notification)\b/;

const LIFECYCLE_NOISE_RE =
  /^(?:\S+ )?turn (?:completed|cancelled|canceled)(?: \((?:in|out|tools)=\d+(?:, (?:in|out|tools)=\d+)*\))?$/i;

/** Clean-exit, memory, and driver bookkeeping lines. They belong in the collapsed details. */
const TECHNICAL_RE =
  /^(?:\[exit=(?:Some\(0\)|0)\]|\[memory\] saved\b|(?:\[status\]\s*)?Driver '[^']*' completed turn\b)/;

const NO_CODE_PREFIX_RE =
  /^finished without code changes; nothing to merge:\s*/i;
const REVIEW_READY_PREFIX_RE =
  /^ready for review & merge \(\d+ changed file(?:s|\(s\))?\):\s*/i;

/** The kernel bounds long summaries, so the closing tag can be missing. */
const MEMORY_BLOCK_RE = /<tomo_memory>[\s\S]*?(?:<\/tomo_memory>|$)/gi;

/** Driver placeholders such as `codex turn completed (in=1, out=2)`. Mirrors the kernel's `is_lifecycle_noise`. */
export function isLifecycleNoise(text: string): boolean {
  return LIFECYCLE_NOISE_RE.test(text.trim());
}

/** Lines that the conversation never shows. */
export function isStreamNoise(text: string): boolean {
  return HARNESS_NOISE_RE.test(text.trim()) || isLifecycleNoise(text);
}

export function isTechnicalLine(text: string): boolean {
  return TECHNICAL_RE.test(text.trim());
}

/** The agent's own words in an attention summary, or an empty string if there are none. */
export function stripAttentionPrefix(summary: string): string {
  const body = summary
    .trim()
    .replace(NO_CODE_PREFIX_RE, "")
    .replace(REVIEW_READY_PREFIX_RE, "")
    .replace(MEMORY_BLOCK_RE, "")
    .trim();
  return isLifecycleNoise(body) ? "" : body;
}
