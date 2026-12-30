import {
  getAllWorkItemsList,
  getAttemptIdsForWorkItem,
  getAttemptMeta,
  isTerminalState,
  isWorkItemSettled,
  normalizeLifecycleState,
  waitReasonName,
} from "./selectors";
import { collectTaskIntents } from "./taskIntents";
import type {
  ChatMessage,
  ChatStateResponse,
  InboxItem,
  TimelineTransition,
  ViewsSnapshot,
} from "./types";

export type DecisionKind =
  | "intent"
  | "split"
  | "launch"
  | "verify"
  | "reviewStarted"
  | "review"
  | "waiting"
  | "approved"
  | "rejected"
  | "followup"
  | "adopted"
  | "merged"
  | "failed"
  | "aborted";

export interface FeedCause {
  kind: "rejected" | "upstream" | "parent";
  ids: number[];
}

export interface DecisionEvent {
  type: "decision";
  key: string;
  kind: DecisionKind;
  tsMs: number;
  seq: number;
  workItemIds: number[];
  attemptIds: number[];
  /** Verification outcome, e.g. `Passed`. */
  outcome?: string;
  /** Kernel `WaitReason`. */
  reason?: string;
  detail?: string;
  cause?: FeedCause;
  /** Time since the previous decision point of the same attempt. */
  durationMs?: number;
  message?: ChatMessage;
}

export interface TransitionEvent {
  type: "transition";
  key: string;
  tsMs: number;
  seq: number;
  workItemIds: number[];
  attemptIds: number[];
  transition: TimelineTransition;
}

export type FeedEvent = DecisionEvent | TransitionEvent;

export type FeedItem =
  | DecisionEvent
  | { type: "transitions"; key: string; tsMs: number; items: TransitionEvent[] };

/** Attempts of one task that start within this window count as one parallel launch. */
const PARALLEL_LAUNCH_MS = 60_000;
/** The kernel log line and the state change of one action land within this window. */
const SAME_ACTION_MS = 5_000;

type TimedTransition = TimelineTransition & { timestamp_ms: number };

function timedLane(views: ViewsSnapshot, attemptId: number): TimedTransition[] {
  return (views.timeline.lanes[String(attemptId)] ?? [])
    .filter(
      (tr): tr is TimedTransition =>
        typeof tr.timestamp_ms === "number" && tr.timestamp_ms > 0,
    )
    .sort((a, b) => a.seq_id - b.seq_id);
}

function attemptStart(views: ViewsSnapshot, attemptId: number): number {
  const started = getAttemptMeta(views, attemptId)?.started_at_ms ?? 0;
  const first = timedLane(views, attemptId)[0]?.timestamp_ms ?? 0;
  if (started > 0 && first > 0) return Math.min(started, first);
  return started || first;
}

function parentOf(
  views: ViewsSnapshot,
  workItemId: number,
  attemptId: number,
): number | null {
  const ref = views.dag.nodes[String(workItemId)]?.attempts.find(
    (a) => a.attempt_id === attemptId,
  );
  return typeof ref?.parent_attempt_id === "number"
    ? ref.parent_attempt_id
    : null;
}

/** A human sent the request back: only rejections resume or fail with the `Approval` reason. */
export function isRejection(tr: TimelineTransition): boolean {
  const to = normalizeLifecycleState(tr.to);
  return (
    normalizeLifecycleState(tr.from) === "waitinghuman" &&
    (to === "executing" || to === "failed") &&
    normalizeLifecycleState(waitReasonName(tr.reason)) === "approval"
  );
}

