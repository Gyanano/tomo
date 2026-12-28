import { useMemo, useRef, useState } from "react";
import { motion } from "motion/react";
import {
  CaretDown,
  ChatText,
  CheckCircle,
  Code,
  GitDiff,
  GitMerge,
  ShieldCheck,
  ShieldWarning,
  SpinnerGap,
  StopCircle,
  WarningCircle,
  XCircle,
} from "@phosphor-icons/react";
import type {
  AttemptEvent,
  InboxItem,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { translateDriver, translateState, useI18n } from "@/lib/i18n";
import {
  getAvailableBots,
  resolveBotForAttempt,
  resolveReviewerBot,
} from "@/lib/bots";
import {
  getAttemptDiff,
  getAttemptDriver,
  getAttemptDriverState,
  getAttemptEvents,
  getAttemptIdsForWorkItem,
  getAttemptMeta,
  getAttemptPendingAttention,
  getAttemptWorkspaceId,
  isAttemptReviewing,
  isTerminalState,
} from "@/lib/selectors";
import { LIVE_EVENT_TRANSITION, SPRING_SMOOTH } from "@/lib/motion";
import { cn, formatClock, formatElapsed, stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Tip } from "@/components/ui/tooltip";
import {
  Conversation,
  ConversationContent,
  ConversationEmptyState,
  ConversationScrollButton,
} from "@/components/ai/conversation";
import {
  Message,
  MessageActions,
  MessageAvatar,
  MessageBranch,
  MessageContent,
  MessageCopyAction,
  MessageDivider,
} from "@/components/ai/message";
import {
  PromptInput,
  PromptInputSubmit,
  PromptInputTextarea,
  PromptInputToolbar,
  PromptInputTools,
  type PromptSubmitStatus,
} from "@/components/ai/prompt-input";
import {
  Reasoning,
  ReasoningContent,
  ReasoningTrigger,
} from "@/components/ai/reasoning";
import {
  ChainOfThought,
  ChainOfThoughtContent,
  ChainOfThoughtHeader,
  ChainOfThoughtStep,
} from "@/components/ai/chain-of-thought";
import {
  Tool,
  ToolContent,
  ToolHeader,
  ToolInput,
  ToolOutput,
} from "@/components/ai/tool";
import {
  Terminal,
  TerminalContent,
  TerminalCopyButton,
  TerminalHeader,
} from "@/components/ai/terminal";
import {
  Confirmation,
  ConfirmationAction,
  ConfirmationActions,
  ConfirmationRequest,
  ConfirmationTitle,
} from "@/components/ai/confirmation";
import {
  Plan,
  PlanContent,
  PlanDescription,
  PlanHeader,
  PlanTitle,
  PlanTrigger,
} from "@/components/ai/plan";
import {
  Context,
  ContextContent,
  ContextTrigger,
} from "@/components/ai/context";
import { Shimmer } from "@/components/ai/shimmer";
import { Suggestion, Suggestions } from "@/components/ai/suggestion";
import type { RejectTarget } from "./RejectDialog";

interface ThreadViewProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  workItemId: number;
  selectedAttemptId: number | null;
  hasToken: boolean;
  inspectorOpen: boolean;
  embedded?: boolean;
  busyAction: string | null;
  onSelectAttempt: (attemptId: number) => void;
  onToggleInspector: () => void;
  onFollowUp: (attemptId: number, prompt: string) => Promise<void>;
  onReview: (
    attemptId: number,
    reviewerDriver: string,
    reviewerBotId?: string,
  ) => void;
  onVerifyMerge: (attemptId: number) => void;
  onAbort: (attemptId: number) => void;
  onEditorAction: (
    workspaceId: number,
    action: "read_only" | "take_over" | "return",
  ) => void;
  onApprove: (item: InboxItem) => void;
  onOpenReject: (target: RejectTarget) => void;
}

