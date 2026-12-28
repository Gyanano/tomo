import { useMemo } from "react";
import { ArrowRight } from "@phosphor-icons/react";
import type {
  TimelineTransition,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import {
  humanizeTimelineReason,
  humanizeTimelineState,
} from "@/lib/humanize";
import {
  getHiddenWorkItemSet,
  isTerminalState,
  normalizeLifecycleState,
} from "@/lib/selectors";
import { cn, formatClock, formatElapsed, stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";

interface GanttSegment {
  key: string;
  startMs: number;
  endMs: number;
  state: string;
  from?: string;
  reason?: string;
  isLive: boolean;
}

interface GanttRow {
  attemptId: number;
  workItemId?: number;
  title: string;
  state: string;
  startMs: number;
  endMs: number;
  totalDurationMs: number;
  segments: GanttSegment[];
  transitions: TimelineTransition[];
  isRunning: boolean;
}

const LEFT_COL_W = 232;
const ROW_H = 60;
const MIN_SPAN_MS = 10_000;

function segmentColorClass(state: string): string {
  const tone = stateTone(state);
  if (tone === "ok") return "bg-status-ok/80 hover:bg-status-ok text-black";
  if (tone === "warn") return "bg-status-warn/80 hover:bg-status-warn text-black";
  if (tone === "danger")
    return "bg-status-danger/80 hover:bg-status-danger text-white";
  if (tone === "info") return "bg-status-info/80 hover:bg-status-info text-white";
  return "bg-muted hover:bg-border-strong text-fg";
}

function formatAxisTick(tsMs: number, spanMs: number): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return "";
  if (spanMs > 24 * 60 * 60 * 1000) {
    try {
      return new Date(tsMs).toLocaleString([], {
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return formatClock(tsMs);
    }
  }
  return formatClock(tsMs);
}

export function TimelineView({
  views,
  settings = null,
  onOpenAttempt,
}: {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
}) {
  const { t } = useI18n();

  const { rows, minTs, spanMs, depEdges } = useMemo(() => {
    if (!views) {
      return {
        rows: [] as GanttRow[],
        minTs: 0,
        maxTs: MIN_SPAN_MS,
        spanMs: MIN_SPAN_MS,
        depEdges: [] as Array<{
          key: string;
          fromIdx: number;
          toIdx: number;
          fromEndPct: number;
          toStartPct: number;
        }>,
      };
    }

    const attemptIds = new Set<number>();
    for (const k of Object.keys(views.timeline.lanes ?? {})) {
      const n = Number(k);
      if (Number.isFinite(n)) attemptIds.add(n);
    }
    for (const k of Object.keys(views.diffs.attempts ?? {})) {
      const n = Number(k);
      if (Number.isFinite(n)) attemptIds.add(n);
    }
    for (const k of Object.keys(views.attempt_meta ?? {})) {
      const n = Number(k);
      if (Number.isFinite(n)) attemptIds.add(n);
    }

    const nowMs = Date.now();
    const built: GanttRow[] = [];

    const hidden = getHiddenWorkItemSet(views);
    for (const aid of attemptIds) {
      const key = String(aid);
      const transitions = [...(views.timeline.lanes?.[key] ?? [])].sort(
        (a, b) => a.seq_id - b.seq_id,
      );
      const meta = views.attempt_meta?.[key];
      const attDiff = views.diffs.attempts?.[key];
      const events = views.attempt_events?.[key] ?? [];
      const workItemId = attDiff?.work_item_id ?? meta?.work_item_id;
      if (typeof workItemId === "number" && hidden.has(workItemId)) continue;
      const wiTitle =
        (typeof workItemId === "number"
          ? views.diffs.work_items[String(workItemId)]?.title ||
            views.dag.nodes[String(workItemId)]?.title
          : undefined) ||
        meta?.title ||
        t("inbox.attemptBadge", { id: key });

      const driverState = views.attempt_drivers?.[key] ?? "Unknown";
      const lastTransition = transitions[transitions.length - 1];
      const state = attDiff?.state || lastTransition?.to || "Unknown";
      const isRunning = driverState === "Running" && !isTerminalState(state);

      const firstEvTs = events.find((e) => e.ts_ms > 0)?.ts_ms;
      const lastEvTs = [...events].reverse().find((e) => e.ts_ms > 0)?.ts_ms;
      const firstTrTs = transitions.find(
        (tr) => typeof tr.timestamp_ms === "number" && tr.timestamp_ms > 0,
      )?.timestamp_ms;
      const lastTrTs = [...transitions]
        .reverse()
        .find((tr) => typeof tr.timestamp_ms === "number" && tr.timestamp_ms > 0)?.timestamp_ms;

      const anchorStart =
        (meta?.started_at_ms && meta.started_at_ms > 0
          ? meta.started_at_ms
          : undefined) ??
        firstTrTs ??
        firstEvTs ??
        lastTrTs ??
        0;

      const elapsedEnd =
        meta?.started_at_ms && meta.started_at_ms > 0 && meta.elapsed_ms > 0
          ? meta.started_at_ms + meta.elapsed_ms
          : undefined;
      const anchorEnd = Math.max(
        anchorStart,
        meta?.updated_at_ms && meta.updated_at_ms > 0 ? meta.updated_at_ms : 0,
        elapsedEnd ?? 0,
        lastEvTs ?? 0,
        lastTrTs ?? 0,
        isRunning ? nowMs : 0,
      );

      if (anchorStart <= 0 && transitions.length === 0) continue;

      const timedTransitions = transitions.filter(
        (tr) => typeof tr.timestamp_ms === "number" && tr.timestamp_ms > 0,
      );

      const segments: GanttSegment[] = [];
      if (timedTransitions.length > 0) {
        const startCursor = Math.min(
          anchorStart > 0 ? anchorStart : timedTransitions[0].timestamp_ms!,
          timedTransitions[0].timestamp_ms!,
        );
        if (timedTransitions[0].timestamp_ms! > startCursor) {
          segments.push({
            key: `${aid}-init`,
            startMs: startCursor,
            endMs: timedTransitions[0].timestamp_ms!,
            state: timedTransitions[0].from,
            isLive: false,
          });
        }
        for (let i = 0; i < timedTransitions.length; i++) {
          const tr = timedTransitions[i];
          const next = timedTransitions[i + 1];
          const segStart = tr.timestamp_ms!;
          const isLast = i === timedTransitions.length - 1;
          const segEnd = next
            ? Math.max(segStart, next.timestamp_ms!)
            : Math.max(segStart, anchorEnd);
          segments.push({
            key: `${aid}-${tr.seq_id}-${tr.to}`,
            startMs: segStart,
            endMs: segEnd,
            state: tr.to,
            from: tr.from,
            reason: tr.reason,
            isLive: isLast && isRunning,
          });
        }
      } else {
        const fallbackStart = anchorStart > 0 ? anchorStart : nowMs - 5000;
        const fallbackEnd =
          anchorEnd > fallbackStart ? anchorEnd : fallbackStart + 1000;
        segments.push({
          key: `${aid}-single`,
          startMs: fallbackStart,
          endMs: fallbackEnd,
          state,
          isLive: isRunning,
        });
      }

      const rowStart = segments[0].startMs;
      const rowEnd = segments[segments.length - 1].endMs;
      const totalDurationMs =
        meta?.elapsed_ms && meta.elapsed_ms > 0
          ? meta.elapsed_ms
          : Math.max(0, rowEnd - rowStart);

      built.push({
        attemptId: aid,
        workItemId,
        title: wiTitle,
        state,
        startMs: rowStart,
        endMs: rowEnd,
        totalDurationMs,
        segments,
        transitions,
        isRunning,
      });
    }

    built.sort((a, b) => {
      if (a.startMs !== b.startMs) return a.startMs - b.startMs;
      if ((a.workItemId ?? 0) !== (b.workItemId ?? 0)) {
        return (a.workItemId ?? 0) - (b.workItemId ?? 0);
      }
      return a.attemptId - b.attemptId;
    });

    if (built.length === 0) {
      return {
        rows: built,
        minTs: 0,
        maxTs: MIN_SPAN_MS,
        spanMs: MIN_SPAN_MS,
        depEdges: [] as Array<{
          key: string;
          fromIdx: number;
          toIdx: number;
          fromEndPct: number;
          toStartPct: number;
        }>,
      };
    }

    const rawMin = Math.min(...built.map((r) => r.startMs));
    const rawMax = Math.max(...built.map((r) => r.endMs));
    const rawSpan = Math.max(rawMax - rawMin, MIN_SPAN_MS);
    const pad = Math.round(rawSpan * 0.04);
    const gMin = rawMin - pad;
    const gMax = rawMin + rawSpan + pad;
    const gSpan = Math.max(gMax - gMin, MIN_SPAN_MS);

    // Map each work item to its winner attempt (falling back to latest active/last attempt)
    // so Best-of-N dependency connectors never anchor on a cancelled sibling (R2-03).
    const depRowByWi = new Map<number, number>();
    built.forEach((row, idx) => {
      if (typeof row.workItemId !== "number") return;
      const winnerId = views.diffs.work_items[String(row.workItemId)]?.winner_attempt_id;
      if (typeof winnerId === "number") {
        if (row.attemptId === winnerId) depRowByWi.set(row.workItemId, idx);
        return;
      }
      depRowByWi.set(row.workItemId, idx);
    });

    const edges: Array<{
      key: string;
      fromIdx: number;
      toIdx: number;
      fromEndPct: number;
      toStartPct: number;
    }> = [];
    built.forEach((row, toIdx) => {
      if (typeof row.workItemId !== "number") return;
      const deps = views.dag.nodes[String(row.workItemId)]?.dependencies ?? [];
      for (const depWid of deps) {
        const fromIdx = depRowByWi.get(depWid);
        if (fromIdx === undefined || fromIdx === toIdx) continue;
        const fromRow = built[fromIdx];
        edges.push({
          key: `${depWid}-${row.workItemId}-${row.attemptId}`,
          fromIdx,
          toIdx,
          fromEndPct: ((fromRow.endMs - gMin) / gSpan) * 100,
          toStartPct: ((row.startMs - gMin) / gSpan) * 100,
        });
      }
    });

    return {
      rows: built,
      minTs: gMin,
      maxTs: gMax,
      spanMs: gSpan,
      depEdges: edges,
    };
  }, [views, t]);

  const ticks = useMemo(() => {
    const count = 6;
    return Array.from({ length: count }, (_, idx) => {
      const pct = (idx / (count - 1)) * 100;
      const ts = minTs + (spanMs * idx) / (count - 1);
      return { pct, label: formatAxisTick(ts, spanMs) };
    });
  }, [minTs, spanMs]);

  const totalTrackHeight = rows.length * ROW_H;

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">
            {t("timeline.title")}
          </h1>
          <p className="text-xs text-fg-muted">{t("timeline.subtitle")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-3 text-[11px] text-fg-muted">
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-sm bg-status-info/80" />
            {t("timeline.legendRunning")}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-sm bg-status-warn/80" />
            {t("timeline.legendWaiting")}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-sm bg-status-ok/80" />
            {t("timeline.legendDone")}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-sm bg-status-danger/80" />
            {t("timeline.legendFailed")}
          </span>
        </div>
      </div>

      {rows.length === 0 ? (
        <Card>
          <CardContent className="p-8 text-center text-xs text-fg-subtle">
            {t("timeline.empty")}
          </CardContent>
        </Card>
      ) : (
        <Card className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <ScrollArea horizontal className="min-h-0 flex-1">
            <div className="min-w-[880px]">
              {/* Sticky Time Ruler */}
              <div className="sticky top-0 z-10 flex border-b border-border bg-bg-surface">
                <div
                  className="flex shrink-0 items-center border-r border-border px-3 py-2 text-[11px] font-medium text-fg-muted"
                  style={{ width: LEFT_COL_W }}
                >
                  {t("timeline.laneHeader")}
                </div>
                <div className="relative h-9 min-w-[640px] flex-1">
                  {ticks.map((tick, idx) => (
                    <div
                      key={idx}
                      className="absolute top-0 flex h-full -translate-x-1/2 flex-col items-center justify-center"
                      style={{
                        left:
                          idx === 0
                            ? "4px"
                            : idx === ticks.length - 1
                              ? "calc(100% - 4px)"
                              : `${tick.pct}%`,
                        transform:
                          idx === 0
                            ? "none"
                            : idx === ticks.length - 1
                              ? "translateX(-100%)"
                              : "translateX(-50%)",
                      }}
                    >
                      <span className="whitespace-nowrap font-mono text-[10px] text-fg-subtle tabular-nums">
                        {tick.label}
                      </span>
                    </div>
                  ))}
                </div>
              </div>

              {/* Swimlane Rows + SVG Dependency Overlay */}
              <div className="relative">
                {/* Vertical gridlines spanning all rows */}
                <div
                  className="pointer-events-none absolute inset-y-0 right-0"
                  style={{ left: LEFT_COL_W }}
                >
                  {ticks.map((tick, idx) => (
                    <div
                      key={idx}
                      className="absolute inset-y-0 border-l border-border/50"
                      style={{ left: `${tick.pct}%` }}
                    />
                  ))}

                  {/* Dependency connectors */}
                  {depEdges.length > 0 && (
                    <svg
                      className="pointer-events-none absolute inset-0 h-full w-full overflow-visible"
                      viewBox={`0 0 1000 ${Math.max(totalTrackHeight, 1)}`}
                      preserveAspectRatio="none"
                    >
                      {depEdges.map((edge) => {
                        const x1 = Math.max(0, Math.min(1000, edge.fromEndPct * 10));
                        const y1 = edge.fromIdx * ROW_H + ROW_H / 2;
                        const x2 = Math.max(0, Math.min(1000, edge.toStartPct * 10));
                        const y2 = edge.toIdx * ROW_H + ROW_H / 2;
                        const midX = (x1 + x2) / 2;
                        return (
                          <path
                            key={edge.key}
                            d={`M ${x1} ${y1} C ${midX} ${y1}, ${midX} ${y2}, ${x2} ${y2}`}
                            fill="none"
                            stroke="currentColor"
                            strokeWidth={1.5}
                            strokeDasharray="4 3"
                            className="text-fg-subtle/50"
                          />
                        );
                      })}
                    </svg>
                  )}
                </div>

                {rows.map((row) => {
                  const bot = resolveBotForAttempt(views, settings, row.attemptId);
                  const rowStartPct = ((row.startMs - minTs) / spanMs) * 100;
                  const rowEndPct = ((row.endMs - minTs) / spanMs) * 100;
                  const rowWidthPct = Math.max(rowEndPct - rowStartPct, 0.8);
                  const showExternalDuration = rowWidthPct < 10;

                  return (
                    <div
                      key={row.attemptId}
                      className="flex border-b border-border/60 transition-colors last:border-b-0 hover:bg-bg-hover/40"
                      style={{ height: ROW_H }}
                    >
                      {/* Fixed Left Info Cell */}
                      <div
                        className="flex shrink-0 items-center border-r border-border bg-bg-elevated/40 px-2.5"
                        style={{ width: LEFT_COL_W }}
                      >
                        <Button
                          variant="ghost"
                          type="button"
                          onClick={() =>
                            typeof row.workItemId === "number" &&
                            onOpenAttempt(row.workItemId, row.attemptId)
                          }
                          disabled={typeof row.workItemId !== "number"}
                          className="flex h-auto w-full min-w-0 items-center justify-start gap-2 rounded-md px-1.5 py-1.5 text-left hover:bg-bg-hover"
                        >
                          <BotAvatar
                            avatar={bot.avatar}
                            size={24}
                            label={bot.name}
                          />
                          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                            <div className="flex items-center gap-1.5">
                              <span className="truncate text-[11px] font-medium text-fg">
                                {row.title}
                              </span>
                            </div>
                            <div className="flex items-center gap-1.5">
                              <span className="font-mono text-[10px] text-fg-subtle">
                                {typeof row.workItemId === "number"
                                  ? `#${row.workItemId} / #${row.attemptId}`
                                  : `#${row.attemptId}`}
                              </span>
                              <Badge
                                variant={stateTone(row.state)}
                                className="h-4 px-1.5 text-[9px] leading-none"
                              >
                                {humanizeTimelineState(t, row.state)}
                              </Badge>
                            </div>
                          </div>
                        </Button>
                      </div>

                      {/* Right Proportional Gantt Bar Track */}
                      <div className="relative flex min-w-[640px] flex-1 items-center">
                        {row.segments.map((seg, segIdx) => {
                          const leftPct = Math.max(
                            0,
                            ((seg.startMs - minTs) / spanMs) * 100,
                          );
                          const widthPct = Math.max(
                            ((seg.endMs - seg.startMs) / spanMs) * 100,
                            0.6,
                          );
                          const segDuration = Math.max(0, seg.endMs - seg.startMs);
                          const isFirst = segIdx === 0;
                          const isLast = segIdx === row.segments.length - 1;
                          const showInsideLabel =
                            !showExternalDuration && isLast && widthPct >= 10;

                          return (
                            <Tooltip key={seg.key}>
                              <TooltipTrigger asChild>
                                <Button
                                  variant="ghost"
                                  type="button"
                                  onClick={() =>
                                    typeof row.workItemId === "number" &&
                                    onOpenAttempt(row.workItemId, row.attemptId)
                                  }
                                  disabled={typeof row.workItemId !== "number"}
                                  className={cn(
                                    "absolute h-6 min-w-[10px] justify-start overflow-hidden px-1.5 py-0 text-[10px] font-medium transition-opacity",
                                    isFirst ? "rounded-l-md" : "rounded-l-none",
                                    isLast ? "rounded-r-md" : "rounded-r-none",
                                    segmentColorClass(seg.state),
                                    seg.isLive && "ring-1 ring-status-info/70 animate-pulse",
                                  )}
                                  style={{
                                    left: `${leftPct}%`,
                                    width: `${Math.min(widthPct, 100 - leftPct)}%`,
                                  }}
                                >
                                  {showInsideLabel && (
                                    <span className="truncate font-mono text-[10px] tabular-nums">
                                      {formatElapsed(row.totalDurationMs)}
                                    </span>
                                  )}
                                </Button>
                              </TooltipTrigger>
                              <TooltipContent
                                side="top"
                                className="max-w-xs space-y-1 p-2.5 text-[11px]"
                              >
                                <div className="flex items-center gap-1.5 font-medium text-fg">
                                  {seg.from && (
                                    <>
                                      <span className="text-fg-muted">
                                        {humanizeTimelineState(t, seg.from)}
                                      </span>
                                      <ArrowRight className="h-3 w-3 text-fg-subtle" />
                                    </>
                                  )}
                                  <span>{humanizeTimelineState(t, seg.state)}</span>
                                </div>
                                <div className="font-mono text-[10px] text-fg-muted tabular-nums">
                                  {formatClock(seg.startMs)} →{" "}
                                  {formatClock(seg.endMs)}
                                </div>
                                <div className="text-[10px] text-fg-subtle">
                                  {t("timeline.duration")}:{" "}
                                  <span className="font-mono text-fg tabular-nums">
                                    {formatElapsed(segDuration)}
                                  </span>
                                </div>
                                {seg.reason && (
                                  <div className="text-[10px] text-fg-muted">
                                    {humanizeTimelineReason(t, seg.reason)}
                                  </div>
                                )}
                                {normalizeLifecycleState(row.state) !==
                                  normalizeLifecycleState(seg.state) && (
                                  <div className="border-t border-border/60 pt-1 text-[10px] text-fg-subtle">
                                    {t("timeline.inspect")} #{row.attemptId}
                                  </div>
                                )}
                              </TooltipContent>
                            </Tooltip>
                          );
                        })}

                        {showExternalDuration && (
                          <span
                            className="pointer-events-none absolute ml-2 whitespace-nowrap font-mono text-[10px] text-fg-muted tabular-nums"
                            style={{
                              left: `${Math.min(rowStartPct + rowWidthPct, 94)}%`,
                            }}
                          >
                            {formatElapsed(row.totalDurationMs)}
                          </span>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </ScrollArea>
        </Card>
      )}
    </div>
  );
}