function attemptEvents(
  views: ViewsSnapshot,
  workItemId: number,
  attemptId: number,
): FeedEvent[] {
  const lane = timedLane(views, attemptId);
  const logs = views.attempt_events?.[String(attemptId)] ?? [];
  const wi = views.diffs.work_items[String(workItemId)];
  const lostToWinner =
    typeof wi?.winner_attempt_id === "number" &&
    wi.winner_attempt_id !== attemptId;
  const refs = { workItemIds: [workItemId], attemptIds: [attemptId] };
  const out: FeedEvent[] = [];
  const decide = (
    kind: DecisionKind,
    tsMs: number,
    seq: number,
    extra: Partial<DecisionEvent> = {},
  ) =>
    out.push({
      type: "decision",
      key: `${kind}-${attemptId}-${seq}`,
      kind,
      tsMs,
      seq,
      ...refs,
      ...extra,
    });

  let hasVerifyLog = false;
  for (const ev of logs) {
    if (ev.kind === "verify") {
      const match = ev.detail.match(/outcome:\s*(\w+)\s*(?:\(([\s\S]*)\))?\s*$/);
      if (!match) continue;
      hasVerifyLog = true;
      decide("verify", ev.ts_ms, ev.seq, {
        key: `verify-log-${attemptId}-${ev.seq}`,
        outcome: match[1],
        detail: match[2],
      });
    } else if (ev.kind === "review") {
      decide("review", ev.ts_ms, ev.seq, { detail: ev.detail });
    } else if (
      ev.kind === "review_trace" &&
      ev.detail.startsWith("Starting read-only cross-review")
    ) {
      decide("reviewStarted", ev.ts_ms, ev.seq);
    }
  }

  const lastVerifying = lane
    .filter((tr) => normalizeLifecycleState(tr.from) === "verifying")
    .pop();
  let awaitingApproval = false;
  for (const tr of lane) {
    const from = normalizeLifecycleState(tr.from);
    const to = normalizeLifecycleState(tr.to);
    const reason = waitReasonName(tr.reason) || undefined;
    const ts = tr.timestamp_ms;

    // The kernel records no transition for an approval. The next one simply leaves `Executing`.
    if (awaitingApproval && from !== "waitinghuman") {
      decide("approved", ts, tr.seq_id - 0.5);
    }
    awaitingApproval =
      to === "waitinghuman" &&
      normalizeLifecycleState(reason ?? "") === "approval";

    // Log lines are lost on restart, while the projected outcome survives.
    if (!hasVerifyLog && tr === lastVerifying) {
      const outcome = views.diffs.attempts[String(attemptId)]?.verify_outcome;
      if (outcome && !/^(none|pending)$/i.test(outcome)) {
        decide("verify", ts, tr.seq_id - 0.25, { outcome });
      }
    }

    if (to === "waitinghuman") {
      decide("waiting", ts, tr.seq_id, { reason });
    } else if (isRejection(tr)) {
      decide("rejected", ts, tr.seq_id);
    } else if (
      (from === "waitinghuman" || from === "failed") &&
      to === "executing"
    ) {
      const message = logs.find(
        (ev) =>
          ev.kind === "user" && Math.abs(ev.ts_ms - ts) <= SAME_ACTION_MS,
      );
      decide("followup", ts, tr.seq_id, { detail: message?.detail });
    } else if (to === "integrated") {
      decide(from === "waitinghuman" ? "adopted" : "merged", ts, tr.seq_id);
    } else if (to === "failed" && !(from === "verifying" && hasVerifyLog)) {
      decide("failed", ts, tr.seq_id, { reason });
    } else if (/^cancell?ed$/.test(to) && !lostToWinner) {
      decide("aborted", ts, tr.seq_id, { reason });
    } else {
      out.push({
        type: "transition",
        key: `tr-${attemptId}-${tr.seq_id}`,
        tsMs: ts,
        seq: tr.seq_id,
        ...refs,
        transition: tr,
      });
    }
  }

  // Fill in durations and link the first result after a rejection back to it.
  out.sort(compareEvents);
  let lastTs = attemptStart(views, attemptId);
  let sentBack = false;
  for (const ev of out) {
    if (ev.type !== "decision") continue;
    if (ev.kind !== "approved" && lastTs > 0 && ev.tsMs > lastTs) {
      ev.durationMs = ev.tsMs - lastTs;
    }
    lastTs = ev.tsMs;
    if (sentBack && ev.kind !== "rejected") {
      ev.cause = { kind: "rejected", ids: [attemptId] };
      sentBack = false;
    }
    if (ev.kind === "rejected") sentBack = true;
  }
  return out;
}

