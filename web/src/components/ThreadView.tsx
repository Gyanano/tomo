import { useEffect, useRef, useState } from "react";
import {
  ArrowUp,
  CaretDown,
  CaretRight,
  CheckCircle,
  Code,
  GitDiff,
  GitMerge,
  Lock,
  ShieldCheck,
  ShieldWarning,
  SpinnerGap,
  StopCircle,
  TerminalWindow,
  WarningCircle,
  XCircle,
} from "@phosphor-icons/react";
import type { AttemptEvent, InboxItem, ViewsSnapshot } from "@/lib/types";
import { translateDriver, translateState, useI18n } from "@/lib/i18n";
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
import {
  cn,
  formatClock,
  formatElapsed,
  stateTone,
} from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Textarea } from "@/components/ui/textarea";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";
import type { RejectTarget } from "./RejectDialog";

interface ThreadViewProps {
  views: ViewsSnapshot | null;
  workItemId: number;
  selectedAttemptId: number | null;
  hasToken: boolean;
  inspectorOpen: boolean;
  busyAction: string | null;
  onSelectAttempt: (attemptId: number) => void;
  onToggleInspector: () => void;
  onFollowUp: (attemptId: number, prompt: string) => Promise<void>;
  onReview: (attemptId: number, reviewerDriver: string) => void;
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
  workItemId,
  selectedAttemptId,
  hasToken,
  inspectorOpen,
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
  const endRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);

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
        : attemptIds[attemptIds.length - 1] ?? null;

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
      ? views?.attempt_logs[String(activeAttemptId)] ?? []
      : [];
  const isAttemptTerminal = diff ? isTerminalState(diff.state) : false;
  const pendingAttention =
    activeAttemptId !== null && !isAttemptTerminal
      ? getAttemptPendingAttention(views, activeAttemptId)
      : [];

  useEffect(() => {
    if (!isRunning) return;
    endRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [isRunning, events.length, rawLogs.length]);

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
    setFollowUp("");
    await onFollowUp(activeAttemptId, text);
  };

  const disabledReason = !hasToken ? t("common.readonlyTooltip") : undefined;

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-bg-base">
      {/* Header */}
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
                {t("thread.running")}
              </Badge>
            )}
            {isReviewing && (
              <Badge variant="accent">
                <SpinnerGap className="h-3 w-3 animate-spin" />
                {t("thread.reviewing")}
              </Badge>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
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
                  <DropdownMenuContent align="end">
                    <DropdownMenuItem
                      onSelect={() => onReview(activeAttemptId, "claude")}
                    >
                      {t("thread.reviewWithClaude")}
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      onSelect={() => onReview(activeAttemptId, "codex")}
                    >
                      {t("thread.reviewWithCodex")}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>

                <Tip
                  label={
                    disabledReason ??
                    (isReviewing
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
                      disabled={!hasToken || isBusy || busyAction !== null}
                      onClick={() => onVerifyMerge(activeAttemptId)}
                    >
                      <GitMerge className="h-3.5 w-3.5" />
                      {busyAction === `verify-${activeAttemptId}`
                        ? t("thread.verifying")
                        : t("thread.verifyAndMerge")}
                    </Button>
                  </span>
                </Tip>

                <Tip label={disabledReason ?? t("thread.abortTooltip")}>
                  <span>
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={!hasToken || busyAction !== null}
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

        {/* Attempt switcher tabs */}
        {attemptIds.length > 0 && (
          <div className="flex items-center justify-between gap-2 overflow-x-auto thin-scroll">
            <div className="flex items-center gap-1">
              {attemptIds.map((aid) => {
                const aDriver = getAttemptDriver(views, aid);
                const aRun = getAttemptDriverState(views, aid) === "Running";
                const aReview = isAttemptReviewing(views, aid);
                const aSelected = aid === activeAttemptId;
                const isWinner = wiDiff?.winner_attempt_id === aid;
                return (
                  <button
                    key={aid}
                    type="button"
                    onClick={() => onSelectAttempt(aid)}
                    className={cn(
                      "inline-flex items-center gap-1.5 whitespace-nowrap rounded-md border px-2.5 py-1 text-[11px] font-medium transition-colors",
                      aSelected
                        ? "border-accent/50 bg-accent-soft text-fg"
                        : "border-border bg-bg-elevated text-fg-muted hover:border-border-strong hover:text-fg",
                    )}
                  >
                    {(aRun || aReview) && (
                      <SpinnerGap className="h-3 w-3 animate-spin text-accent" />
                    )}
                    <span className="font-mono">
                      {t("thread.attemptTab", { id: aid })}
                    </span>
                    <span className="text-fg-subtle">({aDriver})</span>
                    {aReview && (
                      <Badge variant="accent">{t("thread.reviewingTag")}</Badge>
                    )}
                    {isWinner && (
                      <Badge variant="ok">{t("thread.winnerTag")}</Badge>
                    )}
                  </button>
                );
              })}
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

      {/* Event stream */}
      <ScrollArea viewportRef={viewportRef} className="min-h-0 flex-1">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-3 px-4 py-5">
          {activeAttemptId === null ? (
            <div className="rounded-lg border border-border bg-bg-surface p-6 text-center text-xs text-fg-subtle">
              {t("thread.noAttempts")}
            </div>
          ) : (
            <>
              {/* Prompt card */}
              {meta?.prompt && (
                <div className="rounded-lg border border-border-strong bg-bg-surface p-4">
                  <div className="mb-1.5 flex items-center justify-between gap-2 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                    <span>{t("thread.prompt")}</span>
                    <span className="font-mono font-normal normal-case">
                      {translateDriver(t, driver)} / {meta.sandbox_tier}
                    </span>
                  </div>
                  <div className="whitespace-pre-wrap break-words text-[13px] leading-relaxed text-fg">
                    {meta.prompt}
                  </div>
                </div>
              )}

              {/* Verify outcome banner */}
              {diff &&
                diff.verify_outcome &&
                diff.verify_outcome.toLowerCase() !== "none" &&
                diff.verify_outcome.toLowerCase() !== "notrun" && (
                  <div
                    className={cn(
                      "flex items-center justify-between gap-3 rounded-lg border px-4 py-2.5 text-xs",
                      stateTone(diff.verify_outcome) === "ok" &&
                        "border-status-ok/35 bg-status-ok-soft text-status-ok",
                      stateTone(diff.verify_outcome) === "danger" &&
                        "border-status-danger/35 bg-status-danger-soft text-status-danger",
                      stateTone(diff.verify_outcome) === "warn" &&
                        "border-status-warn/35 bg-status-warn-soft text-status-warn",
                      (stateTone(diff.verify_outcome) === "info" ||
                        stateTone(diff.verify_outcome) === "neutral") &&
                        "border-border-strong bg-bg-surface text-fg",
                    )}
                  >
                    <span className="flex items-center gap-2 font-medium">
                      <ShieldCheck className="h-4 w-4 shrink-0" />
                      {t("thread.verificationLabel", {
                        outcome: translateState(t, diff.verify_outcome),
                      })}
                    </span>
                    <span className="font-mono text-[11px] opacity-80">
                      {t("thread.changedCount", {
                        count: diff.changed_paths.length,
                      })}
                    </span>
                  </div>
                )}

              {/* Structured events or log fallback */}
              {events.length > 0 ? (
                events.map((ev) => (
                  <EventCard key={`${ev.seq}-${ev.ts_ms}`} event={ev} />
                ))
              ) : rawLogs.length > 0 ? (
                rawLogs.map((line, i) => <LogLineCard key={i} line={line} />)
              ) : (
                <div className="rounded-lg border border-border bg-bg-surface p-6 text-center text-xs text-fg-subtle">
                  {isRunning
                    ? t("thread.waitingForOutput")
                    : t("thread.noEvents")}
                </div>
              )}

              {/* Inline pending attention / approval cards */}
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

              <div ref={endRef} />
            </>
          )}
        </div>
      </ScrollArea>

      {/* Follow-up composer */}
      {activeAttemptId !== null && (
        <div className="border-t border-border bg-bg-surface px-4 py-3">
          <div className="mx-auto w-full max-w-3xl">
            <div
              className={cn(
                "flex items-end gap-2 rounded-lg border bg-bg-elevated p-2 transition-colors",
                isRunning
                  ? "border-accent/35"
                  : "border-border focus-within:border-accent",
              )}
            >
              <Textarea
                value={followUp}
                onChange={(e) => setFollowUp(e.target.value)}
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
                rows={1}
                className="max-h-36 min-h-[36px] flex-1 border-transparent bg-transparent px-1.5 py-1.5 text-[13px] focus-visible:border-transparent focus-visible:ring-0"
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    void handleSendFollowUp();
                  }
                }}
              />
              <Tip
                label={
                  !hasToken
                    ? t("common.readonlyTooltip")
                    : isReviewing
                      ? t("thread.followUpReviewing")
                      : isRunning
                        ? t("thread.followUpRunning")
                        : t("thread.followUpSendTooltip")
                }
              >
                <span>
                  <Button
                    variant="default"
                    size="icon"
                    disabled={
                      !hasToken ||
                      isBusy ||
                      !followUp.trim() ||
                      busyAction !== null
                    }
                    onClick={() => void handleSendFollowUp()}
                    aria-label={t("thread.followUpAria")}
                  >
                    {isBusy ? (
                      <SpinnerGap className="h-4 w-4 animate-spin" />
                    ) : !hasToken ? (
                      <Lock className="h-4 w-4" />
                    ) : (
                      <ArrowUp className="h-4 w-4" weight="bold" />
                    )}
                  </Button>
                </span>
              </Tip>
            </div>
            <div className="mt-1.5 flex items-center justify-between px-1 text-[10px] text-fg-subtle">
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
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function EventCard({ event }: { event: AttemptEvent }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const k = event.kind.toLowerCase();
  const titleLower = event.title.toLowerCase();

  const isReview = k.includes("review") || titleLower.startsWith("[review]");
  const isVerify = k.includes("verify") || titleLower.startsWith("[verify]");
  const isUser = k.includes("user") || k.includes("prompt");
  const isTool =
    k.includes("tool") ||
    k.includes("cmd") ||
    k.includes("command") ||
    k.includes("file") ||
    k.includes("think") ||
    k.includes("exec");

  if (isReview) {
    return (
      <div className="rounded-lg border border-accent/35 bg-accent-soft p-3.5">
        <div className="mb-1 flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-[11px] font-semibold text-accent">
            <CheckCircle className="h-3.5 w-3.5" />
            {event.title || t("thread.defaultReviewTitle")}
          </span>
          <span className="font-mono text-[10px] text-fg-subtle">
            {formatClock(event.ts_ms)}
          </span>
        </div>
        <div className="whitespace-pre-wrap break-words text-xs leading-relaxed text-fg">
          {event.detail}
        </div>
      </div>
    );
  }

  if (isVerify) {
    const fail =
      event.detail.toLowerCase().includes("fail") ||
      event.title.toLowerCase().includes("fail");
    return (
      <div
        className={cn(
          "rounded-lg border p-3.5",
          fail
            ? "border-status-danger/35 bg-status-danger-soft"
            : "border-status-ok/35 bg-status-ok-soft",
        )}
      >
        <div className="mb-1 flex items-center justify-between gap-2">
          <span
            className={cn(
              "flex items-center gap-1.5 text-[11px] font-semibold",
              fail ? "text-status-danger" : "text-status-ok",
            )}
          >
            {fail ? (
              <XCircle className="h-3.5 w-3.5" />
            ) : (
              <ShieldCheck className="h-3.5 w-3.5" />
            )}
            {event.title || t("thread.defaultVerifyTitle")}
          </span>
          <span className="font-mono text-[10px] text-fg-subtle">
            {formatClock(event.ts_ms)}
          </span>
        </div>
        <pre className="whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-fg">
          {event.detail}
        </pre>
      </div>
    );
  }

  if (isTool) {
    return (
      <Collapsible open={open} onOpenChange={setOpen}>
        <div className="overflow-hidden rounded-md border border-border bg-bg-surface">
          <CollapsibleTrigger asChild>
            <button
              type="button"
              className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[11px] transition-colors hover:bg-bg-hover"
            >
              <span className="flex min-w-0 items-center gap-2">
                {open ? (
                  <CaretDown className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                ) : (
                  <CaretRight className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                )}
                <TerminalWindow className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                <span className="truncate font-mono text-fg">
                  {event.title || event.kind}
                </span>
              </span>
              <span className="shrink-0 font-mono text-[10px] text-fg-subtle">
                {formatClock(event.ts_ms)}
              </span>
            </button>
          </CollapsibleTrigger>
          <CollapsibleContent>
            {event.detail && (
              <pre className="max-h-72 overflow-y-auto whitespace-pre-wrap break-words border-t border-border bg-bg-base p-3 font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll">
                {event.detail}
              </pre>
            )}
          </CollapsibleContent>
        </div>
      </Collapsible>
    );
  }

  return (
    <div
      className={cn(
        "rounded-lg border p-3.5",
        isUser
          ? "border-border-strong bg-bg-elevated"
          : "border-border bg-bg-surface",
      )}
    >
      <div className="mb-1 flex items-center justify-between gap-2 text-[10px] uppercase tracking-wider text-fg-subtle">
        <span className="font-semibold">{event.title || event.kind}</span>
        <span className="font-mono normal-case">
          {formatClock(event.ts_ms)}
        </span>
      </div>
      <div className="whitespace-pre-wrap break-words text-[13px] leading-relaxed text-fg">
        {event.detail}
      </div>
    </div>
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
      <div className="whitespace-pre-wrap break-words rounded-lg border border-status-ok/35 bg-status-ok-soft px-3.5 py-2.5 font-mono text-[11px] text-fg">
        {line}
      </div>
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
    <div className="rounded-lg border border-status-warn/45 bg-status-warn-soft p-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 items-start gap-2">
          <WarningCircle className="mt-0.5 h-4 w-4 shrink-0 text-status-warn" />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs font-semibold text-fg">
                {t("thread.attentionTitle", { reason: att.reason })}
              </span>
              {att.blocking && (
                <Badge variant="warn">{t("thread.blocking")}</Badge>
              )}
            </div>
            <p className="mt-1 break-words text-xs text-fg-muted">
              {att.summary}
            </p>
          </div>
        </div>
      </div>

      {att.protected_paths.length > 0 && (
        <div className="mt-3 flex flex-col gap-1 rounded-md border border-status-warn/25 bg-bg-base/70 p-2.5">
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

      <div className="mt-3 flex flex-wrap items-center gap-2">
        {hasApprovalDigest && (
          <Tip label={readonlyTip}>
            <span>
              <Button
                variant="success"
                size="sm"
                disabled={!hasToken || busy}
                onClick={onApprove}
              >
                <CheckCircle className="h-3.5 w-3.5" />
                {t("thread.approve")}
              </Button>
            </span>
          </Tip>
        )}
        <Tip label={readonlyTip}>
          <span>
            <Button
              variant="danger"
              size="sm"
              disabled={!hasToken || busy}
              onClick={onReject}
            >
              <XCircle className="h-3.5 w-3.5" />
              {t("thread.reject")}
            </Button>
          </span>
        </Tip>
        {typeof att.attempt_id === "number" && (
          <Tip label={readonlyTip}>
            <span>
              <Button
                variant="outline"
                size="sm"
                disabled={!hasToken || busy}
                onClick={onVerifyMerge}
              >
                <GitMerge className="h-3.5 w-3.5" />
                {t("thread.verifyAndMerge")}
              </Button>
            </span>
          </Tip>
        )}
      </div>
    </div>
  );
}
