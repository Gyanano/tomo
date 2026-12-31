import { useMemo, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  CaretDown,
  CheckCircle,
  GitMerge,
  Trophy,
} from "@phosphor-icons/react";
import type {
  DagAttemptRef,
  DagNode,
  InboxItem,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { isAttemptBusy } from "@/lib/busy";
import { translateState, useI18n, type TranslateFn } from "@/lib/i18n";
import { isRejection } from "@/lib/activityFeed";
import { resolveBotForAttempt } from "@/lib/bots";
import { humanizeTimelineReason } from "@/lib/humanize";
import { stripMarkdown } from "@/lib/markdown";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import { stripAttentionPrefix } from "@/lib/noise";
import {
  getAttemptDiff,
  getAttemptMeta,
  getOpenAttentionByWorkItem,
  getPrimaryAttemptId,
  isPureResultAttempt,
  normalizeLifecycleState,
} from "@/lib/selectors";
import {
  attemptElapsedMs,
  attemptNowLine,
  attemptOutcomeLine,
  computeLayers,
  curvePath,
  flowTone,
  isFailedState,
  TONE_DOT,
} from "@/lib/taskFlow";
import { cn, formatElapsed } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { ItemResult } from "./ResultBadge";
import { stripAttachmentMarkers } from "./RichUserMessage";
import { Badge } from "@/components/ui/badge";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/components/ui/breadcrumb";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { ZoomControl } from "@/components/ZoomControl";
import { useCanvasZoom } from "@/lib/canvas-view";
import { ScrollArea } from "@/components/ui/scroll-area";

const ATT_W = 232;
const ATT_H = 84;
const COL_GAP = 148;
const ROW_GAP = 20;
const PAD = 24;
const MAX_FILES = 8;

/** The label for an attempt state; a delivered answer does not read as waiting for a person. */
function attemptStateLabel(
  t: TranslateFn,
  state: string,
  isResult: boolean,
): string {
  return isResult && normalizeLifecycleState(state) === "waitinghuman"
    ? t("inbox.resultReady")
    : translateState(t, state);
}

/** A failed or stopped branch in which nothing is still alive. */
function findDiscarded(
  attempts: DagAttemptRef[],
  winnerId: number | undefined,
): Set<number> {
  const discarded = new Set<number>();
  const isDiscarded = (a: DagAttemptRef, seen: Set<number>): boolean => {
    if (a.attempt_id === winnerId || !isFailedState(a.state)) return false;
    if (seen.has(a.attempt_id)) return true;
    seen.add(a.attempt_id);
    return attempts
      .filter((c) => c.parent_attempt_id === a.attempt_id)
      .every((c) => isDiscarded(c, seen));
  };
  for (const a of attempts) {
    if (isDiscarded(a, new Set())) discarded.add(a.attempt_id);
  }
  return discarded;
}

export function TaskLineageView({
  views,
  settings,
  node,
  defaultAttemptId,
  hasToken,
  busyKeys,
  onBack,
  onOpenAttempt,
  onSelectThread,
  onApprove,
  onOpenVerifyMerge,
  onAdoptDecision,
  backLabel,
}: {
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  node: DagNode;
  defaultAttemptId: number | null;
  hasToken: boolean;
  busyKeys: ReadonlySet<string>;
  onBack: () => void;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onSelectThread: (workItemId: number) => void;
  onApprove?: (item: InboxItem) => void;
  onOpenVerifyMerge?: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  backLabel?: string;
}) {
  const { t } = useI18n();
  const zoom = useCanvasZoom();
  const [showDiscarded, setShowDiscarded] = useState(true);
  const [pickedId, setPickedId] = useState<number | null>(null);

  const wid = node.work_item_id;
  const winnerId = views?.diffs.work_items[String(wid)]?.winner_attempt_id;
  const attentionItems = useMemo(
    () => getOpenAttentionByWorkItem(views).get(wid) ?? [],
    [views, wid],
  );
  const attentionFor = (aid: number) =>
    attentionItems.find((item) => item.attention.attempt_id === aid);

  const discarded = useMemo(
    () => findDiscarded(node.attempts, winnerId),
    [node.attempts, winnerId],
  );

  const layout = useMemo(() => {
    const shown = node.attempts
      .filter((a) => showDiscarded || !discarded.has(a.attempt_id))
      .sort((a, b) => a.attempt_id - b.attempt_id);
    const byId = new Map(shown.map((a) => [a.attempt_id, a]));
    const layerOf = computeLayers([...byId.keys()], (id) => {
      const parent = byId.get(id)?.parent_attempt_id;
      return typeof parent === "number" ? [parent] : [];
    });
    const rows: number[] = [];
    const pos = new Map<number, { x: number; y: number }>();
    for (const a of shown) {
      const layer = layerOf.get(a.attempt_id) ?? 0;
      const row = rows[layer] ?? 0;
      rows[layer] = row + 1;
      pos.set(a.attempt_id, {
        x: PAD + layer * (ATT_W + COL_GAP),
        y: PAD + row * (ATT_H + ROW_GAP),
      });
    }
    const layerCount = Math.max(rows.length, 1);
    const maxRows = Math.max(1, ...rows.map((r) => r ?? 0));
    return {
      shown,
      pos,
      width: PAD * 2 + layerCount * ATT_W + (layerCount - 1) * COL_GAP,
      height: PAD * 2 + maxRows * ATT_H + (maxRows - 1) * ROW_GAP,
    };
  }, [node.attempts, discarded, showDiscarded]);

  /** Why the parent had to be corrected, taken from its latest transition with a reason. */
  const correctionReason = (parentId: number): string | null => {
    const last = [...(views?.timeline.lanes[String(parentId)] ?? [])]
      .sort((a, b) => a.seq_id - b.seq_id)
      .filter((tr) => tr.reason)
      .pop();
    if (!last?.reason) return null;
    return isRejection(last)
      ? t("timeline.evRejected")
      : humanizeTimelineReason(t, last.reason);
  };

  const selectedId =
    pickedId !== null && layout.pos.has(pickedId)
      ? pickedId
      : (winnerId ?? defaultAttemptId ?? getPrimaryAttemptId(views, wid));
  const selected = node.attempts.find((a) => a.attempt_id === selectedId);

  const promptSource = node.attempts[0]?.attempt_id;
  const prompt =
    typeof promptSource === "number"
      ? stripAttachmentMarkers(getAttemptMeta(views, promptSource)?.prompt ?? "")
      : "";
  const upstream = node.dependencies
    .map((id) => views?.dag.nodes[String(id)])
    .filter((n): n is DagNode => Boolean(n));

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-wrap items-center justify-between gap-3">
        <Breadcrumb className="min-w-0">
          <BreadcrumbList>
            <BreadcrumbItem>
              <Button
                variant="ghost"
                size="sm"
                className="gap-1 px-1.5 text-xs"
                onClick={onBack}
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                {backLabel ?? t("dag.title")}
              </Button>
            </BreadcrumbItem>
            <BreadcrumbSeparator />
            <BreadcrumbItem>
              <BreadcrumbPage className="text-xs">
                #{wid} {node.title}
              </BreadcrumbPage>
            </BreadcrumbItem>
          </BreadcrumbList>
        </Breadcrumb>
        <div className="flex items-center gap-2">
          {discarded.size > 0 && (
            <Button
              variant="outline"
              size="sm"
              aria-expanded={showDiscarded}
              onClick={() => setShowDiscarded((v) => !v)}
            >
              {t("dag.discarded", { n: discarded.size })}
              <CaretDown
                className={cn(
                  "h-3 w-3 transition-transform duration-150",
                  !showDiscarded && "-rotate-90",
                )}
              />
            </Button>
          )}
          <ZoomControl zoom={zoom} />
        </div>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-3 lg:flex-row">
        <Card className="flex max-h-48 min-h-0 shrink-0 flex-col overflow-hidden lg:max-h-none lg:w-64">
          <CardHeader className="px-3 py-2.5 text-xs font-semibold">
            {t("dag.taskPrompt")}
          </CardHeader>
          <ScrollArea className="min-h-0 flex-1">
            <CardContent className="flex flex-col gap-4 p-3">
              <p className="whitespace-pre-wrap break-words text-xs leading-relaxed text-fg-muted">
                {prompt || node.title}
              </p>
              {upstream.length > 0 && (
                <div className="flex flex-col gap-2">
                  <span className="text-xs font-semibold text-fg">
                    {t("dag.upstreamResults")}
                  </span>
                  {upstream.map((dep) => {
                    const aid = getPrimaryAttemptId(views, dep.work_item_id);
                    return (
                      <Button
                        key={dep.work_item_id}
                        variant="outline"
                        onClick={() => onSelectThread(dep.work_item_id)}
                        className="h-auto w-full flex-col items-start gap-1 whitespace-normal p-2 text-left font-normal"
                      >
                        <span className="line-clamp-2 text-[11px] font-medium text-fg">
                          #{dep.work_item_id} {dep.title}
                        </span>
                        <span className="line-clamp-3 break-words text-[11px] text-fg-muted">
                          {(aid !== null && attemptOutcomeLine(views, aid)) ||
                            t("dag.noSummary")}
                        </span>
                      </Button>
                    );
                  })}
                </div>
              )}
            </CardContent>
          </ScrollArea>
        </Card>

        <Card className="flex min-h-[200px] min-w-0 flex-1 flex-col overflow-hidden bg-bg-surface/40">
          <ScrollArea horizontal viewportRef={zoom.viewRef} className="min-h-0 flex-1">
            <div
              style={{
                width: `calc(${layout.width}px * var(--zoom, 1))`,
                height: `calc(${layout.height}px * var(--zoom, 1))`,
              }}
            >
              <div
                className="relative origin-top-left"
                style={{
                  width: layout.width,
                  height: layout.height,
                  transform: "scale(var(--zoom, 1))",
                }}
              >
                <svg
                  className="pointer-events-none absolute inset-0"
                  width={layout.width}
                  height={layout.height}
                  aria-hidden="true"
                >
                  {layout.shown.map((a) => {
                    const to = layout.pos.get(a.attempt_id)!;
                    const from =
                      typeof a.parent_attempt_id === "number"
                        ? layout.pos.get(a.parent_attempt_id)
                        : undefined;
                    if (!from) return null;
                    return (
                      <path
                        key={a.attempt_id}
                        d={curvePath(
                          from.x + ATT_W,
                          from.y + ATT_H / 2,
                          to.x,
                          to.y + ATT_H / 2,
                        )}
                        fill="none"
                        stroke="currentColor"
                        strokeWidth={1.5}
                        className={cn(
                          "text-fg-subtle/60",
                          discarded.has(a.attempt_id) && "opacity-50",
                        )}
                      />
                    );
                  })}
                </svg>

                {layout.shown.map((a) => {
                  const parentId = a.parent_attempt_id;
                  if (typeof parentId !== "number") return null;
                  const from = layout.pos.get(parentId);
                  const to = layout.pos.get(a.attempt_id)!;
                  const reason = from ? correctionReason(parentId) : null;
                  if (!from || !reason) return null;
                  return (
                    <div
                      key={`reason-${a.attempt_id}`}
                      className="absolute flex -translate-x-1/2 -translate-y-1/2 justify-center"
                      style={{
                        left: (from.x + ATT_W + to.x) / 2,
                        top: (from.y + to.y + ATT_H) / 2,
                        width: COL_GAP - 28,
                      }}
                    >
                      <Badge variant="warn" className="max-w-full" title={reason}>
                        <span className="truncate">{reason}</span>
                      </Badge>
                    </div>
                  );
                })}

                {layout.shown.map((a) => {
                  const aid = a.attempt_id;
                  const { x, y } = layout.pos.get(aid)!;
                  const bot = resolveBotForAttempt(views, settings, aid);
                  const item = attentionFor(aid);
                  const isResult = isPureResultAttempt(views, wid, aid);
                  const elapsed = attemptElapsedMs(views, aid);
                  return (
                    <Button
                      key={aid}
                      variant="outline"
                      aria-pressed={aid === selectedId}
                      onClick={() => setPickedId(aid)}
                      className={cn(
                        "absolute flex-col items-stretch justify-between gap-1 whitespace-normal rounded-lg bg-bg-elevated p-2.5 text-left font-normal",
                        aid === selectedId && "border-border-strong bg-bg-hover",
                        item?.attention.blocking &&
                          !isResult &&
                          "border-accent ring-1 ring-accent/40",
                        discarded.has(aid) && "opacity-50",
                      )}
                      style={{ left: x, top: y, width: ATT_W, height: ATT_H }}
                    >
                      <span className="flex items-center gap-1.5">
                        <span
                          className={cn(
                            "h-2 w-2 shrink-0 rounded-full",
                            TONE_DOT[
                              flowTone(
                                a.state,
                                Boolean(item) && !isResult,
                                isResult,
                              )
                            ],
                          )}
                        />
                        <BotAvatar avatar={bot.avatar} size={16} />
                        <span className="min-w-0 flex-1 truncate text-[11px] font-medium text-fg">
                          {bot.name}{" "}
                          <span className="font-mono text-fg-subtle">#{aid}</span>
                        </span>
                        {aid === winnerId && (
                          <Trophy
                            className="h-3.5 w-3.5 shrink-0 text-status-ok"
                            weight="fill"
                            aria-label={t("thread.winnerTag")}
                          />
                        )}
                      </span>
                      <span className="truncate text-[11px] text-fg-muted">
                        {attemptNowLine(t, views, aid, a.state, item)}
                      </span>
                      <span className="truncate text-[10px] text-fg-subtle">
                        {attemptStateLabel(t, a.state, isResult)}
                        {elapsed > 0 && ` · ${formatElapsed(elapsed)}`}
                      </span>
                    </Button>
                  );
                })}
              </div>
            </div>
          </ScrollArea>
        </Card>

        {selected && (
          <AttemptOutcomeCard
            views={views}
            settings={settings}
            attempt={selected}
            item={wid}
            title={node.title}
            isWinner={selected.attempt_id === winnerId}
            attention={attentionFor(selected.attempt_id)}
            isResult={isPureResultAttempt(views, wid, selected.attempt_id)}
            hasToken={hasToken}
            busyKeys={busyKeys}
            onOpen={() => onOpenAttempt(wid, selected.attempt_id)}
            onApprove={onApprove}
            onOpenVerifyMerge={onOpenVerifyMerge}
            onAdoptDecision={onAdoptDecision}
          />
        )}
      </div>
    </div>
  );
}

