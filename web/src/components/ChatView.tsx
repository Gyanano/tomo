import {
  memo,
  useDeferredValue,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { motion } from "motion/react";
import {
  Archive,
  ArrowUp,
  Plus,
  CaretDown,
  CheckCircle,
  Command,
  DotsThree,
  FlowArrow,
  GitMerge,
  PencilSimple,
  Play,
  PlugCharging,
  Sparkle,
  SpinnerGap,
  Terminal,
  Trash,
  UploadSimple,
  WarningCircle,
  X,
} from "@phosphor-icons/react";
import {
  adoptWorkItemOption,
  confirmBotProposal,
  gcWorkItemWorkspaces,
  listSkills,
  uploadChatAttachment,
} from "@/lib/api";
import { EMPTY_BUSY_KEYS, isAttemptBusy } from "@/lib/busy";
import { usePreferences } from "@/lib/preferences";
import type {
  BotProfile,
  BotProposalRecord,
  ChatAttachmentRef,
  ChatGroup,
  ChatMessage,
  ChatStateResponse,
  ContextResetCommand,
  DispatchPlanRecord,
  DiscoveredSkill,
  InboxItem,
  InterruptionFact,
  OptionComparisonRecord,
  ReasoningEffort,
  SuperAgentRouterMode,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { toast } from "@/components/ui/sonner";
import { translateDriver, useI18n } from "@/lib/i18n";
import {
  BUILTIN_SKILL_SOURCE,
  getAvailableBots,
  getInstalledRealProviders,
  isBotProviderAvailable,
  isBotSkillEnabled,
  resolveBotForAttempt,
} from "@/lib/bots";
import { formatTokenCount } from "@/lib/models";
import {
  filterSlashCommands,
  isSlashCommandAvailable,
  matchSlashCommand,
  type SlashCommand,
} from "@/lib/slashCommands";
import {
  formatRelativeTime,
  humanizeAttemptSummary,
  humanizeTimelineState,
} from "@/lib/humanize";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import {
  classifyAttention,
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptIdsForWorkItem,
  getTeammateIds,
  getAttemptInterruption,
  getAttemptMeta,
  getAttemptPendingAttention,
  isAttemptReviewing,
  isMergeReconcile,
  type ThreadSummary,
} from "@/lib/selectors";
import { LIVE_EVENT_TRANSITION } from "@/lib/motion";
import { cn, formatClock } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { TeamStrip } from "@/components/TeamStrip";
import { BotAvatar } from "./BotAvatar";
import { PermissionPresetMenu } from "./PermissionPresetMenu";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { FailedCheckHint } from "@/components/HandoffCard";
import { InterruptionCard } from "./InterruptionCard";
import { QuestionCard } from "./QuestionCard";
import { classifyAssistantChatContent } from "@/lib/noise";
import {
  StackTrace,
  StackTraceActions,
  StackTraceContent,
  StackTraceCopyButton,
  StackTraceError,
  StackTraceErrorMessage,
  StackTraceErrorType,
  StackTraceExpandButton,
  StackTraceFrames,
  StackTraceHeader,
} from "@/components/ai/stack-trace";
import {
  ActionProposalCard,
  BotModelDialog,
  ChannelStatusCard,
  SystemEventCard,
} from "./ChatCommandCards";
import { AttachmentPreview } from "./AttachmentPreview";
import { RichUserMessage, stripAttachmentMarkers } from "./RichUserMessage";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Kbd } from "@/components/ui/kbd";
import { Progress } from "@/components/ui/progress";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Tip } from "@/components/ui/tooltip";
import {
  Collapsible,
  CollapsibleTrigger,
  CollapsibleContent,
} from "./ui/collapsible";
import {
  Select,
  SelectTrigger,
  SelectItem,
  SelectContent,
} from "./ui/select";
import { Switch } from "@/components/ui/switch";
import {
  Conversation,
  ConversationContent,
  ConversationEmptyState,
  ConversationScrollButton,
  useConversation,
} from "@/components/ai/conversation";
import {
  Message,
  MessageActions,
  MessageAvatar,
  MessageContent,
  MessageCopyAction,
  MessageDivider,
  SafeMarkdown,
  stripMarkdown,
} from "@/components/ai/message";
import {
  PromptInput,
  PromptInputRichEditor,
  PromptInputSubmit,
  PromptInputToolbar,
  PromptInputTools,
  encodeAttachmentToken,
  encodeMcpToken,
  encodeMentionToken,
  encodeSkillToken,
  expandComposerTokens,
  extractAttachmentTokenIds,
  stripAttachmentTokens,
  type ComposerTokenKind,
  type ComposerTokenMeta,
  type PromptInputRichEditorHandle,
} from "@/components/ai/prompt-input";
import {
  ChainOfThought,
  ChainOfThoughtContent,
  ChainOfThoughtHeader,
  ChainOfThoughtStep,
} from "@/components/ai/chain-of-thought";
import { Shimmer } from "@/components/ai/shimmer";
import { Suggestion, Suggestions } from "@/components/ai/suggestion";
import {
  ConfirmationAction,
  ConfirmationActions,
} from "@/components/ai/confirmation";

interface PendingComposerAttachment {
  ref: ChatAttachmentRef;
  kind: "image" | "video" | "file";
  displayIndex?: number;
  previewDataUrl?: string | null;
}

/** A message shown right after sending, before the server returns the stored one. */
interface OptimisticSend {
  text: string;
  attachments: ChatAttachmentRef[];
  lastMessageId: number;
}

/** Numbers images and videos in order, so restored and newer uploads never share a label. */
function renumberAttachments(list: PendingComposerAttachment[]): {
  list: PendingComposerAttachment[];
  seq: { img: number; vid: number };
} {
  const seq = { img: 0, vid: 0 };
  return {
    list: list.map((att) => {
      if (att.kind === "image") return { ...att, displayIndex: ++seq.img };
      if (att.kind === "video") return { ...att, displayIndex: ++seq.vid };
      return att;
    }),
    seq,
  };
}

interface PreviewModalState {
  label: string;
  filename: string;
  bytes: number;
  kind: "image" | "video";
  src: string;
  pendingAttId?: string;
}

function readFileAsDataUrl(file: File): Promise<string | null> {
  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === "string" && reader.result.startsWith("data:")) {
        resolve(reader.result);
      } else {
        resolve(null);
      }
    };
    reader.onerror = () => resolve(null);
    reader.readAsDataURL(file);
  });
}

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const MAX_ATTACHMENTS = 8;
const MAX_ATTACHMENT_BYTES = 10 * 1024 * 1024;

/** Messages shown at first, and added by each "load earlier" click. */
const MESSAGE_PAGE_SIZE = 30;

const EMPTY_MESSAGES: ChatMessage[] = [];

type SlashItem = {
  key: string;
  label: string;
  subtitle: string;
  disabled: boolean;
  badge?: string;
} & (
  | { kind: "command"; command: SlashCommand }
  | { kind: "skill" | "mcp"; id: string }
);

const SLASH_GROUP_LABELS = {
  command: "chat.slashGroupCommands",
  skill: "chat.slashGroupSkills",
  mcp: "chat.slashGroupConnectors",
} as const;

/** Row callbacks with a stable identity, so memoized rows skip re-renders while the user types. */
interface ChatRowHandlers {
  onConfirmDispatch: (messageId: number) => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
  onOpenVerifyMerge?: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  onResumeInterrupted?: (fact: InterruptionFact) => void;
  onAbandonInterrupted?: (fact: InterruptionFact) => void;
  onRefreshViews?: () => void;
  onPreviewImage: (src: string, filename: string, bytes: number) => void;
  onRestoreContext?: (channelId: string, messageId: number) => Promise<void>;
}

function hasLinkedWorkItems(message: ChatMessage): boolean {
  return (
    (message.linked_work_item_ids ?? []).length > 0 ||
    (message.dispatch?.steps ?? []).some(
      (step) => typeof step.work_item_id === "number",
    )
  );
}

interface ChatViewProps {
  drafts: Record<string, string>;
  setDrafts: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  channelId: string;
  chatState: ChatStateResponse | null;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  installedClis?: string[];
  readyApiProviders?: string[];
  onOpenProviderSettings?: () => void;
  onOpenPalette?: () => void;
  token?: string | null;
  repoPath?: string | null;
  hasToken: boolean;
  sendingChannels: Record<string, boolean>;
  confirmingIds: Record<number, boolean>;
  busyKeys: ReadonlySet<string>;
  chatOrgBusy?: boolean;
  onSendMessage: (
    channelId: string,
    content: string,
    attachments?: ChatAttachmentRef[],
  ) => Promise<boolean>;
  onConfirmDispatch: (messageId: number) => Promise<void>;
  onToggleAutoDispatch: (next: boolean) => void;
  onChangeRouterMode: (mode: SuperAgentRouterMode) => void;
  onEditGroup: (group: ChatGroup) => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
  onCompactChannel?: (channelId: string) => Promise<void>;
  onResetChannel?: (
    channelId: string,
    command: ContextResetCommand,
  ) => Promise<void>;
  onRestoreContext?: (channelId: string, messageId: number) => Promise<void>;
  /** Resolves to `false` when the note was not saved. */
  onRememberNote?: (
    botId: string,
    note: string,
    channelId: string,
  ) => Promise<boolean>;
  /** Resolves to `false` when the settings were not saved. */
  onUpdateBotModel?: (
    botId: string,
    model: string,
    effort: "" | ReasoningEffort,
  ) => Promise<boolean>;
  onConfirmActionProposal?: (proposalId: string) => Promise<void>;
  onDismissActionProposal?: (proposalId: string) => Promise<void>;
  threads?: ThreadSummary[];
  activeSessionWorkItemId?: number | null;
  onSelectSession?: (workItemId: number | null) => void;
  activeSessionNode?: React.ReactNode;
  rightSidebarOpen?: boolean;
  onToggleRightSidebar?: () => void;
  onProposalConfirmed?: () => void;
  /** Cancels the reply in progress. `onSendMessage` must then resolve to `false`. */
  onStopMessage?: (channelId: string) => void;
  /** Falls back to a direct adopt request against the repo in `views`. */
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  /** Opens the recipe dialog. Falls back to `onVerifyMerge`. */
  onOpenVerifyMerge?: (attemptId: number) => void;
  onResumeInterrupted?: (fact: InterruptionFact) => void;
  onAbandonInterrupted?: (fact: InterruptionFact) => void;
  onRefreshViews?: () => void;
}

