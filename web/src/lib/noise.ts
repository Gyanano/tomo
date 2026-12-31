/** Harness lifecycle lines that older kernels logged as status events. */
const HARNESS_NOISE_RE =
  /^(?:\[status\]\s*)?(?:task_started|task_progress|task_notification)\b/;

const LIFECYCLE_NOISE_RE =
  /^(?:\S+ )?turn (?:completed|cancelled|canceled)(?: \((?:in|out|tools)=\d+(?:, (?:in|out|tools)=\d+)*\))?$/i;

/** Clean-exit, memory, and driver bookkeeping lines. The conversation leaves them out. */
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

/** Parses `[TOMO_PREFLIGHT_EXHAUSTED:{verify|review}:{rounds}]` structured escalation text. */
export function parsePreflightExhaustedQuestion(
  raw: string,
): { source: "verify" | "review"; rounds: string; detail: string } | null {
  const m = raw
    .trim()
    .match(/^\[TOMO_PREFLIGHT_EXHAUSTED:(verify|review):(\d+)\](?:\r?\n([\s\S]*))?$/);
  if (!m) return null;
  return {
    source: m[1] === "review" ? "review" : "verify",
    rounds: m[2],
    detail: (m[3] ?? "").trim(),
  };
}

/** The agent's own words in an attention summary, or an empty string if there are none. */
export function stripAttentionPrefix(summary: string): string {
  const body = stripReviewVerdictLine(
    summary
      .trim()
      .replace(NO_CODE_PREFIX_RE, "")
      .replace(REVIEW_READY_PREFIX_RE, "")
      .replace(MEMORY_BLOCK_RE, "")
      .trim(),
  );
  return isLifecycleNoise(body) ? "" : body;
}

const FENCED_ERROR_TRACE_RE = /^```tomo-error-trace\r?\n([\s\S]*?)\r?\n```$/;
const LEGACY_CONFIRM_PREFIX_RE = /^需要你的确认（任务 #\d+）：\s*([\s\S]+)$/;
const LEGACY_SUPPRESSED_BODY_RE =
  /^(?:The turn ended without declaring an outcome\.?|Ready for review & merge\b.*|turn completed\.?|codex turn completed\b.*)$/i;
const LEGACY_ERROR_BODY_RE =
  /(?:^Verification ended with\s+|\bInfraError\b|\bmaterialization failed\b|\bunsafe archive path\b|\bexit code \d+\b|\bError:)/i;

export type AssistantChatContentKind =
  | { kind: "normal" }
  | { kind: "suppress" }
  | { kind: "error_trace"; trace: string };

/**
 * Classifies persisted and live assistant chat messages so routine English event chatter
 * stays out of the timeline and technical errors render inside `<StackTrace>`.
 */
export function classifyAssistantChatContent(
  content: string,
): AssistantChatContentKind {
  const trimmed = content.trim();
  if (!trimmed) return { kind: "normal" };

  const fenced = FENCED_ERROR_TRACE_RE.exec(trimmed);
  if (fenced) {
    return { kind: "error_trace", trace: fenced[1].trim() };
  }

  if (isStreamNoise(trimmed) || LEGACY_SUPPRESSED_BODY_RE.test(trimmed)) {
    return { kind: "suppress" };
  }

  const legacy = LEGACY_CONFIRM_PREFIX_RE.exec(trimmed);
  if (legacy) {
    const body = legacy[1].trim();
    if (isStreamNoise(body) || LEGACY_SUPPRESSED_BODY_RE.test(body)) {
      return { kind: "suppress" };
    }
    if (LEGACY_ERROR_BODY_RE.test(body)) {
      return { kind: "error_trace", trace: body };
    }
  }

  return { kind: "normal" };
}

const UNDECLARED_QUESTION_RE =
  /^The turn ended without declaring an outcome\.?$/i;
const TURN_OUTCOME_FENCE_RE =
  /\s*```tomo-turn-outcome\r?\n[\s\S]*?\r?\n```\s*/g;
const LEGACY_ANSWER_LOG_RE =
  /^Answered question #\d+:\s*The user answered your clarification question\.\r?\nQuestion:[\s\S]*?\r?\n(?:Answer:\s*([\s\S]*?)|Selected option:\s*([^\r\n]+))\r?\nContinue with this (?:answer|choice)\.?$/i;

export function isUndeclaredOutcomeQuestion(summary: string): boolean {
  return UNDECLARED_QUESTION_RE.test(summary.trim());
}

/** Strips an exact trailing `TOMO_REVIEW_VERDICT:` marker line from review prose. */
const REVIEW_VERDICT_LINE_RE =
  /(?:\r?\n)?[ \t]*TOMO_REVIEW_VERDICT:\s*(?:approved|changes_requested)[ \t]*$/i;

/** Internal review, check, and auto-merge bookkeeping lines, left out of the conversation. Checks
 * that fail stay visible, and the end of the conversation names the result. */
const INTERNAL_REVIEW_OR_MERGE_RE =
  /^(?:\[(?:review|auto-merge|verify)\]\s*)?(?:Verdict recorded:|Missing or malformed final-line TOMO_REVIEW_VERDICT|Discarded stale review|Failed to record review verdict|Starting read-only cross-review|Auto-merge |Integrated candidate |Skipped automatic read-only review|Post-CAS |preflight (?:fetch skipped|program |sandbox unavailable|permit unavailable|error|failed|skipped|passed)|Ready for review & merge\b|Running checks: |Checks passed: |No checks apply to this change|Starting Verify & Merge|Verify & Merge outcome: Passed\b)/i;

const REVIEW_FINISHED_PREFIX_RE =
  /^(?:\[review\]\s*)?Review finished \(exit=0\):\s*/i;

export function stripReviewVerdictLine(text: string): string {
  return text.trimEnd().replace(REVIEW_VERDICT_LINE_RE, "").trimEnd();
}

export function stripReviewFinishedPrefix(text: string): string {
  return stripReviewVerdictLine(text.trim().replace(REVIEW_FINISHED_PREFIX_RE, ""));
}

/** Whether the last merge had no checks to run, by the lines of its log. */
export function mergedWithoutChecks(lines: readonly string[]): boolean {
  const last = lines
    .filter((l) => /^(?:Checks passed: |No checks apply to this change)/.test(l.trim()))
    .at(-1);
  return last !== undefined && !last.trim().startsWith("Checks passed");
}

export function isInternalReviewOrMergeLine(text: string): boolean {
  return INTERNAL_REVIEW_OR_MERGE_RE.test(text.trim());
}

/** Strips any fenced `tomo-turn-outcome` trailer from displayed assistant markdown. */
export function stripTurnOutcomeFence(text: string): string {
  const withoutFence = text.includes("```tomo-turn-outcome")
    ? text.replace(TURN_OUTCOME_FENCE_RE, "\n").trim()
    : text;
  return stripReviewVerdictLine(withoutFence);
}

/** Formats legacy internal `[user] Answered question #N: ...` logs as the clean human reply. */
export function cleanUserAnswerLog(text: string): string {
  const m = LEGACY_ANSWER_LOG_RE.exec(text.trim());
  if (!m) return text;
  return (m[1] ?? m[2] ?? text).trim();
}
