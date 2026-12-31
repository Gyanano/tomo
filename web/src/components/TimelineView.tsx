import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  ArrowRight,
  CaretDown,
  Checks,
  HandPalm,
} from "@phosphor-icons/react";
import type {
  ChatStateResponse,
  InboxItem,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { translateState, useI18n, type TranslateFn } from "@/lib/i18n";
import {
  attentionSince,
  buildActivityFeed,
  buildOverview,
  groupTransitions,
  type DecisionEvent,
  type FeedCause,
  type OverviewKind,
  type TransitionEvent,
} from "@/lib/activityFeed";
import { getAvailableBots, resolveBotForAttempt } from "@/lib/bots";
import {
  formatRelativeTime,
  humanizeAttentionReason,
  humanizeTimelineReason,
  humanizeTimelineState,
} from "@/lib/humanize";
import { stripMarkdown } from "@/lib/markdown";
import {
  classifyAttention,
  getAllWorkItemsList,
  getOpenAttentionByWorkItem,
} from "@/lib/selectors";
import { cn, formatClock, formatElapsed } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { MessageAvatar } from "./MessageAvatar";
import { ItemResult } from "./ResultBadge";
import { stripAttachmentMarkers } from "./RichUserMessage";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

const LAST_SEEN_KEY = "tomo.timeline.lastSeen.v1";
const STICK_TO_BOTTOM_PX = 80;

const OVERVIEW_COLORS: Record<OverviewKind, string> = {
  running: "bg-status-ok",
  waiting: "bg-status-warn",
  finished: "bg-muted-foreground/50",
};

type FeedFilter = "all" | "task" | "bot" | "attention";

function readLastSeenMap(): Record<string, number> {
  try {
    const parsed = JSON.parse(localStorage.getItem(LAST_SEEN_KEY) ?? "{}");
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

function readLastSeen(repoPath: string): number {
  const ts = readLastSeenMap()[repoPath];
  return typeof ts === "number" ? ts : 0;
}

function writeLastSeen(repoPath: string, tsMs: number): void {
  if (!repoPath || tsMs <= readLastSeen(repoPath)) return;
  try {
    localStorage.setItem(
      LAST_SEEN_KEY,
      JSON.stringify({ ...readLastSeenMap(), [repoPath]: tsMs }),
    );
  } catch {
    // Without storage the divider only lasts for this session.
  }
}

/** The divider position is fixed while the view is open and moves on leave or on "mark read". */
function useLastSeen(repoPath: string, latestTs: number) {
  const [seen, setSeen] = useState(() => ({
    repoPath,
    tsMs: readLastSeen(repoPath),
  }));
  if (seen.repoPath !== repoPath) {
    setSeen({ repoPath, tsMs: readLastSeen(repoPath) });
  }
  const latestRef = useRef(latestTs);
  useEffect(() => {
    latestRef.current = latestTs;
  }, [latestTs, repoPath]);
  useEffect(
    () => () => writeLastSeen(repoPath, latestRef.current),
    [repoPath],
  );
  const markRead = () => {
    writeLastSeen(repoPath, latestTs);
    setSeen({ repoPath, tsMs: latestTs });
  };
  return { seenTs: seen.tsMs, markRead };
}

function decisionTitle(t: TranslateFn, ev: DecisionEvent): string {
  switch (ev.kind) {
    case "intent":
      return t("timeline.evIntent");
    case "split":
      return ev.workItemIds.length > 1
        ? t("timeline.evSplit", { n: ev.workItemIds.length })
        : t("timeline.evSplitOne");
    case "launch":
      return ev.attemptIds.length > 1
        ? t("timeline.evLaunchMany", { n: ev.attemptIds.length })
        : t("timeline.evLaunch");
    case "verify":
      if (/^passed$/i.test(ev.outcome ?? "")) return t("timeline.evVerifyPassed");
      if (/^failed$/i.test(ev.outcome ?? "")) return t("timeline.evVerifyFailed");
      return t("timeline.evVerifyOther", {
        outcome: translateState(t, ev.outcome ?? ""),
      });
    case "reviewStarted":
      return t("timeline.evReviewStarted");
    case "review":
      return t("timeline.evReview");
    case "waiting":
      return t("timeline.evWaiting");
    case "approved":
      return t("timeline.evApproved");
    case "rejected":
      return t("timeline.evRejected");
    case "followup":
      return t("timeline.evFollowup");
    case "adopted":
      return t("timeline.evAdopted");
    case "merged":
      return t("timeline.evMerged");
    case "failed":
      return t("timeline.evFailed");
    case "aborted":
      return t("timeline.evAborted");
  }
}

const DECISION_DOT: Record<DecisionEvent["kind"], string> = {
  intent: "bg-accent",
  split: "bg-accent",
  launch: "bg-status-info",
  verify: "bg-status-info",
  reviewStarted: "bg-status-info",
  review: "bg-status-info",
  waiting: "bg-status-warn",
  approved: "bg-status-ok",
  rejected: "bg-status-danger",
  followup: "bg-accent",
  adopted: "bg-status-ok",
  merged: "bg-status-ok",
  failed: "bg-status-danger",
  aborted: "bg-fg-subtle",
};

/** Steps whose duration is the time an agent waited for the human. */
const HUMAN_STEPS: ReadonlySet<DecisionEvent["kind"]> = new Set([
  "rejected",
  "followup",
  "adopted",
]);

export interface TimelineViewProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  chatState?: ChatStateResponse | null;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onSelectThread: (workItemId: number) => void;
  onJumpToChat?: (channelId: string) => void;
}

export function TimelineView({
  views,
  settings = null,
  chatState = null,
  onOpenAttempt,
  onSelectThread,
  onJumpToChat,
}: TimelineViewProps) {
  const { t } = useI18n();
  const [filter, setFilter] = useState<FeedFilter>("all");
  const [taskId, setTaskId] = useState<number | null>(null);
  const [botId, setBotId] = useState<string | null>(null);
  const [hoveredTask, setHoveredTask] = useState<number | null>(null);
  const [focus, setFocus] = useState<{ id: number; nonce: number } | null>(
    null,
  );
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const stickRef = useRef(true);

  const tasks = useMemo(() => getAllWorkItemsList(views), [views]);
  const titleOf = useMemo(
    () => new Map(tasks.map((wi) => [wi.id, wi.title])),
    [tasks],
  );
  const events = useMemo(
    () => buildActivityFeed(views, chatState),
    [views, chatState],
  );
  const overview = useMemo(() => buildOverview(views, Date.now()), [views]);

  const waiting = useMemo(() => {
    if (!views) return [];
    const out: Array<{ workItemId: number; item: InboxItem; since: number }> =
      [];
    for (const [workItemId, items] of getOpenAttentionByWorkItem(views)) {
      for (const item of items) {
        if (!item.attention.blocking) continue;
        out.push({ workItemId, item, since: attentionSince(views, item) });
      }
    }
    // Longest wait first. Items without a recorded time go last.
    return out.sort(
      (a, b) => (a.since || Infinity) - (b.since || Infinity),
    );
  }, [views]);

  const bots = useMemo(() => {
    const seen = new Map(
      getAvailableBots(settings).map((b) => [b.id, b.name] as const),
    );
    const used = new Map<string, string>();
    for (const ev of events) {
      for (const aid of ev.attemptIds) {
        const bot = resolveBotForAttempt(views, settings, aid);
        used.set(bot.id, seen.get(bot.id) ?? bot.name);
      }
    }
    return Array.from(used, ([id, name]) => ({ id, name }));
  }, [events, views, settings]);

  // Fall back to the first entry when the picked one disappeared.
  const activeTaskId =
    taskId !== null && titleOf.has(taskId) ? taskId : (tasks[0]?.id ?? null);
  const activeBotId = bots.some((b) => b.id === botId)
    ? botId
    : (bots[0]?.id ?? null);

  const items = useMemo(() => {
    const waitingTasks = new Set(waiting.map((w) => w.workItemId));
    return groupTransitions(
      events.filter((ev) => {
        if (filter === "task") {
          return activeTaskId !== null && ev.workItemIds.includes(activeTaskId);
        }
        if (filter === "bot") {
          return ev.attemptIds.some(
            (aid) =>
              resolveBotForAttempt(views, settings, aid).id === activeBotId,
          );
        }
        if (filter === "attention") {
          return ev.workItemIds.some((id) => waitingTasks.has(id));
        }
        return true;
      }),
    );
  }, [events, filter, activeTaskId, activeBotId, waiting, views, settings]);

  const latestTs = events[events.length - 1]?.tsMs ?? 0;
  const { seenTs, markRead } = useLastSeen(views?.repo_path ?? "", latestTs);
  const dividerIdx =
    seenTs > 0 ? items.findIndex((item) => item.tsMs > seenTs) : -1;

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const onScroll = () => {
      stickRef.current =
        el.scrollHeight - el.scrollTop - el.clientHeight < STICK_TO_BOTTOM_PX;
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [events.length === 0]);

  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [items]);

  useEffect(() => {
    if (!focus) return;
    const target = viewportRef.current?.querySelector<HTMLElement>(
      `[data-feed-tasks~="${focus.id}"]`,
    );
    if (!target) return;
    stickRef.current = false;
    const reduced = window.matchMedia(
      "(prefers-reduced-motion: reduce)",
    ).matches;
    target.scrollIntoView({
      behavior: reduced ? "auto" : "smooth",
      block: "center",
    });
  }, [focus]);

  const focusTask = (id: number) => {
    if (focus?.id === id) {
      setFocus(null);
      return;
    }
    // The task's events may be filtered out right now.
    if (!(filter === "task" && activeTaskId === id)) setFilter("all");
    setFocus({ id, nonce: (focus?.nonce ?? 0) + 1 });
  };

  const highlightedTask = hoveredTask ?? focus?.id ?? null;
  const isDimmed = (ids: number[]) =>
    highlightedTask !== null && !ids.includes(highlightedTask);

  const openEvent = (ev: DecisionEvent) => {
    if (ev.message && onJumpToChat) onJumpToChat(ev.message.channel_id);
    else if (ev.attemptIds.length > 0) {
      onOpenAttempt(ev.workItemIds[0], ev.attemptIds[0]);
    } else onSelectThread(ev.workItemIds[0]);
  };

  return (
    <div className="flex h-full min-h-0 flex-col gap-3 bg-bg-base p-4 sm:p-6">
      <div className="flex shrink-0 flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">
            {t("timeline.title")}
          </h1>
          <p className="text-xs text-fg-muted">{t("timeline.subtitle")}</p>
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={latestTs <= seenTs}
          onClick={markRead}
        >
          <Checks className="h-3.5 w-3.5" />
          {t("timeline.markRead")}
        </Button>
      </div>

      {waiting.length > 0 && (
        <Card className="shrink-0 border-status-warn/40 bg-status-warn-soft">
          <div className="flex items-center gap-1.5 px-3 pb-1 pt-2.5 text-xs font-semibold text-status-warn">
            <HandPalm className="h-3.5 w-3.5" weight="fill" />
            {t("timeline.waitingOnYou", { n: waiting.length })}
          </div>
          <ScrollArea className="max-h-36" viewportClassName="max-h-36">
            <div className="flex flex-col px-3 pb-2">
              {waiting.map(({ workItemId, item, since }) => {
                const aid = item.attention.attempt_id;
                const bot =
                  typeof aid === "number"
                    ? resolveBotForAttempt(views, settings, aid)
                    : null;
                return (
                  <div
                    key={item.attention.dedupe_key}
                    className="flex items-center gap-2 py-1"
                  >
                    {bot && (
                      <BotAvatar avatar={bot.avatar} size={20} label={bot.name} />
                    )}
                    <span className="min-w-0 flex-1 truncate text-xs text-fg">
                      <span className="font-medium">
                        {titleOf.get(workItemId) ?? `#${workItemId}`}
                      </span>{" "}
                      <span className="text-fg-muted">
                        {humanizeAttentionReason(
                          t,
                          item.attention.reason,
                          classifyAttention(views, item),
                        )}
                      </span>
                    </span>
                    {since > 0 && (
                      <span className="shrink-0 font-mono text-[11px] text-fg-muted tabular-nums">
                        {t("timeline.waited", {
                          time: formatElapsed(Date.now() - since),
                        })}
                      </span>
                    )}
                    <Button
                      variant="default"
                      size="sm"
                      onClick={() =>
                        typeof aid === "number"
                          ? onOpenAttempt(workItemId, aid)
                          : onSelectThread(workItemId)
                      }
                    >
                      {t("timeline.handle")}
                    </Button>
                  </div>
                );
              })}
            </div>
          </ScrollArea>
        </Card>
      )}

      {overview.length > 0 && (
        <Card className="shrink-0">
          <div className="flex flex-wrap items-center gap-3 px-3 pb-1 pt-2.5 text-[11px] text-fg-muted">
            <span className="mr-auto text-xs font-semibold text-fg">
              {t("timeline.overview")}
            </span>
            {(
              [
                ["running", t("timeline.legendRunning")],
                ["waiting", t("timeline.legendWaiting")],
                ["finished", t("timeline.legendDone")],
              ] as const
            ).map(([kind, label]) => (
              <span key={kind} className="inline-flex items-center gap-1.5">
                <span
                  className={cn("h-2 w-2 rounded-sm", OVERVIEW_COLORS[kind])}
                />
                {label}
              </span>
            ))}
          </div>
          <ScrollArea className="max-h-28" viewportClassName="max-h-28">
            <div className="flex flex-col px-2 pb-2">
              {overview.map((row) => (
                <Button
                  key={row.workItemId}
                  variant="ghost"
                  aria-pressed={focus?.id === row.workItemId}
                  title={row.title}
                  onClick={() => focusTask(row.workItemId)}
                  className={cn(
                    "h-5 w-full justify-start gap-2 rounded px-1 font-normal",
                    focus?.id === row.workItemId && "bg-bg-hover text-fg",
                  )}
                >
                  <span className="w-40 shrink-0 truncate text-left text-[11px]">
                    <span className="font-mono text-fg-subtle">
                      #{row.workItemId}
                    </span>{" "}
                    {row.title}
                  </span>
                  <span className="relative h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-bg-elevated">
                    {row.segments.map((seg) => (
                      <span
                        key={`${seg.kind}-${seg.startPct}`}
                        className={cn(
                          "absolute inset-y-0 min-w-[2px]",
                          OVERVIEW_COLORS[seg.kind],
                        )}
                        style={{
                          left: `${seg.startPct}%`,
                          width: `${seg.widthPct}%`,
                        }}
                      />
                    ))}
                  </span>
                </Button>
              ))}
            </div>
          </ScrollArea>
        </Card>
      )}

      {events.length === 0 ? (
        <Card>
          <CardContent className="p-8 text-center text-xs text-fg-subtle">
            {t("timeline.empty")}
          </CardContent>
        </Card>
      ) : (
        <>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            <ToggleGroup
              type="single"
              value={filter}
              onValueChange={(v) => v && setFilter(v as FeedFilter)}
            >
              {(
                [
                  ["all", t("timeline.filterAll")],
                  ["task", t("timeline.filterTask")],
                  ["bot", t("timeline.filterBot")],
                  ["attention", t("timeline.filterAttention")],
                ] as const
              ).map(([value, label]) => (
                <ToggleGroupItem
                  key={value}
                  value={value}
                  className="data-[state=on]:border-border data-[state=on]:bg-bg-elevated"
                >
                  {label}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
            {filter === "task" && activeTaskId !== null && (
              <Select
                value={String(activeTaskId)}
                onValueChange={(v) => setTaskId(Number(v))}
              >
                <SelectTrigger
                  className="w-64"
                  aria-label={t("timeline.filterTask")}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {tasks.map((wi) => (
                    <SelectItem key={wi.id} value={String(wi.id)}>
                      #{wi.id} {wi.title}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
            {filter === "bot" && activeBotId !== null && (
              <Select value={activeBotId} onValueChange={setBotId}>
                <SelectTrigger
                  className="w-48"
                  aria-label={t("timeline.filterBot")}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {bots.map((b) => (
                    <SelectItem key={b.id} value={b.id}>
                      {b.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </div>

          <Card className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <ScrollArea className="min-h-0 flex-1" viewportRef={viewportRef}>
              <div className="flex flex-col p-3">
                {items.length === 0 && (
                  <p className="p-6 text-center text-xs text-fg-subtle">
                    {t("timeline.emptyFiltered")}
                  </p>
                )}
                {items.map((item, idx) => (
                  <Fragment key={item.key}>
                    {idx === dividerIdx && idx > 0 && (
                      <div
                        role="separator"
                        className="flex items-center gap-3 py-2 text-[11px] font-medium text-accent"
                      >
                        <Separator className="flex-1 bg-accent/40" />
                        {t("timeline.lastSeen")}
                        <Separator className="flex-1 bg-accent/40" />
                      </div>
                    )}
                    {item.type === "transitions" ? (
                      <TransitionsRow
                        items={item.items}
                        views={views}
                        settings={settings}
                        isDimmed={isDimmed}
                        onOpenAttempt={onOpenAttempt}
                      />
                    ) : (
                      <DecisionRow
                        event={item}
                        views={views}
                        settings={settings}
                        titleOf={titleOf}
                        dimmed={isDimmed(item.workItemIds)}
                        onOpen={() => openEvent(item)}
                        onSelectThread={onSelectThread}
                        onHoverTask={setHoveredTask}
                      />
                    )}
                  </Fragment>
                ))}
              </div>
            </ScrollArea>
          </Card>
        </>
      )}
    </div>
  );
}

function CauseChip({ cause }: { cause: FeedCause }) {
  const { t } = useI18n();
  const ids = cause.ids.map((id) => `#${id}`).join(", ");
  return (
    <span className="rounded bg-bg-elevated px-1.5 py-0.5 text-[10px] text-fg-muted">
      {cause.kind === "rejected"
        ? t("timeline.causeRejected", { ids })
        : cause.kind === "upstream"
          ? t("timeline.causeUpstream", { ids })
          : t("timeline.causeParent", { ids })}
    </span>
  );
}

function DecisionRow({
  event: ev,
  views,
  settings,
  titleOf,
  dimmed,
  onOpen,
  onSelectThread,
  onHoverTask,
}: {
  event: DecisionEvent;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  titleOf: Map<number, string>;
  dimmed: boolean;
  onOpen: () => void;
  onSelectThread: (workItemId: number) => void;
  onHoverTask: (workItemId: number | null) => void;
}) {
  const { t } = useI18n();
  const bots = ev.attemptIds
    .slice(0, 3)
    .map((aid) => ({ aid, bot: resolveBotForAttempt(views, settings, aid) }));
  const detail =
    (ev.detail && stripMarkdown(stripAttachmentMarkers(ev.detail))) ||
    (ev.reason && humanizeTimelineReason(t, ev.reason)) ||
    "";

  return (
    <div
      data-feed-tasks={ev.workItemIds.join(" ")}
      className={cn(
        "flex items-start gap-3 rounded-md px-2 py-2 transition-opacity duration-150",
        dimmed && "opacity-35",
      )}
    >
      <span
        title={formatClock(ev.tsMs)}
        className="w-16 shrink-0 pt-1 text-right text-[11px] text-fg-subtle tabular-nums"
      >
        {formatRelativeTime(ev.tsMs, t)}
      </span>
      <span
        aria-hidden="true"
        className={cn(
          "mt-2 h-2 w-2 shrink-0 rounded-full",
          DECISION_DOT[ev.kind],
        )}
      />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <Button
          variant="ghost"
          onClick={onOpen}
          className="h-auto w-full justify-start gap-2 whitespace-normal p-0 text-left font-normal hover:bg-transparent"
        >
          {ev.message ? (
            <MessageAvatar
              message={ev.message}
              settings={settings}
              size={22}
            />
          ) : (
            <span className="flex shrink-0 -space-x-1.5">
              {bots.map(({ aid, bot }) => (
                <BotAvatar
                  key={aid}
                  avatar={bot.avatar}
                  size={22}
                  label={bot.name}
                />
              ))}
            </span>
          )}
          <span className="min-w-0 flex-1 truncate text-xs text-fg-muted">
            <span className="font-medium text-fg hover:text-accent">
              {decisionTitle(t, ev)}
            </span>
            {detail && ` · ${detail}`}
          </span>
        </Button>
        <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-fg-subtle">
          {ev.workItemIds.map((id) => (
            <Tip key={id} label={titleOf.get(id) ?? `#${id}`}>
              <Button
                variant="outline"
                onClick={() => onSelectThread(id)}
                onMouseEnter={() => onHoverTask(id)}
                onMouseLeave={() => onHoverTask(null)}
                onFocus={() => onHoverTask(id)}
                onBlur={() => onHoverTask(null)}
                className="h-5 max-w-[220px] gap-1 rounded px-1.5 text-[10px] font-normal"
              >
                <span className="font-mono">#{id}</span>
                <span className="truncate">{titleOf.get(id)}</span>
              </Button>
            </Tip>
          ))}
          {(ev.kind === "merged" || ev.kind === "adopted" || ev.kind === "failed") &&
            ev.workItemIds.map((id) => (
              <ItemResult key={`result-${id}`} item={id} title={titleOf.get(id) ?? `#${id}`} className="h-5" />
            ))}
          {ev.cause && <CauseChip cause={ev.cause} />}
          {ev.durationMs !== undefined && ev.durationMs >= 1000 && (
            <span className="tabular-nums">
              {HUMAN_STEPS.has(ev.kind)
                ? t("timeline.waited", { time: formatElapsed(ev.durationMs) })
                : t("timeline.took", { time: formatElapsed(ev.durationMs) })}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}

function TransitionsRow({
  items,
  views,
  settings,
  isDimmed,
  onOpenAttempt,
}: {
  items: TransitionEvent[];
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  isDimmed: (ids: number[]) => boolean;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
}) {
  const { t } = useI18n();
  const taskIds = Array.from(new Set(items.flatMap((i) => i.workItemIds)));
  return (
    <Collapsible
      className={cn(
        "pl-[84px] transition-opacity duration-150",
        isDimmed(taskIds) && "opacity-35",
      )}
    >
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          className="group h-6 gap-1 rounded-full px-2 text-[11px] font-normal text-fg-subtle"
        >
          {t("timeline.stateChanges", { n: items.length })}
          <CaretDown className="h-3 w-3 -rotate-90 transition-transform duration-150 group-data-[state=open]:rotate-0" />
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <div className="flex flex-col gap-0.5 py-1 pl-2">
          {items.map(({ key, transition: tr, tsMs, workItemIds, attemptIds }) => (
            <Button
              key={key}
              variant="ghost"
              onClick={() => onOpenAttempt(workItemIds[0], attemptIds[0])}
              className="h-6 justify-start gap-2 self-start px-1.5 text-[11px] font-normal"
            >
              <span className="font-mono text-[10px] text-fg-subtle tabular-nums">
                {formatClock(tsMs)}
              </span>
              <BotAvatar
                avatar={
                  resolveBotForAttempt(views, settings, attemptIds[0]).avatar
                }
                size={14}
              />
              <span className="font-mono text-[10px]">#{attemptIds[0]}</span>
              {humanizeTimelineState(t, tr.from)}
              <ArrowRight className="h-3 w-3 text-fg-subtle" />
              {humanizeTimelineState(t, tr.to)}
            </Button>
          ))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}
