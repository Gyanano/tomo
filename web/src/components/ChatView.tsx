import { useMemo, useState } from "react";
import { motion } from "motion/react";
import {
  ArrowRight,
  At,
  CheckCircle,
  FlowArrow,
  GitMerge,
  PencilSimple,
  SpinnerGap,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  BotProfile,
  ChatGroup,
  ChatMessage,
  ChatStateResponse,
  DispatchPlanRecord,
  InboxItem,
  SuperAgentRouterMode,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { getAvailableBots, resolveBotForAttempt } from "@/lib/bots";
import {
  formatRelativeTime,
  humanizeAttemptSummary,
  humanizeTimelineState,
} from "@/lib/humanize";
import {
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptIdsForWorkItem,
  getAttemptMeta,
  getAttemptPendingAttention,
  isAttemptReviewing,
} from "@/lib/selectors";
import { LIVE_EVENT_TRANSITION } from "@/lib/motion";
import { cn, formatClock } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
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
  MessageContent,
  MessageCopyAction,
} from "@/components/ai/message";
import {
  PromptInput,
  PromptInputSubmit,
  PromptInputTextarea,
  PromptInputToolbar,
  PromptInputTools,
} from "@/components/ai/prompt-input";
import {
  ChainOfThought,
  ChainOfThoughtContent,
  ChainOfThoughtHeader,
  ChainOfThoughtStep,
} from "@/components/ai/chain-of-thought";
import {
  Plan,
  PlanContent,
  PlanDescription,
  PlanHeader,
  PlanTitle,
  PlanTrigger,
} from "@/components/ai/plan";
import { Shimmer } from "@/components/ai/shimmer";
import { Suggestion, Suggestions } from "@/components/ai/suggestion";
import {
  ConfirmationAction,
  ConfirmationActions,
} from "@/components/ai/confirmation";

interface ChatViewProps {
  channelId: string;
  chatState: ChatStateResponse | null;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  hasToken: boolean;
  sendingChannels: Record<string, boolean>;
  confirmingIds: Record<number, boolean>;
  busyAction: string | null;
  chatOrgBusy?: boolean;
  onSendMessage: (channelId: string, content: string) => Promise<void>;
  onConfirmDispatch: (messageId: number) => Promise<void>;
  onToggleAutoDispatch: (next: boolean) => void;
  onChangeRouterMode: (mode: SuperAgentRouterMode) => void;
  onEditGroup: (group: ChatGroup) => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
}

