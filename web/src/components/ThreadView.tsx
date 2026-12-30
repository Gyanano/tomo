import { useMemo, useRef, useState, type ReactNode } from "react";
import { motion } from "motion/react";
import {
  CaretDown,
  ChatText,
  CheckCircle,
  Code,
  DotsThree,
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
  BotProfile,
  ChatAttachmentRef,
  InboxItem,
  InterruptionFact,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { isAttemptBusy, isBusyKey } from "@/lib/busy";
import { translateDriver, translateState, useI18n, type TranslationKey } from "@/lib/i18n";
import {
  getAvailableBots,
  isBotProviderAvailable,
  isDirectApiDriver,
  resolveBotForAttempt,
  resolveReviewerBot,
} from "@/lib/bots";
import { humanizeAttentionReason, humanizeTimelineState } from "@/lib/humanize";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import {
  isInternalReviewOrMergeLine,
  isLifecycleNoise,
  isStreamNoise,
  isTechnicalLine,
  stripAttentionPrefix,
  cleanUserAnswerLog,
  stripReviewFinishedPrefix,
  stripReviewVerdictLine,
  stripTurnOutcomeFence,
} from "@/lib/noise";
import { HandoffCard } from "@/components/HandoffCard";
import {
  type AttentionClass,
  classifyAttention,
  isAutonomyProposal,
  isMergeReconcile,
  getAttemptDiff,
  getAttemptDriver,
  getAttemptDriverState,
  getAttemptEvents,
  getAllAttemptIds,
  getAttemptIdsForWorkItem,
  getTeammateIds,
  getAttemptInterruption,
  getAttemptMeta,
  getAttemptPendingAttention,
  getAttemptWorkspaceId,
  getBlockedDependentId,
  isAttemptAbortable,
  isAttemptReviewing,
  isNoCodeAttempt,
  isTerminalState,
} from "@/lib/selectors";
import { LIVE_EVENT_TRANSITION, SPRING_SMOOTH } from "@/lib/motion";
import { cn, formatClock, formatElapsed, stateTone } from "@/lib/utils";
import { TeamStrip } from "@/components/TeamStrip";
import { BotAvatar } from "./BotAvatar";
import { RichUserMessage, stripAttachmentMarkers } from "./RichUserMessage";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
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
  SafeMarkdown,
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
import { InterruptionCard } from "./InterruptionCard";
import { QuestionCard } from "./QuestionCard";
import { AutonomyProposalActions, MergeReconcileCard } from "./InboxView";
import type { RejectTarget } from "./RejectDialog";

interface ThreadViewProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  workItemId: number;
  selectedAttemptId: number | null;
  hasToken: boolean;
  inspectorOpen: boolean;
  embedded?: boolean;
  busyKeys: ReadonlySet<string>;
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
  /** Used to load attachment images. */
  token?: string | null;
  repoPath?: string | null;
  /** Bots whose `@name` is shown as a mention. Defaults to the bots in `settings`. */
  bots?: BotProfile[];
  promptAttachments?: ChatAttachmentRef[];
  /** Attachments of each follow-up, keyed by the `seq` of its `user` event. */
  followUpAttachments?: Record<number, ChatAttachmentRef[]>;
  /** Default to the lists in `views`. */
  installedClis?: string[];
  readyApiProviders?: string[];
  /** Stops the current turn or review. Falls back to `onAbort`. */
  onStopFollowUp?: () => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  /** Opens the recipe dialog. Falls back to `onVerifyMerge`. */
  onOpenVerifyMerge?: (attemptId: number) => void;
  onResumeInterrupted: (fact: InterruptionFact) => void;
  onAbandonInterrupted: (fact: InterruptionFact) => void;
  onDecided?: () => void;
}

/** Attempt states that must win over a work item that still says `Running`. */
const SETTLED_ATTEMPT_STATES = new Set([
  "waitinghuman",
  "integrated",
  "returned",
  "failed",
  "cancelled",
  "canceled",
  "abandoned",
]);

function normalizeState(raw: string): string {
  return raw.trim().toLowerCase().replace(/[\s_-]+/g, "");
}

const VERIFY_ISSUE_TITLES = {
  failed: "thread.verifyFailedTitle",
  flaky: "thread.verifyFlakyTitle",
  infraerror: "thread.verifyInfraTitle",
  invalidated: "thread.verifyInvalidatedTitle",
} as const;

