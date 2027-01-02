import { isWindows } from "@/lib/desktop";
import {
  Fragment,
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
  ArrowUp,
  Plus,
  CheckCircle,
  Desktop,
  DeviceMobile,
  DotsThree,
  ListChecks,
  PencilSimple,
  Phone,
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
import { useSidewaysScroll } from "@/lib/canvas-view";
import {
  confirmBotProposal,
  listSkills,
  uploadChatAttachment,
} from "@/lib/api";
import type {
  BotProfile,
  BotDraft,
  BotProposalRecord,
  ChatAttachmentRef,
  ChatGroup,
  ChatMessage,
  ChatRun,
  ChatStateResponse,
  ContextResetCommand,
  DiscoveredSkill,
  UserSettings,
  CardPicks,
} from "@/lib/types";
import { ReadAloud, useReadReplies } from "@/components/ReadAloud";
import { replyWords, stopReading } from "@/lib/readAloud";
import { ApiError, dropMailDraft, sendChatMessage, sendMailDraft } from "@/lib/api";
import { toast } from "@/components/ui/sonner";
import { translateDriver, useI18n } from "@/lib/i18n";
import {
  BUILTIN_SKILL_SOURCE,
  getAvailableBots,
  getInstalledRealProviders,
  isBotProviderAvailable,
  isBotSkillEnabled,
 FIRST_BOT_ID } from "@/lib/bots";
import {
  filterSlashCommands,
  isSlashCommandAvailable,
  matchSlashCommand,
  type SlashCommand,
} from "@/lib/slashCommands";
import {
  formatRelativeTime,
} from "@/lib/humanize";
import { deviceOfChannel, useDevices, useFarBots } from "@/lib/devices";
import { LIVE_EVENT_TRANSITION } from "@/lib/motion";
import { cn, formatClock, isImeKey } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { PermissionPresetMenu } from "./PermissionPresetMenu";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { ContextRing } from "./ContextRing";
import { deviceState, DeviceIcon } from "./DevicesPane";
import { MESSENGER_NAMES } from "./MessengerLinks";
import { ModelPicker, type UpdateBotModel } from "./ModelPicker";
import { isTaskTab, type RightSidebarTab } from "./RightSidebar";
import { BotCard } from "./BotCard";
import { RunCard, RunIcon } from "./RunCard";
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
import { useIsShown, useTypedText } from "@/lib/typed";
import { BotDraftCard, EngineCard } from "./FirstRun";
import { MailDraftCard } from "./MailDraftCard";
import { ReviewNotice } from "./ReviewWorkbench";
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
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Kbd } from "@/components/ui/kbd";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Tip } from "@/components/ui/tooltip";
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
import { Shimmer } from "@/components/ai/shimmer";
import { Suggestion, Suggestions } from "@/components/ai/suggestion";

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
const EMPTY_RUNS: ChatRun[] = [];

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
  onAnswerCard: (message: ChatMessage, card: number, picks: CardPicks) => Promise<void>;
  hasTask: (id: number) => boolean;
  onOpenTask: (id: number) => void;
  onOpenRun: (run: ChatRun) => void;
  onAnswered: () => void;
  onPreviewImage: (src: string, filename: string, bytes: number) => void;
  onRestoreContext?: (channelId: string, messageId: number) => Promise<void>;
  onRetry: (channelId: string) => void;
}

interface ChatViewProps {
  onCall?: (bot: BotProfile) => void;
  drafts: Record<string, string>;
  setDrafts: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  channelId: string;
  chatState: ChatStateResponse | null;
  settings: UserSettings | null;
  installedClis?: string[];
  readyApiProviders?: string[];
  onOpenProviderSettings?: () => void;
  token?: string | null;
  repoPath?: string | null;
  hasToken: boolean;
  chatOrgBusy?: boolean;
  onSendMessage: (
    channelId: string,
    content: string,
    attachments?: ChatAttachmentRef[],
  ) => Promise<boolean>;
  onRetryTurn: (channelId: string) => void;
  onEditGroup: (group: ChatGroup) => void;
  /** Opens a task in its own project. */
  onOpenRun: (run: ChatRun) => void;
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
  onUpdateBotModel?: UpdateBotModel;
  onConfirmActionProposal?: (
    proposalId: string,
    repoPath?: string,
  ) => Promise<void>;
  onDismissActionProposal?: (
    proposalId: string,
    repoPath?: string,
  ) => Promise<void>;
  /** Task shown inside the chat instead of the messages. */
  activeRun?: ChatRun | null;
  onSelectRun: (run: ChatRun | null) => void;
  activeSessionNode?: React.ReactNode;
  /** Tab of the right sidebar, or `null` when it is closed. */
  rightPanel: RightSidebarTab | null;
  onTogglePanel: (tab: RightSidebarTab) => void;
  onProposalConfirmed?: () => void;
  /** Stops the turn that runs in this chat. */
  onStopMessage: (channelId: string) => void;
  onAnswered: () => void;
  /** Opens the window for a new Bot, filled in with a suggestion. */
  onCreateBotFromDraft: (draft: BotDraft) => void;
  onOpenReview: () => void;
}

