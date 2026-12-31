import { useEffect, useMemo, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Check,
  ListChecks,
  ArrowRight,
  CheckCircle,
  Checks,
  Clock,
  EyeSlash,
  GitMerge,
  MagnifyingGlass,
  SpinnerGap,
  StopCircle,
  Trash,
  WarningCircle,
  X,
  XCircle,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import type {
  AutonomyProposal,
  InboxItem,
  InterruptionFact,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { getPreferences, sendCommand } from "@/lib/api";
import { isAttemptBusy, isBusyKey } from "@/lib/busy";
import { useI18n } from "@/lib/i18n";
import { usePreferences } from "@/lib/preferences";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  formatBotLabel,
  getAvailableBots,
  resolveBotForAttempt,
  resolveReviewerBot,
  type ResolvedBot,
} from "@/lib/bots";
import {
  formatRelativeTime,
  humanizeAttemptSummary,
  humanizeAttentionReason,
  humanizeAuthorizationError,
  readActivityReadKeys,
  writeActivityReadKeys,
} from "@/lib/humanize";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import {
  parsePreflightExhaustedQuestion,
  stripAttentionPrefix,
} from "@/lib/noise";
import {
  type AttentionClass,
  buildThreadSummaries,
  classifyAttention,
  getHiddenWorkItemSet,
  getVisiblePendingAttentionItems,
  isAutonomyProposal,
  isMergeReconcile,
  isRuleProposal,
  getAttemptDriverState,
  getAttemptEvents,
  getAttemptInterruption,
  getAttemptMeta,
  isAttemptAbortable,
  isAttemptReviewing,
} from "@/lib/selectors";
import { COLLAPSE_TRANSITION, VIEW_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { InterruptionCard } from "./InterruptionCard";
import { QuestionCard } from "./QuestionCard";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Tip } from "@/components/ui/tooltip";
import {
  ConfirmationAction,
  ConfirmationActions,
} from "@/components/ai/confirmation";
import { SafeMarkdown, stripMarkdown } from "@/components/ai/message";
import type { RejectTarget } from "./RejectDialog";

type StatusFilter = "needs" | "all" | "decision" | "working" | "issue";

/** What the user has to look at. The rest goes on by itself or is over. */
function needsUser(entry: ActivityEntry): boolean {
  return entry.category === "decision" || entry.category === "issue" || isPinnedEntry(entry);
}

interface ActivityEntry {
  key: string;
  tsMs: number;
  workItemId?: number;
  attemptId?: number;
  bot: ResolvedBot;
  title: string;
  summary: string;
  /** `result` is a delivered answer. It stays in the feed but asks for no decision. */
  category: "decision" | "result" | "working" | "issue" | "done";
  attentionItem?: InboxItem;
  attentionClass?: AttentionClass;
  interruption?: InterruptionFact;
  /** Markdown shown when the card is expanded. */
  body?: string;
  canVerifyMerge?: boolean;
  canAdopt?: boolean;
  canAbort?: boolean;
  isUnread: boolean;
}

/** Open items that need a decision stay on top and expanded. */
function isPinnedEntry(entry: ActivityEntry): boolean {
  return Boolean(entry.attentionItem) && entry.category !== "result";
}

/** True only when an Activity card has inline controls/content beyond jumping to the thread. */
function hasInlineExpandable(entry: ActivityEntry): boolean {
  if (entry.interruption) return true;
  if (entry.body) return true;
  if (entry.canAdopt || entry.canVerifyMerge || entry.canAbort) return true;
  const att = entry.attentionItem;
  if (att) {
    if (
      entry.attentionClass === "question" ||
      isMergeReconcile(att) ||
      isRuleProposal(att) ||
      isAutonomyProposal(att) ||
      typeof att.attention.request_id === "number"
    ) {
      return true;
    }
  }
  return false;
}

/** Pending decisions and active/running items can never be dismissed into limbo. */
function canDismissEntry(entry: ActivityEntry): boolean {
  return (
    !entry.attentionItem?.attention.blocking &&
    entry.category !== "decision" &&
    entry.category !== "working"
  );
}

export function useActivity(
  views: ViewsSnapshot | null,
  settings: UserSettings | null,
) {
  const { t } = useI18n();
  const [readKeys, setReadKeys] = useState<Set<string>>(() =>
    readActivityReadKeys(),
  );
  const [dismissedPrefs, setDismissedPrefs] = usePreferences<{ keys: string }>(
    "tomo.inbox.dismissed.v1",
    { keys: "[]" },
  );
  const dismissedKeys = useMemo<string[]>(() => {
    try {
      const parsed = JSON.parse(dismissedPrefs.keys);
      return Array.isArray(parsed)
        ? parsed.filter((k): k is string => typeof k === "string")
        : [];
    } catch {
      return [];
    }
  }, [dismissedPrefs.keys]);
  const dismissedSet = useMemo(() => new Set(dismissedKeys), [dismissedKeys]);

  const entries = useMemo<ActivityEntry[]>(() => {
    if (!views) return [];
    const list: ActivityEntry[] = [];
    const attentionByAttempt = new Set<number>();
    const coveredWorkItems = new Set<number>();
    const hidden = getHiddenWorkItemSet(views);
    const threads = buildThreadSummaries(views);
    const threadByWorkItem = new Map(threads.map((th) => [th.workItemId, th]));

    // 1. Visible pending human decisions first (excludes hidden & settled work items)
    for (const item of getVisiblePendingAttentionItems(views)) {
      const att = item.attention;
      const attemptId = att.attempt_id;
      if (typeof attemptId === "number") {
        attentionByAttempt.add(attemptId);
      }
      const resolvedWid =
        att.work_item_id ??
        (typeof attemptId === "number"
          ? views.diffs.attempts[String(attemptId)]?.work_item_id
          : undefined);
      if (typeof resolvedWid === "number") {
        coveredWorkItems.add(resolvedWid);
      }
      const meta =
        typeof attemptId === "number" ? getAttemptMeta(views, attemptId) : null;
      const events =
        typeof attemptId === "number" ? getAttemptEvents(views, attemptId) : [];
      const lastTs =
        meta?.updated_at_ms ||
        events[events.length - 1]?.ts_ms ||
        meta?.started_at_ms ||
        0;
      const bot =
        typeof attemptId === "number"
          ? resolveBotForAttempt(views, settings, attemptId)
          : resolveBotForAttempt(views, settings, 0, "claude");
      const attentionClass = classifyAttention(views, item);
      const summary =
        attentionClass === "result"
          ? t("inbox.resultReady")
          : humanizeAttentionReason(t, att.reason, attentionClass);
      const body = isRuleProposal(item)
        ? t("rules.proposalNotice")
        : isAutonomyProposal(item)
          ? t("human.autonomyProposal")
          : isMergeReconcile(item)
            ? t("human.mergeReconcile")
            : (() => {
                const raw = stripAttentionPrefix(att.summary);
                const exh = parsePreflightExhaustedQuestion(raw);
                if (!exh) return raw;
                const head =
                  exh.source === "review"
                    ? t("handoff.reviewExhaustedQuestion", { rounds: exh.rounds })
                    : exh.rounds === "0"
                      ? t("handoff.verifyFailedAsk")
                      : t("handoff.verifyExhaustedQuestion", { rounds: exh.rounds });
                return exh.detail ? `${head}\n${exh.detail}` : head;
              })();
      const wiTitle =
        att.work_item_id !== undefined
          ? views.diffs.work_items[String(att.work_item_id)]?.title ||
            t("thread.workItemFallback", { id: att.work_item_id })
          : stripMarkdown(body) || summary;
      const readiness =
        typeof attemptId === "number"
          ? getAttemptMergeReadiness(views, attemptId)
          : null;
      const interruption =
        typeof attemptId === "number" && typeof att.reason === "object"
          ? (getAttemptInterruption(views, attemptId) ?? undefined)
          : undefined;
      const key = interruption
        ? `att-${att.dedupe_key}-${interruption.interruption_id}`
        : `att-${att.dedupe_key}`;
      list.push({
        key,
        tsMs: lastTs,
        workItemId: att.work_item_id,
        attemptId,
        bot,
        title: wiTitle,
        summary,
        category: attentionClass === "result" ? "result" : "decision",
        attentionItem: item,
        attentionClass,
        interruption,
        // Specialized cards render their own content without duplicating summary markdown.
        body:
          interruption ||
          attentionClass === "question" ||
          isMergeReconcile(item)
            ? undefined
            : body,
        canVerifyMerge: readiness?.canVerifyMerge,
        canAdopt: readiness?.canAdopt,
        canAbort:
          !interruption &&
          typeof attemptId === "number" &&
          isAttemptAbortable(views, attemptId),
        isUnread: !readKeys.has(key),
      });
    }

    // 2. Recent attempts conversational feed
    const attempts = Object.values(views.diffs.attempts).sort(
      (a, b) => b.attempt_id - a.attempt_id,
    );
    for (const att of attempts) {
      if (attentionByAttempt.has(att.attempt_id)) continue;
      if (att.work_item_id !== undefined && hidden.has(att.work_item_id)) {
        continue;
      }
      // Manually cancelled tasks shouldn't spam Activity or show up as unread notifications.
      const wiStateLower =
        att.work_item_id !== undefined
          ? (views.diffs.work_items[String(att.work_item_id)]?.state ?? "").toLowerCase()
          : "";
      if (
        att.state.toLowerCase().includes("cancel") ||
        wiStateLower.includes("cancel")
      ) {
        continue;
      }
      if (att.work_item_id !== undefined) {
        coveredWorkItems.add(att.work_item_id);
      }
      const th =
        att.work_item_id !== undefined
          ? threadByWorkItem.get(att.work_item_id)
          : undefined;
      const meta = getAttemptMeta(views, att.attempt_id);
      const events = getAttemptEvents(views, att.attempt_id);
      const lastTs =
        meta?.updated_at_ms ||
        events[events.length - 1]?.ts_ms ||
        meta?.started_at_ms ||
        0;
      const bot = resolveBotForAttempt(views, settings, att.attempt_id);
      const reviewerBot = resolveReviewerBot(
        views,
        settings,
        att.attempt_id,
        bot,
      );
      const driverState = getAttemptDriverState(views, att.attempt_id);
      const isReviewing = isAttemptReviewing(views, att.attempt_id);
      const hasReviewEvent = events.some(
        (ev) =>
          ev.kind.toLowerCase().includes("review") ||
          ev.title.toLowerCase().startsWith("[review]"),
      );
      const humanized = humanizeAttemptSummary(t, {
        state: att.state,
        driverState,
        verifyOutcome: att.verify_outcome,
        isReviewing,
        hasReviewEvent,
        reviewerName: reviewerBot.name,
        needsAttention: th?.needsAttention,
      });
      const wiTitle =
        att.work_item_id !== undefined
          ? views.diffs.work_items[String(att.work_item_id)]?.title ||
            t("thread.workItemFallback", { id: att.work_item_id })
          : t("inbox.attemptBadge", { id: att.attempt_id });
      const key = `run-${att.attempt_id}-${att.state}-${att.verify_outcome}-${isReviewing ? "r" : "n"}`;
      const isRunning = driverState === "Running";
      const readiness = getAttemptMergeReadiness(views, att.attempt_id);
      list.push({
        key,
        tsMs: lastTs,
        workItemId: att.work_item_id,
        attemptId: att.attempt_id,
        bot,
        title: wiTitle,
        summary: humanized.text,
        category: humanized.category,
        canVerifyMerge: readiness.canVerifyMerge,
        canAdopt: readiness.canAdopt,
        canAbort:
          (isRunning || isReviewing) &&
          isAttemptAbortable(views, att.attempt_id),
        isUnread: !readKeys.has(key),
      });
    }

    // 3. Ensure every sidebar "attention" or "active" work item appears even with 0 attempts
    // (e.g. DAG-blocked/queued tasks or WaitingHuman work items lacking attempt diffs).
    for (const th of threads) {
      if (th.group !== "attention" && th.group !== "active") continue;
      if (coveredWorkItems.has(th.workItemId)) continue;
      const primaryAttemptId = th.attemptIds[0];
      const bot =
        primaryAttemptId !== undefined
          ? resolveBotForAttempt(views, settings, primaryAttemptId)
          : resolveBotForAttempt(views, settings, 0, th.drivers[0] ?? "claude");
      const meta =
        primaryAttemptId !== undefined
          ? getAttemptMeta(views, primaryAttemptId)
          : null;
      const key = `wi-${th.workItemId}-${th.state}`;
      list.push({
        key,
        tsMs: meta?.updated_at_ms || meta?.started_at_ms || 0,
        workItemId: th.workItemId,
        attemptId: primaryAttemptId,
        bot,
        title: th.title,
        summary: th.needsAttention
          ? t("human.needsDecision")
          : th.state.toLowerCase().includes("block")
            ? t("human.waitingUpstream")
            : t("human.queuedReady"),
        category: th.needsAttention ? "decision" : "working",
        isUnread: !readKeys.has(key),
      });
    }

    return list.sort((a, b) => {
      const pinnedA = isPinnedEntry(a);
      if (pinnedA !== isPinnedEntry(b)) return pinnedA ? -1 : 1;
      return b.tsMs - a.tsMs || (b.attemptId ?? 0) - (a.attemptId ?? 0);
    });
  }, [views, settings, readKeys, t]);

  const visibleEntries = useMemo(
    () => entries.filter((e) => !(canDismissEntry(e) && dismissedSet.has(e.key))),
    [entries, dismissedSet],
  );

  // Unread count strictly reflects visible entries (0 when the feed is empty).
  const unreadCount = useMemo(
    () => visibleEntries.filter((e) => e.isUnread).length,
    [visibleEntries],
  );

  const persistRead = (next: Set<string>) => {
    setReadKeys(next);
    writeActivityReadKeys(next);
  };

  const markRead = (key: string) => {
    if (readKeys.has(key)) return;
    const next = new Set(readKeys);
    next.add(key);
    persistRead(next);
  };

  const handleMarkAllRead = () => {
    const next = new Set(readKeys);
    for (const e of visibleEntries) {
      next.add(e.key);
    }
    for (const e of entries) {
      next.add(e.key);
    }
    persistRead(next);
  };

  const dismissEntries = (keys: string[]) => {
    if (keys.length === 0) return;
    setDismissedPrefs({
      keys: JSON.stringify(Array.from(new Set([...dismissedKeys, ...keys]))),
    });
    const nextRead = new Set(readKeys);
    let changed = false;
    for (const k of keys) {
      if (!nextRead.has(k)) {
        nextRead.add(k);
        changed = true;
      }
    }
    if (changed) {
      persistRead(nextRead);
    }
  };

  return {
    entries,
    visibleEntries,
    unreadCount,
    markRead,
    handleMarkAllRead,
    dismissEntries,
  };
}

interface InboxViewProps {
  activity: ReturnType<typeof useActivity>;
  pendingCount?: number;
  settings?: UserSettings | null;
  hasToken: boolean;
  busyKeys: ReadonlySet<string>;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onOpenWorkItem?: (workItemId: number) => void;
  onApprove: (item: InboxItem) => void;
  onOpenReject: (target: RejectTarget) => void;
  onOpenRules: () => void;
  onVerifyMerge: (attemptId: number) => void;
  onAbort: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  /** Opens the recipe dialog. Falls back to `onVerifyMerge`. */
  onOpenVerifyMerge?: (attemptId: number) => void;
  onResumeInterrupted: (fact: InterruptionFact) => void;
  onAbandonInterrupted: (fact: InterruptionFact) => void;
  token?: string | null;
  repoPath?: string | null;
  onDecided?: () => void;
}

export function InboxView({
  activity,
  pendingCount,
  settings = null,
  hasToken,
  busyKeys,
  onOpenAttempt,
  onOpenWorkItem,
  onApprove,
  onOpenReject,
  onOpenRules,
  onVerifyMerge,
  onAbort,
  onAdoptDecision,
  onOpenVerifyMerge,
  onResumeInterrupted,
  onAbandonInterrupted,
  token = null,
  repoPath = null,
  onDecided,
}: InboxViewProps) {
  const { t } = useI18n();
  const {
    visibleEntries,
    unreadCount,
    markRead,
    handleMarkAllRead,
    dismissEntries,
  } = activity;
  const [botFilter, setBotFilter] = useState<string>("all");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("needs");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedKey, setSelectedKey] = useState<string | null>(null);

  const availableBots = useMemo(() => getAvailableBots(settings), [settings]);

  const pendingDecisionCount = useMemo(
    () =>
      pendingCount ??
      visibleEntries.filter((e) => e.category === "decision").length,
    [pendingCount, visibleEntries],
  );

  const clearableKeys = useMemo(
    () =>
      visibleEntries
        .filter(
          (e) =>
            (e.category === "done" || e.category === "issue") &&
            canDismissEntry(e),
        )
        .map((e) => e.key),
    [visibleEntries],
  );

  const filteredEntries = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return visibleEntries.filter((entry) => {
      if (botFilter !== "all" && entry.bot.id !== botFilter) return false;
      if (unreadOnly && !entry.isUnread) return false;
      if (statusFilter === "needs" ? !needsUser(entry) : statusFilter !== "all" && entry.category !== statusFilter) {
        return false;
      }
      if (q) {
        const hay =
          `${entry.title} ${entry.summary} ${entry.bot.name} ${entry.bot.role} #${entry.workItemId ?? ""} #${entry.attemptId ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [visibleEntries, botFilter, unreadOnly, statusFilter, searchQuery]);

  const readonlyTip = !hasToken ? t("common.readonlyTooltip") : undefined;

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-bg-base">
      {/* Header matching Orca clean Activity feed */}
      <header className="flex shrink-0 flex-col gap-2.5 mx-auto w-full max-w-3xl px-5 pb-2 pt-5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h1 className="text-[15px] font-semibold tracking-tight text-fg">
              {t("inbox.activityTitle")}
            </h1>
            <span className="font-mono text-xs font-medium text-fg-subtle">
              {filteredEntries.length}
            </span>
            {pendingDecisionCount > 0 && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-auto p-0 hover:bg-transparent"
                onClick={() =>
                  setStatusFilter((prev) =>
                    prev === "decision" ? "needs" : "decision",
                  )
                }
                aria-pressed={statusFilter === "decision"}
              >
                <Badge
                  variant="warn"
                  className={cn(
                    "cursor-pointer tabular-nums",
                    statusFilter === "decision" && "ring-1 ring-status-warn",
                  )}
                >
                  {t("inbox.pendingBadge", { count: pendingDecisionCount })}
                </Badge>
              </Button>
            )}
          </div>
          <div className="flex items-center gap-1">
            {clearableKeys.length > 0 && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => dismissEntries(clearableKeys)}
                className="gap-1 text-[11px] text-fg-muted hover:text-fg"
              >
                <Trash className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">{t("inbox.clearCompleted")}</span>
              </Button>
            )}
            <Tip label={t("inbox.markAllRead")}>
              <Button
                variant="ghost"
                size="sm"
                className="gap-1.5 text-fg-muted hover:text-fg"
                disabled={unreadCount === 0}
                onClick={handleMarkAllRead}
                aria-label={t("inbox.markAllRead")}
              >
                <Checks className="h-3.5 w-3.5" />
                <span className="hidden sm:inline text-[11px]">
                  {t("inbox.markAllRead")}
                </span>
              </Button>
            </Tip>
          </div>
        </div>

        {/* Compact filter strip */}
        <div className="flex flex-wrap items-center gap-1.5">
          <div className="w-[152px]">
            <Select value={botFilter} onValueChange={setBotFilter}>
              <SelectTrigger
                className="h-7 px-2 text-[11px]"
                aria-label={t("inbox.allBots")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="all">{t("inbox.allBots")}</SelectItem>
                {availableBots.map((b) => (
                  <SelectItem key={b.id} value={b.id}>
                    <span className="inline-flex items-center gap-1.5">
                      <BotAvatar avatar={b.avatar} size={14} />
                      <span>{formatBotLabel(b)}</span>
                    </span>
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="w-[124px]">
            <Select
              value={statusFilter}
              onValueChange={(v) => setStatusFilter(v as StatusFilter)}
            >
              <SelectTrigger
                className="h-7 px-2 text-[11px]"
                aria-label={t("inbox.filterAll")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="needs">{t("inbox.filterNeeds")}</SelectItem>
                <SelectItem value="all">{t("inbox.filterAll")}</SelectItem>
                <SelectItem value="decision">
                  {t("inbox.filterDecision")}
                </SelectItem>
                <SelectItem value="working">
                  {t("inbox.filterWorking")}
                </SelectItem>
                <SelectItem value="issue">{t("inbox.filterIssues")}</SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="ml-auto flex items-center gap-1.5">
            <Button
              variant="ghost"
              type="button"
              aria-pressed={unreadOnly}
              onClick={() => setUnreadOnly((p) => !p)}
              className={cn(
                "h-auto justify-start whitespace-normal p-0 press-scale inline-flex h-7 items-center gap-1.5 rounded-md border px-2.5 text-[11px] font-medium whitespace-nowrap",
                unreadOnly
                  ? "border-accent/50 bg-accent-soft text-accent"
                  : "border-border bg-bg-elevated text-fg-muted hover:border-border-strong hover:text-fg",
              )}
            >
              {unreadOnly && (
                <span className="h-1.5 w-1.5 rounded-full bg-accent" />
              )}
              <span>{t("inbox.unreadOnly")}</span>
              {unreadCount > 0 && (
                <span className="font-mono text-[10px] opacity-80">
                  {unreadCount}
                </span>
              )}
            </Button>
            <Tip label={t("inbox.searchToggle")}>
              <Button
                variant={searchOpen ? "secondary" : "ghost"}
                size="icon-sm"
                onClick={() => {
                  setSearchOpen((prev) => {
                    if (prev) setSearchQuery("");
                    return !prev;
                  });
                }}
                aria-label={t("inbox.searchToggle")}
              >
                {searchOpen ? (
                  <X className="h-3.5 w-3.5" />
                ) : (
                  <MagnifyingGlass className="h-3.5 w-3.5" />
                )}
              </Button>
            </Tip>
          </div>
        </div>

        <AnimatePresence initial={false}>
          {searchOpen && (
            <motion.div
              key="activity-search"
              initial={{ height: 0, opacity: 0 }}
              animate={{ height: "auto", opacity: 1 }}
              exit={{ height: 0, opacity: 0 }}
              transition={COLLAPSE_TRANSITION}
              className="overflow-hidden"
            >
              <Input
                autoFocus
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder={t("inbox.searchPlaceholder")}
                className="h-8 bg-bg-base text-xs"
              />
            </motion.div>
          )}
        </AnimatePresence>
      </header>

      {/* Feed list */}
      <ScrollArea className="min-h-0 flex-1">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-1.5 px-2 py-4 sm:px-4">
          {filteredEntries.length === 0 ? (
            <div className="flex flex-col items-center gap-3 py-16 text-center text-xs text-fg-subtle">
              {visibleEntries.length === 0 || (statusFilter === "needs" && !searchQuery && botFilter === "all" && !unreadOnly)
                ? t("inbox.allClear")
                : t("inbox.emptyFiltered")}
              {statusFilter === "needs" && visibleEntries.length > 0 && (
                <Button variant="outline" size="sm" type="button" onClick={() => setStatusFilter("all")}>
                  {t("inbox.showAll", { count: visibleEntries.length })}
                </Button>
              )}
            </div>
          ) : (
            filteredEntries.map((entry) => {
              const expandable = hasInlineExpandable(entry);
              const selected =
                expandable && (selectedKey === entry.key || isPinnedEntry(entry));
              const relTime = formatRelativeTime(entry.tsMs, t);
              const refNum = entry.workItemId ?? entry.attemptId;

              const card = (
                <motion.div
                  key={entry.key}
                  layout="position"
                  initial={{ opacity: 0, y: 4 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={VIEW_TRANSITION}
                  className={cn(
                    "group relative flex flex-col gap-2 rounded-xl border px-4 py-4 transition-colors",
                    expandable && selectedKey === entry.key
                      ? "border-border-strong bg-bg-elevated/80"
                      : isPinnedEntry(entry)
                        ? "border-border bg-card hover:bg-secondary"
                        : "border-transparent hover:bg-bg-surface",
                  )}
                >
                  <Button
                    variant="ghost"
                    className="absolute inset-0 h-full w-full rounded-xl hover:bg-transparent"
                    aria-label={entry.title}
                    aria-expanded={expandable ? selected : undefined}
                    onClick={() => {
                      markRead(entry.key);
                      if (!expandable) {
                        if (
                          typeof entry.workItemId === "number" &&
                          typeof entry.attemptId === "number"
                        ) {
                          onOpenAttempt(entry.workItemId, entry.attemptId);
                        } else if (typeof entry.workItemId === "number") {
                          onOpenWorkItem?.(entry.workItemId);
                        }
                        return;
                      }
                      setSelectedKey((prev) =>
                        prev === entry.key ? null : entry.key,
                      );
                    }}
                  />
                  {/* Row 1: Avatar + Role-Name + Relative Time */}
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2">
                      <BotAvatar
                        avatar={entry.bot.avatar}
                        size={24}
                        label={formatBotLabel(entry.bot)}
                      />
                      <span className="truncate text-xs font-semibold text-fg">
                        {formatBotLabel(entry.bot)}
                      </span>
                      {entry.isUnread && (
                        <span
                          className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent"
                          aria-label={t("inbox.unreadOnly")}
                        />
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {!expandable && (
                        <ArrowRight className="h-3.5 w-3.5 text-fg-subtle opacity-0 transition-opacity group-hover:opacity-100" />
                      )}
                      {relTime && (
                        <span className="font-mono text-[11px] tabular-nums text-fg-subtle">
                          {relTime}
                        </span>
                      )}
                    </div>
                  </div>

                  {/* Row 2: Clean readable task title */}
                  <div className="line-clamp-2 pl-8 text-[13px] font-medium leading-snug text-fg">
                    {entry.title}
                  </div>

                  {/* Row 3: Subtle semantic icon + #id · warm conversational summary */}
                  <div className="flex items-start gap-1.5 pl-8 text-xs leading-relaxed text-fg-muted">
                    <CategoryIcon category={entry.category} />
                    <span className="min-w-0 flex-1 break-words">
                      {typeof refNum === "number" && (
                        <span className="font-mono text-[11px] text-fg-subtle">
                          #{refNum} ·{" "}
                        </span>
                      )}
                      {entry.summary}
                    </span>
                  </div>

                  {/* Inline actions on pending or selected cards */}
                  <AnimatePresence initial={false}>
                    {selected && (
                      <motion.div
                        key={`actions-${entry.key}`}
                        initial={{ height: 0, opacity: 0 }}
                        animate={{ height: "auto", opacity: 1 }}
                        exit={{ height: 0, opacity: 0 }}
                        transition={COLLAPSE_TRANSITION}
                        className="relative overflow-hidden"
                        onClick={(e) => e.stopPropagation()}
                      >
                        {entry.interruption && (
                          <div className="pl-8 pt-1">
                            <InterruptionCard
                              fact={entry.interruption}
                              autoResume={settings?.automation?.auto_merge ?? false}
                              hasToken={hasToken}
                              busyKeys={busyKeys}
                              onResume={onResumeInterrupted}
                              onAbandon={onAbandonInterrupted}
                            />
                          </div>
                        )}
                        {entry.attentionItem &&
                          entry.attentionClass === "question" &&
                          typeof entry.attemptId === "number" && (
                            <div className="pl-8 pt-1">
                              <QuestionCard
                                attemptId={entry.attemptId}
                                token={token}
                                repoPath={repoPath}
                                hasToken={hasToken}
                                onAnswered={onDecided}
                              />
                            </div>
                          )}
                        {entry.attentionItem &&
                          isMergeReconcile(entry.attentionItem) && (
                            <div className="pl-8 pt-1">
                              <MergeReconcileCard
                                item={entry.attentionItem}
                                token={token}
                                repoPath={repoPath}
                                hasToken={hasToken}
                                onDecided={onDecided}
                              />
                            </div>
                          )}
                        {(entry.body || entry.canAdopt) && (
                          <div className="flex flex-col gap-1.5 pl-8 pt-1 text-xs leading-relaxed text-fg-muted">
                            {entry.body && (
                              <div className="max-h-64 overflow-y-auto [overflow-wrap:anywhere] thin-scroll">
                                <SafeMarkdown text={entry.body} />
                              </div>
                            )}
                            {entry.canAdopt && (
                              <span>{t("merge.reasonNoCode")}</span>
                            )}
                          </div>
                        )}
                        <ConfirmationActions className="pl-8 pt-2">
                          {entry.attentionItem &&
                            isRuleProposal(entry.attentionItem) && (
                              <ConfirmationAction
                                variant="outline"
                                onClick={onOpenRules}
                              >
                                <ListChecks className="h-3.5 w-3.5" />
                                {t("rules.openPage")}
                              </ConfirmationAction>
                            )}
                          {entry.attentionItem &&
                            isAutonomyProposal(entry.attentionItem) && (
                              <AutonomyProposalActions
                                item={entry.attentionItem}
                                token={token}
                                repoPath={repoPath}
                                hasToken={hasToken}
                                onOpenRules={onOpenRules}
                                onDecided={onDecided}
                              />
                            )}
                          {entry.attentionItem &&
                            typeof entry.attentionItem.attention.request_id ===
                              "number" && (
                              <>
                                <ConfirmationAction
                                  variant="success"
                                  disabled={!hasToken || isAttemptBusy(busyKeys, entry.attentionItem!.attention.attempt_id)}
                                  onClick={() => onApprove(entry.attentionItem!)}
                                  tooltip={readonlyTip}
                                >
                                  <CheckCircle className="h-3.5 w-3.5" />
                                  {t("approval.review")}
                                </ConfirmationAction>
                                <ConfirmationAction
                                  variant="danger"
                                  disabled={!hasToken || isAttemptBusy(busyKeys, entry.attentionItem!.attention.attempt_id)}
                                  onClick={() =>
                                    onOpenReject({
                                      attemptId:
                                        entry.attentionItem!.attention
                                          .attempt_id,
                                      requestId:
                                        entry.attentionItem!.attention
                                          .request_id,
                                      dedupeKey:
                                        entry.attentionItem!.attention
                                          .dedupe_key,
                                      summary: entry.body ?? "",
                                    })
                                  }
                                  tooltip={readonlyTip}
                                >
                                  <XCircle className="h-3.5 w-3.5" />
                                  {t("inbox.sendBack")}
                                </ConfirmationAction>
                              </>
                            )}

                          {entry.canVerifyMerge &&
                            typeof entry.attemptId === "number" && (
                              <ConfirmationAction
                                variant={
                                  entry.attentionItem ? "outline" : "success"
                                }
                                disabled={!hasToken || isAttemptBusy(busyKeys, entry.attemptId)}
                                onClick={() =>
                                  (onOpenVerifyMerge ?? onVerifyMerge)(
                                    entry.attemptId!,
                                  )
                                }
                                tooltip={readonlyTip}
                              >
                                <GitMerge className="h-3.5 w-3.5" />
                                {t("inbox.verifyMergeAction")}
                              </ConfirmationAction>
                            )}

                          {entry.canAdopt &&
                            onAdoptDecision &&
                            typeof entry.attemptId === "number" && (
                              <ConfirmationAction
                                variant="outline"
                                disabled={!hasToken || isAttemptBusy(busyKeys, entry.attemptId)}
                                onClick={() =>
                                  void onAdoptDecision(entry.attemptId!)
                                }
                                tooltip={readonlyTip}
                              >
                                <CheckCircle className="h-3.5 w-3.5" />
                                {isBusyKey(busyKeys, `adopt-${entry.attemptId}`)
                                  ? t("verifyMerge.adopting")
                                  : t("verifyMerge.adopt")}
                              </ConfirmationAction>
                            )}

                          {entry.canAbort &&
                            typeof entry.attemptId === "number" && (
                              <ConfirmationAction
                                variant="danger"
                                disabled={!hasToken || isAttemptBusy(busyKeys, entry.attemptId)}
                                onClick={() => onAbort(entry.attemptId!)}
                                tooltip={readonlyTip}
                              >
                                <StopCircle className="h-3.5 w-3.5" />
                                {entry.category === "result"
                                  ? t("thread.discardResult")
                                  : entry.attentionItem &&
                                      typeof entry.attentionItem.attention
                                        .request_id !== "number"
                                    ? t("inbox.dismissAbort")
                                    : t("inbox.pauseAction")}
                              </ConfirmationAction>
                            )}

                          {typeof entry.workItemId === "number" &&
                            typeof entry.attemptId === "number" && (
                              <Button
                                variant="ghost"
                                size="sm"
                                onClick={() => {
                                  markRead(entry.key);
                                  onOpenAttempt(
                                    entry.workItemId!,
                                    entry.attemptId!,
                                  );
                                }}
                              >
                                {t("inbox.openConversation")}
                                <ArrowRight className="h-3.5 w-3.5" />
                              </Button>
                            )}
                        </ConfirmationActions>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </motion.div>
              );

              if (!canDismissEntry(entry)) return card;
              return (
                <ContextMenu key={entry.key}>
                  <ContextMenuTrigger asChild>{card}</ContextMenuTrigger>
                  <ContextMenuContent>
                    <ContextMenuItem
                      onSelect={() => dismissEntries([entry.key])}
                    >
                      <EyeSlash className="h-3.5 w-3.5" />
                      {t("inbox.hideEntry")}
                    </ContextMenuItem>
                  </ContextMenuContent>
                </ContextMenu>
              );
            })
          )}
        </div>
      </ScrollArea>
    </div>
  );
}

function CategoryIcon({ category }: { category: ActivityEntry["category"] }) {
  if (category === "done") {
    return (
      <CheckCircle
        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-ok"
        weight="fill"
      />
    );
  }
  if (category === "result") {
    return <CheckCircle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-subtle" />;
  }
  if (category === "decision") {
    return (
      <WarningCircle
        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-warn"
        weight="fill"
      />
    );
  }
  if (category === "issue") {
    return (
      <XCircle
        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-danger"
        weight="fill"
      />
    );
  }
  return <Clock className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />;
}

function parseDedupeId(key: string, prefix: string): number | null {
  if (!key.startsWith(prefix)) return null;
  const raw = key.slice(prefix.length).split(":", 1)[0];
  const parsed = Number.parseInt(raw, 10);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

type ProposalWithDigest = AutonomyProposal & { text_digest?: string };

/** Confirm/reject controls for a Bot-proposed soft autonomy preference. */
export function AutonomyProposalActions({
  item,
  token = null,
  repoPath = null,
  hasToken,
  onOpenRules,
  onDecided,
}: {
  item: InboxItem;
  token?: string | null;
  repoPath?: string | null;
  hasToken: boolean;
  onOpenRules?: () => void;
  onDecided?: () => void | Promise<void>;
}) {
  const { t } = useI18n();
  const proposalId = parseDedupeId(
    item.attention.dedupe_key,
    "autonomy-proposal:",
  );
  const [digest, setDigest] = useState<string | null>(null);
  const [busy, setBusy] = useState<"confirm" | "reject" | null>(null);

  useEffect(() => {
    if (!hasToken || proposalId === null) {
      setDigest(null);
      return;
    }
    const controller = new AbortController();
    void getPreferences(token, repoPath, controller.signal)
      .then((res) => {
        if (controller.signal.aborted) return;
        const match = (res.proposals as ProposalWithDigest[]).find(
          (p) => p.proposal_id === proposalId,
        );
        setDigest(
          match && typeof match.text_digest === "string" && match.text_digest
            ? match.text_digest
            : null,
        );
      })
      .catch(() => {
        if (!controller.signal.aborted) setDigest(null);
      });
    return () => controller.abort();
  }, [hasToken, token, repoPath, proposalId]);

  const act = async (action: "confirm" | "reject") => {
    if (proposalId === null || !hasToken) return;
    if (action === "confirm" && !digest) return;
    setBusy(action);
    try {
      await sendCommand(
        token,
        action === "confirm"
          ? {
              kind: "ConfirmAutonomyProposal",
              proposal_id: proposalId,
              text_digest: digest!,
            }
          : {
              kind: "RejectAutonomyProposal",
              proposal_id: proposalId,
            },
        repoPath,
      );
      await onDecided?.();
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
    }
  };

  const readonlyTip = hasToken ? undefined : t("common.readonlyTooltip");

  return (
    <>
      <ConfirmationAction
        variant="success"
        disabled={!hasToken || busy !== null || proposalId === null || !digest}
        onClick={() => void act("confirm")}
        tooltip={readonlyTip}
      >
        {busy === "confirm" ? (
          <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
        ) : (
          <Check className="h-3.5 w-3.5" />
        )}
        {t("prefs.confirm")}
      </ConfirmationAction>
      <ConfirmationAction
        variant="outline"
        disabled={!hasToken || busy !== null || proposalId === null}
        onClick={() => void act("reject")}
        tooltip={readonlyTip}
      >
        {busy === "reject" ? (
          <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
        ) : (
          <X className="h-3.5 w-3.5" />
        )}
        {t("prefs.reject")}
      </ConfirmationAction>
      {onOpenRules && (
        <ConfirmationAction variant="ghost" onClick={onOpenRules}>
          <ListChecks className="h-3.5 w-3.5" />
          {t("rules.openPage")}
        </ConfirmationAction>
      )}
    </>
  );
}

/** Manual reconciliation card for an unverified post-restart merge intent. */
export function MergeReconcileCard({
  item,
  token = null,
  repoPath = null,
  hasToken,
  onDecided,
}: {
  item: InboxItem;
  token?: string | null;
  repoPath?: string | null;
  hasToken: boolean;
  onDecided?: () => void | Promise<void>;
}) {
  const { t } = useI18n();
  const mergeOpId = parseDedupeId(item.attention.dedupe_key, "merge-reconcile:");
  const [busy, setBusy] = useState<"happened" | "not_happened" | null>(null);

  const resolve = async (markCommitted: boolean) => {
    if (mergeOpId === null || !hasToken) return;
    const key = markCommitted ? "happened" : "not_happened";
    setBusy(key);
    try {
      await sendCommand(
        token,
        {
          kind: "ResolveMergeIntent",
          merge_operation_id: mergeOpId,
          mark_committed: markCommitted,
          resolution: markCommitted ? "confirmed_landed" : "confirmed_not_landed",
        },
        repoPath,
      );
      await onDecided?.();
    } catch (err) {
      toast.error(t("rules.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
    }
  };

  const readonlyTip = hasToken ? undefined : t("common.readonlyTooltip");

  return (
    <Card
      data-testid="merge-reconcile-card"
      className="border-status-warn/40 bg-bg-surface"
    >
      <CardHeader className="flex-wrap px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <GitMerge className="h-4 w-4 shrink-0 text-status-warn" />
          <span className="text-xs font-semibold text-fg">
            {t("mergeReconcile.title")}
          </span>
        </div>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 p-4">
        <p className="text-xs leading-relaxed text-fg-muted">
          {t("mergeReconcile.description")}
        </p>
        <ConfirmationActions>
          <ConfirmationAction
            variant="success"
            disabled={!hasToken || busy !== null || mergeOpId === null}
            onClick={() => void resolve(true)}
            tooltip={readonlyTip}
          >
            {busy === "happened" ? (
              <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <CheckCircle className="h-3.5 w-3.5" />
            )}
            {t("mergeReconcile.happened")}
          </ConfirmationAction>
          <ConfirmationAction
            variant="danger"
            disabled={!hasToken || busy !== null || mergeOpId === null}
            onClick={() => void resolve(false)}
            tooltip={readonlyTip}
          >
            {busy === "not_happened" ? (
              <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <XCircle className="h-3.5 w-3.5" />
            )}
            {t("mergeReconcile.notHappened")}
          </ConfirmationAction>
        </ConfirmationActions>
      </CardContent>
    </Card>
  );
}