export function ChatView({
  drafts,
  setDrafts,
  channelId,
  chatState,
  views,
  settings,
  installedClis = [],
  readyApiProviders = [],
  onOpenProviderSettings,
  onOpenPalette,
  token = null,
  repoPath = null,
  hasToken,
  sendingChannels,
  confirmingIds,
  busyKeys,
  chatOrgBusy = false,
  onSendMessage,
  onConfirmDispatch,
  onToggleAutoDispatch,
  onChangeRouterMode,
  onEditGroup,
  onOpenWorkItem,
  onApprove,
  onVerifyMerge,
  onCompactChannel,
  onResetChannel,
  onRestoreContext,
  onRememberNote,
  onUpdateBotModel,
  onConfirmActionProposal,
  onDismissActionProposal,
  threads = [],
  activeSessionWorkItemId = null,
  onSelectSession,
  activeSessionNode,
  rightSidebarOpen = false,
  onToggleRightSidebar,
  onProposalConfirmed,
  onStopMessage,
  onAdoptDecision,
  onOpenVerifyMerge,
  onResumeInterrupted,
  onAbandonInterrupted,
  onRefreshViews,
}: ChatViewProps) {
  const { t } = useI18n();
  const [confirmingProposalId, setConfirmingProposalId] = useState<string | null>(
    null,
  );
  const pendingBotProposals = useMemo<BotProposalRecord[]>(
    () => (chatState?.bot_proposals ?? []).filter((p) => !p.confirmed),
    [chatState?.bot_proposals],
  );
  const handleConfirmBotProposal = async (proposal: BotProposalRecord) => {
    if (!hasToken || confirmingProposalId !== null) return;
    setConfirmingProposalId(proposal.id);
    try {
      await confirmBotProposal(token, proposal.id, repoPath);
      toast.success(
        t("chat.botProposalConfirmed", { name: proposal.specialist.name }),
      );
      onProposalConfirmed?.();
    } catch (err) {
      toast.error(t("chat.botProposalFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setConfirmingProposalId(null);
    }
  };
  const channelActionProposals = useMemo(
    () =>
      (chatState?.action_proposals ?? []).filter(
        (p) => p.status === "pending" && p.channel_id === channelId,
      ),
    [chatState?.action_proposals, channelId],
  );
  /** Channels whose local `/status` card is open. */
  const [statusOpen, setStatusOpen] = useState<Record<string, boolean>>({});
  const showStatus = Boolean(statusOpen[channelId]);
  const [modelDialogBotId, setModelDialogBotId] = useState<string | null>(null);
  // Rows are memoized, so relative timestamps need their own refresh signal.
  const [minuteTick, setMinuteTick] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setMinuteTick((n) => n + 1), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  // Per-channel draft & inline token state (F-20) so switching channels never leaks state.
  const [mentionOpen, setMentionOpen] = useState(false);
  const [mentionQuery, setMentionQuery] = useState<string | null>(null);
  const [slashQuery, setSlashQuery] = useState<string | null>(null);
  const [slashIndex, setSlashIndex] = useState(0);
  const [skillsCatalog, setSkillsCatalog] = useState<DiscoveredSkill[]>([]);
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const dragCounterRef = useRef(0);
  const [archivedPrefs, setArchivedPrefs] = usePreferences<{ ids: string }>(
    "tomo.archived_work_items.v1",
    { ids: "[]" },
  );
  const archivedWorkItems = useMemo<number[]>(() => {
    try {
      const parsed = JSON.parse(archivedPrefs.ids);
      return Array.isArray(parsed) ? parsed.filter((n) => typeof n === "number") : [];
    } catch {
      return [];
    }
  }, [archivedPrefs.ids]);
  const setArchivedWorkItems = (updater: (prev: number[]) => number[]) => {
    setArchivedPrefs({ ids: JSON.stringify(updater(archivedWorkItems)) });
  };
  const [mentionIndex, setMentionIndex] = useState(0);
  const [channelAttachments, setChannelAttachments] = useState<
    Record<string, PendingComposerAttachment[]>
  >({});
  const [uploadingCounts, setUploadingCounts] = useState<
    Record<string, number>
  >({});
  const [attachmentVersion, setAttachmentVersion] = useState(0);
  const [previewModal, setPreviewModal] = useState<PreviewModalState | null>(
    null,
  );
  const editorRef = useRef<PromptInputRichEditorHandle | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const channelSeqRef = useRef<Record<string, { img: number; vid: number }>>(
    {},
  );
  const [optimisticSends, setOptimisticSends] = useState<
    Record<string, OptimisticSend>
  >({});
  const inFlightSendsRef = useRef<Set<string>>(new Set());
  const slashViewportRef = useRef<HTMLDivElement | null>(null);
  const mentionViewportRef = useRef<HTMLDivElement | null>(null);
  const activeChannelRef = useRef(channelId);
  activeChannelRef.current = channelId;
  const activeRepoRef = useRef(repoPath);
  activeRepoRef.current = repoPath;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const sendScopeKey = `${repoPath ?? ""}::${channelId}`;

  const draft = drafts[channelId] ?? "";
  const optimisticSend = optimisticSends[sendScopeKey];
  const sending =
    Boolean(sendingChannels[channelId]) || optimisticSend !== undefined;
  const pendingAttachments = channelAttachments[channelId] ?? [];
  const previewableAttachments = useMemo(
    () =>
      pendingAttachments.filter(
        (a) => a.kind === "image" || a.kind === "video",
      ),
    [pendingAttachments],
  );
  const uploadingCount = uploadingCounts[channelId] ?? 0;
  const isUploading = uploadingCount > 0;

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
        ? (chatState?.chat_groups.find((g) => `group:${g.id}` === channelId) ??
          null)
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
    () => (isBotDm ? (botById.get(channelId.slice(4)) ?? null) : null),
    [isBotDm, botById, channelId],
  );

  // The header and composer follow `channelId` at once. The message list renders in the background,
  // also on first mount, so a long history never blocks the click.
  const deferredChannelId = useDeferredValue<string | null>(channelId, null);
  // Without a token the state can never load, so show the empty channel instead of a spinner.
  const isLoadingChannel =
    deferredChannelId !== channelId || (chatState === null && hasToken);
  const messages = chatState?.messages[channelId] ?? EMPTY_MESSAGES;

  const [messageWindow, setMessageWindow] = useState({
    channelId,
    count: MESSAGE_PAGE_SIZE,
  });
  const visibleCount =
    messageWindow.channelId === channelId
      ? messageWindow.count
      : MESSAGE_PAGE_SIZE;
  const hiddenCount = Math.max(0, messages.length - visibleCount);
  const visibleMessages = useMemo(
    () => (hiddenCount > 0 ? messages.slice(hiddenCount) : messages),
    [messages, hiddenCount],
  );

  const latestHandlers: ChatRowHandlers = {
    onConfirmDispatch: (messageId) => void onConfirmDispatch(messageId),
    onOpenWorkItem,
    onApprove,
    onVerifyMerge,
    onOpenVerifyMerge,
    onAdoptDecision,
    onResumeInterrupted,
    onAbandonInterrupted,
    onRefreshViews,
    onPreviewImage: (src, filename, bytes) =>
      setPreviewModal({ label: filename, filename, bytes, kind: "image", src }),
    onRestoreContext,
  };
  const latestHandlersRef = useRef(latestHandlers);
  useLayoutEffect(() => {
    latestHandlersRef.current = latestHandlers;
  });
  // Rows check whether an optional handler exists, so a missing one must stay missing.
  const hasOpenVerifyMerge = onOpenVerifyMerge !== undefined;
  const hasAdoptDecision = onAdoptDecision !== undefined;
  const hasResumeInterrupted = onResumeInterrupted !== undefined;
  const hasAbandonInterrupted = onAbandonInterrupted !== undefined;
  const hasRefreshViews = onRefreshViews !== undefined;
  const hasRestoreContext = onRestoreContext !== undefined;
  const rowHandlers = useMemo<ChatRowHandlers>(() => {
    const latest = () => latestHandlersRef.current;
    return {
      onConfirmDispatch: (id) => latest().onConfirmDispatch(id),
      onOpenWorkItem: (wid, aid) => latest().onOpenWorkItem(wid, aid),
      onApprove: (item) => latest().onApprove(item),
      onVerifyMerge: (aid) => latest().onVerifyMerge(aid),
      onOpenVerifyMerge: hasOpenVerifyMerge
        ? (aid) => latest().onOpenVerifyMerge?.(aid)
        : undefined,
      onAdoptDecision: hasAdoptDecision
        ? (aid) => latest().onAdoptDecision?.(aid)
        : undefined,
      onResumeInterrupted: hasResumeInterrupted
        ? (fact) => latest().onResumeInterrupted?.(fact)
        : undefined,
      onAbandonInterrupted: hasAbandonInterrupted
        ? (fact) => latest().onAbandonInterrupted?.(fact)
        : undefined,
      onRefreshViews: hasRefreshViews
        ? () => latest().onRefreshViews?.()
        : undefined,
      onPreviewImage: (src, filename, bytes) =>
        latest().onPreviewImage(src, filename, bytes),
      onRestoreContext: hasRestoreContext
        ? async (cid, id) => {
            await latest().onRestoreContext?.(cid, id);
          }
        : undefined,
    };
  }, [
    hasOpenVerifyMerge,
    hasAdoptDecision,
    hasResumeInterrupted,
    hasAbandonInterrupted,
    hasRefreshViews,
    hasRestoreContext,
  ]);

  // The stored message can arrive before the reply does. Drop the local copy then.
  const optimisticMessage =
    optimisticSend &&
    !messages.some(
      (m) => m.role === "user" && m.id > optimisticSend.lastMessageId,
    )
      ? optimisticSend
      : null;
  const autoDispatch = chatState?.superagent_auto_dispatch ?? false;
  const routerMode: SuperAgentRouterMode =
    chatState?.superagent_router_mode ?? "auto";

  const providerCheckReady = views !== null || settings !== null;
  const installedReal = useMemo(
    () => getInstalledRealProviders(installedClis, readyApiProviders),
    [installedClis, readyApiProviders],
  );
  const composerBlockedMessage = useMemo(() => {
    if (!providerCheckReady) return null;
    if (installedReal.length === 0) {
      return t("provider.noneInstalledDesc");
    }
    if (
      isBotDm &&
      activeBot &&
      !isBotProviderAvailable(activeBot.driver, installedClis, readyApiProviders)
    ) {
      return t("provider.botUnavailable", {
        driver: translateDriver(t, activeBot.driver),
      });
    }
    return null;
  }, [
    providerCheckReady,
    installedReal.length,
    isBotDm,
    activeBot,
    installedClis,
    readyApiProviders,
    t,
  ]);
  const isComposerBlocked = composerBlockedMessage !== null;

  const attachmentLabel = (att: PendingComposerAttachment): string => {
    if (att.kind === "image") {
      return t("chat.inlineImageLabel", { n: att.displayIndex ?? 1 });
    }
    if (att.kind === "video") {
      return t("chat.inlineVideoLabel", { n: att.displayIndex ?? 1 });
    }
    return att.ref.filename;
  };

  const botThreads = useMemo(() => {
    if (!isBotDm || !activeBot) return [];
    const matching = threads.filter((th) =>
      th.attemptIds.some(
        (aid) => resolveBotForAttempt(views, settings, aid)?.id === activeBot.id,
      ),
    );
    const rank = (th: ThreadSummary) =>
      th.group === "attention" || th.needsAttention
        ? 0
        : th.group === "active" || th.isRunning || th.isReviewing
          ? 1
          : 2;
    return [...matching].sort((a, b) => rank(a) - rank(b));
  }, [isBotDm, activeBot, threads, views, settings]);

  const resolveComposerToken = (
    kind: ComposerTokenKind,
    id: string,
  ): ComposerTokenMeta => {
    if (kind === "mention") {
      const bot = botById.get(id);
      return {
        label: `@${bot?.name ?? id}`,
        tone: "mention",
        removable: true,
      };
    }
    if (kind === "skill") {
      return {
        label: `/${id}`,
        tone: "skill",
        removable: true,
      };
    }
    if (kind === "mcp") {
      const srv = settings?.mcp_servers?.find((s) => s.id === id);
      return {
        label: `/${srv?.name ?? id}`,
        tone: "mcp",
        removable: true,
      };
    }
    const att = pendingAttachments.find((a) => a.ref.id === id);
    if (!att) {
      return { label: id.slice(0, 8), tone: "file", removable: true };
    }
    return {
      label: attachmentLabel(att),
      tone: att.kind,
      clickable:
        (att.kind === "image" || att.kind === "video") &&
        Boolean(att.previewDataUrl),
      removable: true,
    };
  };

  const openPendingPreview = (att: PendingComposerAttachment) => {
    if (
      (att.kind !== "image" && att.kind !== "video") ||
      !att.previewDataUrl
    ) {
      return;
    }
    setPreviewModal({
      label: attachmentLabel(att),
      filename: att.ref.filename,
      bytes: att.ref.bytes,
      kind: att.kind,
      src: att.previewDataUrl,
      pendingAttId: att.ref.id,
    });
  };

  const handleClickInlineToken = (kind: ComposerTokenKind, id: string) => {
    if (kind !== "att") return;
    const att = pendingAttachments.find((a) => a.ref.id === id);
    if (att) openPendingPreview(att);
  };

  const handleDraftChange = (nextVal: string) => {
    const cid = activeChannelRef.current;
    setDraftForChannel(cid, nextVal);
    const presentIds = extractAttachmentTokenIds(nextVal);
    setChannelAttachments((prev) => {
      const list = prev[cid];
      if (!list || list.length === 0) return prev;
      const filtered = list.filter((a) => presentIds.has(a.ref.id));
      if (filtered.length === list.length) return prev;
      return { ...prev, [cid]: filtered };
    });
    setPreviewModal((prev) =>
      prev?.pendingAttId && !presentIds.has(prev.pendingAttId) ? null : prev,
    );
  };

  const handleTokensRemoved = (
    _removed: Array<{ kind: ComposerTokenKind; id: string }>,
  ) => {
    // Ref-counted removal is handled in `handleDraftChange` using the live serialized text so
    // deleting one duplicate placeholder pill keeps the attachment preview alive while another
    // pill referencing the same attachment id remains in the draft.
  };

  const uploadAttachmentFiles = async (files: File[]) => {
    if (!hasToken || files.length === 0) return;
    const cid = channelId;
    const currentTotal =
      (channelAttachments[cid]?.length ?? 0) + (uploadingCounts[cid] ?? 0);
    const remainingSlots = Math.max(0, MAX_ATTACHMENTS - currentTotal);
    if (remainingSlots <= 0) {
      toast.error(t("chat.attachmentTooMany"));
      return;
    }
    const validFiles: File[] = [];
    for (const file of files) {
      if (file.size > MAX_ATTACHMENT_BYTES) {
        toast.error(t("chat.attachmentTooLarge"), { description: file.name });
        continue;
      }
      if (validFiles.length >= remainingSlots) {
        toast.error(t("chat.attachmentTooMany"));
        break;
      }
      validFiles.push(file);
    }
    if (validFiles.length === 0) return;
    setUploadingCounts((prev) => ({
      ...prev,
      [cid]: (prev[cid] ?? 0) + validFiles.length,
    }));
    const seenBatchIds = new Set<string>(
      (channelAttachments[cid] ?? []).map((a) => a.ref.id),
    );
    await Promise.all(
      validFiles.map(async (file) => {
        try {
          const isPreviewMedia =
            file.type.startsWith("image/") || file.type.startsWith("video/");
          const [ref, previewDataUrl] = await Promise.all([
            uploadChatAttachment(token, file, repoPath),
            isPreviewMedia ? readFileAsDataUrl(file) : Promise.resolve(null),
          ]);
          const isDuplicate = seenBatchIds.has(ref.id);
          if (!isDuplicate) {
            seenBatchIds.add(ref.id);
            const kind: "image" | "video" | "file" = ref.is_image
              ? "image"
              : ref.mime_type.startsWith("video/")
                ? "video"
                : "file";
            setChannelAttachments((prev) => {
              const existing = prev[cid] ?? [];
              if (existing.some((a) => a.ref.id === ref.id)) return prev;
              const seq = channelSeqRef.current[cid] ?? { img: 0, vid: 0 };
              let displayIndex: number | undefined;
              if (kind === "image") {
                seq.img += 1;
                displayIndex = seq.img;
              } else if (kind === "video") {
                seq.vid += 1;
                displayIndex = seq.vid;
              }
              channelSeqRef.current[cid] = seq;
              const entry: PendingComposerAttachment = {
                ref,
                kind,
                displayIndex,
                previewDataUrl,
              };
              return { ...prev, [cid]: [...existing, entry] };
            });
            setAttachmentVersion((v) => v + 1);
          }
          const tok = encodeAttachmentToken(ref.id);
          if (activeChannelRef.current === cid && editorRef.current) {
            editorRef.current.insertTokenAtCaret(tok);
          } else {
            setDraftForChannel(cid, (prev) =>
              prev ? `${prev} ${tok} ` : `${tok} `,
            );
          }
        } catch (err) {
          toast.error(t("chat.attachmentUploadFailed"), {
            description: err instanceof Error ? err.message : String(err),
          });
        } finally {
          setUploadingCounts((prev) => ({
            ...prev,
            [cid]: Math.max(0, (prev[cid] ?? 1) - 1),
          }));
        }
      }),
    );
  };

  const removeAttachment = (attId: string) => {
    const cid = activeChannelRef.current;
    setChannelAttachments((prev) => ({
      ...prev,
      [cid]: (prev[cid] ?? []).filter((a) => a.ref.id !== attId),
    }));
    const removedInPlace =
      activeChannelRef.current === cid &&
      Boolean(editorRef.current?.removeToken("att", attId));
    if (!removedInPlace) {
      setDraftForChannel(cid, (prev) => stripAttachmentTokens(prev, attId));
      setAttachmentVersion((v) => v + 1);
    }
    setPreviewModal((prev) => (prev?.pendingAttId === attId ? null : prev));
  };

  const rememberNote = async (botId: string, note: string) => {
    if (!onRememberNote) return;
    const cid = channelId;
    const originRepo = repoPath;
    setDraftForChannel(cid, "");
    const saved = await onRememberNote(botId, note, cid);
    if (saved || !mountedRef.current || activeRepoRef.current !== originRepo) {
      return;
    }
    setDraftForChannel(cid, (current) =>
      current.trim() ? current : `/remember ${note}`,
    );
  };

  /** Runs a native command. It never reaches the model. */
  const runSlashCommand = (command: SlashCommand, argument = "") => {
    const cid = channelId;
    setSlashQuery(null);
    if (!hasToken) return;
    if (!isSlashCommandAvailable(command, cid)) {
      toast.info(t("chat.cmdBotOnly", { command: `/${command.id}` }));
      return;
    }
    if (command.id === "remember") {
      if (argument && activeBot) {
        void rememberNote(activeBot.id, argument);
      } else {
        toast.info(t("chat.cmdRememberHint"));
      }
      return;
    }
    // Only a draft that holds the command itself is cleared, never text typed for a message.
    setDraftForChannel(cid, (prev) => (prev.trim().startsWith("/") ? "" : prev));
    switch (command.id) {
      case "compact":
        void onCompactChannel?.(cid);
        break;
      case "new":
      case "clear":
        void onResetChannel?.(cid, command.id);
        break;
      case "stop":
        if (sending && onStopMessage) onStopMessage(cid);
        else toast.info(t("chat.cmdStopIdle"));
        break;
      case "status":
        setStatusOpen((prev) => ({ ...prev, [cid]: true }));
        break;
      case "model":
        if (activeBot) setModelDialogBotId(activeBot.id);
        break;
    }
  };

  const handleSubmit = async () => {
    const cid = channelId;
    const originRepo = repoPath;
    const scopeKey = `${originRepo ?? ""}::${cid}`;
    const rawDraft = drafts[cid] ?? "";
    const attachments = channelAttachments[cid] ?? [];
    // Checked before the busy guards below, because `/stop` has to work during a reply.
    const native = attachments.length === 0 ? matchSlashCommand(rawDraft) : null;
    if (native) {
      runSlashCommand(native.command, native.argument);
      return;
    }
    const fileIndexById = new Map<string, number>();
    let fileSeq = 0;
    for (const a of attachments) {
      if (a.kind === "file") {
        fileSeq += 1;
        fileIndexById.set(a.ref.id, fileSeq);
      }
    }
    const expanded = expandComposerTokens(rawDraft, (kind, id) => {
      if (kind === "mention") {
        const bot = botById.get(id);
        return `@${bot?.name ?? id}`;
      }
      if (kind === "skill") {
        return `[skill: ${id}]`;
      }
      if (kind === "mcp") {
        return `[mcp: ${id}]`;
      }
      // R1-06: Emit neutral numbered placeholders instead of raw filenames so private
      // attachment names never leak into public attempt_meta.title or prompt fields.
      const att = attachments.find((a) => a.ref.id === id);
      if (!att) return "";
      if (att.kind === "image") {
        return `[${t("chat.inlineImageLabel", { n: att.displayIndex ?? 1 })}]`;
      }
      if (att.kind === "video") {
        return `[${t("chat.inlineVideoLabel", { n: att.displayIndex ?? 1 })}]`;
      }
      return `[File #${fileIndexById.get(id) ?? 1}]`;
    }).trim();
    if (
      (!expanded && attachments.length === 0) ||
      !hasToken ||
      isComposerBlocked ||
      sendingChannels[cid] ||
      inFlightSendsRef.current.has(scopeKey) ||
      (uploadingCounts[cid] ?? 0) > 0
    ) {
      return;
    }
    setMentionOpen(false);
    setMentionQuery(null);
    setSlashQuery(null);

    const refs = attachments.map((a) => a.ref);
    const lastMessageId = (chatState?.messages[cid] ?? []).reduce(
      (max, m) => Math.max(max, m.id),
      0,
    );
    inFlightSendsRef.current.add(scopeKey);
    setOptimisticSends((prev) => ({
      ...prev,
      [scopeKey]: { text: expanded, attachments: refs, lastMessageId },
    }));
    setDraftForChannel(cid, "");
    setChannelAttachments((prev) => ({ ...prev, [cid]: [] }));
    channelSeqRef.current[cid] = { img: 0, vid: 0 };
    setAttachmentVersion((v) => v + 1);

    let sent = false;
    try {
      sent = await onSendMessage(
        cid,
        expanded,
        refs.length > 0 ? refs : undefined,
      );
    } catch (err) {
      toast.error(t("chat.sendFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      inFlightSendsRef.current.delete(scopeKey);
      setOptimisticSends((prev) => {
        const next = { ...prev };
        delete next[scopeKey];
        return next;
      });
    }
    // R1-10: Never restore an unsent draft after unmount or repo switch.
    if (sent || !mountedRef.current || activeRepoRef.current !== originRepo) return;

    // Put the unsent message back in front of anything typed since.
    setDraftForChannel(cid, (current) =>
      current.trim() ? `${rawDraft}\n${current}` : rawDraft,
    );
    setChannelAttachments((prev) => {
      const merged = renumberAttachments([...attachments, ...(prev[cid] ?? [])]);
      channelSeqRef.current[cid] = merged.seq;
      return { ...prev, [cid]: merged.list };
    });
    setAttachmentVersion((v) => v + 1);
  };

  const mentionCandidates =
    isGroup && groupMembers.length > 0 ? groupMembers : enabledBots;

  const filteredMentions = useMemo(() => {
    if (mentionQuery === null) return [];
    const q = mentionQuery.trim().toLowerCase();
    if (!q) return mentionCandidates;
    return mentionCandidates.filter(
      (b) =>
        b.name.toLowerCase().includes(q) ||
        b.role.toLowerCase().includes(q) ||
        b.id.toLowerCase().includes(q),
    );
  }, [mentionCandidates, mentionQuery]);

  const insertMentionFromTrigger = (bot: BotProfile) => {
    editorRef.current?.replaceMentionTriggerWithToken(
      encodeMentionToken(bot.id),
    );
    setMentionQuery(null);
    setMentionOpen(false);
  };

  useEffect(() => {
    if (slashQuery === null || !hasToken) return;
    let cancelled = false;
    void listSkills(undefined, token, activeBot?.id ?? null)
      .then((res) => {
        if (!cancelled) setSkillsCatalog(res.skills ?? []);
      })
      .catch(() => {
        if (!cancelled) setSkillsCatalog([]);
      });
    return () => {
      cancelled = true;
    };
  }, [slashQuery, hasToken, token, activeBot?.id]);

  const botSupportsMcpInjection = useMemo(() => {
    const drv = activeBot?.driver ?? settings?.default_driver ?? "claude";
    return (
      drv === "claude" ||
      drv === "openai_api" ||
      drv === "anthropic_api" ||
      drv === "gemini_api" ||
      drv === "deepseek_api"
    );
  }, [activeBot?.driver, settings?.default_driver]);

  // A command replaces the whole message, so none are offered in the middle of other text.
  const trimmedDraft = draft.trim();
  const canOfferCommands =
    slashQuery !== null &&
    (trimmedDraft === "" || trimmedDraft === `/${slashQuery}`);

  const slashItems = useMemo<SlashItem[]>(() => {
    if (slashQuery === null) return [];
    const q = slashQuery.trim().toLowerCase();
    const out: SlashItem[] = [];
    if (canOfferCommands) {
      for (const command of filterSlashCommands(channelId, slashQuery, t)) {
        out.push({
          key: `command:${command.id}`,
          kind: "command",
          command,
          label: `/${command.id}`,
          subtitle: t(command.descriptionKey),
          disabled: false,
        });
      }
    }
    for (const sk of skillsCatalog) {
      const builtin = sk.source === BUILTIN_SKILL_SOURCE;
      const isEnabledOnBot =
        activeBot !== null && isBotSkillEnabled(activeBot, sk.name, builtin);
      if (builtin && activeBot && !isEnabledOnBot) continue;
      if (
        q &&
        !sk.name.toLowerCase().includes(q) &&
        !sk.description.toLowerCase().includes(q)
      ) {
        continue;
      }
      out.push({
        key: `skill:${sk.name}`,
        kind: "skill",
        id: sk.name,
        label: `/${sk.name}`,
        subtitle: sk.description || sk.source,
        disabled: false,
        badge: builtin
          ? t("skills.builtinBadge")
          : isEnabledOnBot
            ? undefined
            : t("chat.slashPromptOnly"),
      });
    }
    for (const srv of settings?.mcp_servers ?? []) {
      if (!srv.enabled) continue;
      if (
        q &&
        !srv.id.toLowerCase().includes(q) &&
        !srv.name.toLowerCase().includes(q)
      ) {
        continue;
      }
      out.push({
        key: `mcp:${srv.id}`,
        kind: "mcp",
        id: srv.id,
        label: `/${srv.name}`,
        subtitle: botSupportsMcpInjection
          ? srv.transport
          : t("chat.slashMcpUnsupported"),
        disabled: !botSupportsMcpInjection,
        badge: "MCP",
      });
    }
    return out;
  }, [
    slashQuery,
    canOfferCommands,
    channelId,
    skillsCatalog,
    settings?.mcp_servers,
    activeBot,
    botSupportsMcpInjection,
    t,
  ]);

  useEffect(() => {
    if (slashQuery === null) return;
    slashViewportRef.current
      ?.querySelector('[data-active="true"]')
      ?.scrollIntoView({ block: "nearest" });
  }, [slashQuery, slashIndex, slashItems.length]);

  useEffect(() => {
    if (mentionQuery === null) return;
    mentionViewportRef.current
      ?.querySelector('[data-active="true"]')
      ?.scrollIntoView({ block: "nearest" });
  }, [mentionQuery, mentionIndex, filteredMentions.length]);

  const pickSlashItem = (item: SlashItem) => {
    if (item.disabled) return;
    if (item.kind === "command") {
      if (!item.command.takesArgument) {
        runSlashCommand(item.command);
        return;
      }
      // Focus first: the editor moves the caret to the end only while it is focused.
      editorRef.current?.focus();
      setDraftForChannel(channelId, `/${item.command.id} `);
      setSlashQuery(null);
      return;
    }
    const encoded =
      item.kind === "skill"
        ? encodeSkillToken(item.id)
        : encodeMcpToken(item.id);
    editorRef.current?.replaceSlashTriggerWithToken(encoded);
    setSlashQuery(null);
  };

  const handleArchiveWorkItem = (wid: number) => {
    setArchivedWorkItems((prev) =>
      prev.includes(wid) ? prev : [...prev, wid],
    );
    if (activeSessionWorkItemId === wid && onSelectSession) {
      onSelectSession(null);
    }
    toast.success(t("chat.workItemArchived", { id: wid }));
  };

  const handleUnarchiveWorkItem = (wid: number) => {
    setArchivedWorkItems((prev) => prev.filter((id) => id !== wid));
  };

  const handleGcWorkItem = async (wid: number) => {
    if (!hasToken) return;
    try {
      const res = await gcWorkItemWorkspaces(token, wid, repoPath);
      const summary =
        res.reclaimed > 0
          ? t("chat.gcReclaimed", { id: wid, count: res.reclaimed })
          : t("chat.gcNothing", { id: wid });
      if (res.skipped.length > 0) {
        toast.warning(summary, { description: res.skipped.join("\n") });
      } else if (res.reclaimed > 0) {
        toast.success(summary);
      } else {
        toast.info(summary);
      }
    } catch (err) {
      toast.error(t("chat.gcFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const archivedSet = useMemo(
    () => new Set(archivedWorkItems),
    [archivedWorkItems],
  );
  const visibleBotThreads = useMemo(() => {
    return botThreads.filter((th) => {
      const isRun = th.isRunning || th.isReviewing;
      const isAttn = th.group === "attention" || th.needsAttention;
      const isSelected = activeSessionWorkItemId === th.workItemId;
      if (isRun || isAttn || isSelected) return true;
      if (archivedSet.has(th.workItemId)) return false;
      return true;
    });
  }, [botThreads, archivedSet, activeSessionWorkItemId]);
  const primaryBotThreads = useMemo(
    () =>
      visibleBotThreads.filter(
        (th, idx) =>
          idx < 3 ||
          th.workItemId === activeSessionWorkItemId ||
          th.isRunning ||
          th.isReviewing ||
          th.group === "attention" ||
          th.needsAttention,
      ),
    [visibleBotThreads, activeSessionWorkItemId],
  );
  const overflowBotThreads = useMemo(() => {
    const primaryIds = new Set(primaryBotThreads.map((t) => t.workItemId));
    return botThreads.filter((th) => !primaryIds.has(th.workItemId));
  }, [botThreads, primaryBotThreads]);

  const handleDragEnter = (e: React.DragEvent) => {
    if (!e.dataTransfer?.types?.includes("Files")) return;
    e.preventDefault();
    dragCounterRef.current += 1;
    setIsDraggingFiles(true);
  };

  const handleDragOver = (e: React.DragEvent) => {
    if (!e.dataTransfer?.types?.includes("Files")) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  };

  const handleDragLeave = (e: React.DragEvent) => {
    if (!e.dataTransfer?.types?.includes("Files")) return;
    dragCounterRef.current = Math.max(0, dragCounterRef.current - 1);
    if (dragCounterRef.current === 0) {
      setIsDraggingFiles(false);
    }
  };

  const handleDropFiles = (e: React.DragEvent) => {
    e.preventDefault();
    dragCounterRef.current = 0;
    setIsDraggingFiles(false);
    if (!hasToken || isUploading || !e.dataTransfer?.files?.length) return;
    const files: File[] = [];
    const items = Array.from(e.dataTransfer.items ?? []);
    if (items.length > 0) {
      for (const item of items) {
        const entry = (
          item as DataTransferItem & {
            webkitGetAsEntry?: () => { isDirectory?: boolean } | null;
          }
        ).webkitGetAsEntry?.();
        if (entry?.isDirectory) {
          toast.error(t("chat.dropFolderRejected"));
          continue;
        }
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    } else {
      files.push(...Array.from(e.dataTransfer.files));
    }
    if (files.length > 0) {
      void uploadAttachmentFiles(files);
    }
  };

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
    <div
      className="relative flex h-full min-h-0 flex-1 flex-col bg-bg-base"
      onDragEnter={handleDragEnter}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDropFiles}
    >
      {isDraggingFiles && (
        <div className="pointer-events-none absolute inset-3 z-50 flex items-center justify-center rounded-2xl border-2 border-dashed border-accent bg-bg-base/85 backdrop-blur-xs">
          <div className="flex items-center gap-2 text-sm font-medium text-fg">
            <UploadSimple className="h-5 w-5 text-accent" />
            <span>{t("chat.dropFilesOverlay")}</span>
          </div>
        </div>
      )}
      {/* Header */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-5 py-4">
        <div className="flex min-w-0 items-center gap-2.5">
          {isSuperAgent ? (
            <>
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
              <BotAvatar avatar={activeBot?.avatar} size={28} />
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
        {(onOpenPalette || onToggleRightSidebar) && (
          <div className="flex shrink-0 items-center gap-1">
            {onOpenPalette && (
              <Tip label={t("sidebar.paletteShortcut")} side="bottom">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="h-7 w-7 shrink-0 text-fg-muted hover:text-fg"
                  onClick={onOpenPalette}
                  aria-label={t("chat.searchCommands")}
                >
                  <Command className="h-4 w-4" />
                </Button>
              </Tip>
            )}
            {onToggleRightSidebar && (
              <Tip
                label={
                  isBotDm ? t("chat.botDetailsMenu") : t("rightSidebar.toggle")
                }
                side="bottom"
              >
                <Button
                  variant={rightSidebarOpen ? "secondary" : "ghost"}
                  size="icon-sm"
                  data-testid="chat-header-details-btn"
                  className="h-7 w-7 shrink-0"
                  onClick={onToggleRightSidebar}
                  aria-label={
                    isBotDm
                      ? t("chat.botDetailsMenu")
                      : t("rightSidebar.toggle")
                  }
                >
                  <DotsThree className="h-4 w-4" weight="bold" />
                </Button>
              </Tip>
            )}
          </div>
        )}
      </header>

      {/* Per-Bot Session / Worker Tab Switcher (collapsible + ContextMenu archive/GC) */}
      {isBotDm && botThreads.length > 0 && onSelectSession && (
        <div
          data-testid="bot-session-tabs"
          className="flex shrink-0 items-center gap-1.5 overflow-x-auto border-b border-border/60 bg-bg-surface/40 px-5 py-1.5 thin-scroll"
        >
          <Button
            variant={activeSessionWorkItemId === null ? "secondary" : "ghost"}
            size="sm"
            data-testid="bot-session-tab-main"
            onClick={() => onSelectSession(null)}
            className="h-7 shrink-0 gap-1.5 rounded-full px-2.5 text-[11px]"
          >
            {t("chat.mainChat")}
          </Button>
          {primaryBotThreads.map((th) => {
            const isSelected = activeSessionWorkItemId === th.workItemId;
            const isAttn = th.group === "attention" || th.needsAttention;
            const isRun = th.isRunning || th.isReviewing;
            return (
              <ContextMenu key={th.workItemId}>
                <ContextMenuTrigger asChild>
                  <Button
                    variant={isSelected ? "secondary" : "ghost"}
                    size="sm"
                    data-testid={`bot-session-tab-${th.workItemId}`}
                    onClick={() => onSelectSession(th.workItemId)}
                    className="h-7 max-w-[220px] shrink-0 gap-1.5 rounded-full px-2.5 text-[11px]"
                  >
                    {isRun ? (
                      <SpinnerGap className="h-3 w-3 shrink-0 animate-spin text-fg-muted" />
                    ) : (
                      <span
                        className={cn(
                          "h-1.5 w-1.5 shrink-0 rounded-full",
                          isAttn
                            ? "bg-status-warn"
                            : th.group === "completed"
                              ? "bg-status-ok"
                              : "bg-accent",
                        )}
                      />
                    )}
                    <span className="font-mono text-[10px] text-fg-subtle">
                      #{th.workItemId}
                    </span>
                    <span className="truncate">{th.title}</span>
                    {th.attemptIds.length > 1 && (
                      <Badge
                        variant="neutral"
                        className="h-4 px-1 py-0 font-mono text-[9px]"
                      >
                        {th.attemptIds.length}w
                      </Badge>
                    )}
                  </Button>
                </ContextMenuTrigger>
                <ContextMenuContent>
                  <ContextMenuItem
                    disabled={isRun}
                    onSelect={() => handleArchiveWorkItem(th.workItemId)}
                  >
                    <Archive className="h-3.5 w-3.5" />
                    {t("chat.archiveWorkItem")}
                  </ContextMenuItem>
                  <ContextMenuItem
                    disabled={isRun || !hasToken}
                    onSelect={() => void handleGcWorkItem(th.workItemId)}
                  >
                    <Trash className="h-3.5 w-3.5" />
                    {t("chat.reclaimWorktree")}
                  </ContextMenuItem>
                </ContextMenuContent>
              </ContextMenu>
            );
          })}
          {overflowBotThreads.length > 0 && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-7 shrink-0 gap-1 rounded-full px-2.5 text-[11px] text-fg-muted"
                >
                  <span>
                    {t("chat.moreSessions", { count: overflowBotThreads.length })}
                  </span>
                  <CaretDown className="h-3 w-3" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="w-64">
                {overflowBotThreads.map((th) => {
                  const isArchived = archivedSet.has(th.workItemId);
                  return (
                    <DropdownMenuItem
                      key={th.workItemId}
                      onSelect={() => {
                        if (isArchived) handleUnarchiveWorkItem(th.workItemId);
                        onSelectSession(th.workItemId);
                      }}
                      className="flex items-center justify-between gap-2 text-xs"
                    >
                      <span className="truncate">
                        #{th.workItemId} {th.title}
                      </span>
                      {isArchived && (
                        <Badge variant="neutral" className="text-[9px]">
                          {t("chat.archivedTag")}
                        </Badge>
                      )}
                    </DropdownMenuItem>
                  );
                })}
              </DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      )}

      {isBotDm && activeSessionWorkItemId !== null && activeSessionNode ? (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {activeSessionNode}
        </div>
      ) : (
        <>
          {/* Stream */}
          {isLoadingChannel ? (
            <div
              data-testid="chat-loading"
              role="status"
              className="flex min-h-0 flex-1 items-center justify-center gap-2 text-xs text-fg-muted"
            >
              <SpinnerGap className="h-4 w-4 animate-spin" />
              <span>{t("chat.loadingMessages")}</span>
            </div>
          ) : (
          <Conversation
            key={channelId}
          >
            <ConversationContent
              className={
                messages.length === 0 &&
                !optimisticMessage &&
                !(isBotDm && botThreads.length > 0)
                  ? "min-h-full justify-center"
                  : undefined
              }
            >
              <LoadEarlierMessages
                hiddenCount={hiddenCount}
                onLoad={() =>
                  setMessageWindow({
                    channelId,
                    count: visibleCount + MESSAGE_PAGE_SIZE,
                  })
                }
              />
              {messages.length === 0 && optimisticMessage ? null : messages.length ===
                  0 &&
                isBotDm &&
                botThreads.length > 0 ? (
                <div
                  data-testid="bot-pending-sessions"
                  className="mx-auto flex w-full max-w-2xl flex-col gap-3 py-4"
                >
                  <div className="flex items-center gap-2 text-xs font-medium text-fg-muted">
                    <BotAvatar avatar={activeBot?.avatar} size={22} />
                    <span>{t("chat.pendingSessionsHint")}</span>
                  </div>
                  <div className="flex flex-col gap-2">
                    {botThreads.map((th) => (
                      <LinkedWorkItemCard
                        key={th.workItemId}
                        workItemId={th.workItemId}
                        views={views}
                        settings={settings}
                        hasToken={hasToken}
                        busyKeys={busyKeys}
                        onOpen={(aid) => {
                          if (onSelectSession) {
                            onSelectSession(th.workItemId);
                          } else {
                            onOpenWorkItem(th.workItemId, aid);
                          }
                        }}
                        onApprove={onApprove}
                        onVerifyMerge={onVerifyMerge}
                        onOpenVerifyMerge={onOpenVerifyMerge}
                        onAdoptDecision={onAdoptDecision}
                        onResumeInterrupted={onResumeInterrupted}
                        onAbandonInterrupted={onAbandonInterrupted}
                        onRefreshViews={onRefreshViews}
                        token={token}
                      />
                    ))}
                  </div>
                </div>
              ) : messages.length === 0 ? (
                <div className="flex flex-col items-center gap-4">
                  <ConversationEmptyState
                    icon={
                      isSuperAgent ? (
                        <TomoLogo
                          size={40}
                          className="rounded-xl dark:bg-secondary ring-0"
                        />
                      ) : isGroup ? (
                        <GroupAvatarMosaic bots={groupMembers} size={40} />
                      ) : (
                        <BotAvatar avatar={activeBot?.avatar} size={40} />
                      )
                    }
                    title={
                      isSuperAgent
                        ? t("chat.emptySuperTitle")
                        : isGroup
                          ? (activeGroup?.name ?? t("chat.groupsSection"))
                          : (activeBot?.name ?? "Bot")
                    }
                    description={
                      isSuperAgent
                        ? t("chat.emptySuperDesc")
                        : isGroup
                          ? t("chat.emptyGroupDesc")
                          : t("chat.emptyBotDesc", {
                              name: activeBot?.name ?? "Bot",
                            })
                    }
                  />
                  <div className="flex max-w-xl flex-wrap items-center justify-center gap-2 px-4">
                    {starterSuggestions.map((s) => (
                      <Button
                        key={s}
                        variant="outline"
                        size="sm"
                        type="button"
                        className="h-7 rounded-full px-3 text-[11px] font-normal text-fg-muted hover:text-fg"
                        onClick={() =>
                          setDraftForChannel(channelId, (prev) =>
                            prev.trim() ? `${prev}\n${s}` : s,
                          )
                        }
                      >
                        {s}
                      </Button>
                    ))}
                  </div>
                </div>
              ) : (
                visibleMessages.map((msg) => {
                  if (msg.system_event) {
                    return (
                      <SystemEventCard
                        key={msg.id}
                        message={msg}
                        botById={botById}
                        hasToken={hasToken}
                        onRestoreContext={rowHandlers.onRestoreContext}
                      />
                    );
                  }
                  // Only rows with task cards read live task state, so only they follow it.
                  const linked = hasLinkedWorkItems(msg);
                  return (
                    <ChatMessageRow
                      key={msg.id}
                      message={msg}
                      views={linked ? views : null}
                      settings={linked ? settings : null}
                      botById={botById}
                      bots={allBots}
                      token={token}
                      repoPath={repoPath}
                      hasToken={hasToken}
                      confirming={Boolean(confirmingIds[msg.id])}
                      busyKeys={linked ? busyKeys : EMPTY_BUSY_KEYS}
                      minuteTick={minuteTick}
                      handlers={rowHandlers}
                    />
                  );
                })
              )}

              {optimisticMessage && (
                <motion.div
                  initial={{ opacity: 0, y: 5 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={LIVE_EVENT_TRANSITION}
                >
                  <Message from="user">
                    <div
                      data-testid="optimistic-user-message"
                      aria-busy="true"
                      className="flex min-w-0 max-w-full flex-1 flex-col items-end opacity-70"
                    >
                      <RichUserMessage
                        text={optimisticMessage.text}
                        attachments={optimisticMessage.attachments}
                        token={token}
                        repoPath={repoPath}
                        bots={allBots}
                      />
                    </div>
                  </Message>
                </motion.div>
              )}

              {showStatus && (
                <ChannelStatusCard
                  bot={activeBot}
                  budget={chatState?.channel_budgets?.[channelId] ?? null}
                  settings={settings}
                  onDismiss={() =>
                    setStatusOpen((prev) => ({ ...prev, [channelId]: false }))
                  }
                />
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
          )}

      {/* Omni-Composer */}
      <div className="shrink-0 px-3 pb-5 pt-2 sm:px-6">
        <div className="relative mx-auto flex w-full max-w-3xl flex-col gap-2">
          {pendingBotProposals.length > 0 && (
            <div className="flex flex-col gap-2">
              {pendingBotProposals.map((proposal) => {
                const tierLabel =
                  proposal.specialist.requested_tier === "ContainerOrRemote"
                    ? "container"
                    : proposal.specialist.requested_tier === "LocalTrusted"
                      ? "local"
                      : "native";
                const repos = proposal.specialist.allowed_repo_paths ?? [];
                const isConfirming = confirmingProposalId === proposal.id;
                return (
                  <Card
                    key={proposal.id}
                    className="flex flex-col gap-2 border-border bg-card p-3 sm:flex-row sm:items-center sm:justify-between"
                  >
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge variant="accent" className="text-[10px]">
                          <Sparkle className="mr-1 h-3 w-3" />
                          {t("chat.botProposalTitle")}
                        </Badge>
                        <span className="truncate text-xs font-semibold">
                          {proposal.specialist.name}
                        </span>
                        <span className="truncate text-[11px] text-fg-muted">
                          {proposal.specialist.role}
                        </span>
                      </div>
                      <div className="max-h-24 overflow-y-auto text-[11px] text-fg-subtle thin-scroll">
                        <SafeMarkdown
                          text={
                            proposal.summary || proposal.specialist.instructions
                          }
                        />
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-fg-subtle">
                        <Badge variant="neutral" className="text-[10px]">
                          {t("chat.botProposalTier")}: {tierLabel}
                        </Badge>
                        <Badge variant="neutral" className="text-[10px]">
                          {t("chat.botProposalRepos")}:{" "}
                          {repos.length > 0
                            ? `${repos.length}`
                            : t("chat.botProposalAllRepos")}
                        </Badge>
                      </div>
                    </div>
                    <Button
                      size="sm"
                      type="button"
                      disabled={!hasToken || confirmingProposalId !== null}
                      onClick={() => void handleConfirmBotProposal(proposal)}
                      className="shrink-0"
                    >
                      {isConfirming ? (
                        <>
                          <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                          {t("chat.botProposalConfirming")}
                        </>
                      ) : (
                        <>
                          <CheckCircle className="h-3.5 w-3.5" />
                          {t("chat.botProposalConfirm")}
                        </>
                      )}
                    </Button>
                  </Card>
                );
              })}
            </div>
          )}
          {channelActionProposals.length > 0 &&
            onConfirmActionProposal &&
            onDismissActionProposal && (
              <div className="flex max-h-[40vh] flex-col gap-2 overflow-y-auto thin-scroll">
                {channelActionProposals.map((proposal) => (
                  <ActionProposalCard
                    key={proposal.id}
                    proposal={proposal}
                    botById={botById}
                    hasToken={hasToken}
                    onConfirm={onConfirmActionProposal}
                    onDismiss={onDismissActionProposal}
                  />
                ))}
              </div>
            )}
          {slashQuery !== null && (
            <div
              data-testid="slash-picker"
              className="absolute bottom-full left-0 z-40 mb-2 w-96 max-w-full overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-lg"
            >
              <ScrollArea
                className="max-h-80"
                viewportRef={slashViewportRef}
                viewportClassName="[&>div]:!block"
              >
                {slashItems.length === 0 ? (
                  <div className="px-2.5 py-2 text-[11px] text-fg-subtle">
                    {t("chat.slashEmpty")}
                  </div>
                ) : (
                  slashItems.map((item, idx) => {
                    const startsGroup =
                      idx === 0 || slashItems[idx - 1].kind !== item.kind;
                    const isActive = idx === slashIndex;
                    const runsNow =
                      item.kind === "command" && !item.command.takesArgument;
                    return (
                      // The marker wraps the group label too, so scrolling reveals both.
                      <div
                        key={item.key}
                        data-active={isActive ? "true" : undefined}
                      >
                        {startsGroup && (
                          <>
                            {idx > 0 && <Separator className="my-1" />}
                            <div className="px-2 pb-0.5 pt-1 text-[10px] font-semibold text-fg-subtle">
                              {t(SLASH_GROUP_LABELS[item.kind])}
                            </div>
                          </>
                        )}
                        <Button
                          variant="ghost"
                          type="button"
                          disabled={item.disabled}
                          data-testid={`slash-item-${item.key}`}
                          onMouseDown={(e) => e.preventDefault()}
                          onClick={() => pickSlashItem(item)}
                          className={cn(
                            "h-auto flex w-full items-center justify-start gap-2 whitespace-normal rounded-md px-2 py-1.5 text-left text-xs",
                            isActive
                              ? "bg-sidebar-accent text-fg"
                              : "text-fg hover:bg-bg-hover",
                          )}
                        >
                          {item.kind === "command" ? (
                            <Terminal className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          ) : item.kind === "mcp" ? (
                            <PlugCharging className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          ) : (
                            <Sparkle className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          )}
                          <div className="min-w-0 flex-1">
                            <div className="truncate font-medium">
                              {item.label}
                            </div>
                            <div className="truncate text-[10px] text-fg-subtle">
                              {item.subtitle}
                            </div>
                          </div>
                          {item.badge && (
                            <Badge
                              variant="neutral"
                              className="shrink-0 text-[9px]"
                            >
                              {item.badge}
                            </Badge>
                          )}
                          {isActive && runsNow && (
                            <span className="flex shrink-0 items-center gap-1 text-[10px] text-fg-subtle">
                              {t("chat.slashRunNow")}
                              <Kbd>Enter</Kbd>
                            </span>
                          )}
                        </Button>
                      </div>
                    );
                  })
                )}
              </ScrollArea>
            </div>
          )}

          {mentionQuery !== null && (
            <div
              data-testid="mention-picker"
              className="absolute bottom-full left-0 z-40 mb-2 w-72 overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-lg"
            >
              <ScrollArea
                className="max-h-56"
                viewportRef={mentionViewportRef}
                viewportClassName="[&>div]:!block"
              >
                {filteredMentions.length === 0 ? (
                  <div className="px-2.5 py-2 text-[11px] text-fg-subtle">
                    {t("common.none")}
                  </div>
                ) : (
                  filteredMentions.map((bot, idx) => (
                    <Button
                      key={bot.id}
                      variant="ghost"
                      type="button"
                      data-testid={`mention-option-${bot.id}`}
                      data-active={idx === mentionIndex ? "true" : undefined}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => insertMentionFromTrigger(bot)}
                      className={cn(
                        "h-auto flex w-full items-center justify-start gap-2 whitespace-normal rounded-md px-2 py-1.5 text-left text-xs",
                        idx === mentionIndex
                          ? "bg-sidebar-accent text-fg"
                          : "text-fg hover:bg-bg-hover",
                      )}
                    >
                      <BotAvatar avatar={bot.avatar} size={20} label={bot.name} />
                      <span className="font-medium">@{bot.name}</span>
                      <span className="ml-auto truncate text-[10px] text-fg-subtle">
                        {bot.role}
                      </span>
                    </Button>
                  ))
                )}
              </ScrollArea>
            </div>
          )}

          {composerBlockedMessage && (
            <Alert
              variant="warn"
              data-testid="chat-provider-warning"
              className="flex flex-wrap items-center justify-between gap-2 py-2.5"
            >
              <AlertDescription className="flex min-w-0 flex-1 items-center gap-2 text-xs">
                <WarningCircle className="h-4 w-4 shrink-0" />
                <span>{composerBlockedMessage}</span>
              </AlertDescription>
              {onOpenProviderSettings && (
                <Button
                  variant="outline"
                  size="sm"
                  type="button"
                  onClick={onOpenProviderSettings}
                  className="h-7 shrink-0 text-[11px]"
                >
                  {t("provider.configureBtn")}
                </Button>
              )}
            </Alert>
          )}

          <PromptInput onSubmit={() => void handleSubmit()}>
            {(previewableAttachments.length > 0 || isUploading) && (
              <div
                data-testid="chat-attachment-previews"
                className="mb-2 flex flex-wrap items-center gap-2"
              >
                {previewableAttachments.map((att) => {
                  const lbl = attachmentLabel(att);
                  return (
                    <div
                      key={att.ref.id}
                      data-testid={`attachment-preview-${att.ref.id}`}
                      className="group/prev relative h-14 w-14 shrink-0 overflow-hidden rounded-lg border border-border bg-bg-elevated"
                    >
                      <div
                        role="button"
                        tabIndex={0}
                        aria-label={`${t("chat.previewAttachment")} ${lbl}`}
                        title={`${lbl} (${att.ref.filename})`}
                        onClick={() => openPendingPreview(att)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            openPendingPreview(att);
                          }
                        }}
                        className="flex h-full w-full cursor-pointer items-center justify-center"
                      >
                        {att.kind === "image" && att.previewDataUrl ? (
                          <img
                            src={att.previewDataUrl}
                            alt={lbl}
                            className="h-full w-full object-cover transition-transform duration-150 group-hover/prev:scale-105"
                          />
                        ) : (
                          <div className="flex h-full w-full flex-col items-center justify-center gap-0.5 bg-bg-elevated text-fg-muted">
                            <Play className="h-5 w-5" weight="fill" />
                            <span className="max-w-[48px] truncate text-[9px]">
                              {lbl}
                            </span>
                          </div>
                        )}
                      </div>
                      <span className="pointer-events-none absolute bottom-1 left-1 rounded bg-black/70 px-1 py-px font-mono text-[9px] font-medium leading-none text-white">
                        #{att.displayIndex ?? 1}
                      </span>
                      <Button
                        data-no-press-scale
                        variant="ghost"
                        size="icon-sm"
                        type="button"
                        data-testid={`remove-attachment-${att.ref.id}`}
                        aria-label={`${t("chat.removeAttachment")} ${lbl}`}
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={(e) => {
                          e.stopPropagation();
                          removeAttachment(att.ref.id);
                        }}
                        className="absolute right-0.5 top-0.5 h-5 w-5 rounded-full bg-black/75 p-0 text-white hover:bg-black hover:text-white"
                      >
                        <X className="h-3 w-3" weight="bold" />
                      </Button>
                    </div>
                  );
                })}
                {isUploading && (
                  <Badge
                    variant="info"
                    className="gap-1 rounded-full px-2 py-0.5 text-[11px]"
                  >
                    <SpinnerGap className="h-3 w-3 animate-spin" />
                    <span>{t("chat.uploadingAttachment")}</span>
                  </Badge>
                )}
              </div>
            )}
            <PromptInputRichEditor
              ref={editorRef}
              value={draft}
              onChange={handleDraftChange}
              tokenVersion={attachmentVersion + enabledBots.length * 10000}
              resolveToken={resolveComposerToken}
              onClickToken={handleClickInlineToken}
              onTokensRemoved={handleTokensRemoved}
              onPasteFiles={(files) => {
                if (hasToken) void uploadAttachmentFiles(files);
              }}
              onMentionTriggerChange={(trig) => {
                setMentionQuery(trig ? trig.query : null);
                if (trig) setMentionIndex(0);
              }}
              onSlashTriggerChange={(trig) => {
                setSlashQuery(trig ? trig.query : null);
                if (trig) setSlashIndex(0);
              }}
              onKeyDown={(e) => {
                if (slashQuery !== null && !e.nativeEvent.isComposing) {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    setSlashQuery(null);
                    return;
                  }
                  if (e.key === "Enter" || e.key === "Tab") {
                    e.preventDefault();
                    e.stopPropagation();
                    const picked =
                      slashItems[Math.min(slashIndex, slashItems.length - 1)];
                    if (picked && !picked.disabled) {
                      pickSlashItem(picked);
                    } else if (e.key === "Enter") {
                      setSlashQuery(null);
                    }
                    return;
                  }
                  if (slashItems.length > 0) {
                    if (e.key === "ArrowDown") {
                      e.preventDefault();
                      setSlashIndex((prev) => (prev + 1) % slashItems.length);
                      return;
                    }
                    if (e.key === "ArrowUp") {
                      e.preventDefault();
                      setSlashIndex(
                        (prev) =>
                          (prev - 1 + slashItems.length) % slashItems.length,
                      );
                      return;
                    }
                  }
                }
                if (mentionQuery !== null && !e.nativeEvent.isComposing) {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    setMentionQuery(null);
                    return;
                  }
                  if (e.key === "Enter" || e.key === "Tab") {
                    e.preventDefault();
                    e.stopPropagation();
                    if (filteredMentions.length > 0) {
                      const picked =
                        filteredMentions[
                          Math.min(mentionIndex, filteredMentions.length - 1)
                        ];
                      if (picked) {
                        insertMentionFromTrigger(picked);
                      }
                    } else if (e.key === "Enter") {
                      setMentionQuery(null);
                    }
                    return;
                  }
                  if (filteredMentions.length > 0) {
                    if (e.key === "ArrowDown") {
                      e.preventDefault();
                      setMentionIndex(
                        (prev) => (prev + 1) % filteredMentions.length,
                      );
                      return;
                    }
                    if (e.key === "ArrowUp") {
                      e.preventDefault();
                      setMentionIndex(
                        (prev) =>
                          (prev - 1 + filteredMentions.length) %
                          filteredMentions.length,
                      );
                      return;
                    }
                  }
                }
              }}
              onBlur={() => {
                setMentionQuery(null);
              }}
              onSubmitShortcut={() => void handleSubmit()}
              disabled={!hasToken}
              placeholder={
                !hasToken ? t("common.readonlyTooltip") : placeholder
              }
            />
            <PromptInputToolbar>
              <PromptInputTools className="shrink-0">
                {/* shadcn-file-input */}
                <input
                  ref={fileInputRef}
                  type="file"
                  multiple
                  className="hidden"
                  onChange={(e) => {
                    const list = Array.from(e.target.files ?? []);
                    e.target.value = "";
                    if (list.length > 0) {
                      void uploadAttachmentFiles(list);
                    }
                  }}
                />
                <Popover open={mentionOpen} onOpenChange={setMentionOpen}>
                  <PopoverTrigger asChild>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      className="h-8 w-8 rounded-full border border-border-strong"
                      disabled={!hasToken || isUploading}
                      aria-label={t("chat.addMenu")}
                      title={t("chat.addMenu")}
                    >
                      {isUploading ? (
                        <SpinnerGap size={15} className="animate-spin" />
                      ) : (
                        <Plus size={16} />
                      )}
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent
                    align="start"
                    side="top"
                    className="max-h-[50vh] w-64 overflow-y-auto rounded-xl p-1.5"
                  >
                    <Button
                      variant="ghost"
                      type="button"
                      onClick={() => {
                        setMentionOpen(false);
                        fileInputRef.current?.click();
                      }}
                      className="flex h-auto w-full items-center justify-start gap-2 rounded-md px-2 py-1.5 text-left text-xs text-fg hover:bg-bg-hover"
                    >
                      <UploadSimple className="h-3.5 w-3.5 text-fg-muted" />
                      <span>{t("chat.attachFile")}</span>
                    </Button>
                    <Button
                      variant="ghost"
                      type="button"
                      onClick={() => {
                        setMentionOpen(false);
                        setSlashQuery("");
                        setSlashIndex(0);
                      }}
                      className="flex h-auto w-full items-center justify-start gap-2 rounded-md px-2 py-1.5 text-left text-xs text-fg hover:bg-bg-hover"
                    >
                      <Sparkle className="h-3.5 w-3.5 text-fg-muted" />
                      <span>{t("chat.slashMenuEntry")}</span>
                    </Button>
                    {messages.length === 0 && !draft.trim() && (
                      <>
                        <div className="my-1 border-t border-border/60" />
                        <Suggestions className="flex-col items-stretch">
                          {starterSuggestions.map((s) => (
                            <Suggestion
                              key={s}
                              suggestion={s}
                              className="h-auto justify-start whitespace-normal rounded-lg border-transparent py-2 text-left"
                              onClick={(val) => {
                                setDraftForChannel(channelId, val);
                                setMentionOpen(false);
                              }}
                            />
                          ))}
                        </Suggestions>
                      </>
                    )}
                  </PopoverContent>
                </Popover>
                <PermissionPresetMenu
                  token={token}
                  repoPath={repoPath}
                  hasToken={hasToken}
                  sessionKey={channelId}
                />
              </PromptInputTools>

              <PromptInputTools className="ml-auto justify-end">
                {(() => {
                  const budget = chatState?.channel_budgets?.[channelId];
                  if (!budget) return null;
                  const isRouter =
                    channelId === "superagent" ||
                    budget.budget_kind === "router";
                  const pct = Math.min(100, Math.round(budget.usage_ratio * 100));
                  const fmtTok = formatTokenCount;
                  const toneClass = isRouter
                    ? "border-border-strong text-muted-foreground"
                    : pct >= 85
                      ? "border-status-danger/50 text-status-danger"
                      : pct >= budget.auto_compact_threshold
                        ? "border-status-warn/50 text-status-warn"
                        : "border-border-strong text-muted-foreground";
                  return (
                    <Popover>
                      <PopoverTrigger asChild>
                        <Button
                          variant="outline"
                          size="sm"
                          className={cn(
                            "h-7 rounded-full px-2.5 text-[11px] tabular-nums",
                            toneClass,
                          )}
                          aria-label={t(
                            isRouter
                              ? "chat.routerBudgetTitle"
                              : "chat.contextBudgetTitle",
                          )}
                        >
                          {isRouter
                            ? t("chat.routerHistoryPill", {
                                count: budget.message_count,
                              })
                            : `${fmtTok(budget.estimated_tokens)} / ${fmtTok(budget.context_window)} · ${pct}%`}
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent align="end" className="w-72 p-3">
                        <div className="flex flex-col gap-2.5">
                          <div className="flex items-center justify-between gap-2 text-xs font-medium">
                            <span>
                              {t(
                                isRouter
                                  ? "chat.routerBudgetTitle"
                                  : "chat.contextBudgetTitle",
                              )}
                            </span>
                            {isRouter ? (
                              <Badge variant="neutral" className="text-[10px]">
                                {t("chat.routerBudgetBadge")}
                              </Badge>
                            ) : (
                              <span className="tabular-nums text-fg-muted">
                                {pct}%
                              </span>
                            )}
                          </div>
                          {isRouter ? (
                            <p className="text-[11px] leading-relaxed text-fg-muted">
                              {t("chat.routerBudgetExplain")}
                            </p>
                          ) : (
                            <>
                              {budget.model_name && (
                                <div className="truncate font-mono text-[10px] text-fg-subtle">
                                  {budget.model_name}
                                  {budget.soft_context_budget
                                    ? ` · ${fmtTok(budget.soft_context_budget)}`
                                    : ""}
                                </div>
                              )}
                              <Progress value={pct} className="h-1.5" />
                            </>
                          )}
                          <div className="grid grid-cols-2 gap-1.5 text-[11px] text-fg-muted tabular-nums">
                            <span>
                              {t("chat.contextMessages", {
                                count: budget.message_count,
                              })}
                            </span>
                            <span>
                              {t("chat.contextCompacted", {
                                count: budget.compacted_count,
                              })}
                            </span>
                            {!isRouter && (
                              <>
                                <span>
                                  {t("chat.contextInTok", {
                                    count: fmtTok(budget.total_input_tokens),
                                  })}
                                </span>
                                <span>
                                  {t("chat.contextOutTok", {
                                    count: fmtTok(budget.total_output_tokens),
                                  })}
                                </span>
                              </>
                            )}
                          </div>
                          {onCompactChannel && (
                            <Button
                              variant="outline"
                              size="sm"
                              disabled={!hasToken || budget.message_count <= 10}
                              onClick={() => void onCompactChannel(channelId)}
                            >
                              {t("chat.compactContextBtn")}
                            </Button>
                          )}
                        </div>
                      </PopoverContent>
                    </Popover>
                  );
                })()}
                {!isBotDm && (
                  <>
                    <Select
                      value={routerMode}
                      disabled={!hasToken || chatOrgBusy}
                      onValueChange={(value) =>
                        onChangeRouterMode(value as SuperAgentRouterMode)
                      }
                    >
                      <SelectTrigger
                        aria-label={t("chat.router")}
                        title={t(
                          routerMode === "auto"
                            ? "chat.routerHybrid"
                            : "chat.routerRule",
                        )}
                        className="w-auto max-w-[128px] rounded-full border-border-strong bg-transparent text-muted-foreground"
                      >
                        <span>
                          {t(
                            routerMode === "auto"
                              ? "chat.router"
                              : "chat.routerRule",
                          )}
                        </span>
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="auto">
                          {t("chat.routerHybrid")}
                        </SelectItem>
                        <SelectItem value="rule_only">
                          {t("chat.routerRule")}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                    <div className="inline-flex h-8 min-w-0 items-center gap-1.5 rounded-full border border-border-strong px-2.5 text-xs text-muted-foreground">
                      <span className="truncate">{t("chat.autoDispatch")}</span>
                      <Switch
                        checked={autoDispatch}
                        disabled={!hasToken || chatOrgBusy}
                        onCheckedChange={onToggleAutoDispatch}
                        aria-label={t("chat.autoDispatch")}
                      />
                    </div>
                  </>
                )}
              </PromptInputTools>
              <PromptInputSubmit
                status={sending ? "submitted" : "ready"}
                locked={!hasToken}
                disabled={
                  !hasToken ||
                  isComposerBlocked ||
                  (!draft.trim() && pendingAttachments.length === 0) ||
                  sending ||
                  isUploading
                }
                onStop={
                  sending && hasToken && onStopMessage
                    ? () => onStopMessage(channelId)
                    : undefined
                }
                ariaLabel={
                  sending && onStopMessage ? t("chat.stop") : t("chat.send")
                }
              />
            </PromptInputToolbar>
          </PromptInput>
        </div>
      </div>

      {activeBot && onUpdateBotModel && (
        <BotModelDialog
          bot={activeBot}
          settings={settings}
          open={modelDialogBotId === activeBot.id}
          onOpenChange={(open) =>
            setModelDialogBotId(open ? activeBot.id : null)
          }
          onSave={onUpdateBotModel}
        />
      )}

      <Dialog
        open={previewModal !== null}
        onOpenChange={(open) => {
          if (!open) setPreviewModal(null);
        }}
      >
        <DialogContent className="max-w-3xl">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2 text-sm">
              <span>{previewModal?.label ?? t("chat.attachmentPreviewTitle")}</span>
              {previewModal && (
                <span className="truncate font-mono text-[11px] font-normal text-fg-subtle">
                  {previewModal.filename} ({formatByteSize(previewModal.bytes)})
                </span>
              )}
            </DialogTitle>
          </DialogHeader>
          {previewModal && (
            <div className="flex max-h-[65vh] items-center justify-center overflow-hidden rounded-lg border border-border bg-bg-base p-2">
              {previewModal.kind === "image" ? (
                <img
                  src={previewModal.src}
                  alt={previewModal.filename}
                  className="max-h-[60vh] max-w-full rounded object-contain"
                />
              ) : (
                <video
                  src={previewModal.src}
                  controls
                  className="max-h-[60vh] max-w-full rounded"
                />
              )}
            </div>
          )}
          <DialogFooter>
            {previewModal?.pendingAttId && (
              <Button
                variant="danger"
                size="sm"
                type="button"
                onClick={() => removeAttachment(previewModal.pendingAttId!)}
              >
                <Trash className="h-3.5 w-3.5" />
                {t("chat.removeAttachment")}
              </Button>
            )}
            <Button
              variant="secondary"
              size="sm"
              type="button"
              onClick={() => setPreviewModal(null)}
            >
              {t("common.close")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
        </>
      )}
    </div>
  );
}

/** Reveals older messages and keeps the ones on screen in place. */
function LoadEarlierMessages({
  hiddenCount,
  onLoad,
}: {
  hiddenCount: number;
  onLoad: () => void;
}) {
  const { t } = useI18n();
  const { viewportRef } = useConversation();
  // Distance from the bottom, saved before older rows appear. WebKit has no scroll anchoring.
  const distanceRef = useRef<number | null>(null);

  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (el && distanceRef.current !== null) {
      el.scrollTop = el.scrollHeight - distanceRef.current;
    }
    distanceRef.current = null;
  }, [hiddenCount, viewportRef]);

  if (hiddenCount === 0) return null;
  return (
    <Button
      variant="ghost"
      size="sm"
      type="button"
      data-testid="load-earlier-messages"
      onClick={() => {
        const el = viewportRef.current;
        distanceRef.current = el ? el.scrollHeight - el.scrollTop : null;
        onLoad();
      }}
      className="self-center rounded-full font-normal"
    >
      <ArrowUp className="h-3 w-3" />
      {t("chat.loadEarlierMessages", { count: hiddenCount })}
    </Button>
  );
}

interface ChatMessageRowProps {
  message: ChatMessage;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  botById: Map<string, BotProfile>;
  bots: BotProfile[];
  token: string | null;
  repoPath: string | null;
  hasToken: boolean;
  confirming: boolean;
  busyKeys: ReadonlySet<string>;
  /** Changes every minute to refresh the relative timestamp. */
  minuteTick: number;
  handlers: ChatRowHandlers;
}

/** Every refresh parses new message objects, so messages are compared by content. */
function areRowPropsEqual(
  prev: ChatMessageRowProps,
  next: ChatMessageRowProps,
): boolean {
  const { message: prevMessage, ...prevRest } = prev;
  const { message: nextMessage, ...nextRest } = next;
  const keys = Object.keys(nextRest) as Array<keyof typeof nextRest>;
  return (
    keys.every((key) => Object.is(prevRest[key], nextRest[key])) &&
    (prevMessage === nextMessage ||
      JSON.stringify(prevMessage) === JSON.stringify(nextMessage))
  );
}

const ChatMessageRow = memo(function ChatMessageRow({
  message,
  views,
  settings,
  botById,
  bots,
  token,
  repoPath,
  hasToken,
  confirming,
  busyKeys,
  handlers,
}: ChatMessageRowProps) {
  const {
    onOpenWorkItem,
    onApprove,
    onVerifyMerge,
    onOpenVerifyMerge,
    onAdoptDecision,
    onResumeInterrupted,
    onAbandonInterrupted,
    onRefreshViews,
    onPreviewImage,
  } = handlers;
  const { t } = useI18n();
  const isUser = message.role === "user";
  const isSuper = message.role === "superagent";
  const relTime =
    formatRelativeTime(message.created_at_ms, t) ||
    formatClock(message.created_at_ms);

  const senderBot = message.bot_id
    ? (botById.get(message.bot_id) ?? null)
    : null;

  const linkedIds = useMemo(() => {
    const set = new Set<number>(message.linked_work_item_ids ?? []);
    for (const step of message.dispatch?.steps ?? []) {
      if (typeof step.work_item_id === "number") {
        set.add(step.work_item_id);
      }
    }
    return Array.from(set);
  }, [message]);

  const classified = useMemo(
    () => (isUser ? { kind: "normal" as const } : classifyAssistantChatContent(message.content)),
    [isUser, message.content],
  );

  // Skip routine raw-English event chatter completely when it carries no card/attachments.
  if (
    classified.kind === "suppress" &&
    !message.dispatch &&
    !message.comparison &&
    !(message.attachments && message.attachments.length > 0) &&
    linkedIds.length === 0
  ) {
    return null;
  }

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
        {!isUser && (
          <div className="flex items-center gap-2 text-xs">
            <span className="font-semibold">
              {isSuper
                ? t("chat.superagentTitle")
                : message.author_name || senderBot?.name || "Bot"}
            </span>
            <span className="text-[11px] tabular-nums text-muted-foreground">
              {relTime}
            </span>
          </div>
        )}
        {isUser ? (
          <RichUserMessage
            text={message.content}
            attachments={message.attachments}
            token={token}
            repoPath={repoPath}
            bots={bots}
          />
        ) : classified.kind === "error_trace" ? (
          <div className="flex w-full flex-col gap-1.5">
            <span className="text-xs text-fg-muted">
              {t("chat.taskErrorOccurred")}
            </span>
            <StackTrace trace={classified.trace} defaultOpen={false}>
              <StackTraceHeader>
                <StackTraceError>
                  <StackTraceErrorType />
                  <StackTraceErrorMessage />
                </StackTraceError>
                <StackTraceActions>
                  <StackTraceCopyButton />
                  <StackTraceExpandButton />
                </StackTraceActions>
              </StackTraceHeader>
              <StackTraceContent>
                <StackTraceFrames />
              </StackTraceContent>
            </StackTrace>
          </div>
        ) : classified.kind === "suppress" ? null : (
          <>
            <MessageContent from="assistant" text={message.content} />
            {message.attachments && message.attachments.length > 0 && (
              <div
                data-testid={`message-attachments-${message.id}`}
                className="flex flex-wrap gap-2"
              >
                {message.attachments.map((att) => (
                  <AttachmentPreview
                    key={att.id}
                    attachment={att}
                    token={token}
                    repoPath={repoPath}
                    onPreview={onPreviewImage}
                  />
                ))}
              </div>
            )}
          </>
        )}
        {classified.kind === "normal" && (
          <MessageActions className="-mt-1 h-5">
            {isUser && (
              <span className="text-[10px] text-muted-foreground">{relTime}</span>
            )}
            <MessageCopyAction
              text={
                isUser ? stripAttachmentMarkers(message.content) : message.content
              }
            />
          </MessageActions>
        )}

        {/* A single hand-over to one Bot is already told by the reply and the task card. */}
        {message.dispatch && !isPlainHandOver(message) && (
          <DispatchPlanCard
            plan={message.dispatch}
            botById={botById}
            pendingConfirmation={Boolean(message.pending_confirmation)}
            hasToken={hasToken}
            confirming={confirming}
            onConfirm={() => handlers.onConfirmDispatch(message.id)}
          />
        )}

        {/* Wave D: Anonymized multi-option comparison card */}
        {message.comparison && (
          <OptionComparisonCard
            comparison={message.comparison}
            comparisonMessageId={message.id}
            token={token}
            hasToken={hasToken}
            onOpenWorkItem={onOpenWorkItem}
          />
        )}

        {/* The card with the live state stays at the message that started the task. */}
        {!message.dispatch && linkedIds.length > 0 && (
          <div className="flex flex-wrap gap-1.5">
            {linkedIds.map((wiId) => (
              <Button
                key={wiId}
                variant="outline"
                size="sm"
                className="h-7 text-[11px]"
                onClick={() => onOpenWorkItem(wiId)}
              >
                {t("chat.openTask", { id: wiId })}
              </Button>
            ))}
          </div>
        )}
        {message.dispatch && linkedIds.length > 0 && (
          <div className="flex w-full flex-col gap-1.5">
            {linkedIds.map((wiId) => (
              <LinkedWorkItemCard
                key={wiId}
                workItemId={wiId}
                views={views}
                settings={settings}
                hasToken={hasToken}
                busyKeys={busyKeys}
                onOpen={(aid) => onOpenWorkItem(wiId, aid)}
                onApprove={onApprove}
                onVerifyMerge={onVerifyMerge}
                onOpenVerifyMerge={onOpenVerifyMerge}
                onAdoptDecision={onAdoptDecision}
                onResumeInterrupted={onResumeInterrupted}
                onAbandonInterrupted={onAbandonInterrupted}
                onRefreshViews={onRefreshViews}
                token={token}
              />
            ))}
          </div>
        )}
      </div>
    </Message>
  );
}, areRowPropsEqual);

function isPlainHandOver(message: ChatMessage): boolean {
  const steps = message.dispatch?.steps ?? [];
  return (
    message.dispatch?.router_engine === "rule" &&
    !message.pending_confirmation &&
    steps.length === 1 &&
    steps[0].status === "dispatched"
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

  const description = plan.denoised_summary || plan.rationale;
  const steps = plan.steps ?? [];
  const allDispatched =
    steps.length > 0 && steps.every((s) => s.status === "dispatched");

  return (
    <div className="w-full">
      {allDispatched && (
        <MessageDivider>{t("chat.dispatchedBadge")}</MessageDivider>
      )}
      <Collapsible
        defaultOpen={pendingConfirmation}
        className="rounded-2xl border border-border bg-card"
      >
        <CollapsibleTrigger asChild>
          <Button
            variant="ghost"
            data-no-press-scale
            className="group h-auto w-full justify-start gap-2 rounded-2xl px-3 py-2.5 text-foreground"
          >
            <FlowArrow size={16} />
            <span className="min-w-0 flex-1 truncate text-left">
              {modeLabel} ·{" "}
              {description
                ? stripMarkdown(description)
                : t("chat.denoisedIntent")}
            </span>
            {pendingConfirmation && (
              <Badge variant="warn">{t("chat.awaitingConfirm")}</Badge>
            )}
            <CaretDown
              size={14}
              className="group-data-[state=open]:rotate-180"
            />
          </Button>
        </CollapsibleTrigger>
        <CollapsibleContent className="flex flex-col gap-2.5 px-3 pb-3 text-xs leading-relaxed text-muted-foreground data-[state=closed]:hidden">
          <div className="flex flex-wrap items-center gap-1.5">
            <span>{engineLabel}</span>
            {plan.fallback_reason && (
              <Badge variant="neutral" className="font-mono text-[10px]">
                {t("chat.routerFallback", { reason: plan.fallback_reason })}
              </Badge>
            )}
          </div>
          {description && <SafeMarkdown text={description} />}
          {steps.length > 0 && (
            <ChainOfThought defaultOpen={pendingConfirmation}>
              <ChainOfThoughtHeader>
                <span>{t("ai.cotHeader", { count: steps.length })}</span>
              </ChainOfThoughtHeader>
              <ChainOfThoughtContent>
                {steps.map((step) => {
                  const bot = botById.get(step.bot_id);
                  const labelName = step.bot_name || bot?.name || step.bot_id;
                  const status =
                    step.status === "failed" || step.error
                      ? "error"
                      : step.status === "dispatched"
                        ? "complete"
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
                  const labelBase = `${step.step_index + 1}. ${step.title} (${labelName})`;
                  const label =
                    step.best_of_n && step.best_of_n > 1
                      ? `${labelBase} · ${t("chat.compareOptionsCount", { count: step.best_of_n })}`
                      : labelBase;
                  return (
                    <ChainOfThoughtStep
                      key={step.step_index}
                      status={status}
                      label={label}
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
        </CollapsibleContent>
      </Collapsible>
    </div>
  );
}

function OptionComparisonCard({
  comparison,
  comparisonMessageId,
  token,
  hasToken,
  onOpenWorkItem,
}: {
  comparison: OptionComparisonRecord;
  comparisonMessageId: number;
  token: string | null;
  hasToken: boolean;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
}) {
  const { t } = useI18n();
  const [adoptingId, setAdoptingId] = useState<number | null>(null);
  const [localAdoptedId, setLocalAdoptedId] = useState<number | null>(null);
  const [localRevealed, setLocalRevealed] = useState<
    Record<number, { driver: string; botName: string | null }>
  >({});

  const adoptedId =
    comparison.adopted_attempt_id ?? localAdoptedId ?? null;
  const mergedId = comparison.merged_attempt_id ?? null;
  const superseded = Boolean(comparison.superseded);
  const decided = adoptedId !== null || mergedId !== null;
  // B3: Strictly require the immutable originating repo_path — never fall back to ambient repoPath!
  const targetRepo = comparison.repo_path ?? null;

  const handleAdopt = async (opt: OptionComparisonRecord["options"][number]) => {
    if (!hasToken || adoptingId !== null || superseded || !targetRepo) return;
    setAdoptingId(opt.attempt_id);
    try {
      // B4: Never reclaim winning workspace when the option has code changes!
      const res = await adoptWorkItemOption(
        token,
        comparison.work_item_id,
        opt.attempt_id,
        targetRepo,
        !opt.has_diff,
        {
          expectedRevision: opt.candidate_revision,
          expectedRepoPath: targetRepo,
          comparisonMessageId,
        },
      );
      setLocalAdoptedId(res.adopted_attempt_id);
      setLocalRevealed((prev) => ({
        ...prev,
        [res.adopted_attempt_id]: {
          driver: res.revealed_driver,
          botName: res.revealed_bot_name ?? null,
        },
      }));
      toast.success(
        t("chat.compareAdoptedToast", {
          count: res.reclaimed_siblings,
        }),
      );
    } catch (err) {
      toast.error(t("chat.compareAdoptFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setAdoptingId(null);
    }
  };

  return (
    <Card
      data-testid={`comparison-card-${comparison.work_item_id}`}
      className="flex w-full flex-col gap-3 rounded-2xl border border-border bg-card p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Sparkle className="h-4 w-4 shrink-0 text-primary" />
          <span className="truncate text-xs font-semibold text-foreground">
            {t("chat.compareTitle")} · #{comparison.work_item_id}
          </span>
        </div>
        <Badge
          variant={superseded ? "neutral" : decided ? "ok" : "neutral"}
          className="text-[10px]"
        >
          {superseded
            ? t("chat.compareSuperseded")
            : decided
              ? t("chat.compareRevealed")
              : t("chat.compareBlindBadge")}
        </Badge>
      </div>

      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        {comparison.options.map((opt) => {
          const isAdopted = adoptedId === opt.attempt_id;
          const isMerged = mergedId === opt.attempt_id;
          const isWinner = isAdopted || isMerged;
          const revealed = localRevealed[opt.attempt_id];
          const driverName = opt.revealed_driver ?? revealed?.driver ?? null;
          const botName = opt.revealed_bot_name ?? revealed?.botName ?? null;
          const elapsedSec =
            opt.elapsed_ms > 0 ? `${Math.max(1, Math.round(opt.elapsed_ms / 1000))}s` : null;

          return (
            <div
              key={opt.attempt_id}
              className={cn(
                "flex flex-col gap-2 rounded-xl border p-2.5 text-xs",
                isWinner
                  ? "border-primary/50 bg-primary/5"
                  : "border-border bg-background/50",
              )}
            >
              <div className="flex items-center justify-between gap-1.5">
                <div className="flex min-w-0 items-center gap-1.5">
                  <span className="font-semibold text-foreground">
                    {opt.label}
                  </span>
                  {elapsedSec && (
                    <span className="font-mono text-[10px] text-muted-foreground">
                      {elapsedSec}
                    </span>
                  )}
                </div>
                {isMerged ? (
                  <Badge variant="ok" className="text-[10px]">
                    {t("chat.compareMergedBadge")}
                  </Badge>
                ) : isAdopted ? (
                  <Badge variant="ok" className="text-[10px]">
                    {t("chat.compareAdoptedBadge")}
                  </Badge>
                ) : null}
              </div>

              {(botName || driverName) && decided && (
                <div className="flex flex-wrap items-center gap-1 text-[10px] text-muted-foreground">
                  <span>{t("chat.compareSourceLabel")}:</span>
                  <span className="font-medium text-foreground">
                    {botName ? `${botName} (${driverName ?? ""})` : driverName}
                  </span>
                </div>
              )}

              <OptionSummary text={opt.summary} />

              {opt.changed_files.length > 0 && (
                <div className="flex flex-wrap gap-1">
                  {opt.changed_files.slice(0, 4).map((f) => (
                    <Badge
                      key={f}
                      variant="neutral"
                      className="max-w-full truncate font-mono text-[9px]"
                    >
                      {f}
                    </Badge>
                  ))}
                  {opt.changed_files.length > 4 && (
                    <Badge variant="neutral" className="text-[9px]">
                      +{opt.changed_files.length - 4}
                    </Badge>
                  )}
                </div>
              )}

              <div className="mt-auto flex items-center justify-end gap-1.5 pt-1">
                {opt.has_diff && (
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      onOpenWorkItem(comparison.work_item_id, opt.attempt_id)
                    }
                  >
                    {t("chat.compareViewDiff")}
                  </Button>
                )}
                {!decided && !superseded && (
                  <Button
                    variant="default"
                    size="sm"
                    disabled={!hasToken || adoptingId !== null || !targetRepo}
                    onClick={() => void handleAdopt(opt)}
                  >
                    {adoptingId === opt.attempt_id && (
                      <SpinnerGap className="h-3 w-3 animate-spin" />
                    )}
                    {t("chat.compareAdoptBtn")}
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </Card>
  );
}

const OPTION_SUMMARY_PREVIEW_CHARS = 220;

function OptionSummary({ text }: { text: string }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const plain = useMemo(() => stripMarkdown(text), [text]);
  const bodyClass =
    "break-words text-[11px] leading-relaxed text-muted-foreground";

  if (plain.length <= OPTION_SUMMARY_PREVIEW_CHARS) {
    return (
      <div className={bodyClass}>
        <SafeMarkdown text={text} />
      </div>
    );
  }
  return (
    <Collapsible open={open} onOpenChange={setOpen}>
      {!open && <p className={cn("line-clamp-4", bodyClass)}>{plain}</p>}
      <CollapsibleContent className={bodyClass}>
        <SafeMarkdown text={text} />
      </CollapsibleContent>
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-no-press-scale
          className="mt-1 h-6 gap-1 px-1.5 text-[10px] font-normal"
        >
          <CaretDown
            className={cn("h-3 w-3 transition-transform", open && "rotate-180")}
          />
          {t("inspector.tabDetails")}
        </Button>
      </CollapsibleTrigger>
    </Collapsible>
  );
}

function LinkedWorkItemCard({
  workItemId,
  views,
  settings,
  hasToken,
  busyKeys,
  onOpen,
  onApprove,
  onVerifyMerge,
  onOpenVerifyMerge,
  onAdoptDecision,
  onResumeInterrupted,
  onAbandonInterrupted,
  onRefreshViews,
  token,
}: {
  workItemId: number;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  hasToken: boolean;
  busyKeys: ReadonlySet<string>;
  onOpen: (attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
  onOpenVerifyMerge?: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  onResumeInterrupted?: (fact: InterruptionFact) => void;
  onAbandonInterrupted?: (fact: InterruptionFact) => void;
  onRefreshViews?: () => void;
  token: string | null;
}) {
  const { t } = useI18n();
  const [adopting, setAdopting] = useState(false);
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

  // Prioritize actual pending decision type over generic merge buttons.
  const pendingAttention =
    activeAid !== undefined ? getAttemptPendingAttention(views, activeAid) : [];
  const interruption =
    activeAid !== undefined ? getAttemptInterruption(views, activeAid) : null;
  const questionAttention =
    pendingAttention.find(
      (item) => classifyAttention(views, item) === "question",
    ) ?? null;
  const mergeReconcileAttention =
    pendingAttention.find((item) => isMergeReconcile(item)) ?? null;
  const approvableAttention =
    pendingAttention.find(
      (item) =>
        classifyAttention(views, item) !== "result" &&
        classifyAttention(views, item) !== "question" &&
        !isMergeReconcile(item) &&
        item.attention.blocking &&
        item.attention.request_id !== undefined &&
        item.attention.request_id !== null,
    ) ?? null;
  const hasSpecificPending =
    interruption !== null ||
    questionAttention !== null ||
    mergeReconcileAttention !== null ||
    approvableAttention !== null;

  const attStateNorm = (diff?.state ?? wi?.state ?? "")
    .trim()
    .toLowerCase()
    .replace(/[\s_-]+/g, "");
  const isRunning =
    driverState === "Running" ||
    attStateNorm === "executing" ||
    attStateNorm === "waitingchildren" ||
    attStateNorm === "running" ||
    attStateNorm === "verifying" ||
    attStateNorm === "integrating";
  const isDone = attStateNorm === "integrated" || attStateNorm === "succeeded";
  const isFailed = attStateNorm === "failed";

  // The recipe dialog can supply a missing recipe. The direct request cannot.
  const hasVerifyRecipe = Boolean(
    meta?.verify_program?.trim() || settings?.default_verify_program?.trim(),
  );
  const readiness =
    activeAid !== undefined ? getAttemptMergeReadiness(views, activeAid) : null;
  const canVerifyMerge =
    !hasSpecificPending &&
    Boolean(readiness?.canVerifyMerge) &&
    (onOpenVerifyMerge !== undefined || hasVerifyRecipe);
  const canAdopt = !hasSpecificPending && Boolean(readiness?.canAdopt);

  const handleAdopt = async (attemptId: number) => {
    if (adopting) return;
    setAdopting(true);
    try {
      if (onAdoptDecision) {
        await onAdoptDecision(attemptId);
      } else if (views) {
        await adoptWorkItemOption(
          token,
          workItemId,
          attemptId,
          views.repo_path,
          true,
          { expectedRepoPath: views.repo_path },
        );
        toast.success(t("thread.adoptedToast", { id: workItemId }));
      }
    } catch (err) {
      toast.error(t("thread.adoptFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setAdopting(false);
    }
  };

  const spoken = humanizeAttemptSummary(t, {
    state: diff?.state ?? wi?.state ?? "Queued",
    driverState,
    verifyOutcome: diff?.verify_outcome ?? "None",
    isReviewing,
    hasReviewEvent: false,
    needsAttention: Boolean(approvableAttention),
  });

  return (
    <div
      role="link"
      tabIndex={0}
      onClick={() => onOpen(activeAid)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpen(activeAid);
        }
      }}
      className="flex cursor-pointer flex-col gap-2 rounded-lg border border-border bg-bg-surface p-3 transition-colors duration-150 hover:border-border-strong hover:bg-bg-elevated/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        {bot && <BotAvatar avatar={bot.avatar} size={20} />}
        <span className="font-mono text-[11px] text-fg-subtle">
          #{workItemId}
        </span>
        <span className="min-w-0 flex-1 truncate text-xs font-semibold text-fg">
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

      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-fg-muted">
        <span className="flex items-center gap-1.5">
          {approvableAttention || questionAttention || mergeReconcileAttention || interruption ? (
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
          <span>
            {approvableAttention
              ? approvableAttention.attention.summary || spoken.text
              : mergeReconcileAttention
                ? mergeReconcileAttention.attention.summary || spoken.text
                : canAdopt
                  ? t("inbox.resultReady")
                  : canVerifyMerge
                    ? t("inbox.changesReadyToMerge")
                    : spoken.text}
          </span>
        </span>
        {diff && diff.changed_paths.length > 0 && (
          <span className="font-mono text-[10px] text-fg-subtle">
            {t("inbox.filesChanged", { count: diff.changed_paths.length })}
          </span>
        )}
      </div>

      {activeAid !== undefined && !isRunning && (
        <FailedCheckHint
          by={views?.attempt_handoffs?.[String(activeAid)]?.failed_check_by}
        />
      )}

      {activeAid !== undefined && getTeammateIds(views, activeAid).length > 0 && (
        <TeamStrip
          views={views}
          settings={settings}
          attemptIds={[activeAid, ...getTeammateIds(views, activeAid)]}
          onSelect={onOpen}
        />
      )}

      {interruption && (
        <div onClick={(e) => e.stopPropagation()}>
          <InterruptionCard
            fact={interruption}
            autoResume={settings?.automation?.auto_merge ?? false}
            hasToken={hasToken}
            busyKeys={busyKeys}
            onResume={(f) => onResumeInterrupted?.(f)}
            onAbandon={(f) => onAbandonInterrupted?.(f)}
          />
        </div>
      )}

      {!interruption && questionAttention && activeAid !== undefined && (
        <div onClick={(e) => e.stopPropagation()}>
          <QuestionCard
            attemptId={activeAid}
            token={token}
            repoPath={views?.repo_path ?? null}
            hasToken={hasToken}
            onAnswered={onRefreshViews}
          />
        </div>
      )}

      {canAdopt && (
        <div className="text-[11px] text-fg-muted">
          {t("merge.reasonNoCode")}
        </div>
      )}

      {(approvableAttention || canVerifyMerge || canAdopt) && (
        <div onClick={(e) => e.stopPropagation()}>
          <ConfirmationActions>
            {approvableAttention && (
              <ConfirmationAction
                variant="success"
                disabled={!hasToken || isAttemptBusy(busyKeys, activeAid)}
                onClick={() => onApprove(approvableAttention)}
              >
                <CheckCircle className="h-3.5 w-3.5" />
                {t("approval.review")}
              </ConfirmationAction>
            )}
            {canVerifyMerge && activeAid !== undefined && (
              <ConfirmationAction
                variant="success"
                disabled={!hasToken || isAttemptBusy(busyKeys, activeAid)}
                onClick={() => (onOpenVerifyMerge ?? onVerifyMerge)(activeAid)}
              >
                <GitMerge className="h-3.5 w-3.5" />
                {t("handoff.approveDeliver")}
              </ConfirmationAction>
            )}
            {canAdopt && activeAid !== undefined && (
              <ConfirmationAction
                variant="outline"
                disabled={!hasToken || isAttemptBusy(busyKeys, activeAid) || adopting}
                onClick={() => void handleAdopt(activeAid)}
              >
                {adopting ? (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <CheckCircle className="h-3.5 w-3.5" />
                )}
                {adopting ? t("verifyMerge.adopting") : t("verifyMerge.adopt")}
              </ConfirmationAction>
            )}
          </ConfirmationActions>
        </div>
      )}
    </div>
  );
}