export function ChatView({
  onCall,
  drafts,
  setDrafts,
  channelId,
  chatState,
  settings,
  installedClis = [],
  readyApiProviders = [],
  onOpenProviderSettings,
  token = null,
  repoPath = null,
  hasToken,
  chatOrgBusy = false,
  onSendMessage,
  onRetryTurn,
  onEditGroup,
  onOpenRun,
  onCompactChannel,
  onResetChannel,
  onRestoreContext,
  onRememberNote,
  onUpdateBotModel,
  onConfirmActionProposal,
  onDismissActionProposal,
  activeRun = null,
  onSelectRun,
  activeSessionNode,
  rightPanel,
  onTogglePanel,
  onProposalConfirmed,
  onStopMessage,
  onAnswered,
  onCreateBotFromDraft,
  onOpenReview,
}: ChatViewProps) {
  const tabStripRef = useSidewaysScroll();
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
      await confirmBotProposal(
        token,
        proposal.id,
        proposal.repo_path ?? repoPath,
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
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const draft = drafts[channelId] ?? "";
  const optimisticSend = optimisticSends[channelId];
  const live = chatState?.live?.[channelId] ?? null;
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

  const farBots = useFarBots();
  const { devices } = useDevices();
  /** The device on which this chat lives, if it is another one. */
  const farDevice = devices.find((d) => d.id === deviceOfChannel(channelId)) ?? null;
  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const enabledBots = useMemo(
    () => allBots.filter((b) => b.enabled),
    [allBots],
  );
  const botById = useMemo(
    () => new Map([...allBots, ...farBots].map((b) => [b.id, b])),
    [allBots, farBots],
  );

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
  const lastSentId = useMemo(
    () => messages.reduce((id, m) => (m.role === "user" ? m.id : id), 0),
    [messages],
  );
  const visibleMessages = useMemo(
    () => (hiddenCount > 0 ? messages.slice(hiddenCount) : messages),
    [messages, hiddenCount],
  );

  const latestHandlers: ChatRowHandlers = {
    onAnswerCard: async (message, card, picks) => {
      try {
        stopReading();
        await sendChatMessage(token, message.channel_id, { card: { message: message.id, card, picks } });
      } catch (err) {
        const known = err instanceof ApiError && err.body === "answered";
        toast.error(t(known ? "card.already" : "card.failed"));
      }
      onAnswered();
    },
    hasTask: (id) => !!chatState?.runs[id],
    onOpenTask: (id) => {
      const run = chatState?.runs[id];
      if (run) onOpenRun(run);
    },
    onOpenRun,
    onAnswered,
    onPreviewImage: (src, filename, bytes) =>
      setPreviewModal({ label: filename, filename, bytes, kind: "image", src }),
    onRestoreContext,
    onRetry: (channel) => {
      stopReading();
      onRetryTurn(channel);
    },
  };
  const latestHandlersRef = useRef(latestHandlers);
  useLayoutEffect(() => {
    latestHandlersRef.current = latestHandlers;
  });
  // Rows check whether an optional handler exists, so a missing one must stay missing.
  const hasRestoreContext = onRestoreContext !== undefined;
  const rowHandlers = useMemo<ChatRowHandlers>(() => {
    const latest = () => latestHandlersRef.current;
    return {
      onAnswerCard: (message, card, picks) => latest().onAnswerCard(message, card, picks),
      hasTask: (id) => latest().hasTask(id),
      onOpenTask: (id) => latest().onOpenTask(id),
      onOpenRun: (run) => latest().onOpenRun(run),
      onAnswered: () => latest().onAnswered(),
      onPreviewImage: (src, filename, bytes) =>
        latest().onPreviewImage(src, filename, bytes),
      onRestoreContext: hasRestoreContext
        ? async (cid, id) => {
            await latest().onRestoreContext?.(cid, id);
          }
        : undefined,
      onRetry: (cid) => latest().onRetry(cid),
    };
  }, [hasRestoreContext]);

  const runs = chatState?.runs;
  // A task has one card with its live state, at the newest message about it.
  const newestMessageOfRun = useMemo(() => {
    const out = new Map<number, number>();
    for (const m of messages) for (const id of m.runs ?? []) out.set(id, m.id);
    return out;
  }, [messages]);
  const queuedIds = useMemo(
    () => new Set(chatState?.queued?.[channelId] ?? []),
    [chatState?.queued, channelId],
  );
  const lastMessage = messages[messages.length - 1];
  useReadReplies(
    `${channelId}:${activeRun?.id ?? ""}`,
    !!settings?.auto_read && hasToken && !activeRun,
    chatState ? `chat-${lastMessage?.id ?? "empty"}` : undefined,
    lastMessage && lastMessage.role !== "user" && !lastMessage.system_event &&
      classifyAssistantChatContent(lastMessage.content).kind === "normal" ? replyWords(lastMessage) : undefined,
  );
  const lastIsShown = useIsShown(lastMessage);
  const openReviews = (chatState?.reviews ?? []).filter((r) => r.channel_id === channelId);
  const mailFault = (err: unknown) => {
    const words = err instanceof Error ? err.message : String(err);
    toast.error(t("mail.failed"), { description: words.includes("changed") ? t("mail.changed") : words });
  };
  const mailDrafts = (chatState?.mail_drafts ?? []).filter((d) => `bot:${d.bot_id}` === channelId);
  const botDrafts = (chatState?.bot_drafts ?? []).filter((d) => d.channel_id === channelId);

  // The first words of Tomo ask for its engine.
  const choosesEngine =
    channelId === `bot:${FIRST_BOT_ID}` &&
    messages.length === 1 &&
    lastMessage.typed === true &&
    lastIsShown &&
    !live &&
    !optimisticSend;

  // The stored message can arrive before the reply does. Drop the local copy then.
  const optimisticMessage =
    optimisticSend &&
    !messages.some(
      (m) => m.role === "user" && m.id > optimisticSend.lastMessageId,
    )
      ? optimisticSend
      : null;
  const providerCheckReady = settings !== null;
  const installedReal = useMemo(
    () => getInstalledRealProviders(installedClis, readyApiProviders),
    [installedClis, readyApiProviders],
  );
  const composerBlockedMessage = useMemo(() => {
    if (farDevice) {
      return farDevice.state === "online"
        ? null
        : t("devices.chatOff", { name: farDevice.name, state: deviceState(t, farDevice) });
    }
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
    farDevice,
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

  /** Open tasks of this chat: the ones that need the user first, then the newest. */
  const openRuns = useMemo(
    () =>
      Object.values(runs ?? {})
        .filter((run) => run.channel_id === channelId && !run.device)
        .filter((run) => run.status === "needs_you" || run.status === "working")
        .sort(
          (a, b) =>
            Number(b.status === "needs_you") - Number(a.status === "needs_you") ||
            b.id - a.id,
        ),
    [runs, channelId],
  );
  // A finished task that is being read keeps its tab. The task panel lists all others.
  const tabRuns =
    activeRun && !openRuns.some((run) => run.id === activeRun.id)
      ? [...openRuns, activeRun]
      : openRuns;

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
    setDraftForChannel(cid, "");
    const saved = await onRememberNote(botId, note, cid);
    if (saved || !mountedRef.current) {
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
        if (live) onStopMessage(cid);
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
    const scopeKey = cid;
    const rawDraft = drafts[cid] ?? "";
    const attachments = channelAttachments[cid] ?? [];
    // Checked before the busy guards below, because `/stop` has to work during a reply.
    const native = attachments.length === 0 ? matchSlashCommand(rawDraft) : null;
    if (native) {
      stopReading();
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
    stopReading();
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
    // Never restore an unsent draft after unmount.
    if (sent || !mountedRef.current) return;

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
    if (farDevice) {
      // The skills of the other device are not known here.
      setSkillsCatalog([]);
      return;
    }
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
  }, [slashQuery, hasToken, token, activeBot?.id, farDevice?.id]);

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

  const placeholder = isGroup
    ? t("chat.composerPlaceholderGroup")
    : t("chat.composerPlaceholderBot", { name: activeBot?.name ?? "Bot" });

  const starterSuggestions = [
    t("chat.suggest1"),
    t("chat.suggest2"),
    t("chat.suggest3"),
  ];

  // During a turn an empty composer stops it, and a filled one sends the next message.
  const hasDraft = draft.trim().length > 0 || pendingAttachments.length > 0;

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
      <header className="flex shrink-0 items-center justify-between gap-3 px-5 py-4">
        <div className="flex min-w-0 items-center gap-2.5">
          {isGroup && activeGroup ? (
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
                  {farDevice && (
                    <Badge variant="neutral" className="gap-1 text-[10px]">
                      <DeviceIcon os={farDevice.os} className="h-2.5 w-2.5" />
                      {farDevice.name}
                    </Badge>
                  )}
                </div>
                {activeBot?.persona_prompt && (
                  <div className="max-w-md truncate text-[11px] text-fg-muted">
                    {activeBot.persona_prompt.trim().split("\n")[0]}
                  </div>
                )}
              </div>
            </>
          )}
        </div>
        <div className={cn("flex shrink-0 items-center gap-1", farDevice && "hidden")}>
          {activeBot && !deviceOfChannel(channelId) && hasToken && (
            <Tip label={t("call.start")} side="bottom">
              <Button variant="ghost" size="icon" aria-label={t("call.start")}
                disabled={!onCall} onClick={() => onCall?.(activeBot)}>
                <Phone size={18} />
              </Button>
            </Tip>
          )}
          <Tip label={t("rightSidebar.tasks")} side="bottom">
            <Button
              variant={rightPanel && isTaskTab(rightPanel) ? "secondary" : "ghost"}
              size="icon-sm"
              data-testid="chat-header-tasks-btn"
              className="relative h-8 w-8 shrink-0"
              onClick={() => onTogglePanel("tasks")}
              aria-label={
                openRuns.length > 0
                  ? t("tasks.openCount", { count: openRuns.length })
                  : t("rightSidebar.tasks")
              }
            >
              <ListChecks className="h-[18px] w-[18px]" />
              {openRuns.length > 0 && (
                <span
                  className={cn(
                    "absolute -right-0.5 -top-0.5 flex h-4 min-w-4 items-center justify-center rounded-full px-1 text-[9px] font-semibold tabular-nums",
                    openRuns.some((run) => run.status === "needs_you")
                      ? "bg-status-warn text-black"
                      : "bg-accent text-accent-fg",
                  )}
                >
                  {openRuns.length}
                </span>
              )}
            </Button>
          </Tip>
          <Tip
            label={isBotDm ? t("chat.botDetailsMenu") : t("rightSidebar.toggle")}
            side="bottom"
          >
            <Button
              variant={rightPanel && !isTaskTab(rightPanel) ? "secondary" : "ghost"}
              size="icon-sm"
              data-testid="chat-header-details-btn"
              className="h-8 w-8 shrink-0"
              onClick={() => onTogglePanel("overview")}
              aria-label={
                isBotDm ? t("chat.botDetailsMenu") : t("rightSidebar.toggle")
              }
            >
              <DotsThree className="h-[18px] w-[18px]" weight="bold" />
            </Button>
          </Tip>
        </div>
      </header>

      {/* Main chat, and the tasks that are still open */}
      {(openRuns.length > 0 || activeRun !== null) && (
        <div
          ref={tabStripRef}
          data-testid="bot-session-tabs"
          className="flex shrink-0 items-center gap-1.5 overflow-x-auto border-b border-border/60 bg-bg-surface/40 px-5 py-1.5 thin-scroll"
        >
          <Button
            variant={activeRun === null ? "secondary" : "ghost"}
            size="sm"
            data-testid="bot-session-tab-main"
            onClick={() => onSelectRun(null)}
            className="h-7 shrink-0 gap-1.5 rounded-full px-2.5 text-[11px]"
          >
            {t("chat.mainChat")}
          </Button>
          {tabRuns.map((run) => (
            <Button
              key={run.id}
              variant={activeRun?.id === run.id ? "secondary" : "ghost"}
              size="sm"
              data-testid={`bot-session-tab-${run.id}`}
              onClick={() => onSelectRun(run)}
              className="h-7 max-w-[240px] shrink-0 gap-1.5 rounded-full px-2.5 text-[11px]"
            >
              <RunIcon run={run} />
              <span className="truncate">{run.title}</span>
              <span className="max-w-[90px] truncate text-[10px] text-fg-subtle">
                {run.project}
              </span>
            </Button>
          ))}
        </div>
      )}

      {activeRun !== null && activeSessionNode ? (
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
            className="tomo-appear"
            resetKey={optimisticMessage ? "sending" : lastSentId}
          >
            <ConversationContent
              className={
                messages.length === 0 && !optimisticMessage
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
                0 ? (
                <div className="flex flex-col items-center gap-4">
                  <ConversationEmptyState
                    icon={
                      isGroup ? (
                        <GroupAvatarMosaic bots={groupMembers} size={40} />
                      ) : (
                        <BotAvatar avatar={activeBot?.avatar} size={40} />
                      )
                    }
                    title={
                      isGroup
                        ? (activeGroup?.name ?? t("chat.groupsSection"))
                        : (activeBot?.name ?? "Bot")
                    }
                    description={
                      isGroup
                        ? t("chat.emptyGroupDesc")
                        : t("chat.emptyBotHint", {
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
                visibleMessages.map((msg, index) => {
                  const cards = (msg.runs ?? []).flatMap((id) => {
                    const run = runs?.[String(id)];
                    return run ? [run] : [];
                  });
                  if (msg.system_event) {
                    return (
                      <div key={msg.id} className="flex w-full flex-col gap-2">
                        <SystemEventCard
                          message={msg}
                          botById={botById}
                          hasToken={hasToken}
                          onRestoreContext={rowHandlers.onRestoreContext}
                          onRetry={
                            msg.id === lastMessage?.id && !live
                              ? rowHandlers.onRetry
                              : undefined
                          }
                        />
                        {cards
                          .filter((run) => newestMessageOfRun.get(run.id) === msg.id)
                          .map((run) => (
                            <RunCard
                              key={run.id}
                              run={run}
                              botById={botById}
                              token={token}
                              hasToken={hasToken}
                              onOpen={rowHandlers.onOpenRun}
                              onAnswered={rowHandlers.onAnswered}
                            />
                          ))}
                      </div>
                    );
                  }
                  const previous = visibleMessages[index - 1];
                  return (
                    <Fragment key={msg.id}>
                      {msg.project && msg.project !== previous?.project && (
                        <MessageDivider>
                          {t("chat.fromProject", { name: msg.project })}
                        </MessageDivider>
                      )}
                      <ChatMessageRow
                        message={msg}
                        runs={cards.length > 0 ? cards : EMPTY_RUNS}
                        ownsCard={(run) => newestMessageOfRun.get(run.id) === msg.id}
                        cardsHere={cards
                          .filter((run) => newestMessageOfRun.get(run.id) === msg.id)
                          .map((run) => run.id)
                          .join()}
                        queued={queuedIds.has(msg.id)}
                        speaker={activeBot?.name ?? activeGroup?.name ?? "Bot"}
                        botById={botById}
                        bots={allBots}
                        token={token}
                        repoPath={repoPath}
                        hasToken={hasToken}
                        minuteTick={minuteTick}
                        handlers={rowHandlers}
                      />
                    </Fragment>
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

              {choosesEngine && (
                <EngineCard
                  token={token}
                  apiEngines={readyApiProviders}
                  onChosen={onAnswered}
                  onAddKey={() => onOpenProviderSettings?.()}
                />
              )}
              {lastIsShown &&
                botDrafts.map((draft) => (
                  <BotDraftCard
                    key={draft.id}
                    draft={draft}
                    token={token}
                    disabled={!hasToken}
                    onCreate={onCreateBotFromDraft}
                  />
                ))}

              {lastIsShown &&
                mailDrafts.map((draft) => (
                  <MailDraftCard
                    key={`${draft.id}-${draft.version}`}
                    draft={draft}
                    disabled={!hasToken}
                    className="ml-[34px] w-[calc(100%-34px)] max-w-xl"
                    onSend={(last) => sendMailDraft(token, draft.id, last).then(() => undefined, mailFault)}
                    onDrop={() => dropMailDraft(token, draft.id).then(() => undefined, mailFault)}
                  />
                ))}

              {lastIsShown &&
                openReviews.map((review) => (
                  <ReviewNotice key={review.id} review={review} onOpen={onOpenReview} />
                ))}

              {live && (
                <LiveTurnLine
                  bot={botById.get(live.bot_id) ?? null}
                  activity={live.activity}
                />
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
                        {!isWindows && (
                          <Badge variant="neutral" className="text-[10px]">
                            {t("chat.botProposalTier")}: {tierLabel}
                          </Badge>
                        )}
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
                    onConfirm={(id) =>
                      onConfirmActionProposal(id, proposal.repo_path)
                    }
                    onDismiss={(id) =>
                      onDismissActionProposal(id, proposal.repo_path)
                    }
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
              {onOpenProviderSettings && !farDevice && (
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
                if (slashQuery !== null && !isImeKey(e)) {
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
                if (mentionQuery !== null && !isImeKey(e)) {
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
                {!farDevice && (
                  <PermissionPresetMenu
                    token={token}
                    repoPath={repoPath}
                    hasToken={hasToken}
                    sessionKey={channelId}
                  />
                )}
              </PromptInputTools>

              <PromptInputTools className="ml-auto justify-end">
                {activeBot && !farDevice && onUpdateBotModel && activeBot.driver !== "mock" && (
                  <ModelPicker
                    bot={activeBot}
                    settings={settings}
                    installedClis={installedClis}
                    readyApiProviders={readyApiProviders}
                    disabled={!hasToken}
                    onUpdate={onUpdateBotModel}
                    onCustom={() => setModelDialogBotId(activeBot.id)}
                  />
                )}
                {chatState?.channel_budgets?.[channelId] && (
                  <ContextRing
                    channelId={channelId}
                    budget={chatState.channel_budgets[channelId]}
                    token={token}
                    hasToken={hasToken}
                    busy={live !== null}
                    onCompact={onCompactChannel}
                  />
                )}
              </PromptInputTools>
              <PromptInputSubmit
                status={live && !hasDraft ? "submitted" : "ready"}
                locked={!hasToken}
                disabled={!hasToken || isComposerBlocked || !hasDraft || isUploading}
                onStop={
                  live && !hasDraft && hasToken
                    ? () => onStopMessage(channelId)
                    : undefined
                }
                ariaLabel={live && !hasDraft ? t("chat.stop") : t("chat.send")}
              />
            </PromptInputToolbar>
          </PromptInput>
        </div>
      </div>

      {activeBot && !farDevice && onUpdateBotModel && (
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
  runs: ChatRun[];
  /** Whether the card of a task belongs to this message. */
  ownsCard: (run: ChatRun) => boolean;
  /** Tasks whose card is here, for the comparison of rows. */
  cardsHere: string;
  /** The Bot has not seen this message yet. */
  queued: boolean;
  speaker: string;
  botById: Map<string, BotProfile>;
  bots: BotProfile[];
  token: string | null;
  repoPath: string | null;
  hasToken: boolean;
  /** Changes every minute to refresh the relative timestamp. */
  minuteTick: number;
  handlers: ChatRowHandlers;
}

/** Every refresh parses new message objects, so messages are compared by content. */
function areRowPropsEqual(
  prev: ChatMessageRowProps,
  next: ChatMessageRowProps,
): boolean {
  const { message: prevMessage, runs: prevRuns, ownsCard: _a, ...prevRest } = prev;
  const { message: nextMessage, runs: nextRuns, ownsCard: _b, ...nextRest } = next;
  const keys = Object.keys(nextRest) as Array<keyof typeof nextRest>;
  return (
    keys.every((key) => Object.is(prevRest[key], nextRest[key])) &&
    (prevRuns === nextRuns || JSON.stringify(prevRuns) === JSON.stringify(nextRuns)) &&
    (prevMessage === nextMessage ||
      JSON.stringify(prevMessage) === JSON.stringify(nextMessage))
  );
}

const ChatMessageRow = memo(function ChatMessageRow({
  message,
  runs,
  ownsCard,
  queued,
  speaker,
  botById,
  bots,
  token,
  repoPath,
  hasToken,
  handlers,
}: ChatMessageRowProps) {
  const { onOpenRun, onAnswered, onPreviewImage, onAnswerCard, onOpenTask, hasTask } = handlers;
  const typedText = useTypedText(message);
  const isShown = useIsShown(message);
  const { t } = useI18n();
  const { id: selfId } = useDevices();
  const isUser = message.role === "user";
  const relTime =
    formatRelativeTime(message.created_at_ms, t) ||
    formatClock(message.created_at_ms);

  const senderBot = message.bot_id
    ? (botById.get(message.bot_id) ?? null)
    : null;

  const classified = useMemo(
    () => (isUser ? { kind: "normal" as const } : classifyAssistantChatContent(message.content)),
    [isUser, message.content],
  );

  // Skip routine raw-English event chatter completely when it carries no card/attachments.
  if (
    classified.kind === "suppress" &&
    runs.length === 0 &&
    !(message.attachments && message.attachments.length > 0)
  ) {
    return null;
  }

  return (
    <Message from={isUser ? "user" : "assistant"}>
      {!isUser && (
        <MessageAvatar
          variant={senderBot?.avatar}
          label={message.author_name || senderBot?.name || "Bot"}
          size={24}
        />
      )}

      <div
        className={cn(
          "flex min-w-0 max-w-full flex-1 flex-col gap-2",
          isUser && "items-end",
        )}
      >
        {!isUser && (
          <div className="flex items-center gap-2 text-xs">
            <span className="font-semibold">
              {message.author_name || senderBot?.name || "Bot"}
            </span>
            <span className="text-[11px] tabular-nums text-muted-foreground">
              {relTime}
            </span>
          </div>
        )}
        {message.origin && (
          <span className="flex items-center gap-1 text-[11px] text-muted-foreground">
            <DeviceMobile className="h-3 w-3" />
            {t("messenger.from", { app: t(MESSENGER_NAMES[message.origin.via]) })}
          </span>
        )}
        {message.device && message.device.id !== selfId && (
          <span className="flex items-center gap-1 text-[11px] text-muted-foreground">
            <Desktop className="h-3 w-3" />
            {t("messenger.from", { app: message.device.name })}
          </span>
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
            <MessageContent from="assistant" text={typedText} />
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
              <span className="text-[10px] text-muted-foreground">
                {queued ? t("chat.queuedHint", { bot: speaker }) : relTime}
              </span>
            )}
            <MessageCopyAction
              text={
                isUser ? stripAttachmentMarkers(message.content) : message.content
              }
            />
            {!isUser && <ReadAloud id={`chat-${message.id}`} text={replyWords(message)} disabled={!hasToken} />}
          </MessageActions>
        )}

        {isShown && message.cards?.map((card, n) => (
          <BotCard
            key={n}
            card={card}
            from={message.author_name || senderBot?.name || "Bot"}
            disabled={!hasToken}
            hasTask={hasTask}
            onTask={onOpenTask}
            onAnswer={(picks) => onAnswerCard(message, n, picks)}
          />
        ))}
        {runs.map((run) =>
          ownsCard(run) ? (
            <RunCard
              key={run.id}
              run={run}
              botById={botById}
              token={token}
              hasToken={hasToken}
              onOpen={onOpenRun}
              onAnswered={onAnswered}
            />
          ) : (
            <Button
              key={run.id}
              variant="outline"
              size="sm"
              type="button"
              className="h-7 max-w-full gap-1.5 self-start text-[11px]"
              onClick={() => onOpenRun(run)}
            >
              <RunIcon run={run} />
              <span className="truncate">{run.title}</span>
            </Button>
          ),
        )}
      </div>
    </Message>
  );
}, areRowPropsEqual);

/** Shows that a Bot works on an answer, and what it does right now. */
function LiveTurnLine({
  bot,
  activity,
}: {
  bot: BotProfile | null;
  activity: string;
}) {
  const { t } = useI18n();
  const step = describeActivity(activity);
  return (
    <div
      data-testid="live-turn"
      role="status"
      className="flex min-w-0 items-center gap-2 px-1 text-xs text-fg-muted"
    >
      <SpinnerGap className="h-3.5 w-3.5 shrink-0 animate-spin" />
      <Shimmer active>
        {t("chat.turnWorking", { bot: bot?.name ?? "Bot" })}
      </Shimmer>
      {step && <span className="min-w-0 truncate text-fg-subtle">{step}</span>}
    </div>
  );
}

/** The words or the tool of a progress line, without its prefix. */
function describeActivity(line: string): string {
  const match = /^\[(assistant|tool|cmd)\]\s*(.*)$/.exec(line.trim());
  if (!match) return "";
  return match[1] === "assistant" ? stripMarkdown(match[2]) : match[2];
}
