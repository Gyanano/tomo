import type {
  AttemptDiffView,
  AttemptEvent,
  AttemptMeta,
  DriverStopState,
  InboxItem,
  ViewsSnapshot,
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
  needsAttention: boolean;
  changedFilesCount: number;
  group: "attention" | "active" | "completed";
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

  const attemptIds = getAttemptIdsForWorkItem(views, workItemId);
  if (attemptIds.length === 0) return wiState;

  const ACTIVE_ATTEMPT_STATES = new Set([
    "executing",
    "verifying",
    "integrating",
    "cancelling",
    "running",
    "ready",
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

export function getAttemptIdsForWorkItem(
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

export function getAttemptPendingAttention(
  views: ViewsSnapshot | null,
  attemptId: number,
): InboxItem[] {
  return getPendingAttentionItems(views).filter(
    (item) => item.attention.attempt_id === attemptId,
  );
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
  const attentionWorkItems = new Set<number>();
  const attentionAttempts = new Set<number>();
  for (const item of pendingItems) {
    if (typeof item.attention.work_item_id === "number") {
      attentionWorkItems.add(item.attention.work_item_id);
    }
    if (typeof item.attention.attempt_id === "number") {
      attentionAttempts.add(item.attention.attempt_id);
    }
  }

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
    let hasAttemptAttention = false;

    for (const aid of attemptIds) {
      driverSet.add(getAttemptDriver(views, aid));
      if (getAttemptDriverState(views, aid) === "Running") {
        isRunning = true;
      }
      if (isAttemptReviewing(views, aid)) {
        isReviewing = true;
      }
      if (attentionAttempts.has(aid)) {
        hasAttemptAttention = true;
      }
      const ad = views.diffs.attempts[String(aid)];
      if (ad) {
        changedFilesCount = Math.max(changedFilesCount, ad.changed_paths.length);
        if (ad.state.toLowerCase().includes("waitinghuman")) {
          hasAttemptAttention = true;
        }
      }
    }

    const wiTerminal = isTerminalState(state);
    const needsAttention =
      !wiTerminal &&
      (attentionWorkItems.has(wiId) ||
        hasAttemptAttention ||
        state.toLowerCase().includes("waitinghuman"));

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
  if (preferredAttemptId && ids.includes(preferredAttemptId)) {
    return preferredAttemptId;
  }
  const wi = views?.diffs.work_items[String(workItemId)];
  if (wi?.winner_attempt_id && ids.includes(wi.winner_attempt_id)) {
    return wi.winner_attempt_id;
  }
  return ids[ids.length - 1];
}
