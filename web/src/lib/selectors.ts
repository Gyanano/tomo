import type {
  AttemptDiffView,
  AttemptEvent,
  AttemptMeta,
  DriverStopState,
  InboxItem,
  InterruptionFact,
  ViewsSnapshot,
  WaitReason,
} from "./types";
import { extractAttemptDriverFromLogs, stateTone } from "./utils";

export interface ThreadSummary {
  workItemId: number;
  title: string;
  state: string;
  trust: string;
  winnerAttemptId?: number;
  attemptIds: number[];
  drivers: string[];
  isRunning: boolean;
  isReviewing: boolean;
  /** True only when `attentionKind` is `decision`. */
  needsAttention: boolean;
  attentionKind: "decision" | "result" | null;
  changedFilesCount: number;
  group: "attention" | "active" | "completed";
}

export type AttentionClass =
  | "permission"
  | "question"
  | "review"
  | "result"
  | "incident";

/** True once a candidate commit exists and it changes no files. */
export function isNoCodeAttempt(
  diff?: {
    candidate_oid?: string | null;
    changed_paths?: string[];
  } | null,
): boolean {
  return (
    Boolean(diff?.candidate_oid) && (diff?.changed_paths?.length ?? 0) === 0
  );
}

/** A Bot asks for a standing rule. It is decided on the rules page, not on a card. */
export function isRuleProposal(item: InboxItem): boolean {
  return item.attention.dedupe_key.startsWith("rule-proposal:");
}

/** A Bot proposes a natural-language autonomy preference. Decided on the preferences section. */
export function isAutonomyProposal(item: InboxItem): boolean {
  return item.attention.dedupe_key.startsWith("autonomy-proposal:");
}

/** A merge intent could not be automatically reconciled after restart. */
export function isMergeReconcile(item: InboxItem): boolean {
  return item.attention.dedupe_key.startsWith("merge-reconcile:");
}

/** Separates delivered answers (`result`) from items that need a human decision. */
export function classifyAttention(
  views: ViewsSnapshot | null,
  item: InboxItem,
): AttentionClass {
  const att = item.attention;
  if (typeof att.request_id === "number" || Boolean(att.manifest_digest_hex)) {
    return "permission";
  }
  if (
    att.dedupe_key.startsWith("clarification:") ||
    waitReasonName(att.reason).toLowerCase() === "clarification"
  ) {
    return "question";
  }
  if (att.dedupe_key.startsWith("review-ready:")) {
    const diff =
      typeof att.attempt_id === "number"
        ? getAttemptDiff(views, att.attempt_id)
        : null;
    if ((diff?.changed_paths.length ?? 0) > 0) return "review";
    if (isNoCodeAttempt(diff)) return "result";
  }
  return "incident";
}

/** The first visible task that is blocked and depends on this one. */
export function getBlockedDependentId(
  views: ViewsSnapshot | null,
  workItemId: number,
): number | null {
  if (!views) return null;
  const hidden = getHiddenWorkItemSet(views);
  const dependent = Object.values(views.dag.nodes)
    .sort((a, b) => a.work_item_id - b.work_item_id)
    .find(
      (n) =>
        n.dependencies.includes(workItemId) &&
        !hidden.has(n.work_item_id) &&
        normalizeLifecycleState(
          views.diffs.work_items[String(n.work_item_id)]?.state ?? n.state,
        ) === "blocked",
    );
  return dependent?.work_item_id ?? null;
}

export function waitReasonName(reason: WaitReason | null | undefined): string {
  return typeof reason === "string" ? reason : reason ? "Interrupted" : "";
}

export function getAttemptInterruption(
  views: ViewsSnapshot | null,
  attemptId: number,
): InterruptionFact | null {
  return views?.interruptions?.[String(attemptId)] ?? null;
}

export function isTerminalState(state: string): boolean {
  const s = state.toLowerCase();
  return (
    s.includes("succeeded") ||
    s.includes("integrated") ||
    s.includes("failed") ||
    s.includes("cancelled") ||
    s.includes("canceled") ||
    s.includes("returned")
  );
}

const SETTLED_ATTEMPT_STATES = new Set([
  "waitinghuman",
  "integrated",
  "returned",
  "failed",
  "cancelled",
  "canceled",
  "abandoned",
]);

export function normalizeLifecycleState(raw: string): string {
  return raw.trim().toLowerCase().replace(/[\s_-]+/g, "");
}