export function ThreadView({
  views,
  settings = null,
  workItemId,
  selectedAttemptId,
  hasToken,
  inspectorOpen,
  embedded = false,
  busyKeys,
  onSelectAttempt,
  onToggleInspector,
  onFollowUp,
  onReview,
  onVerifyMerge,
  onAbort,
  onEditorAction,
  onApprove,
  onOpenReject,
  token = null,
  repoPath = null,
  bots,
  promptAttachments,
  followUpAttachments,
  installedClis,
  readyApiProviders,
  onStopFollowUp,
  onAdoptDecision,
  onOpenVerifyMerge,
  onResumeInterrupted,
  onAbandonInterrupted,
  onDecided,
}: ThreadViewProps) {
  const { t } = useI18n();
  // Keyed by attempt, so a failed send restores its draft to the attempt it came from.
  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [pendingFollowUps, setPendingFollowUps] = useState<
    Record<number, { text: string; lastSeq: number }>
  >({});
  const followUpRef = useRef<HTMLTextAreaElement | null>(null);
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
    selectedAttemptId &&
    getAllAttemptIds(views, workItemId).includes(selectedAttemptId)
      ? selectedAttemptId
      : wiDiff?.winner_attempt_id &&
          attemptIds.includes(wiDiff.winner_attempt_id)
        ? wiDiff.winner_attempt_id
        : (attemptIds[attemptIds.length - 1] ?? null);

  const leadId =
    activeAttemptId !== null
      ? (getAttemptMeta(views, activeAttemptId)?.parent_attempt_id ??
        activeAttemptId)
      : null;
  const teammateIds = leadId !== null ? getTeammateIds(views, leadId) : [];
  const isTeammate = leadId !== activeAttemptId;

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
  const attemptState =
    diff?.state ??
    dagNode?.attempts.find((a) => a.attempt_id === activeAttemptId)?.state ??
    "";
  const isAttemptTerminal = isTerminalState(attemptState);
  const isWorkTerminal =
    isTerminalState(wiState) || typeof wiDiff?.winner_attempt_id === "number";
  const isEffectivelyTerminal = isAttemptTerminal || isWorkTerminal;
  const canAbortActive =
    activeAttemptId !== null && isAttemptAbortable(views, activeAttemptId);
  const isAttemptSettled = SETTLED_ATTEMPT_STATES.has(
    normalizeState(attemptState),
  );
  const isRunning = driverState === "Running" && !isEffectivelyTerminal;
  const isReviewing =
    activeAttemptId !== null
      ? isAttemptReviewing(views, activeAttemptId)
      : false;
  const isBusy = isRunning || isReviewing;
  const showRunning = isRunning && !isAttemptSettled;
  const headerState = isWorkTerminal
    ? wiState
    : isAttemptSettled
      ? attemptState
      : wiState;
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
  const interruption =
    activeAttemptId !== null && !isEffectivelyTerminal
      ? getAttemptInterruption(views, activeAttemptId)
      : null;
  const pendingAttention =
    activeAttemptId !== null && !isEffectivelyTerminal
      ? getAttemptPendingAttention(views, activeAttemptId).filter(
          (item) =>
            classifyAttention(views, item) !== "result" &&
            !(interruption && typeof item.attention.reason === "object"),
        )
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
  const mentionBots = useMemo(
    () => bots ?? getAvailableBots(settings),
    [bots, settings],
  );

  const readyClis = installedClis ?? views?.installed_clis ?? [];
  const readyApis = readyApiProviders ?? views?.ready_api_providers ?? [];
  const reviewCandidates = getAvailableBots(settings).filter(
    (b) =>
      b.enabled && isBotProviderAvailable(b.driver, readyClis, readyApis),
  );
  const reviewGroups = [
    {
      label: t("settings.groupCli"),
      bots: reviewCandidates.filter((b) => !isDirectApiDriver(b.driver)),
    },
    {
      label: t("settings.groupApi"),
      bots: reviewCandidates.filter((b) => isDirectApiDriver(b.driver)),
    },
  ].filter((group) => group.bots.length > 0);
  const savedReviewDriver = meta?.reviewer_bot_id
    ? reviewerBot?.driver
    : settings?.default_review_driver;
  const missingReviewDriver =
    savedReviewDriver &&
    savedReviewDriver !== "auto" &&
    !isBotProviderAvailable(savedReviewDriver, readyClis, readyApis)
      ? savedReviewDriver
      : null;

  const readiness =
    activeAttemptId !== null
      ? getAttemptMergeReadiness(views, activeAttemptId)
      : null;
  const isNoCode = Boolean(readiness?.isNoCode) && !isEffectivelyTerminal;
  const hasPendingApproval = pendingAttention.some(needsApproval);
  const canAdopt = Boolean(readiness?.canAdopt && onAdoptDecision);
  const isAdopting = isBusyKey(busyKeys, `adopt-${activeAttemptId}`);
  const isActiveBusy = isAttemptBusy(busyKeys, activeAttemptId);
  const openVerifyMerge = onOpenVerifyMerge ?? onVerifyMerge;

  const verifyOutcome = normalizeState(diff?.verify_outcome ?? "");
  const verifyIssueTitle =
    verifyOutcome in VERIFY_ISSUE_TITLES
      ? VERIFY_ISSUE_TITLES[verifyOutcome as keyof typeof VERIFY_ISSUE_TITLES]
      : null;

  // Snapshot existing event keys on switch so historical loads render instantly
  // while newly arriving stream events fade/slide gently.
  if (seenAttemptRef.current !== activeAttemptId) {
    seenAttemptRef.current = activeAttemptId;
    initialSeqsRef.current = new Set(
      events.map((ev) => `${ev.seq}-${ev.ts_ms}`),
    );
  }
  const initialKeys = useMemo(() => initialSeqsRef.current, [activeAttemptId]);

  const streamItems = useMemo(() => buildStream(events), [events]);
  const displayItems = useMemo(
    () => collapseProcessRuns(streamItems),
    [streamItems],
  );
  const cleanLogs = rawLogs.filter((line) => !isStreamNoise(line));
  const visibleLogs = cleanLogs.filter(
    (line) => !isTechnicalLine(line) && !isInternalReviewOrMergeLine(line),
  );
  const technicalLogs = cleanLogs.filter(
    (line) => isTechnicalLine(line) || isInternalReviewOrMergeLine(line),
  );
  const activeHandoff =
    activeAttemptId !== null
      ? views?.attempt_handoffs?.[String(activeAttemptId)] ?? null
      : null;
  const lastContentIdx = streamItems.reduce(
    (last, item, idx) => (item.type === "details" ? last : idx),
    -1,
  );

  const followUp =
    activeAttemptId !== null ? (drafts[activeAttemptId] ?? "") : "";
  const setFollowUp = (next: string) => {
    if (activeAttemptId === null) return;
    setDrafts((prev) => ({ ...prev, [activeAttemptId]: next }));
  };

  const pendingFollowUp =
    activeAttemptId !== null ? pendingFollowUps[activeAttemptId] : undefined;
  const isSending =
    pendingFollowUp !== undefined ||
    busyKeys.has(`followup-${activeAttemptId}`);
  // The kernel logs the follow-up before the request resolves, so drop the local copy then.
  const optimisticFollowUp =
    pendingFollowUp &&
    !events.some(
      (ev) => ev.seq > pendingFollowUp.lastSeq && isUserKind(ev.kind),
    )
      ? pendingFollowUp.text
      : null;

  const showResultActions =
    isNoCode && !isBusy && !isSending && !hasPendingApproval;
  const downstreamId = showResultActions
    ? getBlockedDependentId(views, workItemId)
    : null;
  // The latest turn can end without an assistant message. The kernel's closing note then
  // holds the only answer. Adopting resolves that note, so the winner keeps showing it.
  const resultNote =
    views?.inbox.items[`review-ready:${activeAttemptId}`] ?? null;
  const lastUserIdx = streamItems.reduce(
    (last, item, idx) =>
      item.type === "event" && item.role === "user" ? idx : last,
    -1,
  );
  const hasLatestAnswer =
    streamItems.length > 0
      ? streamItems.some(
          (item, idx) =>
            idx > lastUserIdx &&
            item.type === "event" &&
            item.role === "assistant" &&
            item.text.trim() !== "",
        )
      : visibleLogs.some((line) => line.trim().startsWith("[assistant]"));
  const showFallbackAnswer =
    resultNote !== null &&
    !hasLatestAnswer &&
    !isBusy &&
    !isSending &&
    isNoCodeAttempt(diff) &&
    (!resultNote.resolved || wiDiff?.winner_attempt_id === activeAttemptId);
  const fallbackAnswer = showFallbackAnswer
    ? stripAttentionPrefix(resultNote.attention.summary)
    : "";

  const handleSendFollowUp = async () => {
    const text = followUp.trim();
    if (
      activeAttemptId === null ||
      !text ||
      !hasToken ||
      isSending ||
      isActiveBusy
    ) {
      return;
    }
    const attemptId = activeAttemptId;
    const lastSeq = events.reduce((max, ev) => Math.max(max, ev.seq), -1);
    setDrafts((prev) => ({ ...prev, [attemptId]: "" }));
    setPendingFollowUps((prev) => ({ ...prev, [attemptId]: { text, lastSeq } }));
    try {
      await onFollowUp(attemptId, text);
    } catch {
      setDrafts((prev) => {
        const typedSince = prev[attemptId]?.trim();
        return {
          ...prev,
          [attemptId]: typedSince ? `${text}\n\n${typedSince}` : text,
        };
      });
    } finally {
      setPendingFollowUps((prev) => {
        const next = { ...prev };
        delete next[attemptId];
        return next;
      });
    }
  };

  const submitStatus: PromptSubmitStatus = isSending
    ? "submitted"
    : isBusy && !followUp.trim()
      ? "streaming"
      : "ready";
  const canStop = hasToken && (isBusy || isSending);
  const stopLabel = onStopFollowUp ? t("chat.stop") : t("thread.abort");
  const handleStop = () => {
    if (onStopFollowUp) onStopFollowUp();
    else if (activeAttemptId !== null) onAbort(activeAttemptId);
  };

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
            <Badge variant={stateTone(headerState)}>
              {humanizeTimelineState(t, headerState)}
            </Badge>
            {showRunning && normalizeState(headerState) !== "running" && (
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
                        : isEffectivelyTerminal
                          ? t("thread.alreadyTerminalTooltip")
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
                          disabled={
                            !hasToken ||
                            isBusy ||
                            isEffectivelyTerminal ||
                            isActiveBusy
                          }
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
                    {reviewGroups.map((group) => (
                      <DropdownMenuGroup key={group.label}>
                        <DropdownMenuLabel>{group.label}</DropdownMenuLabel>
                        {group.bots.map((b) => {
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
                      </DropdownMenuGroup>
                    ))}
                    {missingReviewDriver && (
                      <DropdownMenuItem disabled>
                        {t("settings.driverUnavailable", {
                          driver: translateDriver(t, missingReviewDriver),
                        })}
                      </DropdownMenuItem>
                    )}
                    {reviewGroups.length === 0 && !missingReviewDriver && (
                      <DropdownMenuItem disabled className="whitespace-normal">
                        {t("provider.noneInstalledDesc")}
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuContent>
                </DropdownMenu>

                {isNoCode && onAdoptDecision ? (
                  <Tip
                    label={
                      disabledReason ??
                      t(readiness?.reasonKey ?? "merge.reasonNoCode")
                    }
                  >
                    <span>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!hasToken || !canAdopt || isActiveBusy}
                        onClick={() => void onAdoptDecision(activeAttemptId)}
                      >
                        <CheckCircle className="h-3.5 w-3.5" />
                        {isAdopting
                          ? t("verifyMerge.adopting")
                          : t("verifyMerge.adopt")}
                      </Button>
                    </span>
                  </Tip>
                ) : isNoCode || hasPendingApproval ? null : (
                  <Tip
                    label={
                      disabledReason ??
                      t(readiness?.reasonKey ?? "merge.reasonNotReady")
                    }
                  >
                    <span>
                      <Button
                        variant="success"
                        size="sm"
                        disabled={
                          !hasToken ||
                          !readiness?.canVerifyMerge ||
                          isActiveBusy
                        }
                        onClick={() => openVerifyMerge(activeAttemptId)}
                      >
                        <GitMerge className="h-3.5 w-3.5" />
                        {isBusyKey(busyKeys, `verify-${activeAttemptId}`)
                          ? t("thread.verifying")
                          : t("handoff.approveDeliver")}
                      </Button>
                    </span>
                  </Tip>
                )}

                {canAbortActive && (
                  <Tip label={disabledReason ?? t("thread.abortTooltip")}>
                    <span>
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={!hasToken || isActiveBusy}
                        onClick={() => onAbort(activeAttemptId)}
                      >
                        <StopCircle className="h-3.5 w-3.5" />
                        {t("thread.abort")}
                      </Button>
                    </span>
                  </Tip>
                )}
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
        {activeBot && teammateIds.length === 0 && (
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
              {(attemptIds.length > 1 ? attemptIds : []).map((aid) => {
                const aBot = resolveBotForAttempt(views, settings, aid);
                const aRun =
                  getAttemptDriverState(views, aid) === "Running" &&
                  !SETTLED_ATTEMPT_STATES.has(
                    normalizeState(getAttemptDiff(views, aid)?.state ?? ""),
                  );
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

      {leadId !== null && teammateIds.length > 0 && (
        <div className="border-b border-border px-4 py-2">
          <TeamStrip
            views={views}
            settings={settings}
            attemptIds={[leadId, ...teammateIds]}
            selectedId={activeAttemptId}
            onSelect={onSelectAttempt}
            className="mx-auto max-h-32 w-full max-w-3xl overflow-y-auto thin-scroll"
          />
        </div>
      )}

      {/* Conversation stream with smart stick-to-bottom + floating jump button */}
      <Conversation resetKey={activeAttemptId}>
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
                    <RichUserMessage
                      text={meta.prompt}
                      attachments={promptAttachments}
                      token={token}
                      repoPath={repoPath}
                      bots={mentionBots}
                      className="max-w-full"
                    />
                    <MessageActions>
                      <span className="text-[11px] text-muted-foreground">
                        {t("thread.prompt")} · {translateDriver(t, driver)} /{" "}
                        {meta.sandbox_tier}
                      </span>
                      <MessageCopyAction
                        text={stripAttachmentMarkers(meta.prompt)}
                      />
                    </MessageActions>
                  </div>
                </Message>
              )}

              {displayItems.length > 0 ? (
                displayItems.map((entry) =>
                  entry.type === "process_run" ? (
                    <ProcessRunDisclosure
                      key={entry.key}
                      items={entry.items}
                      botAvatar={activeBot?.avatar}
                      botName={activeBot?.name}
                      reviewerAvatar={reviewerBot?.avatar}
                      reviewerName={reviewerBot?.name}
                      isStreaming={
                        isRunning && entry.lastIndex >= lastContentIdx
                      }
                      renderUser={(text, seq) => (
                        <RichUserMessage
                          text={cleanUserAnswerLog(text)}
                          attachments={followUpAttachments?.[seq]}
                          token={token}
                          repoPath={repoPath}
                          bots={mentionBots}
                          className="max-w-full"
                        />
                      )}
                    />
                  ) : (
                    <StreamItemView
                      key={entry.item.key}
                      item={entry.item}
                      botAvatar={activeBot?.avatar}
                      botName={activeBot?.name}
                      reviewerAvatar={reviewerBot?.avatar}
                      reviewerName={reviewerBot?.name}
                      isStreaming={
                        isRunning &&
                        entry.lastIndex === lastContentIdx
                      }
                      animateIn={!initialKeys.has(entry.item.eventKey)}
                      renderUser={(text, seq) => (
                        <RichUserMessage
                          text={cleanUserAnswerLog(text)}
                          attachments={followUpAttachments?.[seq]}
                          token={token}
                          repoPath={repoPath}
                          bots={mentionBots}
                          className="max-w-full"
                        />
                      )}
                    />
                  ),
                )
              ) : visibleLogs.length > 0 ? (
                visibleLogs.map((line, i) => <LogLineCard key={i} line={line} />)
              ) : optimisticFollowUp !== null || showFallbackAnswer ? null : (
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

              {streamItems.length === 0 && technicalLogs.length > 0 && (
                <div className="-mt-3 pl-9">
                  <TechnicalDetails
                    rows={technicalLogs.map((line, i) => ({
                      key: `log-${i}`,
                      label: "",
                      text: line,
                    }))}
                  />
                </div>
              )}

              {showFallbackAnswer &&
                (fallbackAnswer ? (
                  <Message from="assistant">
                    <MessageAvatar
                      variant={activeBot?.avatar}
                      label={activeBot?.name}
                      size={24}
                    />
                    <MessageContent>
                      {activeBot && (
                        <div className="mb-1 text-xs font-semibold text-foreground">
                          {activeBot.name}
                        </div>
                      )}
                      <SafeMarkdown text={fallbackAnswer} />
                      <MessageActions>
                        <MessageCopyAction text={fallbackAnswer} />
                      </MessageActions>
                    </MessageContent>
                  </Message>
                ) : (
                  <p className="text-xs text-fg-subtle">
                    {t("thread.resultEmpty", {
                      bot: activeBot?.name ?? "Bot",
                    })}
                  </p>
                ))}

              {optimisticFollowUp !== null && (
                <Message from="user">
                  <div
                    data-testid="optimistic-follow-up"
                    aria-busy="true"
                    className="flex max-w-[85%] flex-col items-end gap-1 opacity-70"
                  >
                    <RichUserMessage
                      text={optimisticFollowUp}
                      bots={mentionBots}
                      className="max-w-full"
                    />
                    <SpinnerGap className="h-3 w-3 animate-spin text-fg-subtle" />
                  </div>
                </Message>
              )}

              {/* Outcome of the last verification. A new turn makes it stale. */}
              {diff && !isRunning && verifyOutcome === "passed" && (
                <MessageDivider>
                  <ShieldCheck className="h-4 w-4 shrink-0 text-status-ok" />
                  {t("thread.verificationLabel", {
                    outcome: translateState(t, diff.verify_outcome),
                  })}
                  {t("thread.changedCount", {
                    count: diff.changed_paths.length,
                  })}
                </MessageDivider>
              )}
              {!isRunning && verifyIssueTitle && (
                <Alert variant={verifyOutcome === "failed" ? "danger" : "warn"}>
                  <ShieldWarning className="h-4 w-4 shrink-0" />
                  <AlertTitle className="leading-4">
                    {t(verifyIssueTitle)}
                  </AlertTitle>
                </Alert>
              )}
              {normalizeState(attemptState) === "failed" && (
                <Alert variant="danger">
                  <XCircle className="h-4 w-4 shrink-0" />
                  <AlertTitle className="leading-4">
                    {t("thread.failedTitle")}
                  </AlertTitle>
                </Alert>
              )}
              {/^cancell?ed$/.test(normalizeState(attemptState)) && (
                <Alert>
                  <StopCircle className="h-4 w-4 shrink-0" />
                  <AlertTitle className="leading-4">
                    {t("thread.cancelledTitle")}
                  </AlertTitle>
                </Alert>
              )}

              {activeHandoff?.preflight === "running" && (
                <HandoffCard
                  variant="checking"
                  botName={activeBot?.name ?? t("common.unknown")}
                  botAvatar={activeBot?.avatar}
                  stage="preflight"
                />
              )}
              {activeHandoff?.review === "running" && (
                <HandoffCard
                  variant="checking"
                  botName={activeBot?.name ?? t("common.unknown")}
                  botAvatar={activeBot?.avatar}
                  stage="review"
                />
              )}
              {activeHandoff?.merged && activeAttemptId !== null && (
                <HandoffCard
                  variant="delivered"
                  failedCheckBy={activeHandoff.failed_check_by}
                  checked={activeHandoff.preflight === "passed"}
                  botName={activeBot?.name ?? t("common.unknown")}
                  botAvatar={activeBot?.avatar}
                  reviewerName={
                    activeHandoff.review === "approved"
                      ? activeHandoff.reviewer_bot_name
                      : null
                  }
                  onViewChanges={() => {
                    if (!inspectorOpen) onToggleInspector();
                  }}
                />
              )}
              {!activeHandoff?.merged &&
                (activeHandoff?.preflight === "failed_exhausted" ||
                  activeHandoff?.preflight === "failed_needs_human") &&
                activeAttemptId !== null && (
                  <HandoffCard
                    variant="stuck"
                    failedCheckBy={activeHandoff.failed_check_by}
                    botName={activeBot?.name ?? t("common.unknown")}
                    botAvatar={activeBot?.avatar}
                    rounds={activeHandoff.heal_round}
                    blockedBy={activeHandoff.blocked_by}
                    hasToken={hasToken}
                    busy={isActiveBusy}
                    onContinueFix={() => {
                      void onFollowUp(
                        activeAttemptId,
                        t("handoff.continueFixPrompt"),
                      );
                    }}
                    onSwitchBot={() => {
                      const nextBot = reviewGroups
                        .flatMap((g) => g.bots)
                        .find((b) => b.id !== activeBot?.id);
                      if (nextBot) {
                        onReview(activeAttemptId, nextBot.driver, nextBot.id);
                      }
                    }}
                    onInspect={() => {
                      if (!inspectorOpen) onToggleInspector();
                    }}
                  />
                )}
              {interruption && (
                <InterruptionCard
                  fact={interruption}
                  autoResume={settings?.automation?.auto_merge ?? false}
                  hasToken={hasToken}
                  busyKeys={busyKeys}
                  onResume={onResumeInterrupted}
                  onAbandon={onAbandonInterrupted}
                />
              )}

              {/* Inline pending human decision cards */}
              {pendingAttention.map((item) => {
                const attentionClass = classifyAttention(views, item);
                // The hand-off card above already covers a merge that was refused.
                if (
                  activeHandoff?.blocked_by === "merge" &&
                  item.attention.dedupe_key.startsWith("anti-tamper:")
                ) {
                  return null;
                }
                if (attentionClass === "question" && activeAttemptId !== null) {
                  return (
                    <QuestionCard
                      key={item.attention.dedupe_key}
                      attemptId={activeAttemptId}
                      token={token}
                      repoPath={repoPath}
                      hasToken={hasToken}
                      onAnswered={onDecided}
                    />
                  );
                }
                if (isMergeReconcile(item)) {
                  return (
                    <MergeReconcileCard
                      key={item.attention.dedupe_key}
                      item={item}
                      token={token}
                      repoPath={repoPath}
                      hasToken={hasToken}
                      onDecided={onDecided}
                    />
                  );
                }
                if (isAutonomyProposal(item)) {
                  return (
                    <Confirmation key={item.attention.dedupe_key}>
                      <ConfirmationTitle
                        icon={
                          <WarningCircle className="h-4 w-4 shrink-0 text-status-warn" />
                        }
                      >
                        {t("prefs.proposals")}
                      </ConfirmationTitle>
                      <ConfirmationRequest>
                        <SafeMarkdown text={t("human.autonomyProposal")} />
                      </ConfirmationRequest>
                      <ConfirmationActions>
                        <AutonomyProposalActions
                          item={item}
                          token={token}
                          repoPath={repoPath}
                          hasToken={hasToken}
                          onDecided={onDecided}
                        />
                      </ConfirmationActions>
                    </Confirmation>
                  );
                }
                if (
                  attentionClass === "review" &&
                  !needsApproval(item) &&
                  readiness?.canVerifyMerge &&
                  activeAttemptId !== null
                ) {
                  return (
                    <HandoffCard
                      key={item.attention.dedupe_key}
                      variant="decision"
                      failedCheckBy={activeHandoff?.failed_check_by}
                      botName={activeBot?.name ?? t("common.unknown")}
                      botAvatar={activeBot?.avatar}
                      preflightPassed={activeHandoff?.preflight === "passed"}
                      reviewerName={
                        activeHandoff?.review === "approved"
                          ? activeHandoff.reviewer_bot_name
                          : null
                      }
                      hasToken={hasToken}
                      busy={isAttemptBusy(busyKeys, item.attention.attempt_id)}
                      onApproveDeliver={() => openVerifyMerge(activeAttemptId)}
                      onSendBack={() =>
                        onOpenReject({
                          attemptId: item.attention.attempt_id,
                          requestId: item.attention.request_id,
                          dedupeKey: item.attention.dedupe_key,
                          summary: stripAttentionPrefix(item.attention.summary),
                        })
                      }
                    />
                  );
                }
                return (
                  <AttentionCard
                    key={item.attention.dedupe_key}
                    item={item}
                    attentionClass={attentionClass}
                    changedFilesCount={diff?.changed_paths.length ?? 0}
                    hasToken={hasToken}
                    busy={isAttemptBusy(busyKeys, item.attention.attempt_id)}
                    onApprove={() => onApprove(item)}
                    onReject={() =>
                      onOpenReject({
                        attemptId: item.attention.attempt_id,
                        requestId: item.attention.request_id,
                        dedupeKey: item.attention.dedupe_key,
                        summary: stripAttentionPrefix(item.attention.summary),
                      })
                    }
                    onVerifyMerge={
                      readiness?.canVerifyMerge
                        ? () => openVerifyMerge(activeAttemptId)
                        : undefined
                    }
                    onContinue={
                      attentionClass === "incident" && activeAttemptId !== null
                        ? () => {
                            void onFollowUp(
                              activeAttemptId,
                              t("thread.incidentContinuePrompt"),
                            );
                          }
                        : undefined
                    }
                  />
                );
              })}

              {showResultActions && (
                <div
                  data-testid="no-code-decision"
                  className="flex flex-wrap items-center gap-1 text-fg-muted"
                >
                  {canAdopt && (
                    <Tip label={disabledReason ?? t("verifyMerge.noCodeDesc")}>
                      <span>
                        <Button
                          variant="ghost"
                          size="sm"
                          disabled={!hasToken || isActiveBusy}
                          onClick={() => void onAdoptDecision?.(activeAttemptId)}
                        >
                          <CheckCircle className="h-3.5 w-3.5" />
                          {isAdopting
                            ? t("verifyMerge.adopting")
                            : t("verifyMerge.adopt")}
                        </Button>
                      </span>
                    </Tip>
                  )}
                  <Tip label={disabledReason}>
                    <span>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={!hasToken}
                        onClick={() => followUpRef.current?.focus()}
                      >
                        <ChatText className="h-3.5 w-3.5" />
                        {t("thread.followUp")}
                      </Button>
                    </span>
                  </Tip>
                  {canAbortActive && (
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          disabled={!hasToken || isActiveBusy}
                          aria-label={t("rail.more")}
                        >
                          <DotsThree className="h-4 w-4" />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="start">
                        <DropdownMenuItem
                          className="text-status-danger"
                          onSelect={() => onAbort(activeAttemptId)}
                        >
                          <StopCircle className="h-3.5 w-3.5" />
                          {t("thread.discardResult")}
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  )}
                  {downstreamId !== null && (
                    <span className="px-1.5 text-[11px] text-fg-subtle">
                      {t("thread.downstreamWaiting", { id: downstreamId })}
                    </span>
                  )}
                </div>
              )}
            </>
          )}
        </ConversationContent>
        <ConversationScrollButton />
      </Conversation>

      {/* Follow-up PromptInput + contextual Suggestions */}
      {activeAttemptId !== null && !isTeammate && (
        <div className="px-4 pb-5 pt-2">
          <div className="mx-auto flex w-full max-w-3xl flex-col gap-2">
            {hasToken && !isBusy && !isSending && !followUp.trim() && (
              <Suggestions className="flex-wrap overflow-x-visible">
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
                ref={followUpRef}
                value={followUp}
                onChange={(e) => setFollowUp(e.target.value)}
                onSubmitShortcut={() => void handleSendFollowUp()}
                disabled={!hasToken}
                placeholder={
                  !hasToken
                    ? t("common.readonlyTooltip")
                    : isReviewing
                      ? t("thread.followUpReviewing")
                      : isRunning
                        ? t("thread.followUpRunning")
                        : isEffectivelyTerminal
                          ? t("handoff.reopenPlaceholder")
                          : t("handoff.followUpPlaceholder")
                }
              />
              <PromptInputToolbar>
                <PromptInputTools className="px-1 text-[10px] text-fg-subtle">
                  <span>
                    {isReviewing
                      ? t("thread.followUpHintReviewing")
                      : isRunning
                        ? t("thread.followUpHintRunning")
                        : isEffectivelyTerminal
                          ? t("handoff.reopenHint")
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
                      : canStop
                        ? stopLabel
                        : t("thread.followUpSendTooltip")
                  }
                >
                  <span>
                    <PromptInputSubmit
                      status={submitStatus}
                      locked={!hasToken}
                      disabled={
                        !hasToken || !followUp.trim() || isActiveBusy
                      }
                      onStop={canStop && !followUp.trim() ? handleStop : undefined}
                      ariaLabel={
                        canStop && !followUp.trim()
                          ? stopLabel
                          : t("thread.followUpAria")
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

function needsApproval(item: InboxItem): boolean {
  const att = item.attention;
  return Boolean(att.manifest_digest_hex) || typeof att.request_id === "number";
}

/** Labels the kernel records when the user answers a command request (`team.rs`). */
const COMMAND_REPLIES: Record<string, TranslationKey | undefined> = {
  "Run it": "question.commandApprove",
  "Do not run it": "question.commandDeny",
};

type EventRole =
  | "assistant"
  | "user"
  | "thinking"
  | "plan"
  | "review"
  | "verify"
  | "divider"
  | "tool"
  | "file"
  | "result"
  | "result_error"
  | "cmd"
  | "cmd_done"
  | "error"
  | "rate_limit"
  | "exit"
  | "diagnostic"
  | "noise";

interface ToolCard {
  key: string;
  kind: "tool" | "cmd" | "file";
  title: string;
  input: string;
  output: string;
  state: "pending" | "ok" | "error";
  meta: string;
}

interface StreamItemBase {
  key: string;
  /** Key of the first event, used to animate only new arrivals. */
  eventKey: string;
}

type StreamItem = StreamItemBase &
  (
    | {
        type: "event";
        role: "assistant" | "user" | "thinking" | "plan" | "review" | "verify" | "divider";
        event: AttemptEvent;
        text: string;
      }
    | { type: "tools"; cards: ToolCard[] }
    | { type: "alert"; tone: "danger" | "warn"; text: string; tsMs: number }
    | { type: "details"; events: AttemptEvent[] }
  );

type ToolGroup = Extract<StreamItem, { type: "tools" }>;

/** Reviewer output keeps its own log prefix inside the review event. */
const NESTED_PREFIX_RE = /^\[([a-z-]+)[^\]]*\]\s*([\s\S]*)$/;
/** Only a clean exit is dropped, so a failed review still shows its exit code. */
const REVIEW_DONE_RE = /^Review finished \(exit=(?:Some\(0\)|0)\):\s*/;
const CMD_EXIT_RE = /\s*\(exit=(-?\d+|\?)\)\s*$/;

function isUserKind(kind: string): boolean {
  const k = kind.toLowerCase();
  return k.includes("user") || k.includes("prompt");
}

function classifyEvent(event: AttemptEvent): { role: EventRole; text: string } {
  const k = event.kind.toLowerCase();
  const title = event.title.toLowerCase();
  const text = event.detail;
  const as = (role: EventRole, body = text) => ({ role, text: body });

  // The exit event carries the turn's exit code, so it stays in the technical details.
  if (k !== "exit" && !isUserKind(k)) {
    if (isLifecycleNoise(text)) return as("noise");
    if (isTechnicalLine(text) || isInternalReviewOrMergeLine(text)) {
      return as("diagnostic");
    }
  }
  if (k === "status" || k === "review_trace") {
    if (isStreamNoise(text)) return as("noise");
    if (isInternalReviewOrMergeLine(text)) return as("diagnostic");
    if (k === "status" && text.startsWith("[tool-out]")) {
      return as("result", text.slice("[tool-out]".length).trim());
    }
    return as("diagnostic");
  }
  if (k === "exit") return as("exit");
  if (k.includes("review") || title.startsWith("[review]")) {
    const nested = text.match(NESTED_PREFIX_RE);
    if (nested) {
      const body = stripReviewVerdictLine(nested[2].trim());
      if (isInternalReviewOrMergeLine(body)) return as("diagnostic", body);
      if (nested[1] === "assistant") return as("review", body);
      if (nested[1] === "error") return as("error", body);
      if (nested[1] === "rate-limit") return as("rate_limit", body);
      if (isStreamNoise(text)) return as("noise");
      return as("diagnostic");
    }
    if (
      text.startsWith("Starting read-only cross-review") ||
      isInternalReviewOrMergeLine(text)
    ) {
      return as("diagnostic");
    }
    return as("review", stripReviewFinishedPrefix(text));
  }
  if (k.includes("auto_merge") || title.startsWith("[auto-merge]")) {
    return as("diagnostic");
  }
  if (k.includes("verify") || title.startsWith("[verify]")) return as("verify");
  if (k.includes("plan") || title.startsWith("[plan]")) return as("plan");
  if (k.includes("rate_limit")) return as("rate_limit");
  if (k === "tool_error") return as("result_error");
  if (/^tool_(?:out|output|result|done)$/.test(k)) return as("result");
  if (k === "cmd_done") return as("cmd_done");
  if (/cmd|command|exec/.test(k)) return as("cmd");
  if (k.includes("file")) return as("file");
  if (k.includes("tool")) return as("tool");
  if (k.includes("error")) return as("error");
  if (k.includes("think") || k.includes("reason")) return as("thinking");
  if (isUserKind(k)) return as("user", text || event.title);
  if (k.includes("assistant")) return as("assistant");
  if (/checkpoint|milestone|context|state_change/.test(k)) return as("divider");
  return as("diagnostic");
}

function firstLine(text: string): string {
  return text.split("\n", 1)[0].trim();
}

/** Folds the flat event log into what the conversation shows, one turn at a time. */
function buildStream(events: AttemptEvent[]): StreamItem[] {
  const items: StreamItem[] = [];

  let group: ToolGroup | null = null;
  let diagnostics: AttemptEvent[] = [];
  let pendingCmds: ToolCard[] = [];
  let batch: { group: ToolGroup; calls: ToolCard[]; results: ToolCard[] } | null =
    null;
  let hasAnswer = false;
  let hasAlert = false;
  let exit: { event: AttemptEvent; at: number } | null = null;
  let reviewTexts = new Set<string>();

  const eventKey = (ev: AttemptEvent) => `${ev.seq}-${ev.ts_ms}`;

  const ensureGroup = (ev: AttemptEvent): ToolGroup => {
    if (!group) {
      group = {
        type: "tools",
        key: `tools-${ev.seq}`,
        eventKey: eventKey(ev),
        cards: [],
      };
      items.push(group);
    }
    return group;
  };

  /**
   * Log lines carry no call id. Results pair with calls only when the counts match; otherwise
   * they stay separate cards, so no call is blamed for another call's error.
   */
  const settleBatch = () => {
    if (!batch) return;
    const { group: owner, calls, results } = batch;
    if (calls.length === results.length) {
      calls.forEach((call, i) => {
        call.output = results[i].output;
        call.state = results[i].state;
      });
    } else {
      const last = calls[calls.length - 1];
      const at = last ? owner.cards.indexOf(last) + 1 : owner.cards.length;
      owner.cards.splice(at, 0, ...results);
    }
    batch = null;
  };

  const closeTurn = () => {
    settleBatch();
    const exitCode = exit?.event.title.match(/-?\d+/)?.[0];
    // A failed exit repeats the error that was already shown.
    if (
      exit &&
      !hasAnswer &&
      exit.event.detail.trim() &&
      !isLifecycleNoise(exit.event.detail) &&
      (exitCode === "0" || !hasAlert)
    ) {
      const { event, at } = exit;
      const base = { key: `exit-${eventKey(event)}`, eventKey: eventKey(event) };
      items.splice(
        at,
        0,
        exitCode === "0"
          ? { ...base, type: "event", role: "assistant", event, text: event.detail }
          : {
              ...base,
              type: "alert",
              tone: "danger",
              text: event.detail,
              tsMs: event.ts_ms,
            },
      );
    }
    if (diagnostics.length > 0) {
      items.push({
        type: "details",
        key: `details-${diagnostics[0].seq}`,
        eventKey: eventKey(diagnostics[0]),
        events: diagnostics,
      });
    }
    group = null;
    diagnostics = [];
    pendingCmds = [];
    hasAnswer = false;
    hasAlert = false;
    exit = null;
    reviewTexts = new Set();
  };

  for (const event of events) {
    const { role, text } = classifyEvent(event);
    const key = eventKey(event);
    const card = (init: Partial<ToolCard>): ToolCard => ({
      key: `card-${event.seq}`,
      kind: "tool",
      title: event.title || event.kind,
      input: text,
      output: "",
      state: "pending",
      meta: formatClock(event.ts_ms),
      ...init,
    });

    switch (role) {
      case "noise":
        break;

      case "exit":
        exit = { event, at: items.length };
        diagnostics.push(event);
        break;

      case "diagnostic":
        diagnostics.push(event);
        break;

      case "tool": {
        const owner = ensureGroup(event);
        const name = event.title || event.kind;
        const call = card({
          title: text ? `${name}: ${firstLine(text)}` : name,
        });
        if (batch && batch.results.length > 0) settleBatch();
        if (batch) {
          batch.group = owner;
          batch.calls.push(call);
        } else {
          batch = { group: owner, calls: [call], results: [] };
        }
        owner.cards.push(call);
        break;
      }

      case "result":
      case "result_error": {
        batch ??= { group: ensureGroup(event), calls: [], results: [] };
        batch.results.push(
          card({
            title: firstLine(text) || event.title || event.kind,
            input: "",
            output: text,
            state: role === "result_error" ? "error" : "ok",
          }),
        );
        break;
      }

      case "cmd": {
        const cmd = card({ kind: "cmd", title: firstLine(text) || event.title });
        ensureGroup(event).cards.push(cmd);
        pendingCmds.push(cmd);
        break;
      }

      case "cmd_done": {
        const code = text.match(CMD_EXIT_RE)?.[1];
        const command = text.replace(CMD_EXIT_RE, "").trim();
        let cmd = pendingCmds.find((c) => c.input.trim() === command);
        if (cmd) {
          pendingCmds = pendingCmds.filter((c) => c !== cmd);
        } else {
          cmd = card({
            kind: "cmd",
            title: firstLine(command) || event.title,
            input: command,
          });
          ensureGroup(event).cards.push(cmd);
        }
        if (code !== undefined && code !== "0" && code !== "?") {
          cmd.state = "error";
          cmd.output = `exit=${code}`;
        } else {
          cmd.state = "ok";
          if (code === "?") cmd.meta = `exit=? · ${cmd.meta}`;
        }
        break;
      }

      case "file": {
        const owner = ensureGroup(event);
        const previous = owner.cards[owner.cards.length - 1];
        // Codex logs a file change when it starts and again when it completes.
        if (
          previous?.kind === "file" &&
          previous.state === "pending" &&
          previous.input === text
        ) {
          previous.state = "ok";
        } else {
          owner.cards.push(
            card({ kind: "file", title: firstLine(text) || event.title }),
          );
        }
        break;
      }

      case "error":
      case "rate_limit":
        group = null;
        hasAlert = true;
        items.push({
          type: "alert",
          key: `alert-${key}`,
          eventKey: key,
          tone: role === "error" ? "danger" : "warn",
          text: text || event.title,
          tsMs: event.ts_ms,
        });
        break;

      default: {
        if (role === "user") closeTurn();
        if (role === "review") {
          // The closing verdict usually repeats the reviewer's last message.
          const verdict = text.replace(REVIEW_DONE_RE, "").trim() || text;
          if (reviewTexts.has(verdict)) {
            diagnostics.push(event);
            break;
          }
          reviewTexts.add(verdict);
          group = null;
          items.push({
            type: "event",
            key,
            eventKey: key,
            role,
            event,
            text: verdict,
          });
          break;
        }
        if (role === "assistant") hasAnswer = true;
        group = null;
        items.push({ type: "event", key, eventKey: key, role, event, text });
      }
    }
  }
  closeTurn();
  return items;
}

/** Only an explicit `Passed` is green. A line without an outcome is progress output. */
function verifyStatus(text: string): "ok" | "error" | "neutral" {
  const outcome =
    text.match(/outcome:\s*([a-z]+)/i)?.[1] ??
    text.trim().match(/^(passed|failed|flaky|infraerror|invalidated)\b/i)?.[1];
  if (outcome) return outcome.toLowerCase() === "passed" ? "ok" : "error";
  return /\b(?:fail(?:ed|ure)?|error)\b/i.test(text) ? "error" : "neutral";
}

function parseExitCode(text: string): number | undefined {
  const code = text.match(/exit(?:[ _]code)?[=:]\s*(?:Some\()?(-?\d+)/i)?.[1];
  return code === undefined ? undefined : Number(code);
}

type DisplayStreamEntry =
  | { type: "single"; item: StreamItem; lastIndex: number }
  | { type: "process_run"; key: string; items: StreamItem[]; lastIndex: number };

function isQuietProcessItem(item: StreamItem): boolean {
  if (item.type === "details") return true;
  if (item.type === "event" && item.role === "thinking") return true;
  if (item.type === "tools") {
    return item.cards.every((c) => c.state !== "error");
  }
  return false;
}

/**
 * Folds consecutive non-error internal process/tool items into a single quiet disclosure.
 * Errors, alerts, and human-facing messages always remain visible.
 */
function collapseProcessRuns(items: StreamItem[]): DisplayStreamEntry[] {
  const out: DisplayStreamEntry[] = [];
  let buffer: StreamItem[] = [];

  const flush = (endIdx: number) => {
    if (buffer.length === 0) return;
    if (buffer.length === 1) {
      out.push({ type: "single", item: buffer[0], lastIndex: endIdx });
    } else {
      out.push({
        type: "process_run",
        key: `proc-${buffer[0].key}`,
        items: buffer,
        lastIndex: endIdx,
      });
    }
    buffer = [];
  };

  items.forEach((item, idx) => {
    if (isQuietProcessItem(item)) {
      buffer.push(item);
    } else {
      flush(idx - 1);
      out.push({ type: "single", item, lastIndex: idx });
    }
  });
  flush(items.length - 1);
  return out;
}

function ProcessRunDisclosure({
  items,
  botAvatar,
  botName,
  reviewerAvatar,
  reviewerName,
  isStreaming,
  renderUser,
}: {
  items: StreamItem[];
  botAvatar?: string | null;
  botName?: string;
  reviewerAvatar?: string | null;
  reviewerName?: string;
  isStreaming: boolean;
  renderUser: (text: string, seq: number) => ReactNode;
}) {
  const { t } = useI18n();
  const count = items.reduce((sum, item) => {
    if (item.type === "tools") return sum + item.cards.length;
    if (item.type === "details") return sum + item.events.length;
    return sum + 1;
  }, 0);

  return (
    <Collapsible data-testid="process-run-disclosure">
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-no-press-scale
          className="group h-7 gap-1.5 rounded-md border border-transparent px-2 text-[11px] font-normal text-fg-subtle hover:border-border hover:bg-bg-surface hover:text-fg-muted"
        >
          <CaretDown className="h-3 w-3 shrink-0 transition-transform group-data-[state=open]:rotate-180" />
          <Shimmer active={isStreaming}>
            {t("ai.cotHeader", { count })}
          </Shimmer>
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent className="pt-1.5">
        <div className="flex flex-col gap-2 border-l border-border pl-3">
          {items.map((item) => (
            <StreamItemView
              key={item.key}
              item={item}
              botAvatar={botAvatar}
              botName={botName}
              reviewerAvatar={reviewerAvatar}
              reviewerName={reviewerName}
              isStreaming={false}
              animateIn={false}
              renderUser={renderUser}
            />
          ))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}

function StreamItemView({
  item,
  botAvatar,
  botName,
  reviewerAvatar,
  reviewerName,
  isStreaming,
  animateIn,
  renderUser,
}: {
  item: StreamItem;
  botAvatar?: string | null;
  botName?: string;
  reviewerAvatar?: string | null;
  reviewerName?: string;
  isStreaming: boolean;
  animateIn: boolean;
  renderUser: (text: string, seq: number) => ReactNode;
}) {
  const node =
    item.type === "tools" ? (
      <ToolGroupCard cards={item.cards} isActive={isStreaming} />
    ) : item.type === "details" ? (
      <div className="-mt-3 pl-9">
        <TechnicalDetails
          rows={item.events.map((ev) => ({
            key: `${ev.seq}-${ev.ts_ms}`,
            label: `${formatClock(ev.ts_ms)} ${ev.title || ev.kind}`,
            text: ev.detail,
          }))}
        />
      </div>
    ) : item.type === "alert" ? (
      <StreamAlert tone={item.tone} text={item.text} tsMs={item.tsMs} />
    ) : (
      <EventCard
        role={item.role}
        event={item.event}
        text={stripTurnOutcomeFence(item.text)}
        botAvatar={botAvatar}
        botName={botName}
        reviewerAvatar={reviewerAvatar}
        reviewerName={reviewerName}
        isStreaming={isStreaming}
        renderUser={renderUser}
      />
    );

  // Decided once per item, so a card keeps its open state while its group grows.
  const [animated] = useState(animateIn);
  if (!animated) return node;
  return (
    <motion.div
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={LIVE_EVENT_TRANSITION}
    >
      {node}
    </motion.div>
  );
}

function ToolGroupCard({
  cards,
  isActive,
}: {
  cards: ToolCard[];
  isActive: boolean;
}) {
  const { t } = useI18n();
  const errorCount = cards.filter((c) => c.state === "error").length;

  return (
    <ChainOfThought>
      <ChainOfThoughtHeader>
        <Shimmer active={isActive}>
          {t("ai.cotHeader", { count: cards.length })}
        </Shimmer>
        {errorCount > 0 && (
          <Badge variant="danger">
            <XCircle className="h-3 w-3" weight="fill" />
            {errorCount}
          </Badge>
        )}
      </ChainOfThoughtHeader>
      <ChainOfThoughtContent>
        {cards.map((card, idx) => {
          const isError = card.state === "error";
          const isLive =
            isActive &&
            card.state === "pending" &&
            (card.kind === "cmd" || idx === cards.length - 1);
          return (
            <Tool key={card.key}>
              <ToolHeader
                title={card.title}
                state={isError ? "error" : isLive ? "running" : "complete"}
                meta={card.meta}
              />
              <ToolContent>
                {card.input && (
                  <ToolInput label={t("ai.toolInput")} value={card.input} />
                )}
                {card.output && (
                  <ToolOutput
                    label={t("ai.toolOutput")}
                    value={card.output}
                    error={isError}
                  />
                )}
              </ToolContent>
            </Tool>
          );
        })}
      </ChainOfThoughtContent>
    </ChainOfThought>
  );
}

function TechnicalDetails({
  rows,
}: {
  rows: Array<{ key: string; label: string; text: string }>;
}) {
  const { t } = useI18n();
  return (
    <Collapsible>
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-no-press-scale
          className="group h-6 gap-1.5 px-1.5 text-[11px] font-normal text-fg-subtle"
        >
          <CaretDown className="h-3 w-3 transition-transform group-data-[state=open]:rotate-180" />
          {t("thread.technicalDetails")}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <div className="mt-1 flex max-h-72 flex-col gap-1.5 overflow-y-auto rounded-md border border-border bg-bg-surface px-3 py-2 font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll">
          {rows.map((row) => (
            <div key={row.key} className="whitespace-pre-wrap break-words">
              {row.label && (
                <span className="text-fg-subtle">{row.label} </span>
              )}
              {row.text}
            </div>
          ))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}

function StreamAlert({
  tone,
  text,
  tsMs,
}: {
  tone: "danger" | "warn";
  text: string;
  tsMs: number;
}) {
  const { t } = useI18n();
  return (
    <Alert variant={tone}>
      <WarningCircle className="h-4 w-4 shrink-0" />
      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        {tone === "warn" && (
          <AlertTitle className="leading-4">{t("human.rateLimit")}</AlertTitle>
        )}
        <AlertDescription className={cn(tone === "danger" && "mt-0")}>
          <SafeMarkdown text={text} />
        </AlertDescription>
      </div>
      <span className="shrink-0 font-mono text-[10px] opacity-70">
        {formatClock(tsMs)}
      </span>
    </Alert>
  );
}

function EventCard({
  role,
  event,
  text,
  botAvatar,
  botName,
  reviewerAvatar,
  reviewerName,
  isStreaming,
  renderUser,
}: {
  role: Extract<StreamItem, { type: "event" }>["role"];
  event: AttemptEvent;
  text: string;
  botAvatar?: string | null;
  botName?: string;
  reviewerAvatar?: string | null;
  reviewerName?: string;
  isStreaming: boolean;
  renderUser: (text: string, seq: number) => ReactNode;
}) {
  const { t } = useI18n();
  const clock = formatClock(event.ts_ms);

  if (role === "divider") {
    return (
      <MessageDivider>
        {event.title || event.kind} {text} · {clock}
      </MessageDivider>
    );
  }

  if (role === "plan") {
    return (
      <Plan defaultOpen>
        <PlanHeader>
          <div className="min-w-0 flex-1">
            <PlanTitle>{event.title || event.kind}</PlanTitle>
            <PlanDescription>{clock}</PlanDescription>
          </div>
          <PlanTrigger />
        </PlanHeader>
        <PlanContent>
          <SafeMarkdown text={text} />
        </PlanContent>
      </Plan>
    );
  }

  if (role === "review") {
    return (
      <Message from="assistant">
        <MessageAvatar
          variant={reviewerAvatar}
          label={reviewerName}
          size={24}
        />
        <MessageContent>
          <div className="mb-1 flex items-center justify-between gap-2">
            <span className="flex items-center gap-1.5 text-[11px] font-semibold text-accent">
              <ChatText className="h-3.5 w-3.5" />
              {reviewerName} · {t("thread.defaultReviewTitle")}
            </span>
            <span className="font-mono text-[10px] text-fg-subtle">
              {clock}
            </span>
          </div>
          <SafeMarkdown text={text} />
          <MessageActions>
            <MessageCopyAction text={text} />
          </MessageActions>
        </MessageContent>
      </Message>
    );
  }

  if (role === "verify") {
    return (
      <Terminal output={text} status={verifyStatus(text)}>
        <TerminalHeader
          title={t("thread.defaultVerifyTitle")}
          exitCode={parseExitCode(text)}
          meta={clock}
        >
          <TerminalCopyButton />
        </TerminalHeader>
        <TerminalContent />
      </Terminal>
    );
  }

  if (role === "thinking") {
    return (
      <Reasoning isStreaming={isStreaming} startedAtMs={event.ts_ms}>
        <ReasoningTrigger title={t("ai.reasoningDone")} />
        <ReasoningContent>
          <SafeMarkdown text={text} />
        </ReasoningContent>
      </Reasoning>
    );
  }

  if (role === "user") {
    const commandReply = COMMAND_REPLIES[text.trim()];
    return (
      <Message from="user">
        <div className="flex max-w-[85%] flex-col items-end">
          {renderUser(commandReply ? t(commandReply) : text, event.seq)}
          <MessageActions>
            <span className="text-[11px] text-muted-foreground">{clock}</span>
            <MessageCopyAction text={stripAttachmentMarkers(text)} />
          </MessageActions>
        </div>
      </Message>
    );
  }

  return (
    <Message from="assistant">
      <MessageAvatar variant={botAvatar} label={botName} size={24} />
      <MessageContent>
        <div className="mb-1 flex items-center gap-2 text-xs text-muted-foreground">
          <span className="font-semibold text-foreground">
            {botName || event.title || event.kind}
          </span>
          <span className="font-mono normal-case">{clock}</span>
        </div>
        <SafeMarkdown text={text} />
        <MessageActions>
          <MessageCopyAction text={text} />
        </MessageActions>
      </MessageContent>
    </Message>
  );
}

function LogLineCard({ line }: { line: string }) {
  if (line.includes("[review]")) {
    return (
      <div className="break-words rounded-lg border border-accent/35 bg-accent-soft px-3.5 py-2.5 text-xs text-fg">
        <SafeMarkdown text={line} />
      </div>
    );
  }
  if (line.includes("[verify]")) {
    return (
      <Terminal output={line} status={verifyStatus(line)}>
        <TerminalHeader title="[verify]" exitCode={parseExitCode(line)}>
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
  attentionClass,
  changedFilesCount: _changedFilesCount,
  hasToken,
  busy,
  onApprove,
  onReject,
  onVerifyMerge,
  onContinue,
}: {
  item: InboxItem;
  attentionClass: AttentionClass;
  changedFilesCount: number;
  hasToken: boolean;
  busy: boolean;
  onApprove: () => void;
  onReject: () => void;
  onVerifyMerge?: () => void;
  onContinue?: () => void;
}) {
  const { t } = useI18n();
  const att = item.attention;
  const hasApprovalDigest = needsApproval(item);
  const readonlyTip = !hasToken ? t("common.readonlyTooltip") : undefined;
  const body = stripAttentionPrefix(att.summary);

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
        {attentionClass === "permission"
          ? t("thread.permissionTitle")
          : attentionClass === "review"
            ? t("handoff.decisionUnchecked", { bot: t("common.unknown") })
            : humanizeAttentionReason(t, att.reason, attentionClass)}
      </ConfirmationTitle>

      {body && attentionClass !== "incident" && (
        <ConfirmationRequest>
          <SafeMarkdown text={body} />
        </ConfirmationRequest>
      )}
      {/* The text of an incident comes from the kernel and only helps when debugging. */}
      {body && attentionClass === "incident" && (
        <Collapsible>
          <CollapsibleTrigger asChild>
            <Button variant="ghost" size="sm" className="h-6 px-1 text-[11px] text-fg-subtle">
              {t("thread.technicalDetails")}
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="pt-1">
            <ConfirmationRequest>
              <SafeMarkdown text={body} />
            </ConfirmationRequest>
          </CollapsibleContent>
        </Collapsible>
      )}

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
        {onContinue && !hasApprovalDigest && (
          <ConfirmationAction
            variant="success"
            disabled={!hasToken || busy}
            onClick={onContinue}
            tooltip={readonlyTip}
          >
            <CheckCircle className="h-3.5 w-3.5" />
            {t("thread.incidentContinue")}
          </ConfirmationAction>
        )}
        {hasApprovalDigest && (
          <ConfirmationAction
            variant="success"
            disabled={!hasToken || busy}
            onClick={onApprove}
            tooltip={readonlyTip}
          >
            <CheckCircle className="h-3.5 w-3.5" />
            {t("approval.review")}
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
        {onVerifyMerge && !hasApprovalDigest && (
          <ConfirmationAction
            variant="outline"
            disabled={!hasToken || busy}
            onClick={onVerifyMerge}
            tooltip={readonlyTip}
          >
            <GitMerge className="h-3.5 w-3.5" />
            {t("handoff.approveDeliver")}
          </ConfirmationAction>
        )}
      </ConfirmationActions>
    </Confirmation>
  );
}
