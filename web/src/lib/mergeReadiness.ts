import type { TranslationKey } from "./i18n";
import { isUndeclaredOutcomeQuestion } from "./noise";
import {
  classifyAttention,
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptInterruption,
  getAttemptPendingAttention,
  isAttemptReviewing,
  isMergeReconcile,
  isNoCodeAttempt,
} from "./selectors";
import type { ViewsSnapshot } from "./types";

export { isNoCodeAttempt };

export interface MergeReadinessResult {
  /** The kernel would accept a verify-merge request now. Callers still gate on the token. */
  canVerifyMerge: boolean;
  /** The attempt finished without code changes and its result can be adopted instead. */
  canAdopt: boolean;
  isNoCode: boolean;
  /** Tooltip or hint explaining the current state. */
  reasonKey: TranslationKey;
}

export interface MergeReadinessInput {
  attemptState?: string | null;
  workState?: string | null;
  driverState?: string | null;
  isReviewing?: boolean;
  /** The kernel refuses both decisions until the attempt is resumed or abandoned. */
  isInterrupted?: boolean;
  hasPendingApproval?: boolean;
  hasPendingQuestion?: boolean;
  hasBlockingAttention?: boolean;
  isNoCode?: boolean;
}

function normalizeState(raw?: string | null): string {
  return (raw ?? "").trim().toLowerCase().replace(/[\s_-]+/g, "");
}

const TERMINAL_ATTEMPT_STATES = new Set([
  "integrated",
  "returned",
  "failed",
  "cancelled",
  "canceled",
]);
const TERMINAL_WORK_STATES = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "canceled",
]);

/**
 * Mirrors the kernel precondition for verify-merge: the attempt is `Executing` with an idle
 * driver, or `WaitingHuman` without a pending approval.
 */
export function getMergeReadiness(
  input: MergeReadinessInput,
): MergeReadinessResult {
  const attempt = normalizeState(input.attemptState);
  const work = normalizeState(input.workState);
  const driver = normalizeState(input.driverState);
  const isNoCode = Boolean(input.isNoCode);
  const blocked = (reasonKey: TranslationKey): MergeReadinessResult => ({
    canVerifyMerge: false,
    canAdopt: false,
    isNoCode,
    reasonKey,
  });

  if (TERMINAL_ATTEMPT_STATES.has(attempt) || TERMINAL_WORK_STATES.has(work)) {
    return blocked("thread.alreadyTerminalTooltip");
  }
  if (input.isReviewing) return blocked("thread.waitReviewBeforeMerge");
  if (driver === "running") return blocked("thread.waitDriverBeforeMerge");
  if (attempt === "verifying" || attempt === "integrating") {
    return blocked("merge.reasonInProgress");
  }
  if (driver === "unknown") return blocked("human.recoveryUnknown");
  if (input.isInterrupted) return blocked("human.interrupted");
  if (input.hasPendingQuestion) return blocked("merge.reasonQuestion");
  if (input.hasPendingApproval || input.hasBlockingAttention) {
    return blocked("merge.reasonApproval");
  }
  if (attempt !== "waitinghuman" && attempt !== "executing") {
    return blocked("merge.reasonNotReady");
  }
  if (isNoCode) {
    return {
      canVerifyMerge: false,
      canAdopt: attempt === "waitinghuman",
      isNoCode,
      reasonKey: "merge.reasonNoCode",
    };
  }
  return {
    canVerifyMerge: true,
    canAdopt: false,
    isNoCode,
    reasonKey: "thread.verifyMergeTooltip",
  };
}

/** Shared entry point for every view that shows a Verify & Merge or Adopt action. */
export function getAttemptMergeReadiness(
  views: ViewsSnapshot | null,
  attemptId: number,
): MergeReadinessResult {
  const diff = getAttemptDiff(views, attemptId);
  const work =
    diff?.work_item_id !== undefined
      ? views?.diffs.work_items[String(diff.work_item_id)]
      : undefined;
  const pending = getAttemptPendingAttention(views, attemptId);
  return getMergeReadiness({
    attemptState: diff?.state,
    workState: work?.state,
    // Read the raw map: a missing entry means no driver was started, which does not block a
    // merge, while an explicit `Unknown` means the attempt is quarantined.
    driverState:
      getAttemptDriverState(views, attemptId) === "Running"
        ? "Running"
        : views?.attempt_drivers[String(attemptId)],
    isReviewing: isAttemptReviewing(views, attemptId),
    // `diff.pending_manifest` is not cleared after a decision, so use the open inbox request.
    hasPendingApproval: pending.some(
      (item) => typeof item.attention.request_id === "number",
    ),
    hasPendingQuestion: pending.some(
      (item) =>
        classifyAttention(views, item) === "question" &&
        !isUndeclaredOutcomeQuestion(item.attention.summary),
    ),
    hasBlockingAttention: pending.some(
      (item) =>
        (Boolean(item.attention.blocking) &&
          !(
            classifyAttention(views, item) === "question" &&
            isUndeclaredOutcomeQuestion(item.attention.summary)
          )) ||
        isMergeReconcile(item),
    ),
    isNoCode: isNoCodeAttempt(diff),
    isInterrupted: getAttemptInterruption(views, attemptId) !== null,
  });
}