/** True once the work item is terminal or a winning attempt was chosen. */
export function isWorkItemSettled(
  views: ViewsSnapshot | null,
  workItemId: number,
  state?: string,
): boolean {
  const key = String(workItemId);
  const wi = views?.diffs.work_items[key];
  return (
    isTerminalState(state ?? wi?.state ?? views?.dag.nodes[key]?.state ?? "") ||
    typeof wi?.winner_attempt_id === "number"
  );
}

/** Mirrors the kernel's `is_abortable`: a failed attempt stays abortable while its task is open. */
export function isAttemptAbortable(
  views: ViewsSnapshot | null,
  attemptId: number,
): boolean {
  if (!views) return false;
  const diff = views.diffs.attempts[String(attemptId)];
  const node = Object.values(views.dag.nodes).find((n) =>
    n.attempts.some((a) => a.attempt_id === attemptId),
  );
  const state =
    diff?.state ??
    node?.attempts.find((a) => a.attempt_id === attemptId)?.state;
  if (state === undefined) return false;
  const workItemId =
    diff?.work_item_id ??
    node?.work_item_id ??
    views.attempt_meta?.[String(attemptId)]?.work_item_id;
  if (workItemId !== undefined && isWorkItemSettled(views, workItemId)) {
    return false;
  }
  return (
    !isTerminalState(state) || normalizeLifecycleState(state) === "failed"
  );
}

/**
 * Computes a single consistent display state for a WorkItem across Board,
 * Task Flow, Timeline, and Thread headers so a settled attempt never leaves
 * the parent card stuck displaying `Running`.
 */
export function resolveEffectiveWorkItemState(
  views: ViewsSnapshot | null,
  workItemId: number,
  fallbackState?: string,
): string {
  const wiState =
    views?.diffs.work_items[String(workItemId)]?.state ||
    views?.dag.nodes[String(workItemId)]?.state ||
    fallbackState ||
    "Unknown";
  if (!views) return wiState;
  // A finished or adopted work item never downgrades to an attempt's leftover state.
  if (isWorkItemSettled(views, workItemId, wiState)) return wiState;

  const attemptIds = getAttemptIdsForWorkItem(views, workItemId);
  if (attemptIds.length === 0) return wiState;

  const ACTIVE_ATTEMPT_STATES = new Set([
    "executing",
    "verifying",
    "integrating",
    "cancelling",
    "running",
    "ready",
    "waitingchildren",
  ]);
  let anyRunning = false;
  let anyWaitingHuman = false;
  let activeAttemptState: string | null = null;
  for (const aid of attemptIds) {
    const attStateRaw =
      views.diffs.attempts[String(aid)]?.state ??
      views.dag.nodes[String(workItemId)]?.attempts.find(
        (a) => a.attempt_id === aid,
      )?.state ??
      "";
    const norm = normalizeLifecycleState(attStateRaw);
    if (norm === "waitinghuman") {
      anyWaitingHuman = true;
    }
    const driverState = getAttemptDriverState(views, aid);
    if (driverState === "Running" && !isTerminalState(attStateRaw)) {
      anyRunning = true;
    }
    if (ACTIVE_ATTEMPT_STATES.has(norm)) {
      activeAttemptState = attStateRaw;
    }
  }

  if (anyWaitingHuman && !isTerminalState(wiState)) {
    return "WaitingHuman";
  }
  if (anyRunning || activeAttemptState !== null) {
    return isTerminalState(wiState) ? wiState : (activeAttemptState ?? wiState);
  }

  const winnerId = views.diffs.work_items[String(workItemId)]?.winner_attempt_id;
  const latestId =
    typeof winnerId === "number" && attemptIds.includes(winnerId)
      ? winnerId
      : attemptIds[attemptIds.length - 1];
  const latestRaw =
    views.diffs.attempts[String(latestId)]?.state ??
    views.dag.nodes[String(workItemId)]?.attempts.find(
      (a) => a.attempt_id === latestId,
    )?.state ??
    "";
  const latestNorm = normalizeLifecycleState(latestRaw);
  const wiNorm = normalizeLifecycleState(wiState);

  if (
    !isTerminalState(wiState) &&
    SETTLED_ATTEMPT_STATES.has(latestNorm) &&
    (wiNorm === "running" ||
      wiNorm === "executing" ||
      wiNorm === "verifying" ||
      wiNorm === "ready" ||
      wiNorm === "runnable" ||
      wiNorm === "unknown")
  ) {
    return latestRaw;
  }
  return wiState;
}