export function ChatView({
  channelId,
  chatState,
  views,
  settings,
  hasToken,
  sendingChannels,
  confirmingIds,
  busyAction,
  chatOrgBusy = false,
  onSendMessage,
  onConfirmDispatch,
  onToggleAutoDispatch,
  onChangeRouterMode,
  onEditGroup,
  onOpenWorkItem,
  onApprove,
  onVerifyMerge,
}: ChatViewProps) {
  const { t } = useI18n();
  // Per-channel draft state (F-20) so switching channels never leaks drafts.
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [mentionOpen, setMentionOpen] = useState(false);

  const draft = drafts[channelId] ?? "";
  const sending = Boolean(sendingChannels[channelId]);

  const setDraftForChannel = (
    cid: string,
    updater: string | ((prev: string) => string),
  ) => {
    setDrafts((prev) => {
      const current = prev[cid] ?? "";
      const next = typeof updater === "function" ? updater(current) : updater;
      if (next === current) return prev;
      return { ...prev, [cid]: next };
    });
  };

  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const enabledBots = useMemo(
    () => allBots.filter((b) => b.enabled),
    [allBots],
  );
  const botById = useMemo(
    () => new Map(allBots.map((b) => [b.id, b])),
    [allBots],
  );

  const isSuperAgent = channelId === "superagent";
  const isGroup = channelId.startsWith("group:");
  const isBotDm = channelId.startsWith("bot:");

  const activeGroup = useMemo(
    () =>
      isGroup
        ? chatState?.chat_groups.find(
            (g) => `group:${g.id}` === channelId,
          ) ?? null
        : null,
    [isGroup, chatState, channelId],
  );

  const groupMembers = useMemo<BotProfile[]>(
    () =>
      activeGroup
        ? (activeGroup.member_bot_ids ?? [])
            .map((id) => botById.get(id))
            .filter((b): b is BotProfile => Boolean(b))
        : [],
    [activeGroup, botById],
  );

  const activeBot = useMemo(
    () => (isBotDm ? botById.get(channelId.slice(4)) ?? null : null),
    [isBotDm, botById, channelId],
  );

  const messages = chatState?.messages[channelId] ?? [];
  const autoDispatch = chatState?.superagent_auto_dispatch ?? false;
  const routerMode: SuperAgentRouterMode =
    chatState?.superagent_router_mode ?? "auto";

  const handleSubmit = async () => {
    const cid = channelId;
    const text = (drafts[cid] ?? "").trim();
    if (!text || !hasToken || sendingChannels[cid]) return;
    setDraftForChannel(cid, "");
    setMentionOpen(false);
    await onSendMessage(cid, text);
  };

  const insertMention = (bot: BotProfile) => {
    setDraftForChannel(channelId, (prev) => {
      const spacer = prev.length > 0 && !/\s$/.test(prev) ? " " : "";
      return `${prev}${spacer}@${bot.name} `;
    });
    setMentionOpen(false);
  };

  const mentionCandidates =
    isGroup && groupMembers.length > 0 ? groupMembers : enabledBots;

  const placeholder = isSuperAgent
    ? t("chat.composerPlaceholderSuper")
    : isGroup
      ? t("chat.composerPlaceholderGroup")
      : t("chat.composerPlaceholderBot", { name: activeBot?.name ?? "Bot" });

  const starterSuggestions = [
    t("chat.suggest1"),
    t("chat.suggest2"),
    t("chat.suggest3"),
  ];

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-bg-base">
      {/* Header */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-bg-surface px-4 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          {isSuperAgent ? (
            <>
              <TomoLogo size={28} />
              <div className="min-w-0">
                <div className="truncate text-sm font-semibold text-fg">
                  {t("chat.superagentTitle")}
                </div>
                <div className="truncate text-[11px] text-fg-muted">
                  {autoDispatch
                    ? t("chat.superagentSubtitleAuto")
                    : t("chat.superagentSubtitleManual")}
                </div>
              </div>
            </>
          ) : isGroup && activeGroup ? (
            <>
              <GroupAvatarMosaic bots={groupMembers} size={28} />
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="truncate text-sm font-semibold text-fg">
                    {activeGroup.name}
                  </span>
                  <Badge variant="neutral" className="text-[10px]">
                    {t("chat.membersCount", { count: groupMembers.length })}
                  </Badge>
                </div>
                {activeGroup.description && (
                  <div className="truncate text-[11px] text-fg-muted">
                    {activeGroup.description}
                  </div>
                )}
              </div>
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={chatOrgBusy}
                onClick={() => onEditGroup(activeGroup)}
                aria-label={t("chat.editGroup")}
              >
                <PencilSimple className="h-3.5 w-3.5" />
              </Button>
            </>
          ) : (
            <>
              <BotAvatar variant={activeBot?.avatar} size={28} />
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="truncate text-sm font-semibold text-fg">
                    {activeBot?.name ?? channelId.slice(4)}
                  </span>
                  {activeBot?.role && (
                    <Badge variant="neutral" className="text-[10px]">
                      {activeBot.role}
                    </Badge>
                  )}
                </div>
                {activeBot?.persona_prompt && (
                  <div className="max-w-md truncate text-[11px] text-fg-muted">
                    {activeBot.persona_prompt}
                  </div>
                )}
              </div>
            </>
          )}
        </div>

        {/* Right dispatch controls */}
        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex items-center gap-1.5 rounded-md border border-border bg-bg-elevated px-2 py-1 text-[11px]">
            <span className="text-fg-muted">{t("chat.autoDispatch")}</span>
            <Switch
              checked={autoDispatch}
              disabled={!hasToken || chatOrgBusy}
              onCheckedChange={onToggleAutoDispatch}
              aria-label={t("chat.autoDispatch")}
            />
          </div>

          <div className="inline-flex items-center rounded-md border border-border bg-bg-base p-0.5 text-[11px]">
            {(["auto", "rule_only"] as const).map((mode) => {
              const active = routerMode === mode;
              return (
                <button
                  key={mode}
                  type="button"
                  disabled={!hasToken || chatOrgBusy}
                  onClick={() => onChangeRouterMode(mode)}
                  className={cn(
                    "press-scale rounded px-2 py-0.5 font-medium whitespace-nowrap disabled:opacity-45",
                    active
                      ? "border border-border-strong bg-bg-elevated text-fg"
                      : "border border-transparent text-fg-muted hover:text-fg",
                  )}
                >
                  {mode === "auto"
                    ? t("chat.routerHybrid")
                    : t("chat.routerRule")}
                </button>
              );
            })}
          </div>
        </div>
      </header>

      {/* Stream */}
      <Conversation itemCount={messages.length} autoStick>
        <ConversationContent key={channelId}>
          {messages.length === 0 ? (
            <ConversationEmptyState
              icon={
                isSuperAgent ? (
                  <TomoLogo size={40} />
                ) : isGroup ? (
                  <GroupAvatarMosaic bots={groupMembers} size={40} />
                ) : (
                  <BotAvatar variant={activeBot?.avatar} size={40} />
                )
              }
              title={
                isSuperAgent
                  ? t("chat.emptySuperTitle")
                  : isGroup
                    ? activeGroup?.name ?? t("chat.groupsSection")
                    : activeBot?.name ?? "Bot"
              }
              description={
                isSuperAgent
                  ? t("chat.emptySuperDesc")
                  : isGroup
                    ? t("chat.emptyGroupDesc")
                    : t("chat.emptyBotDesc", { name: activeBot?.name ?? "Bot" })
              }
            />
          ) : (
            messages.map((msg) => (
              <motion.div
                key={msg.id}
                initial={{ opacity: 0, y: 5 }}
                animate={{ opacity: 1, y: 0 }}
                transition={LIVE_EVENT_TRANSITION}
              >
                <ChatMessageRow
                  message={msg}
                  views={views}
                  settings={settings}
                  botById={botById}
                  hasToken={hasToken}
                  confirming={Boolean(confirmingIds[msg.id])}
                  busyAction={busyAction}
                  onConfirmDispatch={() => void onConfirmDispatch(msg.id)}
                  onOpenWorkItem={onOpenWorkItem}
                  onApprove={onApprove}
                  onVerifyMerge={onVerifyMerge}
                />
              </motion.div>
            ))
          )}

          {sending && (
            <div className="flex items-center gap-2 px-1 text-xs text-fg-muted">
              <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
              <Shimmer active>{t("chat.denoisedIntent")}</Shimmer>
            </div>
          )}
        </ConversationContent>
        <ConversationScrollButton />
      </Conversation>

      {/* Omni-Composer */}
      <div className="shrink-0 border-t border-border bg-bg-surface px-4 py-3">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-2">
          {messages.length === 0 && !draft.trim() && (
            <Suggestions>
              {starterSuggestions.map((s) => (
                <Suggestion
                  key={s}
                  suggestion={s}
                  onClick={(val) => setDraftForChannel(channelId, val)}
                />
              ))}
            </Suggestions>
          )}

          <PromptInput onSubmit={() => void handleSubmit()}>
            <PromptInputTextarea
              value={draft}
              onChange={(e) => setDraftForChannel(channelId, e.target.value)}
              onSubmitShortcut={() => void handleSubmit()}
              disabled={!hasToken || sending}
              placeholder={
                !hasToken ? t("common.readonlyTooltip") : placeholder
              }
            />
            <PromptInputToolbar>
              <PromptInputTools>
                <Popover open={mentionOpen} onOpenChange={setMentionOpen}>
                  <PopoverTrigger asChild>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      className="h-7 w-7"
                      disabled={!hasToken || mentionCandidates.length === 0}
                      aria-label={t("chat.mentionButton")}
                      title={t("chat.mentionButton")}
                    >
                      <At className="h-3.5 w-3.5" />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent align="start" side="top" className="w-56 p-1">
                    {mentionCandidates.map((bot) => (
                      <button
                        key={bot.id}
                        type="button"
                        onClick={() => insertMention(bot)}
                        className="press-scale flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-fg hover:bg-bg-hover"
                      >
                        <BotAvatar variant={bot.avatar} size={20} />
                        <span className="font-medium">{bot.name}</span>
                        <span className="ml-auto truncate text-[10px] text-fg-subtle">
                          {bot.role}
                        </span>
                      </button>
                    ))}
                  </PopoverContent>
                </Popover>
              </PromptInputTools>

              <PromptInputSubmit
                status={sending ? "submitted" : "ready"}
                locked={!hasToken}
                disabled={!hasToken || !draft.trim() || sending}
                ariaLabel={t("chat.navTab")}
              />
            </PromptInputToolbar>
          </PromptInput>
        </div>
      </div>
    </div>
  );
}