function launchEvents(
  views: ViewsSnapshot,
  workItemId: number,
  attemptIds: number[],
): DecisionEvent[] {
  const starts = attemptIds
    .map((id) => ({
      id,
      tsMs: attemptStart(views, id),
      parent: parentOf(views, workItemId, id),
    }))
    .filter((s) => s.tsMs > 0)
    .sort((a, b) => a.tsMs - b.tsMs || a.id - b.id);

  const groups: Array<typeof starts> = [];
  for (const start of starts) {
    const group = groups.find(
      (g) =>
        g[0].parent === start.parent &&
        start.tsMs - g[0].tsMs <= PARALLEL_LAUNCH_MS,
    );
    if (group) group.push(start);
    else groups.push([start]);
  }

  const upstream = (
    views.dag.nodes[String(workItemId)]?.dependencies ?? []
  ).filter((id) => views.dag.nodes[String(id)]);
  return groups.map((group, idx) => {
    const { id, tsMs, parent } = group[0];
    let cause: FeedCause | undefined;
    if (parent !== null) {
      const rejected = timedLane(views, parent).some(isRejection);
      cause = { kind: rejected ? "rejected" : "parent", ids: [parent] };
    } else if (idx === 0 && upstream.length > 0) {
      cause = { kind: "upstream", ids: upstream };
    }
    return {
      type: "decision",
      key: `launch-${id}`,
      kind: "launch",
      tsMs,
      seq: 0,
      workItemIds: [workItemId],
      attemptIds: group.map((s) => s.id),
      cause,
    };
  });
}

function compareEvents(a: FeedEvent, b: FeedEvent): number {
  return a.tsMs - b.tsMs || a.seq - b.seq;
}

/** Every event of the visible tasks, oldest first. */
export function buildActivityFeed(
  views: ViewsSnapshot | null,
  chatState: ChatStateResponse | null,
): FeedEvent[] {
  if (!views) return [];
  const visible = new Set(getAllWorkItemsList(views).map((wi) => wi.id));
  const out: FeedEvent[] = [];

  for (const intent of collectTaskIntents(chatState, views.repo_path)) {
    const workItemIds = intent.workItemIds.filter((id) => visible.has(id));
    if (workItemIds.length === 0) continue;
    if (intent.source) {
      out.push({
        type: "decision",
        key: `intent-${intent.key}`,
        kind: "intent",
        tsMs: intent.source.created_at_ms,
        seq: -2,
        workItemIds,
        attemptIds: [],
        detail: intent.source.content,
        message: intent.source,
      });
    }
    out.push({
      type: "decision",
      key: `split-${intent.key}`,
      kind: "split",
      tsMs: intent.reply.created_at_ms,
      seq: -1,
      workItemIds,
      attemptIds: [],
      detail: intent.reply.content,
      message: intent.reply,
    });
  }

  for (const wid of visible) {
    const attemptIds = getAttemptIdsForWorkItem(views, wid);
    out.push(...launchEvents(views, wid, attemptIds));
    for (const aid of attemptIds) out.push(...attemptEvents(views, wid, aid));
  }
  return out.sort(compareEvents);
}

/** Folds each run of raw transitions between two decision points into one item. */
export function groupTransitions(events: FeedEvent[]): FeedItem[] {
  const out: FeedItem[] = [];
  for (const ev of events) {
    if (ev.type === "decision") {
      out.push(ev);
      continue;
    }
    const last = out[out.length - 1];
    if (last?.type === "transitions") {
      last.items.push(ev);
      last.tsMs = ev.tsMs;
    } else {
      out.push({
        type: "transitions",
        key: `group-${ev.key}`,
        tsMs: ev.tsMs,
        items: [ev],
      });
    }
  }
  return out;
}