/** Attempts that own the task. Teammates they assigned are left out. */
export function getAttemptIdsForWorkItem(
  views: ViewsSnapshot | null,
  workItemId: number,
): number[] {
  return getAllAttemptIds(views, workItemId).filter(
    (id) => !getAttemptMeta(views, id)?.parent_attempt_id,
  );
}

/** Teammates that worked for one lead, in the order they were assigned. */
export function getTeammateIds(
  views: ViewsSnapshot | null,
  leadId: number,
): number[] {
  return Object.values(views?.attempt_meta ?? {})
    .filter((m) => m.parent_attempt_id === leadId)
    .map((m) => m.attempt_id)
    .sort((a, b) => a - b);
}

export function getAttemptState(
  views: ViewsSnapshot | null,
  attemptId: number,
): string {
  const workItemId = getAttemptMeta(views, attemptId)?.work_item_id;
  return (
    views?.diffs.attempts[String(attemptId)]?.state ??
    views?.dag.nodes[String(workItemId)]?.attempts.find(
      (a) => a.attempt_id === attemptId,
    )?.state ??
    ""
  );
}

export function getAllAttemptIds(
  views: ViewsSnapshot | null,
  workItemId: number,
): number[] {
  if (!views) return [];
  const ids = new Set<number>();

  const dagNode = views.dag.nodes[String(workItemId)];
  if (dagNode) {
    for (const a of dagNode.attempts) ids.add(a.attempt_id);
  }
  for (const att of Object.values(views.diffs.attempts)) {
    if (att.work_item_id === workItemId) ids.add(att.attempt_id);
  }
  if (views.attempt_meta) {
    for (const m of Object.values(views.attempt_meta)) {
      if (m.work_item_id === workItemId) ids.add(m.attempt_id);
    }
  }
  return Array.from(ids).sort((a, b) => a - b);
}

export function getAttemptDriver(
  views: ViewsSnapshot | null,
  attemptId: number,
): string {
  if (!views) return "unknown";
  const meta = views.attempt_meta?.[String(attemptId)];
  if (meta?.driver) return meta.driver.toLowerCase();
  const logs = views.attempt_logs[String(attemptId)];
  if (logs) {
    const inferred = extractAttemptDriverFromLogs(logs);
    if (inferred) return inferred;
  }
  return "agent";
}

export function isAttemptReviewing(
  views: ViewsSnapshot | null,
  attemptId: number,
): boolean {
  if (!views?.active_reviews) return false;
  return views.active_reviews.includes(attemptId);
}

export function getAttemptDriverState(
  views: ViewsSnapshot | null,
  attemptId: number,
): DriverStopState {
  if (!views) return "Unknown";
  // A lead has no process of its own while its teammates work, and teammates report none.
  const isWorking = (id: number) =>
    ["queued", "executing"].includes(
      normalizeLifecycleState(getAttemptState(views, id)),
    );
  const isTeammate = Boolean(getAttemptMeta(views, attemptId)?.parent_attempt_id);
  if (
    getTeammateIds(views, attemptId).some(isWorking) ||
    (isTeammate && isWorking(attemptId))
  ) {
    return "Running";
  }
  return views.attempt_drivers[String(attemptId)] ?? "Unknown";
}

export function getPendingAttentionItems(
  views: ViewsSnapshot | null,
): InboxItem[] {
  if (!views) return [];
  return Object.values(views.inbox.items)
    .filter((item) => !item.resolved)
    .sort((a, b) => {
      if (a.attention.blocking !== b.attention.blocking) {
        return a.attention.blocking ? -1 : 1;
      }
      return (b.attention.attempt_id ?? 0) - (a.attention.attempt_id ?? 0);
    });
}

/** Pending inbox items belonging to visible, unsettled work items (or orphaned daemon requests). */
export function getVisiblePendingAttentionItems(
  views: ViewsSnapshot | null,
): InboxItem[] {
  if (!views) return [];
  const hidden = getHiddenWorkItemSet(views);
  return getPendingAttentionItems(views).filter((item) => {
    const { work_item_id, attempt_id } = item.attention;
    const wid =
      work_item_id ??
      (typeof attempt_id === "number"
        ? views.diffs.attempts[String(attempt_id)]?.work_item_id
        : undefined);
    if (typeof wid === "number" && (hidden.has(wid) || isWorkItemSettled(views, wid))) {
      return false;
    }
    return true;
  });
}

