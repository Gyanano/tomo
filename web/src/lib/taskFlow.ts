import type { TranslationKey } from "./locales/en";
import type { TranslateFn } from "./i18n";
import { translateState } from "./i18n";
import { stripMarkdown } from "./markdown";
import { stripAttentionPrefix } from "./noise";
import {
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptEvents,
  getAttemptMeta,
  isAttemptReviewing,
  isTerminalState,
  normalizeLifecycleState,
} from "./selectors";
import type { InboxItem, ViewsSnapshot } from "./types";

const MAX_LINE_CHARS = 200;

export function isSatisfiedState(state: string): boolean {
  return /integrated|succeeded|completed|done/.test(
    normalizeLifecycleState(state),
  );
}

export function isFailedState(state: string): boolean {
  return /fail|cancel|abort|reject|abandon/.test(
    normalizeLifecycleState(state),
  );
}

export type FlowTone = "ok" | "warn" | "danger" | "info" | "neutral";

/**
 * `stateTone` treats `Succeeded` as neutral, so the flow maps finished states itself.
 * `isResult` marks a delivered answer, whose waiting state is not a warning.
 */
export function flowTone(
  state: string,
  needsHuman = false,
  isResult = false,
): FlowTone {
  if (needsHuman) return "warn";
  if (isSatisfiedState(state)) return "ok";
  if (isFailedState(state)) return "danger";
  const s = normalizeLifecycleState(state);
  if (s.includes("waitinghuman")) return isResult ? "info" : "warn";
  if (s.includes("integrationpending")) return "warn";
  if (/blocked|queued|runnable|unknown|returned/.test(s)) return "neutral";
  return "info";
}

export const TONE_DOT: Record<FlowTone, string> = {
  ok: "bg-status-ok",
  warn: "bg-status-warn",
  danger: "bg-status-danger",
  info: "bg-status-info",
  neutral: "bg-fg-subtle",
};

const TRUST_KEYS: Record<string, TranslationKey> = {
  untrustedexternal: "dag.trustExternal",
  internalderived: "dag.trustInternal",
  humanauthored: "dag.trustHuman",
  trustedkernel: "dag.trustKernel",
};

/** Null when the kernel reported no known trust level. */
export function trustLabel(t: TranslateFn, trust?: string): string | null {
  const key = TRUST_KEYS[normalizeLifecycleState(trust ?? "")];
  return key ? t(key) : null;
}

function firstLine(text: string): string {
  const line = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .find(Boolean);
  return stripMarkdown((line ?? "").slice(0, MAX_LINE_CHARS));
}

/** One line on what an attempt produced, or an empty string if it produced nothing yet. */
export function attemptOutcomeLine(
  views: ViewsSnapshot | null,
  attemptId: number,
): string {
  const diff = getAttemptDiff(views, attemptId);
  const summary = diff?.diff_summary?.trim() ?? "";
  // The kernel usually stores a raw patch here, which says less than the agent's closing message.
  if (summary && !/^(diff --git|---|\+\+\+|@@|index )/.test(summary)) {
    return firstLine(summary);
  }
  const closing = getAttemptEvents(views, attemptId)
    .filter((ev) => ev.kind === "assistant")
    .pop();
  return (
    (closing && firstLine(closing.detail)) ||
    (diff?.changed_paths.slice(0, 3).join(", ") ?? "")
  );
}

const PROGRESS_NOISE = /^(status|diagnostic|exit|cmd_done|tool_output|review_trace)$/;

export function isAttemptActive(
  views: ViewsSnapshot | null,
  attemptId: number,
  state: string,
): boolean {
  return (
    !isTerminalState(state) &&
    (getAttemptDriverState(views, attemptId) === "Running" ||
      isAttemptReviewing(views, attemptId))
  );
}

/** What an attempt is doing now, waits for, or produced. */
export function attemptNowLine(
  t: TranslateFn,
  views: ViewsSnapshot | null,
  attemptId: number,
  state: string,
  attention?: InboxItem,
): string {
  if (isAttemptActive(views, attemptId, state)) {
    const latest = getAttemptEvents(views, attemptId)
      .filter((ev) => !PROGRESS_NOISE.test(ev.kind))
      .pop();
    if (latest) {
      const detail = firstLine(latest.detail);
      return detail ? `${latest.title}: ${detail}` : latest.title;
    }
    return t("human.workingParallel");
  }
  const asked = attention
    ? firstLine(stripAttentionPrefix(attention.attention.summary))
    : "";
  if (asked) return asked;
  return attemptOutcomeLine(views, attemptId) || translateState(t, state);
}

export function attemptElapsedMs(
  views: ViewsSnapshot | null,
  attemptId: number,
): number {
  return getAttemptMeta(views, attemptId)?.elapsed_ms ?? 0;
}

/** Cubic path between two points, leaving and entering horizontally. */
export function curvePath(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
): string {
  const dx = Math.max(32, Math.abs(x2 - x1) * 0.5);
  return `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
}

/** Longest-path layer per node. Unknown parents are ignored and cycles are cut. */
export function computeLayers(
  ids: number[],
  parentsOf: (id: number) => number[],
): Map<number, number> {
  const known = new Set(ids);
  const layers = new Map<number, number>();
  const visiting = new Set<number>();
  const visit = (id: number): number => {
    const cached = layers.get(id);
    if (cached !== undefined) return cached;
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const layer = parentsOf(id)
      .filter((p) => known.has(p))
      .reduce((max, p) => Math.max(max, visit(p) + 1), 0);
    visiting.delete(id);
    layers.set(id, layer);
    return layer;
  };
  for (const id of ids) visit(id);
  return layers;
}