function AttemptOutcomeCard({
  views,
  settings,
  attempt,
  item,
  title,
  isWinner,
  attention,
  isResult,
  hasToken,
  busyKeys,
  onOpen,
  onApprove,
  onOpenVerifyMerge,
  onAdoptDecision,
}: {
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  attempt: DagAttemptRef;
  item: number;
  title: string;
  isWinner: boolean;
  attention?: InboxItem;
  isResult: boolean;
  hasToken: boolean;
  busyKeys: ReadonlySet<string>;
  onOpen: () => void;
  onApprove?: (item: InboxItem) => void;
  onOpenVerifyMerge?: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
}) {
  const { t } = useI18n();
  const aid = attempt.attempt_id;
  const bot = resolveBotForAttempt(views, settings, aid);
  const files = getAttemptDiff(views, aid)?.changed_paths ?? [];
  const readiness = getAttemptMergeReadiness(views, aid);
  const disabled = !hasToken || isAttemptBusy(busyKeys, aid);
  const attentionText = attention
    ? stripMarkdown(stripAttentionPrefix(attention.attention.summary))
    : "";

  return (
    <Card className="flex max-h-72 min-h-0 shrink-0 flex-col overflow-hidden lg:max-h-none lg:w-72">
      <CardHeader className="px-3 py-2.5">
        <span className="flex min-w-0 items-center gap-2 text-xs font-semibold">
          <BotAvatar avatar={bot.avatar} size={18} label={bot.name} />
          <span className="truncate">{bot.name}</span>
          <span className="font-mono font-normal text-fg-subtle">#{aid}</span>
        </span>
        <Badge
          variant={flowTone(
            attempt.state,
            Boolean(attention) && !isResult,
            isResult,
          )}
        >
          {attemptStateLabel(t, attempt.state, isResult)}
        </Badge>
      </CardHeader>
      <ScrollArea className="min-h-0 flex-1">
        <CardContent className="flex flex-col gap-3 p-3 text-xs">
          {isWinner && (
            <Badge variant="ok" className="self-start">
              <Trophy className="h-3 w-3" weight="fill" />
              {t("thread.winnerTag")}
            </Badge>
          )}
          <p className="break-words leading-relaxed text-fg">
            {attemptOutcomeLine(views, aid) || t("dag.noSummary")}
          </p>
          {attentionText && (
            <p className="break-words leading-relaxed text-fg-muted">
              {attentionText}
            </p>
          )}
          {files.length > 0 && (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] text-fg-muted">
                {t("inbox.filesChanged", { count: files.length })}
              </span>
              {files.slice(0, MAX_FILES).map((path) => (
                <span
                  key={path}
                  title={path}
                  className="truncate font-mono text-[11px] text-fg-subtle"
                >
                  {path}
                </span>
              ))}
            </div>
          )}
        </CardContent>
      </ScrollArea>
      <div className="flex flex-wrap gap-2 border-t border-border p-3">
        {attention &&
          onApprove &&
          typeof attention.attention.request_id === "number" && (
            <Button
              variant="success"
              size="sm"
              disabled={disabled}
              onClick={() => onApprove(attention)}
            >
              <CheckCircle className="h-3.5 w-3.5" />
              {t("approval.review")}
            </Button>
          )}
        {readiness.canVerifyMerge && onOpenVerifyMerge && (
          <Button
            variant="success"
            size="sm"
            disabled={disabled}
            onClick={() => onOpenVerifyMerge(aid)}
          >
            <GitMerge className="h-3.5 w-3.5" />
            {t("inbox.verifyMergeAction")}
          </Button>
        )}
        {readiness.canAdopt && onAdoptDecision && (
          <Button
            variant="success"
            size="sm"
            disabled={disabled}
            onClick={() => void onAdoptDecision(aid)}
          >
            <CheckCircle className="h-3.5 w-3.5" />
            {t("verifyMerge.adopt")}
          </Button>
        )}
        {isWinner && <ItemResult item={item} title={title} className="h-7 text-[11px]" />}
        <Button variant="outline" size="sm" onClick={onOpen}>
          {t("inbox.openThread")}
          <ArrowRight className="h-3.5 w-3.5" />
        </Button>
      </div>
    </Card>
  );
}