export function ThreadView({
  views,
  settings = null,
  workItemId,
  selectedAttemptId,
  hasToken,
  inspectorOpen,
  embedded = false,
  busyAction,
  onSelectAttempt,
  onToggleInspector,
  onFollowUp,
  onReview,
  onVerifyMerge,
  onAbort,
  onEditorAction,
  onApprove,
  onOpenReject,
}: ThreadViewProps) {
  const { t } = useI18n();
  const [followUp, setFollowUp] = useState("");
  const seenAttemptRef = useRef<number | null>(null);
  const initialSeqsRef = useRef<Set<string>>(new Set());

  const wiDiff = views?.diffs.work_items[String(workItemId)];
  const dagNode = views?.dag.nodes[String(workItemId)];
  const title =
    wiDiff?.title ||
    dagNode?.title ||
    t("thread.workItemFallback", { id: workItemId });
  const wiState = wiDiff?.state || dagNode?.state || t("common.unknown");

  const attemptIds = getAttemptIdsForWorkItem(views, workItemId);
  const activeAttemptId =
    selectedAttemptId && attemptIds.includes(selectedAttemptId)
      ? selectedAttemptId
      : wiDiff?.winner_attempt_id &&
          attemptIds.includes(wiDiff.winner_attempt_id)
        ? wiDiff.winner_attempt_id
        : (attemptIds[attemptIds.length - 1] ?? null);

  const activeBranchIdx =
    activeAttemptId !== null ? attemptIds.indexOf(activeAttemptId) : -1;

  const meta =
    activeAttemptId !== null ? getAttemptMeta(views, activeAttemptId) : null;
  const diff =
    activeAttemptId !== null ? getAttemptDiff(views, activeAttemptId) : null;
  const driver =
    activeAttemptId !== null
      ? getAttemptDriver(views, activeAttemptId)
      : "unknown";
  const driverState =
    activeAttemptId !== null
      ? getAttemptDriverState(views, activeAttemptId)
      : "Unknown";
  const isRunning = driverState === "Running";
  const isReviewing =
    activeAttemptId !== null
      ? isAttemptReviewing(views, activeAttemptId)
      : false;
  const isBusy = isRunning || isReviewing;
  const workspaceId =
    activeAttemptId !== null
      ? getAttemptWorkspaceId(views, activeAttemptId)
      : null;

  const events =
    activeAttemptId !== null ? getAttemptEvents(views, activeAttemptId) : [];
  const rawLogs =
    activeAttemptId !== null
      ? (views?.attempt_logs[String(activeAttemptId)] ?? [])
      : [];
  const isAttemptTerminal = diff ? isTerminalState(diff.state) : false;
  const pendingAttention =
    activeAttemptId !== null && !isAttemptTerminal
      ? getAttemptPendingAttention(views, activeAttemptId)
      : [];

  const activeBot =
    activeAttemptId !== null
      ? resolveBotForAttempt(views, settings, activeAttemptId)
      : null;
  const reviewerBot =
    activeAttemptId !== null && activeBot
      ? resolveReviewerBot(views, settings, activeAttemptId, activeBot)
      : null;
  const upstreamDepId = dagNode?.dependencies[0] ?? null;
  const upstreamBot = useMemo(() => {
    if (upstreamDepId === null) return null;
    const upNode = views?.dag.nodes[String(upstreamDepId)];
    const upAid = upNode?.attempts[upNode.attempts.length - 1]?.attempt_id;
    if (typeof upAid !== "number") return null;
    return resolveBotForAttempt(views, settings, upAid);
  }, [upstreamDepId, views, settings]);
  const comparePartnerBot = useMemo(() => {
    if (attemptIds.length < 2 || !activeBot) return null;
    const otherId = attemptIds.find((id) => id !== activeAttemptId);
    if (otherId === undefined) return null;
    return resolveBotForAttempt(views, settings, otherId);
  }, [attemptIds, activeAttemptId, activeBot, views, settings]);
  const enabledBots = useMemo(
    () => getAvailableBots(settings).filter((b) => b.enabled),
    [settings],
  );

  // Snapshot existing event keys on switch so historical loads render instantly
  // while newly arriving stream events fade/slide gently.
  if (seenAttemptRef.current !== activeAttemptId) {
    seenAttemptRef.current = activeAttemptId;
    initialSeqsRef.current = new Set(
      events.map((ev) => `${ev.seq}-${ev.ts_ms}`),
    );
  }
  const initialKeys = useMemo(() => initialSeqsRef.current, [activeAttemptId]);

  // Gather tool/cmd/think events for ChainOfThought overview
  const stepEvents = useMemo(
    () =>
      events.filter((ev) => {
        const k = ev.kind.toLowerCase();
        return (
          k.includes("tool") ||
          k.includes("cmd") ||
          k.includes("command") ||
          k.includes("exec") ||
          k.includes("think") ||
          k.includes("reason") ||
          k.includes("file")
        );
      }),
    [events],
  );

  const handleSendFollowUp = async () => {
    if (
      activeAttemptId === null ||
      !followUp.trim() ||
      !hasToken ||
      isBusy ||
      busyAction !== null
    ) {
      return;
    }
    const text = followUp.trim();
    try {
      await onFollowUp(activeAttemptId, text);
      setFollowUp((prev) => (prev.trim() === text ? "" : prev));
    } catch {
      // Preserve draft text on failure so the user can retry without retyping.
    }
  };

  const submitStatus: PromptSubmitStatus =
    busyAction === `followup-${activeAttemptId}`
      ? "submitted"
      : isBusy
        ? "streaming"
        : "ready";

  const disabledReason = !hasToken ? t("common.readonlyTooltip") : undefined;

  const followUpSuggestions = [
    t("ai.suggestFollow1"),
    t("ai.suggestFollow2"),
    t("ai.suggestFollow3"),
  ];

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-bg-base">
      {/* Header */}
      {!embedded && (
      <header className="flex flex-col gap-2 border-b border-border bg-bg-surface px-4 py-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span className="shrink-0 font-mono text-[11px] text-fg-subtle">
              #{workItemId}
            </span>
            <h1 className="truncate text-sm font-semibold text-fg">{title}</h1>
            <Badge variant={stateTone(wiState)}>
              {translateState(t, wiState)}
            </Badge>
            {isRunning && (
              <Badge variant="info">
                <SpinnerGap className="h-3 w-3 animate-spin" />
                <Shimmer active>{t("thread.running")}</Shimmer>
              </Badge>
            )}
            {isReviewing && (
              <Badge variant="accent">
                <SpinnerGap className="h-3 w-3 animate-spin" />
                <Shimmer active>{t("thread.reviewing")}</Shimmer>
              </Badge>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {activeAttemptId !== null && meta && (
              <Context>
                <ContextTrigger
                  turnsUsed={meta.turns_used}
                  changedFilesCount={diff?.changed_paths.length ?? 0}
                />
                <ContextContent
                  turnsUsed={meta.turns_used}
                  elapsedMs={meta.elapsed_ms}
                  changedFilesCount={diff?.changed_paths.length ?? 0}
                  sessionId={meta.session_id}
                  sandboxTier={meta.sandbox_tier}
                  verifyOutcome={diff?.verify_outcome ?? "None"}
                />
              </Context>
            )}

            {activeAttemptId !== null && (
              <>
                <DropdownMenu>
                  <Tip
                    label={
                      disabledReason ??
                      (workspaceId === null
                        ? t("thread.noWorkspaceTooltip")
                        : t("thread.editorTooltip"))
                    }
                  >
                    <span>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={!hasToken || workspaceId === null}
                        >
                          <Code className="h-3.5 w-3.5" />
                          {t("thread.editor")}
                          <CaretDown className="h-3 w-3 text-fg-muted" />
                        </Button>
                      </DropdownMenuTrigger>
                    </span>
                  </Tip>
                  <DropdownMenuContent align="end">
                    <DropdownMenuLabel>
                      {t("thread.workspaceLabel", {
                        id: workspaceId !== null ? `#${workspaceId}` : "",
                      })}
                    </DropdownMenuLabel>
                    <DropdownMenuItem
                      onSelect={() =>
                        workspaceId !== null &&
                        onEditorAction(workspaceId, "read_only")
                      }
                    >
                      {t("thread.openReadOnly")}
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      onSelect={() =>
                        workspaceId !== null &&
                        onEditorAction(workspaceId, "take_over")
                      }
                    >
                      {t("thread.takeOver")}
                    </DropdownMenuItem>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                      onSelect={() =>
                        workspaceId !== null &&
                        onEditorAction(workspaceId, "return")
                      }
                    >
                      {t("thread.returnToBot")}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>

                <DropdownMenu>
                  <Tip
                    label={
                      disabledReason ??
                      (isReviewing
                        ? t("thread.reviewAlreadyRunning")
                        : isRunning
                          ? t("thread.waitBeforeReview")
                          : t("thread.runCrossReview"))
                    }
                  >
                    <span>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={!hasToken || isBusy || busyAction !== null}
                        >
                          {isReviewing ? (
                            <SpinnerGap className="h-3.5 w-3.5 animate-spin text-accent" />
                          ) : (
                            <CheckCircle className="h-3.5 w-3.5" />
                          )}
                          {isReviewing
                            ? t("thread.reviewingEllipsis")
                            : t("thread.crossReview")}
                          <CaretDown className="h-3 w-3 text-fg-muted" />
                        </Button>
                      </DropdownMenuTrigger>
                    </span>
                  </Tip>
                  <DropdownMenuContent
                    align="end"
                    className="max-h-72 w-60 overflow-y-auto thin-scroll"
                  >
                    {enabledBots.map((b) => {
                      const isAuthor = activeBot?.id === b.id;
                      const isSameDriver =
                        !isAuthor && activeBot?.driver === b.driver;
                      return (
                        <DropdownMenuItem
                          key={b.id}
                          disabled={isAuthor}
                          onSelect={() => {
                            if (isAuthor) return;
                            onReview(activeAttemptId, b.driver, b.id);
                          }}
                          className="gap-2"
                        >
                          <BotAvatar avatar={b.avatar} size={16} />
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-xs">
                              {b.name} ({b.role})
                            </div>
                            {isAuthor && (
                              <div className="text-[10px] text-fg-subtle">
                                {t("thread.cannotSelfReview")}
                              </div>
                            )}
                            {isSameDriver && (
                              <div className="text-[10px] text-status-warn">
                                {t("thread.sameDriverReviewWarn")}
                              </div>
                            )}
                          </div>
                        </DropdownMenuItem>
                      );
                    })}
                  </DropdownMenuContent>
                </DropdownMenu>

                <Tip
                  label={
                    disabledReason ??
                    (isAttemptTerminal
                      ? t("thread.alreadyTerminalTooltip")
                      : isReviewing
                        ? t("thread.waitReviewBeforeMerge")
                        : isRunning
                          ? t("thread.waitDriverBeforeMerge")
                          : t("thread.verifyMergeTooltip"))
                  }
                >
                  <span>
                    <Button
                      variant="success"
                      size="sm"
                      disabled={
                        !hasToken ||
                        isAttemptTerminal ||
                        isBusy ||
                        busyAction !== null
                      }
                      onClick={() => onVerifyMerge(activeAttemptId)}
                    >
                      <GitMerge className="h-3.5 w-3.5" />
                      {busyAction === `verify-${activeAttemptId}`
                        ? t("thread.verifying")
                        : t("thread.verifyAndMerge")}
                    </Button>
                  </span>
                </Tip>

                <Tip
                  label={
                    disabledReason ??
                    (isAttemptTerminal
                      ? t("thread.alreadyTerminalTooltip")
                      : t("thread.abortTooltip"))
                  }
                >
                  <span>
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={
                        !hasToken || isAttemptTerminal || busyAction !== null
                      }
                      onClick={() => onAbort(activeAttemptId)}
                    >
                      <StopCircle className="h-3.5 w-3.5" />
                      {t("thread.abort")}
                    </Button>
                  </span>
                </Tip>
              </>
            )}

            <Tip
              label={
                inspectorOpen
                  ? t("thread.hideDiffDrawer")
                  : t("thread.showDiffDrawer")
              }
            >
              <Button
                variant={inspectorOpen ? "secondary" : "outline"}
                size="icon-sm"
                onClick={onToggleInspector}
                aria-label={
                  inspectorOpen
                    ? t("thread.hideDiffDrawer")
                    : t("thread.showDiffDrawer")
                }
              >
                <GitDiff className="h-4 w-4" />
              </Button>
            </Tip>
          </div>
        </div>

        {/* Bot ownership & collaboration strip */}
        {activeBot && (
          <div className="flex flex-wrap items-center gap-2 text-[11px] text-fg-muted">
            {upstreamBot && (
              <span className="inline-flex items-center gap-1 rounded-full border border-border bg-bg-elevated px-2 py-0.5">
                <span className="text-fg-subtle">
                  {t("bot.upstreamLabel")}:
                </span>
                <BotAvatar avatar={upstreamBot.avatar} size={14} />
                <span className="text-fg">{upstreamBot.name}</span>
                <span className="text-fg-subtle">→</span>
              </span>
            )}
            <span className="inline-flex items-center gap-1.5 rounded-full border border-border-strong bg-bg-elevated px-2 py-0.5 text-fg">
              <BotAvatar avatar={activeBot.avatar} size={15} />
              <span className="font-medium">{activeBot.name}</span>
              <span className="text-[10px] text-fg-subtle">
                {activeBot.role}
              </span>
            </span>
            {comparePartnerBot && (
              <span className="inline-flex items-center gap-1.5 text-[11px] text-fg-muted">
                <span className="text-fg-subtle">{t("bot.versusLabel")}</span>
                <span className="inline-flex items-center gap-1 rounded-full border border-border bg-bg-elevated px-2 py-0.5">
                  <BotAvatar avatar={comparePartnerBot.avatar} size={14} />
                  <span className="text-fg">{comparePartnerBot.name}</span>
                </span>
              </span>
            )}
            {isReviewing && reviewerBot && (
              <span className="inline-flex items-center gap-1.5 rounded-full border border-accent/35 bg-accent-soft px-2 py-0.5 text-accent">
                <span>⇄</span>
                <BotAvatar avatar={reviewerBot.avatar} size={14} />
                <span className="font-medium">{reviewerBot.name}</span>
                <span className="text-[10px]">({t("bot.reviewingBy")})</span>
              </span>
            )}
          </div>
        )}

        {/* Attempt switcher tabs + Best-of-N MessageBranch */}
        {attemptIds.length > 0 && (
          <div className="flex items-center justify-between gap-2 overflow-x-auto thin-scroll">
            <div className="flex items-center gap-1.5">
              {attemptIds.map((aid) => {
                const aBot = resolveBotForAttempt(views, settings, aid);
                const aRun = getAttemptDriverState(views, aid) === "Running";
                const aReview = isAttemptReviewing(views, aid);
                const aSelected = aid === activeAttemptId;
                const isWinner = wiDiff?.winner_attempt_id === aid;
                return (
                  <Button
                    variant="ghost"
                    key={aid}
                    type="button"
                    onClick={() => onSelectAttempt(aid)}
                    className={cn(
                      "h-auto justify-start whitespace-normal p-0 press-scale relative inline-flex items-center gap-1.5 whitespace-nowrap rounded-md border px-2.5 py-1 text-[11px] font-medium",
                      aSelected
                        ? "border-transparent text-fg"
                        : "border-border bg-bg-elevated text-fg-muted hover:border-border-strong hover:text-fg",
                    )}
                  >
                    {aSelected && (
                      <motion.span
                        layoutId="attempt-tab-active"
                        transition={SPRING_SMOOTH}
                        className="absolute inset-0 rounded-md border border-accent/50 bg-accent-soft"
                      />
                    )}
                    <span className="relative z-10 inline-flex items-center gap-1.5">
                      {aRun || aReview ? (
                        <SpinnerGap className="h-3 w-3 animate-spin text-accent" />
                      ) : (
                        <BotAvatar avatar={aBot.avatar} size={14} />
                      )}
                      <span>{aBot.name}</span>
                      <span className="font-mono text-[10px] text-fg-subtle">
                        #{aid}
                      </span>
                      {aReview && (
                        <Badge variant="accent">
                          {t("thread.reviewingTag")}
                        </Badge>
                      )}
                      {isWinner && (
                        <Badge variant="ok">{t("thread.winnerTag")}</Badge>
                      )}
                    </span>
                  </Button>
                );
              })}

              {attemptIds.length > 1 && activeBranchIdx >= 0 && (
                <MessageBranch
                  currentIndex={activeBranchIdx}
                  total={attemptIds.length}
                  onChange={(idx) => onSelectAttempt(attemptIds[idx])}
                />
              )}
            </div>

            {meta && (
              <div className="hidden shrink-0 items-center gap-3 font-mono text-[11px] text-fg-subtle md:flex">
                <span>{t("thread.turns", { count: meta.turns_used })}</span>
                <span>{formatElapsed(meta.elapsed_ms)}</span>
                <span>{meta.sandbox_tier}</span>
              </div>
            )}
          </div>
        )}
      </header>
      )}

      {/* Conversation stream with smart stick-to-bottom + floating jump button */}
      <Conversation
        itemCount={events.length + rawLogs.length}
        autoStick={isRunning}
      >
        <ConversationContent>
          {activeAttemptId === null ? (
            <ConversationEmptyState
              icon={<ChatText className="h-6 w-6" />}
              title={t("thread.noAttempts")}
            />
          ) : (
            <>
              {/* Prompt message */}
              {meta?.prompt && (
                <Message from="user">
                  <div className="flex max-w-[85%] flex-col items-end">
                    <MessageContent
                      from="user"
                      className="max-w-full whitespace-pre-wrap"
                    >
                      {meta.prompt}
                    </MessageContent>
                    <MessageActions>
                      <span className="text-[11px] text-muted-foreground">
                        {t("thread.prompt")} · {translateDriver(t, driver)} /{" "}
                        {meta.sandbox_tier}
                      </span>
                      <MessageCopyAction text={meta.prompt} />
                    </MessageActions>
                  </div>
                </Message>
              )}

              {/* Verify outcome banner */}
              {diff &&
                diff.verify_outcome &&
                diff.verify_outcome.toLowerCase() !== "none" &&
                diff.verify_outcome.toLowerCase() !== "notrun" && (
                  <MessageDivider>
                    <ShieldCheck className="h-4 w-4 shrink-0" />
                    {t("thread.verificationLabel", {
                      outcome: translateState(t, diff.verify_outcome),
                    })}
                    {t("thread.changedCount", {
                      count: diff.changed_paths.length,
                    })}
                  </MessageDivider>
                )}

              {/* ChainOfThought summary when multiple steps ran */}
              {stepEvents.length >= 2 && (
                <ChainOfThought defaultOpen={false}>
                  <ChainOfThoughtHeader>
                    <Shimmer active={isRunning}>
                      {t("ai.cotHeader", { count: stepEvents.length })}
                    </Shimmer>
                  </ChainOfThoughtHeader>
                  <ChainOfThoughtContent>
                    {stepEvents.map((ev, idx) => {
                      const isLastActive =
                        isRunning && idx === stepEvents.length - 1;
                      return (
                        <ChainOfThoughtStep
                          key={`${ev.seq}-${idx}`}
                          status={isLastActive ? "active" : "complete"}
                          label={ev.title || ev.kind}
                          description={formatClock(ev.ts_ms)}
                        />
                      );
                    })}
                  </ChainOfThoughtContent>
                </ChainOfThought>
              )}

              {/* Structured AI Elements event stream */}
              {events.length > 0 ? (
                events.map((ev, idx) => {
                  const key = `${ev.seq}-${ev.ts_ms}`;
                  const isLiveArrival = !initialKeys.has(key);
                  const isLastEvent = idx === events.length - 1;
                  return (
                    <EventCard
                      key={key}
                      event={ev}
                      botAvatar={activeBot?.avatar}
                      botName={activeBot?.name}
                      reviewerAvatar={reviewerBot?.avatar}
                      reviewerName={reviewerBot?.name}
                      isStreaming={isRunning && isLastEvent}
                      animateIn={isLiveArrival}
                    />
                  );
                })
              ) : rawLogs.length > 0 ? (
                rawLogs.map((line, i) => <LogLineCard key={i} line={line} />)
              ) : (
                <ConversationEmptyState
                  icon={
                    isRunning ? (
                      <SpinnerGap className="h-5 w-5 animate-spin text-accent" />
                    ) : (
                      <ChatText className="h-5 w-5" />
                    )
                  }
                  title={
                    isRunning
                      ? t("thread.waitingForOutput")
                      : t("thread.noEvents")
                  }
                />
              )}

              {/* Inline pending Confirmation cards */}
              {pendingAttention.map((item) => (
                <AttentionCard
                  key={item.attention.dedupe_key}
                  item={item}
                  hasToken={hasToken}
                  busy={busyAction !== null}
                  onApprove={() => onApprove(item)}
                  onReject={() =>
                    onOpenReject({
                      attemptId: item.attention.attempt_id,
                      requestId: item.attention.request_id,
                      dedupeKey: item.attention.dedupe_key,
                      summary: item.attention.summary,
                    })
                  }
                  onVerifyMerge={() =>
                    item.attention.attempt_id !== undefined &&
                    onVerifyMerge(item.attention.attempt_id)
                  }
                />
              ))}
            </>
          )}
        </ConversationContent>
        <ConversationScrollButton />
      </Conversation>

      {/* Follow-up PromptInput + contextual Suggestions */}
      {activeAttemptId !== null && (
        <div className="px-4 pb-5 pt-2">
          <div className="mx-auto flex w-full max-w-3xl flex-col gap-2">
            {hasToken && !isBusy && !followUp.trim() && (
              <Suggestions>
                {followUpSuggestions.map((s) => (
                  <Suggestion
                    key={s}
                    suggestion={s}
                    onClick={(val) => setFollowUp(val)}
                  />
                ))}
              </Suggestions>
            )}

            <PromptInput
              onSubmit={() => void handleSendFollowUp()}
              className={cn(isRunning && "border-accent/35")}
            >
              <PromptInputTextarea
                value={followUp}
                onChange={(e) => setFollowUp(e.target.value)}
                onSubmitShortcut={() => void handleSendFollowUp()}
                disabled={!hasToken || isBusy || busyAction !== null}
                placeholder={
                  !hasToken
                    ? t("common.readonlyTooltip")
                    : isReviewing
                      ? t("thread.followUpReviewing")
                      : isRunning
                        ? t("thread.followUpRunning")
                        : t("thread.followUpPlaceholder", {
                            id: activeAttemptId,
                          })
                }
              />
              <PromptInputToolbar>
                <PromptInputTools className="px-1 text-[10px] text-fg-subtle">
                  <span>
                    {isReviewing
                      ? t("thread.followUpHintReviewing")
                      : isRunning
                        ? t("thread.followUpHintRunning")
                        : t("thread.followUpHintIdle")}
                  </span>
                  {diff && (
                    <span className="font-mono">
                      {t("thread.filesMeta", {
                        state: translateState(t, diff.state),
                        count: diff.changed_paths.length,
                      })}
                    </span>
                  )}
                </PromptInputTools>
                <Tip
                  label={
                    !hasToken
                      ? t("common.readonlyTooltip")
                      : isRunning
                        ? t("thread.abortTooltip")
                        : t("thread.followUpSendTooltip")
                  }
                >
                  <span>
                    <PromptInputSubmit
                      status={submitStatus}
                      locked={!hasToken}
                      disabled={
                        !hasToken ||
                        (!isRunning &&
                          (!followUp.trim() || busyAction !== null))
                      }
                      onStop={
                        isRunning && hasToken
                          ? () => onAbort(activeAttemptId)
                          : undefined
                      }
                      ariaLabel={
                        isRunning ? t("thread.abort") : t("thread.followUpAria")
                      }
                    />
                  </span>
                </Tip>
              </PromptInputToolbar>
            </PromptInput>
          </div>
        </div>
      )}
    </div>
  );
}

function EventCard({
  event,
  botAvatar,
  botName,
  reviewerAvatar,
  reviewerName,
  isStreaming = false,
  animateIn = false,
}: {
  event: AttemptEvent;
  botAvatar?: string | null;
  botName?: string;
  reviewerAvatar?: string | null;
  reviewerName?: string;
  isStreaming?: boolean;
  animateIn?: boolean;
}) {
  const { t } = useI18n();
  const k = event.kind.toLowerCase();
  const titleLower = event.title.toLowerCase();

  const isReview = k.includes("review") || titleLower.startsWith("[review]");
  const isVerify = k.includes("verify") || titleLower.startsWith("[verify]");
  const isPlan = k.includes("plan") || titleLower.startsWith("[plan]");
  const isReasoning = k.includes("think") || k.includes("reason");
  const isTerminal =
    k.includes("cmd") || k.includes("command") || k.includes("exec");
  const isTool = k.includes("tool") || k.includes("file");
  const isUser = k.includes("user") || k.includes("prompt");

  const wrapMotion = (node: React.ReactNode) =>
    animateIn ? (
      <motion.div
        initial={{ opacity: 0, y: 6 }}
        animate={{ opacity: 1, y: 0 }}
        transition={LIVE_EVENT_TRANSITION}
      >
        {node}
      </motion.div>
    ) : (
      node
    );

  if (/checkpoint|milestone|context|state_change/.test(k)) {
    return wrapMotion(
      <MessageDivider>
        {event.title || event.kind} {event.detail} · {formatClock(event.ts_ms)}
      </MessageDivider>,
    );
  }

  if (isPlan) {
    return wrapMotion(
      <Plan defaultOpen>
        <PlanHeader>
          <div className="min-w-0 flex-1">
            <PlanTitle>{event.title || event.kind}</PlanTitle>
            <PlanDescription>{formatClock(event.ts_ms)}</PlanDescription>
          </div>
          <PlanTrigger />
        </PlanHeader>
        <PlanContent>{event.detail}</PlanContent>
      </Plan>,
    );
  }

  if (isReview) {
    return wrapMotion(
      <Message from="assistant">
        <MessageAvatar
          variant={reviewerAvatar}
          label={reviewerName}
          size={24}
        />
        <MessageContent>
          <div className="mb-1 flex items-center justify-between gap-2">
            <span className="flex items-center gap-1.5 text-[11px] font-semibold text-accent">
              <CheckCircle className="h-3.5 w-3.5" />
              {reviewerName} · {event.title || t("thread.defaultReviewTitle")}
            </span>
            <span className="font-mono text-[10px] text-fg-subtle">
              {formatClock(event.ts_ms)}
            </span>
          </div>
          <MessageContent
            from="assistant"
            text={event.detail}
            className="border-0 bg-transparent p-0"
          />
          <MessageActions>
            <MessageCopyAction text={event.detail} />
          </MessageActions>
        </MessageContent>
      </Message>,
    );
  }

  if (isVerify) {
    const fail =
      event.detail.toLowerCase().includes("fail") ||
      event.title.toLowerCase().includes("fail");
    return wrapMotion(
      <Terminal output={event.detail} status={fail ? "error" : "ok"}>
        <TerminalHeader
          title={event.title || t("thread.defaultVerifyTitle")}
          exitCode={fail ? 1 : 0}
          meta={formatClock(event.ts_ms)}
        >
          <TerminalCopyButton />
        </TerminalHeader>
        <TerminalContent />
      </Terminal>,
    );
  }

  if (isReasoning) {
    return wrapMotion(
      <Reasoning isStreaming={isStreaming} startedAtMs={event.ts_ms}>
        <ReasoningTrigger title={event.title || t("ai.reasoningDone")} />
        <ReasoningContent>{event.detail}</ReasoningContent>
      </Reasoning>,
    );
  }

  if (isTerminal) {
    const fail = event.detail.toLowerCase().includes("error:");
    return wrapMotion(
      <Terminal output={event.detail} status={fail ? "error" : "neutral"}>
        <TerminalHeader
          title={event.title || event.kind}
          meta={formatClock(event.ts_ms)}
        >
          <TerminalCopyButton />
        </TerminalHeader>
        {event.detail && <TerminalContent />}
      </Terminal>,
    );
  }

  if (isTool) {
    return wrapMotion(
      <Tool>
        <ToolHeader
          title={event.title || event.kind}
          state={isStreaming ? "running" : "complete"}
          meta={formatClock(event.ts_ms)}
        />
        <ToolContent>
          {event.title && (
            <ToolInput label={t("ai.toolInput")} value={event.title} />
          )}
          {event.detail && (
            <ToolOutput label={t("ai.toolOutput")} value={event.detail} />
          )}
        </ToolContent>
      </Tool>,
    );
  }

  if (isUser) {
    return wrapMotion(
      <Message from="user">
        <div className="flex max-w-[85%] flex-col items-end">
          <MessageContent
            from="user"
            text={event.detail || event.title}
            className="max-w-full"
          />
          <MessageActions>
            <span className="text-[11px] text-muted-foreground">
              {event.title} · {formatClock(event.ts_ms)}
            </span>
            <MessageCopyAction text={event.detail || event.title} />
          </MessageActions>
        </div>
      </Message>,
    );
  }

  return wrapMotion(
    <Message from="assistant">
      <MessageAvatar variant={botAvatar} label={botName} size={24} />
      <MessageContent>
        <div className="mb-1 flex items-center gap-2 text-xs text-muted-foreground">
          <span className="font-semibold text-foreground">
            {botName || event.title || event.kind}
          </span>
          <span className="font-mono normal-case">
            {formatClock(event.ts_ms)}
          </span>
        </div>
        <MessageContent
          from="assistant"
          text={event.detail}
          className="border-0 bg-transparent p-0"
        />
        <MessageActions>
          <MessageCopyAction text={event.detail} />
        </MessageActions>
      </MessageContent>
    </Message>,
  );
}

function LogLineCard({ line }: { line: string }) {
  const isReview = line.includes("[review]");
  const isVerify = line.includes("[verify]");

  if (isReview) {
    return (
      <div className="whitespace-pre-wrap break-words rounded-lg border border-accent/35 bg-accent-soft px-3.5 py-2.5 text-xs text-fg">
        {line}
      </div>
    );
  }
  if (isVerify) {
    return (
      <Terminal output={line} status="ok">
        <TerminalHeader title="[verify]">
          <TerminalCopyButton />
        </TerminalHeader>
        <TerminalContent />
      </Terminal>
    );
  }
  return (
    <div className="whitespace-pre-wrap break-words rounded-md border border-border bg-bg-surface px-3 py-2 font-mono text-[11px] leading-relaxed text-fg-muted">
      {line}
    </div>
  );
}

function AttentionCard({
  item,
  hasToken,
  busy,
  onApprove,
  onReject,
  onVerifyMerge,
}: {
  item: InboxItem;
  hasToken: boolean;
  busy: boolean;
  onApprove: () => void;
  onReject: () => void;
  onVerifyMerge: () => void;
}) {
  const { t } = useI18n();
  const att = item.attention;
  const hasApprovalDigest = Boolean(att.manifest_digest_hex || att.request_id);
  const readonlyTip = !hasToken ? t("common.readonlyTooltip") : undefined;

  return (
    <Confirmation>
      <ConfirmationTitle
        icon={<WarningCircle className="h-4 w-4 shrink-0 text-status-warn" />}
        badge={
          att.blocking ? (
            <Badge variant="warn">{t("thread.blocking")}</Badge>
          ) : undefined
        }
      >
        {t("thread.attentionTitle", { reason: att.reason })}
      </ConfirmationTitle>

      <ConfirmationRequest>{att.summary}</ConfirmationRequest>

      {att.protected_paths.length > 0 && (
        <div className="flex flex-col gap-1 rounded-md border border-status-warn/25 bg-bg-base/70 p-2.5">
          <div className="flex items-center gap-1.5 text-[10px] font-semibold uppercase tracking-wider text-status-warn">
            <ShieldWarning className="h-3.5 w-3.5" />
            {t("thread.protectedPaths")}
          </div>
          {att.protected_paths.map((p) => (
            <div key={p} className="break-all font-mono text-[11px] text-fg">
              {p}
            </div>
          ))}
        </div>
      )}

      <ConfirmationActions>
        {hasApprovalDigest && (
          <ConfirmationAction
            variant="success"
            disabled={!hasToken || busy}
            onClick={onApprove}
            tooltip={readonlyTip}
          >
            <CheckCircle className="h-3.5 w-3.5" />
            {t("thread.approve")}
          </ConfirmationAction>
        )}
        <ConfirmationAction
          variant="danger"
          disabled={!hasToken || busy}
          onClick={onReject}
          tooltip={readonlyTip}
        >
          <XCircle className="h-3.5 w-3.5" />
          {t("thread.reject")}
        </ConfirmationAction>
        {typeof att.attempt_id === "number" && (
          <ConfirmationAction
            variant="outline"
            disabled={!hasToken || busy}
            onClick={onVerifyMerge}
            tooltip={readonlyTip}
          >
            <GitMerge className="h-3.5 w-3.5" />
            {t("thread.verifyAndMerge")}
          </ConfirmationAction>
        )}
      </ConfirmationActions>
    </Confirmation>
  );
}