export function getAttemptPendingAttention(
  views: ViewsSnapshot | null,
  attemptId: number,
): InboxItem[] {
  return getPendingAttentionItems(views).filter(
    (item) => item.attention.attempt_id === attemptId,
  );
}

/** True when an attempt only delivered an answer and no blocked task waits for it. */
export function isPureResultAttempt(
  views: ViewsSnapshot | null,
  workItemId: number,
  attemptId: number,
): boolean {
  if (getBlockedDependentId(views, workItemId) !== null) return false;
  const items = getAttemptPendingAttention(views, attemptId);
  if (items.length > 0) {
    return items.every((item) => classifyAttention(views, item) === "result");
  }
  const diff = getAttemptDiff(views, attemptId);
  return (
    normalizeLifecycleState(diff?.state ?? "") === "waitinghuman" &&
    isNoCodeAttempt(diff)
  );
}

/** Open inbox items per visible, unsettled work item. Blocking items come first. */
export function getOpenAttentionByWorkItem(
  views: ViewsSnapshot | null,
): Map<number, InboxItem[]> {
  const out = new Map<number, InboxItem[]>();
  if (!views) return out;
  const hidden = getHiddenWorkItemSet(views);
  for (const item of getPendingAttentionItems(views)) {
    const { work_item_id, attempt_id } = item.attention;
    const wid =
      work_item_id ??
      (typeof attempt_id === "number"
        ? views.diffs.attempts[String(attempt_id)]?.work_item_id
        : undefined);
    if (typeof wid !== "number" || hidden.has(wid)) continue;
    if (isWorkItemSettled(views, wid)) continue;
    const list = out.get(wid);
    if (list) list.push(item);
    else out.set(wid, [item]);
  }
  return out;
}

export function getAttemptWorkspaceId(
  views: ViewsSnapshot | null,
  attemptId: number,
): number | null {
  if (!views) return null;
  const fromMap = views.attempt_workspaces[String(attemptId)];
  if (typeof fromMap === "number") return fromMap;
  const fromMeta = views.attempt_meta?.[String(attemptId)]?.workspace_id;
  return typeof fromMeta === "number" ? fromMeta : null;
}

export function getAttemptMeta(
  views: ViewsSnapshot | null,
  attemptId: number,
): AttemptMeta | null {
  if (!views?.attempt_meta) return null;
  return views.attempt_meta[String(attemptId)] ?? null;
}

export function getAttemptDiff(
  views: ViewsSnapshot | null,
  attemptId: number,
): AttemptDiffView | null {
  if (!views) return null;
  return views.diffs.attempts[String(attemptId)] ?? null;
}

export function getAttemptEvents(
  views: ViewsSnapshot | null,
  attemptId: number,
): AttemptEvent[] {
  if (!views?.attempt_events) return [];
  return views.attempt_events[String(attemptId)] ?? [];
}

export function getHiddenWorkItemSet(views: ViewsSnapshot | null): Set<number> {
  return new Set(views?.hidden_work_items ?? []);
}