function ChatMessageRow({
  message,
  views,
  settings,
  botById,
  hasToken,
  confirming,
  busyAction,
  onConfirmDispatch,
  onOpenWorkItem,
  onApprove,
  onVerifyMerge,
}: {
  message: ChatMessage;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  botById: Map<string, BotProfile>;
  hasToken: boolean;
  confirming: boolean;
  busyAction: string | null;
  onConfirmDispatch: () => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
}) {
  const { t } = useI18n();
  const isUser = message.role === "user";
  const isSuper = message.role === "superagent";
  const relTime =
    formatRelativeTime(message.created_at_ms, t) ||
    formatClock(message.created_at_ms);

  const senderBot = message.bot_id ? botById.get(message.bot_id) ?? null : null;

  const linkedIds = useMemo(() => {
    const set = new Set<number>(message.linked_work_item_ids ?? []);
    for (const step of message.dispatch?.steps ?? []) {
      if (typeof step.work_item_id === "number") {
        set.add(step.work_item_id);
      }
    }
    return Array.from(set);
  }, [message]);

  return (
    <Message from={isUser ? "user" : "assistant"}>
      {!isUser &&
        (isSuper ? (
          <div className="mt-0.5 shrink-0">
            <TomoLogo size={24} />
          </div>
        ) : (
          <MessageAvatar
            variant={senderBot?.avatar}
            label={message.author_name || senderBot?.name || "Bot"}
            size={24}
          />
        ))}

      <div
        className={cn(
          "flex min-w-0 max-w-full flex-1 flex-col gap-2",
          isUser && "items-end",
        )}
      >
        <MessageContent
          from={isUser ? "user" : "assistant"}
          className={cn(isUser ? "max-w-[85%]" : "w-full")}
        >
          <div className="mb-1 flex items-center justify-between gap-2 text-[10px] text-fg-subtle">
            <span className="font-semibold text-fg-muted">
              {isUser
                ? message.author_name || "You"
                : isSuper
                  ? message.author_name || t("chat.superagentTitle")
                  : message.author_name || senderBot?.name || "Bot"}
            </span>
            {relTime && (
              <span className="font-mono tabular-nums">{relTime}</span>
            )}
          </div>

          <MessageContent
            from={isUser ? "user" : "assistant"}
            text={message.content}
            className="border-0 bg-transparent p-0"
          />

          <MessageActions>
            <MessageCopyAction text={message.content} />
          </MessageActions>
        </MessageContent>

        {/* Inline SuperAgent Dispatch Plan card (F-02 exact schema) */}
        {message.dispatch && (
          <DispatchPlanCard
            plan={message.dispatch}
            botById={botById}
            pendingConfirmation={Boolean(message.pending_confirmation)}
            hasToken={hasToken}
            confirming={confirming}
            onConfirm={onConfirmDispatch}
          />
        )}

        {/* Embedded Live WorkItem Cards */}
        {linkedIds.length > 0 && (
          <div className="flex w-full flex-col gap-1.5">
            {linkedIds.map((wiId) => (
              <LinkedWorkItemCard
                key={wiId}
                workItemId={wiId}
                views={views}
                settings={settings}
                hasToken={hasToken}
                busyAction={busyAction}
                onOpen={(aid) => onOpenWorkItem(wiId, aid)}
                onApprove={onApprove}
                onVerifyMerge={onVerifyMerge}
              />
            ))}
          </div>
        )}
      </div>
    </Message>
  );
}

