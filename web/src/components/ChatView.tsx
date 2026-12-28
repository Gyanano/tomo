import { useEffect, useMemo, useRef, useState } from "react";
import { motion } from "motion/react";
import {
  Archive,
  ArrowRight,
  Plus,
  CaretDown,
  CheckCircle,
  Command,
  DotsThree,
  FlowArrow,
  GitMerge,
  Paperclip,
  PencilSimple,
  Play,
  PlugCharging,
  Sparkle,
  SpinnerGap,
  Trash,
  UploadSimple,
  WarningCircle,
  X,
} from "@phosphor-icons/react";
import {
  adoptWorkItemOption,
  confirmBotProposal,
  fetchChatAttachmentBlob,
  gcWorkItemWorkspaces,
  listSkills,
  uploadChatAttachment,
} from "@/lib/api";
import { usePreferences } from "@/lib/preferences";
import type {
  BotProfile,
  BotProposalRecord,
  ChatAttachmentRef,
  ChatGroup,
  ChatMessage,
  ChatStateResponse,
  DispatchPlanRecord,
  DiscoveredSkill,
  InboxItem,
  OptionComparisonRecord,
  SuperAgentRouterMode,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { toast } from "@/components/ui/sonner";
import { translateDriver, useI18n } from "@/lib/i18n";
import {
  getAvailableBots,
  getInstalledRealProviders,
  isBotProviderAvailable,
  resolveBotForAttempt,
} from "@/lib/bots";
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
  type ThreadSummary,
} from "@/lib/selectors";
import { LIVE_EVENT_TRANSITION } from "@/lib/motion";
import { cn, formatClock } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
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
import { Progress } from "@/components/ui/progress";
import { ScrollArea } from "@/components/ui/scroll-area";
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
} from "@/components/ai/conversation";
import {
  Message,
  MessageActions,
  MessageAvatar,
  MessageContent,
  MessageCopyAction,
  MessageDivider,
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
  busyAction: string | null;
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
  threads?: ThreadSummary[];
  activeSessionWorkItemId?: number | null;
  onSelectSession?: (workItemId: number | null) => void;
  activeSessionNode?: React.ReactNode;
  rightSidebarOpen?: boolean;
  onToggleRightSidebar?: () => void;
  onProposalConfirmed?: () => void;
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
  onCompactChannel,
  threads = [],
  activeSessionWorkItemId = null,
  onSelectSession,
  activeSessionNode,
  rightSidebarOpen = false,
  onToggleRightSidebar,
  onProposalConfirmed,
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
  const activeChannelRef = useRef(channelId);
  activeChannelRef.current = channelId;

  const draft = drafts[channelId] ?? "";
  const sending = Boolean(sendingChannels[channelId]);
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

  const messages = chatState?.messages[channelId] ?? [];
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
    setDraftForChannel(channelId, nextVal);
    const presentIds = extractAttachmentTokenIds(nextVal);
    setChannelAttachments((prev) => {
      const list = prev[channelId];
      if (!list || list.length === 0) return prev;
      const filtered = list.filter((a) => presentIds.has(a.ref.id));
      if (filtered.length === list.length) return prev;
      return { ...prev, [channelId]: filtered };
    });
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
    await Promise.all(
      validFiles.map(async (file) => {
        try {
          const isPreviewMedia =
            file.type.startsWith("image/") || file.type.startsWith("video/");
          const [ref, previewDataUrl] = await Promise.all([
            uploadChatAttachment(token, file, repoPath),
            isPreviewMedia ? readFileAsDataUrl(file) : Promise.resolve(null),
          ]);
          const kind: "image" | "video" | "file" = ref.is_image
            ? "image"
            : ref.mime_type.startsWith("video/")
              ? "video"
              : "file";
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
          setChannelAttachments((prev) => ({
            ...prev,
            [cid]: [...(prev[cid] ?? []), entry],
          }));
          setAttachmentVersion((v) => v + 1);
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
    const cid = channelId;
    setChannelAttachments((prev) => ({
      ...prev,
      [cid]: (prev[cid] ?? []).filter((a) => a.ref.id !== attId),
    }));
    setDraftForChannel(cid, (prev) => stripAttachmentTokens(prev, attId));
    setAttachmentVersion((v) => v + 1);
    setPreviewModal((prev) => (prev?.pendingAttId === attId ? null : prev));
  };

  const handleSubmit = async () => {
    const cid = channelId;
    const rawDraft = drafts[cid] ?? "";
    const attachments = channelAttachments[cid] ?? [];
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
      const att = attachments.find((a) => a.ref.id === id);
      return att ? `[${attachmentLabel(att)}]` : "";
    }).trim();
    if (
      (!expanded && attachments.length === 0) ||
      !hasToken ||
      isComposerBlocked ||
      sendingChannels[cid] ||
      (uploadingCounts[cid] ?? 0) > 0
    ) {
      return;
    }
    setMentionOpen(false);
    setMentionQuery(null);
    if (
      await onSendMessage(
        cid,
        expanded,
        attachments.length > 0 ? attachments.map((a) => a.ref) : undefined,
      )
    ) {
      setDraftForChannel(cid, (current) => (current === draft ? "" : current));
      setChannelAttachments((prev) => ({ ...prev, [cid]: [] }));
      channelSeqRef.current[cid] = { img: 0, vid: 0 };
      setAttachmentVersion((v) => v + 1);
    }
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

  const slashItems = useMemo(() => {
    if (slashQuery === null) return [];
    const q = slashQuery.trim().toLowerCase();
    const out: Array<{
      key: string;
      kind: "skill" | "mcp";
      id: string;
      label: string;
      subtitle: string;
      disabled: boolean;
      badge?: string;
    }> = [];
    for (const sk of skillsCatalog) {
      if (
        q &&
        !sk.name.toLowerCase().includes(q) &&
        !sk.description.toLowerCase().includes(q)
      ) {
        continue;
      }
      const isEnabledOnBot = Boolean(
        activeBot?.skills?.includes(sk.name),
      );
      out.push({
        key: `skill:${sk.name}`,
        kind: "skill",
        id: sk.name,
        label: `/${sk.name}`,
        subtitle: sk.description || sk.source,
        disabled: false,
        badge: isEnabledOnBot ? undefined : t("chat.slashPromptOnly"),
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
  }, [slashQuery, skillsCatalog, settings?.mcp_servers, activeBot?.skills, botSupportsMcpInjection, t]);

  const insertSlashItem = (item: (typeof slashItems)[number]) => {
    if (item.disabled) return;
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
      if (res.reclaimed > 0) {
        toast.success(
          t("chat.gcReclaimed", { id: wid, count: res.reclaimed }),
        );
      } else {
        toast.info(
          res.skipped[0] || t("chat.gcNothing", { id: wid }),
        );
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
    if (!hasToken || sending || isUploading || !e.dataTransfer?.files?.length) return;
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
          <Conversation itemCount={messages.length} autoStick>
            <ConversationContent
              key={channelId}
              className={
                messages.length === 0 && !(isBotDm && botThreads.length > 0)
                  ? "min-h-full justify-center"
                  : undefined
              }
            >
              {messages.length === 0 && isBotDm && botThreads.length > 0 ? (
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
                        busyAction={busyAction}
                        onOpen={(aid) => {
                          if (onSelectSession) {
                            onSelectSession(th.workItemId);
                          } else {
                            onOpenWorkItem(th.workItemId, aid);
                          }
                        }}
                        onApprove={onApprove}
                        onVerifyMerge={onVerifyMerge}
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
                      token={token}
                      repoPath={repoPath}
                      hasToken={hasToken}
                      confirming={Boolean(confirmingIds[msg.id])}
                      busyAction={busyAction}
                      onConfirmDispatch={() => void onConfirmDispatch(msg.id)}
                      onOpenWorkItem={onOpenWorkItem}
                      onApprove={onApprove}
                      onVerifyMerge={onVerifyMerge}
                      onPreviewImage={(src, filename, bytes) =>
                        setPreviewModal({
                          label: filename,
                          filename,
                          bytes,
                          kind: "image",
                          src,
                        })
                      }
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
                      <p className="line-clamp-1 text-[11px] text-fg-subtle">
                        {proposal.summary || proposal.specialist.instructions}
                      </p>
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
          {slashQuery !== null && (
            <div
              data-testid="slash-picker"
              className="absolute bottom-full left-0 z-40 mb-2 w-80 overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-lg"
            >
              <ScrollArea className="max-h-56" viewportClassName="[&>div]:!block">
                {slashItems.length === 0 ? (
                  <div className="px-2.5 py-2 text-[11px] text-fg-subtle">
                    {t("chat.slashEmpty")}
                  </div>
                ) : (
                  slashItems.map((item, idx) => (
                    <Button
                      key={item.key}
                      variant="ghost"
                      type="button"
                      disabled={item.disabled}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => insertSlashItem(item)}
                      className={cn(
                        "h-auto flex w-full items-center justify-start gap-2 whitespace-normal rounded-md px-2 py-1.5 text-left text-xs",
                        idx === slashIndex
                          ? "bg-sidebar-accent text-fg"
                          : "text-fg hover:bg-bg-hover",
                      )}
                    >
                      {item.kind === "mcp" ? (
                        <PlugCharging className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                      ) : (
                        <Sparkle className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                      )}
                      <div className="min-w-0 flex-1">
                        <div className="truncate font-medium">{item.label}</div>
                        <div className="truncate text-[10px] text-fg-subtle">
                          {item.subtitle}
                        </div>
                      </div>
                      {item.badge && (
                        <Badge variant="neutral" className="shrink-0 text-[9px]">
                          {item.badge}
                        </Badge>
                      )}
                    </Button>
                  ))
                )}
              </ScrollArea>
            </div>
          )}

          {mentionQuery !== null && (
            <div
              data-testid="mention-picker"
              className="absolute bottom-full left-0 z-40 mb-2 w-72 overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-lg"
            >
              <ScrollArea className="max-h-56" viewportClassName="[&>div]:!block">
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
              onPasteFiles={(files) => {
                if (hasToken && !sending) void uploadAttachmentFiles(files);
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
                      insertSlashItem(picked);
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
              disabled={!hasToken || sending}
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
              </PromptInputTools>

              <PromptInputTools className="ml-auto justify-end">
                {(() => {
                  const budget = chatState?.channel_budgets?.[channelId];
                  if (!budget) return null;
                  const isRouter =
                    channelId === "superagent" ||
                    budget.budget_kind === "router";
                  const pct = Math.min(100, Math.round(budget.usage_ratio * 100));
                  const fmtTok = (n: number) =>
                    n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n);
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
                ariaLabel={t("chat.send")}
              />
            </PromptInputToolbar>
          </PromptInput>
        </div>
      </div>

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

function ChatMessageRow({
  message,
  views,
  settings,
  botById,
  token,
  repoPath,
  hasToken,
  confirming,
  busyAction,
  onConfirmDispatch,
  onOpenWorkItem,
  onApprove,
  onVerifyMerge,
  onPreviewImage,
}: {
  message: ChatMessage;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  botById: Map<string, BotProfile>;
  token: string | null;
  repoPath: string | null;
  hasToken: boolean;
  confirming: boolean;
  busyAction: string | null;
  onConfirmDispatch: () => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onApprove: (item: InboxItem) => void;
  onVerifyMerge: (attemptId: number) => void;
  onPreviewImage?: (src: string, filename: string, bytes: number) => void;
}) {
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
              {message.author_name ||
                (isSuper
                  ? t("chat.superagentTitle")
                  : senderBot?.name || "Bot")}
            </span>
            <span className="text-[11px] tabular-nums text-muted-foreground">
              {relTime}
            </span>
          </div>
        )}
        <MessageContent
          from={isUser ? "user" : "assistant"}
          text={message.content}
        />
        {message.attachments && message.attachments.length > 0 && (
          <div
            data-testid={`message-attachments-${message.id}`}
            className={cn(
              "flex flex-wrap gap-2",
              isUser && "justify-end",
            )}
          >
            {message.attachments.map((att) => {
              if (att.is_image) {
                return (
                  <AuthenticatedAttachmentImage
                    key={att.id}
                    attachment={att}
                    token={token}
                    repoPath={repoPath}
                    onPreview={onPreviewImage}
                  />
                );
              }
              return (
                <Badge
                  key={att.id}
                  variant="neutral"
                  className="gap-1.5 rounded-full px-2.5 py-1 text-[11px] font-normal"
                >
                  <Paperclip className="h-3 w-3 shrink-0" />
                  <span className="max-w-[200px] truncate">{att.filename}</span>
                </Badge>
              );
            })}
          </div>
        )}
        <MessageActions className="-mt-1 h-5">
          {isUser && (
            <span className="text-[10px] text-muted-foreground">{relTime}</span>
          )}
          <MessageCopyAction text={message.content} />
        </MessageActions>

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

function AuthenticatedAttachmentImage({
  attachment,
  token,
  repoPath,
  onPreview,
}: {
  attachment: ChatAttachmentRef;
  token: string | null;
  repoPath: string | null;
  onPreview?: (src: string, filename: string, bytes: number) => void;
}) {
  const [dataUrl, setDataUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    let reader: FileReader | null = null;
    let cancelled = false;
    setDataUrl(null);
    setFailed(false);
    const url =
      attachment.url ||
      `/api/v1/chat/attachments/${encodeURIComponent(attachment.file)}`;
    fetchChatAttachmentBlob(url, token, repoPath, controller.signal)
      .then((blob) => {
        if (cancelled) return;
        const mime = (blob.type || attachment.mime_type || "").toLowerCase();
        if (!mime.startsWith("image/") || mime.includes("svg")) {
          setFailed(true);
          return;
        }
        const safeBlob =
          blob.type && blob.type.toLowerCase().startsWith("image/")
            ? blob
            : new Blob([blob], { type: mime });
        reader = new FileReader();
        reader.onload = () => {
          if (cancelled) return;
          if (
            typeof reader?.result === "string" &&
            reader.result.startsWith("data:image/")
          ) {
            setDataUrl(reader.result);
          } else {
            setFailed(true);
          }
        };
        reader.onerror = () => {
          if (!cancelled) setFailed(true);
        };
        reader.readAsDataURL(safeBlob);
      })
      .catch(() => {
        if (!cancelled && !controller.signal.aborted) {
          setFailed(true);
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
      if (reader && reader.readyState === FileReader.LOADING) {
        reader.abort();
      }
    };
  }, [attachment.file, attachment.url, attachment.mime_type, token, repoPath]);

  if (failed || !dataUrl) {
    return (
      <Badge
        variant="neutral"
        className="gap-1.5 rounded-full px-2.5 py-1 text-[11px] font-normal"
      >
        <Paperclip className="h-3 w-3 shrink-0" />
        <span className="max-w-[200px] truncate">{attachment.filename}</span>
      </Badge>
    );
  }

  return (
    <img
      src={dataUrl}
      alt={attachment.filename}
      onClick={() => onPreview?.(dataUrl, attachment.filename, attachment.bytes)}
      className={cn(
        "max-h-56 max-w-full rounded-xl border border-border object-contain",
        onPreview && "cursor-zoom-in transition-opacity hover:opacity-90",
      )}
    />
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
            className="group h-auto w-full justify-start gap-2 rounded-2xl px-3 py-2.5 text-foreground"
          >
            <FlowArrow size={16} />
            <span className="min-w-0 flex-1 truncate text-left">
              {modeLabel} ·{" "}
              {plan.denoised_summary ||
                plan.rationale ||
                t("chat.denoisedIntent")}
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
            <span>
              {engineLabel} ·{" "}
              {plan.denoised_summary || plan.rationale || modeLabel}
            </span>
            {plan.fallback_reason && (
              <Badge variant="neutral" className="font-mono text-[10px]">
                {t("chat.routerFallback", { reason: plan.fallback_reason })}
              </Badge>
            )}
          </div>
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

              <p className="line-clamp-4 whitespace-pre-wrap break-words text-[11px] leading-relaxed text-muted-foreground">
                {opt.summary}
              </p>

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
    activeAid !== undefined ? getAttemptPendingAttention(views, activeAid) : [];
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
  const isDone = attStateNorm === "integrated" || attStateNorm === "succeeded";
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
          {bot && <BotAvatar avatar={bot.avatar} size={20} />}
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

        <Button variant="outline" size="sm" onClick={() => onOpen(activeAid)}>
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