export function buildThreadSummaries(
  views: ViewsSnapshot | null,
): ThreadSummary[] {
  if (!views) return [];

  const hidden = getHiddenWorkItemSet(views);
  const pendingItems = getPendingAttentionItems(views);

  const workItemIds = new Set<number>();
  for (const wi of Object.values(views.diffs.work_items)) {
    if (!hidden.has(wi.work_item_id)) workItemIds.add(wi.work_item_id);
  }
  for (const n of Object.values(views.dag.nodes)) {
    if (!hidden.has(n.work_item_id)) workItemIds.add(n.work_item_id);
  }
  for (const cards of Object.values(views.kanban.columns)) {
    for (const c of cards) {
      if (!hidden.has(c.work_item_id)) workItemIds.add(c.work_item_id);
    }
  }

  const threads: ThreadSummary[] = [];

  for (const wiId of workItemIds) {
    const wiDiff = views.diffs.work_items[String(wiId)];
    const dagNode = views.dag.nodes[String(wiId)];
    const title = wiDiff?.title || dagNode?.title || `Work item #${wiId}`;
    const state = wiDiff?.state || dagNode?.state || "Unknown";
    const trust = wiDiff?.trust || "Standard";
    const winnerAttemptId = wiDiff?.winner_attempt_id;
    const attemptIds = getAttemptIdsForWorkItem(views, wiId);

    const driverSet = new Set<string>();
    let isRunning = false;
    let isReviewing = false;
    let changedFilesCount = 0;
    const items = pendingItems.filter(
      ({ attention }) =>
        attention.work_item_id === wiId ||
        (typeof attention.attempt_id === "number" &&
          attemptIds.includes(attention.attempt_id)),
    );
    const isResult = (item: InboxItem) =>
      classifyAttention(views, item) === "result";
    let hasDecision = items.some((item) => !isResult(item));
    let hasResult = items.some(isResult);

    for (const aid of attemptIds) {
      driverSet.add(getAttemptDriver(views, aid));
      if (getAttemptDriverState(views, aid) === "Running") {
        isRunning = true;
      }
      if (isAttemptReviewing(views, aid)) {
        isReviewing = true;
      }
      const ad = views.diffs.attempts[String(aid)];
      if (ad) {
        changedFilesCount = Math.max(changedFilesCount, ad.changed_paths.length);
        if (
          ad.state.toLowerCase().includes("waitinghuman") &&
          !items.some((item) => item.attention.attempt_id === aid)
        ) {
          if (isNoCodeAttempt(ad)) hasResult = true;
          else hasDecision = true;
        }
      }
    }
    if (
      !hasDecision &&
      !hasResult &&
      state.toLowerCase().includes("waitinghuman")
    ) {
      hasDecision = true;
    }

    const wiTerminal = isTerminalState(state);
    let attentionKind: ThreadSummary["attentionKind"] = null;
    if (!wiTerminal) {
      if (hasDecision) attentionKind = "decision";
      else if (hasResult) {
        // A delivered answer needs a decision only while another task waits for it.
        attentionKind =
          getBlockedDependentId(views, wiId) !== null ? "decision" : "result";
      }
    }
    const needsAttention = attentionKind === "decision";

    const tone = stateTone(state);
    let group: ThreadSummary["group"] = "active";
    if (!isRunning && !isReviewing && (wiTerminal || tone === "ok")) {
      group = "completed";
    } else if (needsAttention) {
      group = "attention";
    }

    threads.push({
      workItemId: wiId,
      title,
      state,
      trust,
      winnerAttemptId,
      attemptIds,
      drivers: Array.from(driverSet),
      isRunning,
      isReviewing,
      needsAttention,
      attentionKind,
      changedFilesCount,
      group,
    });
  }

  return threads.sort((a, b) => b.workItemId - a.workItemId);
}

export function getAllWorkItemsList(
  views: ViewsSnapshot | null,
): Array<{ id: number; title: string; state: string }> {
  if (!views) return [];
  const hidden = getHiddenWorkItemSet(views);
  const map = new Map<number, { id: number; title: string; state: string }>();
  for (const wi of Object.values(views.diffs.work_items)) {
    if (hidden.has(wi.work_item_id)) continue;
    map.set(wi.work_item_id, {
      id: wi.work_item_id,
      title: wi.title,
      state: wi.state,
    });
  }
  for (const node of Object.values(views.dag.nodes)) {
    if (hidden.has(node.work_item_id)) continue;
    if (!map.has(node.work_item_id)) {
      map.set(node.work_item_id, {
        id: node.work_item_id,
        title: node.title,
        state: node.state,
      });
    }
  }
  return Array.from(map.values()).sort((a, b) => b.id - a.id);
}

export function getPrimaryAttemptId(
  views: ViewsSnapshot | null,
  workItemId: number,
  preferredAttemptId?: number | null,
): number | null {
  const ids = getAttemptIdsForWorkItem(views, workItemId);
  if (ids.length === 0) return null;
  // The user can also open the log of a teammate, which is not a candidate of its own.
  if (
    preferredAttemptId &&
    getAllAttemptIds(views, workItemId).includes(preferredAttemptId)
  ) {
    return preferredAttemptId;
  }
  const wi = views?.diffs.work_items[String(workItemId)];
  if (wi?.winner_attempt_id && ids.includes(wi.winner_attempt_id)) {
    return wi.winner_attempt_id;
  }
  return ids[ids.length - 1];
}