/** When the human was first asked, or 0 if the kernel recorded no time. */
export function attentionSince(views: ViewsSnapshot, item: InboxItem): number {
  const aid = item.attention.attempt_id;
  if (typeof aid !== "number") return 0;
  const asked = timedLane(views, aid)
    .filter((tr) => normalizeLifecycleState(tr.to) === "waitinghuman")
    .pop();
  return asked?.timestamp_ms ?? getAttemptMeta(views, aid)?.updated_at_ms ?? 0;
}

export type OverviewKind = "running" | "waiting" | "finished";

export interface OverviewRow {
  workItemId: number;
  title: string;
  segments: Array<{ kind: OverviewKind; startPct: number; widthPct: number }>;
}

function overviewKind(state: string): OverviewKind | null {
  const s = normalizeLifecycleState(state);
  if (s === "waitinghuman") return "waiting";
  if (isTerminalState(s) || s === "abandoned") return "finished";
  if (s === "queued" || s === "blocked" || s === "runnable" || !s) return null;
  return "running";
}

/** One row per task. Where attempts overlap, running wins over waiting, and waiting over finished. */
export function buildOverview(
  views: ViewsSnapshot | null,
  nowMs: number,
): OverviewRow[] {
  if (!views) return [];
  type Interval = { start: number; end: number; kind: OverviewKind };
  const raw = getAllWorkItemsList(views)
    .sort((a, b) => a.id - b.id)
    .map((wi) => {
      const intervals: Interval[] = [];
      const add = (start: number, end: number, state: string) => {
        const kind = overviewKind(state);
        if (kind && end > start) intervals.push({ start, end, kind });
      };
      for (const aid of getAttemptIdsForWorkItem(views, wi.id)) {
        const lane = timedLane(views, aid);
        const start = attemptStart(views, aid);
        if (start <= 0) continue;
        if (lane.length === 0) {
          add(start, nowMs, views.diffs.attempts[String(aid)]?.state ?? "");
          continue;
        }
        add(start, lane[0].timestamp_ms, lane[0].from);
        lane.forEach((tr, i) =>
          add(tr.timestamp_ms, lane[i + 1]?.timestamp_ms ?? nowMs, tr.to),
        );
      }
      // A leftover attempt state must not keep a settled task open.
      if (isWorkItemSettled(views, wi.id, wi.state)) {
        for (const iv of intervals) {
          if (iv.end >= nowMs) iv.kind = "finished";
        }
      }
      return { wi, intervals };
    })
    .filter((row) => row.intervals.length > 0);
  if (raw.length === 0) return [];

  const min = Math.min(...raw.flatMap((r) => r.intervals.map((iv) => iv.start)));
  const span = Math.max(nowMs - min, 1);
  const priority: OverviewKind[] = ["running", "waiting", "finished"];
  return raw.map(({ wi, intervals }) => {
    const cuts = Array.from(
      new Set(intervals.flatMap((iv) => [iv.start, iv.end])),
    ).sort((a, b) => a - b);
    const merged: Interval[] = [];
    for (let i = 0; i + 1 < cuts.length; i++) {
      const [start, end] = [cuts[i], cuts[i + 1]];
      const active = intervals.filter((iv) => iv.start <= start && iv.end >= end);
      const kind = priority.find((k) => active.some((iv) => iv.kind === k));
      if (!kind) continue;
      const last = merged[merged.length - 1];
      if (last?.kind === kind && last.end === start) last.end = end;
      else merged.push({ start, end, kind });
    }
    return {
      workItemId: wi.id,
      title: wi.title,
      segments: merged.map((iv) => ({
        kind: iv.kind,
        startPct: ((iv.start - min) / span) * 100,
        widthPct: ((iv.end - iv.start) / span) * 100,
      })),
    };
  });
}