function DispatchPlanCard({
  plan,
  botById,
  pendingConfirmation,
  hasToken,
  confirming,
  onConfirm,
}: {
  plan: DispatchPlanRecord;
  botById: Map<string, BotProfile>;
  pendingConfirmation: boolean;
  hasToken: boolean;
  confirming: boolean;
  onConfirm: () => void;
}) {
  const { t } = useI18n();
  const modeLabel =
    plan.mode === "direct_reply"
      ? t("chat.modeDirectReply")
      : plan.mode === "merge_followup"
        ? t("chat.modeFollowup")
        : plan.mode === "split_dag"
          ? t("chat.modeMultiBotDag")
          : t("chat.modeSingleTask");

  const engineLabel =
    plan.router_engine === "rule" ? t("chat.engineRule") : t("chat.engineLlm");

  const steps = plan.steps ?? [];
  const allDispatched =
    steps.length > 0 && steps.every((s) => s.status === "dispatched");

  return (
    <Plan defaultOpen={pendingConfirmation || steps.length > 0} className="w-full">
      <PlanHeader>
        <div className="min-w-0 flex-1">
          <PlanTitle>{t("chat.denoisedIntent")}</PlanTitle>
          <PlanDescription>
            {plan.denoised_summary || plan.rationale || modeLabel}
          </PlanDescription>
          <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
            <Badge variant="neutral" className="text-[10px]">
              <FlowArrow className="h-3 w-3" />
              {modeLabel}
            </Badge>
            <Badge variant="neutral" className="text-[10px]">
              {engineLabel}
            </Badge>
            {pendingConfirmation ? (
              <Badge variant="warn" className="text-[10px]">
                {t("chat.awaitingConfirm")}
              </Badge>
            ) : allDispatched ? (
              <Badge variant="ok" className="text-[10px]">
                {t("chat.dispatchedBadge")}
              </Badge>
            ) : null}
          </div>
        </div>
        <PlanTrigger />
      </PlanHeader>

      <PlanContent className="flex flex-col gap-2.5">
        {steps.length > 0 && (
          <ChainOfThought defaultOpen>
            <ChainOfThoughtHeader>
              <span>{t("ai.cotHeader", { count: steps.length })}</span>
            </ChainOfThoughtHeader>
            <ChainOfThoughtContent>
              {steps.map((step) => {
                const bot = botById.get(step.bot_id);
                const labelName = step.bot_name || bot?.name || step.bot_id;
                const status =
                  step.status === "dispatched"
                    ? "complete"
                    : step.status === "failed"
                      ? "pending"
                      : pendingConfirmation
                        ? "pending"
                        : "active";
                const desc = step.error
                  ? step.error
                  : step.work_item_id !== null
                    ? `#${step.work_item_id}${step.attempt_id !== null ? ` / #${step.attempt_id}` : ""}`
                    : step.target_attempt_id !== null
                      ? `#${step.target_attempt_id}`
                      : step.driver;
                return (
                  <ChainOfThoughtStep
                    key={step.step_index}
                    status={status}
                    label={`${step.step_index + 1}. ${step.title} (${labelName})`}
                    description={desc}
                  />
                );
              })}
            </ChainOfThoughtContent>
          </ChainOfThought>
        )}

        {pendingConfirmation && (
          <div className="flex items-center justify-end">
            <Button
              variant="default"
              size="sm"
              disabled={!hasToken || confirming}
              onClick={onConfirm}
            >
              {confirming && (
                <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
              )}
              {confirming
                ? t("chat.confirmingDispatch")
                : t("chat.confirmDispatch")}
            </Button>
          </div>
        )}
      </PlanContent>
    </Plan>
  );
}

function LinkedWorkItemCard({
  workItemId,
  views,
  settings,
  hasToken,
  busyAction,
  onOpen,
  onApprove,
  onVerifyMerge,
}: {
  workItemId: number;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  hasToken: boolean;
  busyAction: string | null;
  onOpen: (attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
}) {
  const { t } = useI18n();
  const wi = views?.diffs.work_items[String(workItemId)];
  const attemptIds = getAttemptIdsForWorkItem(views, workItemId);
  const activeAid =
    wi?.winner_attempt_id ?? attemptIds[attemptIds.length - 1] ?? undefined;
  const diff =
    activeAid !== undefined ? getAttemptDiff(views, activeAid) : null;
  const meta =
    activeAid !== undefined ? getAttemptMeta(views, activeAid) : null;
  const driverState =
    activeAid !== undefined
      ? getAttemptDriverState(views, activeAid)
      : "Unknown";
  const isReviewing =
    activeAid !== undefined ? isAttemptReviewing(views, activeAid) : false;
  const bot =
    activeAid !== undefined
      ? resolveBotForAttempt(views, settings, activeAid)
      : null;

  // F-14: Strict gating for Approve (must be blocking AND have request_id).
  const pendingAttention =
    activeAid !== undefined
      ? getAttemptPendingAttention(views, activeAid)
      : [];
  const approvableAttention =
    pendingAttention.find(
      (item) =>
        item.attention.blocking &&
        item.attention.request_id !== undefined &&
        item.attention.request_id !== null,
    ) ?? null;

  const attStateNorm = (diff?.state ?? wi?.state ?? "")
    .trim()
    .toLowerCase()
    .replace(/[\s_-]+/g, "");
  const isRunning =
    driverState === "Running" ||
    attStateNorm === "executing" ||
    attStateNorm === "running" ||
    attStateNorm === "verifying" ||
    attStateNorm === "integrating";
  const isDone =
    attStateNorm === "integrated" || attStateNorm === "succeeded";
  const isFailed = attStateNorm === "failed";

  // F-14: Strict gating for Verify & Merge (mergeable state AND verify recipe configured).
  const hasVerifyRecipe = Boolean(
    meta?.verify_program?.trim() || settings?.default_verify_program?.trim(),
  );
  const isMergeableState =
    attStateNorm === "readytomerge" ||
    attStateNorm === "candidateready" ||
    attStateNorm === "waitinghuman";
  const canVerifyMerge =
    activeAid !== undefined &&
    !isRunning &&
    !isReviewing &&
    !approvableAttention &&
    isMergeableState &&
    hasVerifyRecipe;

  const spoken = humanizeAttemptSummary(t, {
    state: diff?.state ?? wi?.state ?? "Queued",
    driverState,
    verifyOutcome: diff?.verify_outcome ?? "None",
    isReviewing,
    hasReviewEvent: false,
    needsAttention: Boolean(approvableAttention),
  });

  return (
    <div className="flex flex-col gap-2 rounded-lg border border-border bg-bg-surface p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          {bot && <BotAvatar variant={bot.avatar} size={20} />}
          <span className="font-mono text-[11px] text-fg-subtle">
            #{workItemId}
          </span>
          <span className="truncate text-xs font-semibold text-fg">
            {wi?.title ?? t("thread.workItemFallback", { id: workItemId })}
          </span>
          {wi?.state && (
            <Badge
              variant={
                isDone
                  ? "ok"
                  : isFailed
                    ? "danger"
                    : approvableAttention
                      ? "warn"
                      : "neutral"
              }
            >
              {humanizeTimelineState(t, wi.state)}
            </Badge>
          )}
        </div>

        <Button
          variant="outline"
          size="sm"
          onClick={() => onOpen(activeAid)}
        >
          <span>{t("chat.openWorkItem")}</span>
          <ArrowRight className="h-3.5 w-3.5" />
        </Button>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-fg-muted">
        <span className="flex items-center gap-1.5">
          {approvableAttention ? (
            <WarningCircle
              className="h-3.5 w-3.5 shrink-0 text-status-warn"
              weight="fill"
            />
          ) : isDone ? (
            <CheckCircle
              className="h-3.5 w-3.5 shrink-0 text-status-ok"
              weight="fill"
            />
          ) : isRunning ? (
            <SpinnerGap className="h-3.5 w-3.5 shrink-0 animate-spin text-fg-muted" />
          ) : null}
          <span>{spoken.text}</span>
        </span>
        {diff && diff.changed_paths.length > 0 && (
          <span className="font-mono text-[10px] text-fg-subtle">
            {t("inbox.filesChanged", { count: diff.changed_paths.length })}
          </span>
        )}
      </div>

      {(approvableAttention || canVerifyMerge) && (
        <ConfirmationActions>
          {approvableAttention && (
            <ConfirmationAction
              variant="success"
              disabled={!hasToken || busyAction !== null}
              onClick={() => onApprove(approvableAttention)}
            >
              <CheckCircle className="h-3.5 w-3.5" />
              {t("inbox.approveContinue")}
            </ConfirmationAction>
          )}
          {canVerifyMerge && activeAid !== undefined && (
            <ConfirmationAction
              variant="outline"
              disabled={!hasToken || busyAction !== null}
              onClick={() => onVerifyMerge(activeAid)}
            >
              <GitMerge className="h-3.5 w-3.5" />
              {t("inbox.verifyMergeAction")}
            </ConfirmationAction>
          )}
        </ConfirmationActions>
      )}
    </div>
  );
}
