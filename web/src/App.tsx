import {
  Activity,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { MotionConfig, motion } from "motion/react";
import {
  CaretDown,
  Command,
  GitBranch,
  GitDiff,
  Plus,
  SidebarSimple,
  SpinnerGap,
} from "@phosphor-icons/react";
import type {
  BotProfile,
  ChatAttachmentRef,
  ChatCategory,
  ChatGroup,
  ChatStateResponse,
  ContextResetCommand,
  CreateTaskBody,
  DetectedEditor,
  ExternalIssue,
  GlobalSearchHit,
  InboxItem,
  InterruptionFact,
  KernelLocks,
  LanguageSetting,
  LiveDiffResponse,
  PanoramaResponse,
  ProjectSummary,
  ReasoningEffort,
  ResolvedTheme,
  ThemeMode,
  TrackerProviderId,
  TrackerStatus,
  UnifiedInboxResponse,
  UpdateChatOrganizationBody,
  UserSettings,
  VerifyRecipeBody,
  ViewsSnapshot,
  WsStatus,
} from "@/lib/types";
import {
  ApiError,
  adoptWorkItemOption,
  appendBotMemory,
  cancelChatMessage,
  compactChatChannel,
  confirmActionProposal,
  confirmChatDispatch,
  createTask,
  dismissActionProposal,
  fetchLiveDiff,
  fetchProjects,
  fetchSettings,
  fetchUnifiedInbox,
  fetchViews,
  deleteWorkItemRecord,
  gcWorkItemWorkspaces,
  getChatState,
  getPanorama,
  openEditor,
  readArbiterToken,
  redetectSettings,
  requestReview,
  resetChatChannel,
  restoreChatContext,
  saveSettings,
  selectProject,
  sendChatMessage,
  sendCommand,
  sendFollowUp,
  setApiRuntimeConfig,
  updateChatOrganization,
  verifyAndMerge,
  wsReadonlyUrl,
} from "@/lib/api";
import { isBusyKey } from "@/lib/busy";
import {
  getActiveBackend,
  isNeedsGitInitError,
  isTauriRuntime,
  listenDesktopMenuEvents,
  openRepository,
  pickRepositoryFolder,
  removeRecentRepo,
  sendDesktopNotification,
  setDockBadge,
  setWebviewZoom,
} from "@/lib/desktop";
import {
  LANG_STORAGE_KEY,
  isLanguageSetting,
  translateState,
  useI18n,
  type TranslationKey,
} from "@/lib/i18n";
import { botDisplayName, getAvailableBots, getEnabledBots, isBotProviderAvailable, pickPreferredProvider, withBotSkill } from "@/lib/bots";
import { formatTokenCount } from "@/lib/models";
import type { BotRolePreset } from "@/lib/avatar-kit";
import { BotTemplatesDialog, CreateBotDialog } from "@/components/BotCreateDialogs";
import { VIEW_TRANSITION } from "@/lib/motion";
import { isNoCodeAttempt } from "@/lib/mergeReadiness";
import { stripAttentionPrefix } from "@/lib/noise";
import {
  buildThreadSummaries,
  classifyAttention,
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptEvents,
  getAllAttemptIds,
  getAttemptMeta,
  getAttemptWorkspaceId,
  getVisiblePendingAttentionItems,
  getPrimaryAttemptId,
  isTerminalState,
} from "@/lib/selectors";
import { basename } from "@/lib/utils";
import { TooltipProvider, Tip } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { Alert, AlertDescription } from "@/components/ui/alert";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/components/ui/resizable";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetTitle,
} from "@/components/ui/sheet";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Toaster, toast } from "@/components/ui/sonner";
import { stripMarkdown } from "@/components/ai/message";
import { Sidebar } from "@/components/Sidebar";
import { OnboardingView, WelcomeView } from "@/components/WelcomeView";
import { ExternalTicketsView } from "@/components/ExternalTicketsView";
import { ChatView } from "@/components/ChatView";
import { CategoryDialog, GroupDialog } from "@/components/ChatOrgDialogs";
import { Composer } from "@/components/Composer";
import { ThreadView } from "@/components/ThreadView";
import { RightSidebar, type RightSidebarTab } from "@/components/RightSidebar";
import {
  IconRail,
  taskTabs,
  type WorkspaceView,
  type RailPreferences,
} from "@/components/IconRail";
import { ScheduleView, useSchedule } from "@/components/ScheduleView";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { usePreferences } from "@/lib/preferences";
import { type PluginStorage } from "@/plugins/registry";
import { createPluginStorage, usePluginHost } from "@/plugins/host";
import { PluginHubView } from "@/components/PluginHubView";
import { InboxView, useActivity } from "@/components/InboxView";
import { BoardView } from "@/components/BoardView";
import { DagView } from "@/components/DagView";
import { PanoramaView } from "@/components/PanoramaView";
import { TimelineView } from "@/components/TimelineView";
import { CommandPalette } from "@/components/CommandPalette";
import { SettingsDialog, type SettingsTab } from "@/components/SettingsDialog";
import {
  ApprovalDialog,
  type ApprovalTarget,
} from "@/components/ApprovalDialog";
import { RejectDialog, type RejectTarget } from "@/components/RejectDialog";
import { VerifyMergeDialog } from "@/components/VerifyMergeDialog";

const THEME_STORAGE_KEY = "tomo.theme";
const BACKOFF_MS = [1000, 2000, 5000];
const DESKTOP_MEDIA = "(min-width: 1024px)";

function readInitialTheme(): ThemeMode {
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === "light" || saved === "dark" || saved === "system") {
      return saved;
    }
  } catch {
    // Ignore storage errors.
  }
  return "dark";
}

function getSystemTheme(): ResolvedTheme {
  if (typeof window === "undefined" || !window.matchMedia) return "dark";
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function getIsDesktop(): boolean {
  if (typeof window === "undefined" || !window.matchMedia) return true;
  return window.matchMedia(DESKTOP_MEDIA).matches;
}

interface InFlightChatSend {
  controller: AbortController;
  clientRequestId: string;
  repoPath: string | null;
  /** Set once the user stops the send. Resolves to `null` when the cancel request failed. */
  cancellation: Promise<boolean | null> | null;
}

function createClientRequestId(): string {
  // `randomUUID` only exists in secure contexts.
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}

function lastChannelMessageId(
  state: ChatStateResponse | null,
  channelId: string,
): number {
  return (state?.messages[channelId] ?? []).reduce(
    (max, m) => Math.max(max, m.id),
    0,
  );
}

const VERIFY_OUTCOME_KEYS: Record<string, TranslationKey> = {
  Failed: "thread.verifyFailedTitle",
  Flaky: "thread.verifyFlakyTitle",
  InfraError: "thread.verifyInfraTitle",
  Invalidated: "thread.verifyInvalidatedTitle",
};
const MAX_TOAST_DETAIL_CHARS = 600;

interface ThreadAttachments {
  promptAttachments?: ChatAttachmentRef[];
  followUpAttachments?: Record<number, ChatAttachmentRef[]>;
}

/**
 * Finds the files the user attached in chat to the messages that created or continued a task.
 * The kernel links each reply to its user message through `source_message_id`.
 */
function collectThreadAttachments(
  chatState: ChatStateResponse | null,
  views: ViewsSnapshot | null,
  workItemId: number | null,
  preferredAttemptId: number | null,
): ThreadAttachments {
  if (!chatState || workItemId === null) return {};
  const messages = Object.values(chatState.messages).flat();
  const byId = new Map(messages.map((m) => [m.id, m]));
  const attemptId = getPrimaryAttemptId(views, workItemId, preferredAttemptId);
  const userEvents =
    attemptId !== null
      ? getAttemptEvents(views, attemptId).filter((ev) =>
          ev.kind.toLowerCase().includes("user"),
        )
      : [];

  const out: ThreadAttachments = {};
  const replies = messages
    .filter((m) => m.linked_work_item_ids?.includes(workItemId))
    .sort((a, b) => a.id - b.id);
  for (const reply of replies) {
    if (reply.source_message_id === undefined) continue;
    const source = byId.get(reply.source_message_id);
    if (!source?.attachments?.length) continue;

    const followUpSteps = (reply.dispatch?.steps ?? []).filter(
      (step) =>
        step.work_item_id === workItemId && step.action === "followup_attempt",
    );
    if (followUpSteps.length === 0) {
      out.promptAttachments ??= source.attachments;
      continue;
    }
    if (!followUpSteps.some((step) => step.attempt_id === attemptId)) continue;
    // The kernel logs the follow-up after it stores the user message and before it replies.
    for (const ev of userEvents) {
      if (ev.ts_ms < source.created_at_ms || ev.ts_ms > reply.created_at_ms) {
        continue;
      }
      out.followUpAttachments = {
        ...out.followUpAttachments,
        [ev.seq]: source.attachments,
      };
    }
  }
  return out;
}

export function App() {
  const { t, languageSetting, setLanguageSetting } = useI18n();
  const isTauri = useMemo(() => isTauriRuntime(), []);

  // Desktop / Tauri state
  const [desktopReady, setDesktopReady] = useState(!isTauri);
  const [activeRepoPath, setActiveRepoPath] = useState<string | null>(null);
  const [activeRepoIsWorkbench, setActiveRepoIsWorkbench] = useState(false);
  const [recentRepos, setRecentRepos] = useState<string[]>([]);
  const [openingRepoPath, setOpeningRepoPath] = useState<string | null>(null);
  const [gitInitPath, setGitInitPath] = useState<string | null>(null);
  const [gitInitBusy, setGitInitBusy] = useState(false);
  const [backendEpoch, setBackendEpoch] = useState(0);

  const [token, setToken] = useState<string | null>(() => readArbiterToken());
  const [themeMode, setThemeMode] = useState<ThemeMode>(() =>
    readInitialTheme(),
  );
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme>(() =>
    getSystemTheme(),
  );
  const [isDesktop, setIsDesktop] = useState<boolean>(() => getIsDesktop());

  const [views, setViews] = useState<ViewsSnapshot | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [, setWsStatus] = useState<WsStatus>("reconnecting");

  // Settings state from backend
  const [settings, setSettings] = useState<UserSettings | null>(null);
  const [settingsPath, setSettingsPath] = useState("~/.tomo/settings.json");
  const [settingsClis, setSettingsClis] = useState<string[] | null>(null);
  const [installedCliPaths, setInstalledCliPaths] = useState<
    Record<string, string>
  >({});
  const [readyApiProviders, setReadyApiProviders] = useState<string[] | null>(
    null,
  );
  const [apiProviderStatus, setApiProviderStatus] = useState<
    Record<string, import("./lib/types").ApiProviderStatus>
  >({});
  const [trackerStatus, setTrackerStatus] = useState<
    Record<string, TrackerStatus>
  >({});
  const [effectiveCliProxy, setEffectiveCliProxy] = useState("direct");
  const [effectiveApiProxy, setEffectiveApiProxy] = useState("direct");
  const [taskPlatform, setTaskPlatform] = useState<"tomo" | TrackerProviderId>(
    "tomo",
  );
  const [detectedEditors, setDetectedEditors] = useState<DetectedEditor[]>([]);
  const [projects, setProjects] = useState<ProjectSummary[]>([]);
  const [, setUnifiedInbox] = useState<UnifiedInboxResponse | null>(null);
  const [kernelLocks, setKernelLocks] = useState<KernelLocks | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsInitialTab, setSettingsInitialTab] =
    useState<SettingsTab>("general");
  const [settingsModelsSubTab, setSettingsModelsSubTab] = useState<
    "cli" | "api"
  >("cli");
  const pluginHost = usePluginHost();
  const pluginStoragesRef = useRef<Map<string, PluginStorage>>(new Map());
  const getPluginStorage = useCallback((id: string): PluginStorage => {
    let storage = pluginStoragesRef.current.get(id);
    if (!storage) {
      storage = createPluginStorage(id);
      pluginStoragesRef.current.set(id, storage);
    }
    return storage;
  }, []);
  const [activeBotModal, setActiveBotModal] = useState<
    "create" | "templates" | null
  >(null);
  const [createBotSeed, setCreateBotSeed] =
    useState<Partial<BotProfile> | null>(null);
  const [rightSidebarTab, setRightSidebarTab] =
    useState<RightSidebarTab>("overview");
  const openSettings = useCallback(
    (tab: SettingsTab = "general", modelsSubTab: "cli" | "api" = "cli") => {
      setActiveBotModal(null);
      setSettingsInitialTab(tab);
      setSettingsModelsSubTab(modelsSubTab);
      setSettingsOpen(true);
    },
    [],
  );
  const openCreateBotModal = useCallback(
    (seed?: Partial<BotProfile> | null) => {
      setSettingsOpen(false);
      setCreateBotSeed(seed ?? null);
      setActiveBotModal("create");
    },
    [],
  );
  const openBotTemplatesModal = useCallback(() => {
    setSettingsOpen(false);
    setActiveBotModal("templates");
  }, []);
  const [savingSettings, setSavingSettings] = useState(false);
  const [redetecting, setRedetecting] = useState(false);

  const [activeView, setActiveView] = useState<WorkspaceView>("chat");
  const [chatState, setChatState] = useState<ChatStateResponse | null>(null);
  const [activeChannelId, setActiveChannelId] = useState<string>("superagent");
  const [activeBotSessionId, setActiveBotSessionId] = useState<number | null>(
    null,
  );
  const [sendingChannels, setSendingChannels] = useState<
    Record<string, boolean>
  >({});
  const [confirmingIds, setConfirmingIds] = useState<Record<number, boolean>>(
    {},
  );
  const [chatOrgBusy, setChatOrgBusy] = useState(false);
  const [groupDialogOpen, setGroupDialogOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<ChatGroup | null>(null);
  const [categoryDialogOpen, setCategoryDialogOpen] = useState(false);
  const [editingCategory, setEditingCategory] = useState<ChatCategory | null>(
    null,
  );
  const [selectedWorkItemId, setSelectedWorkItemId] = useState<number | null>(
    null,
  );
  const [selectedAttemptId, setSelectedAttemptId] = useState<number | null>(
    null,
  );
  const [composing, setComposing] = useState(true);
  const [composerDeps, setComposerDeps] = useState<number[]>([]);
  const [panoramaData, setPanoramaData] = useState<PanoramaResponse | null>(
    null,
  );
  const [panoramaError, setPanoramaError] = useState<string | null>(null);
  const [panoramaRetryTick, setPanoramaRetryTick] = useState(0);
  const [panoramaVisited, setPanoramaVisited] = useState(false);
  const [dagFocusWorkItemId, setDagFocusWorkItemId] = useState<number | null>(
    null,
  );

  const [rail, setRail] = usePreferences<RailPreferences>("tomo.rail", {
    schedule: true,
    plugins: true,
    autoHide: false,
  });
  const [onboardingPrefs, setOnboardingPrefs] = usePreferences<{
    completed: boolean;
  }>("tomo.onboarding.v1", { completed: false });
  const seenBlockingKeysRef = useRef<Set<string>>(new Set());
  const hasSeededBlockingRef = useRef(false);
  const [sidebarOpen, setSidebarOpen] = useState(
    () => getIsDesktop() && !rail.autoHide,
  );
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const schedule = useSchedule(
    !isTauri || (desktopReady && activeRepoPath !== null),
    backendEpoch,
    token,
  );
  const activity = useActivity(views, settings);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [approvalTarget, setApprovalTarget] = useState<ApprovalTarget | null>(
    null,
  );
  const [rejectTarget, setRejectTarget] = useState<RejectTarget | null>(null);
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const addBusyKey = useCallback((key: string) => {
    setBusyKeys((prev) => {
      if (prev.has(key)) return prev;
      const next = new Set(prev);
      next.add(key);
      return next;
    });
  }, []);
  const removeBusyKey = useCallback((key: string) => {
    setBusyKeys((prev) => {
      if (!prev.has(key)) return prev;
      const next = new Set(prev);
      next.delete(key);
      return next;
    });
  }, []);
  const [verifyMergeTarget, setVerifyMergeTarget] = useState<{
    attemptId: number;
    expectedRevision?: number;
    repoPath: string | null;
  } | null>(null);

  const [liveDiff, setLiveDiff] = useState<LiveDiffResponse | null>(null);
  const [liveDiffLoading, setLiveDiffLoading] = useState(false);

  const refreshTimerRef = useRef<number | null>(null);
  const lastCursorRef = useRef<number>(-1);
  const hasAutoSelectedRef = useRef(false);
  const hasAppliedServerPrefsRef = useRef(false);
  const chatReqEpochRef = useRef(0);
  const backendEpochRef = useRef(0);
  backendEpochRef.current = backendEpoch;
  const activeBackendRef = useRef<{ baseUrl: string; token: string | null }>({
    baseUrl: "",
    token: null,
  });
  const chatStateRef = useRef<ChatStateResponse | null>(null);
  chatStateRef.current = chatState;
  const inFlightChatRef = useRef<Map<string, InFlightChatSend>>(new Map());
  const settingsRef = useRef<UserSettings | null>(null);
  settingsRef.current = settings;
  const settingsQueueRef = useRef<Promise<void>>(Promise.resolve());
  const orgQueueRef = useRef<Promise<void>>(Promise.resolve());

  const resolvedTheme: ResolvedTheme =
    themeMode === "system" ? systemTheme : themeMode;

  const hasBackendConnection =
    !isTauri || (desktopReady && activeRepoPath !== null);

  const installedClis = useMemo(
    () => settingsClis ?? views?.installed_clis ?? [],
    [settingsClis, views?.installed_clis],
  );
  const effectiveReadyApiProviders = useMemo(
    () => readyApiProviders ?? views?.ready_api_providers ?? [],
    [readyApiProviders, views?.ready_api_providers],
  );

  // Track desktop breakpoint for ResizablePanelGroup vs Sheet drawers.
  useEffect(() => {
    if (typeof window === "undefined") return;
    const mq = window.matchMedia ? window.matchMedia(DESKTOP_MEDIA) : null;
    const sync = () => {
      const nextDesktop = mq ? mq.matches : window.innerWidth >= 1024;
      setIsDesktop(nextDesktop);
      if (!nextDesktop) {
        setSidebarOpen(false);
        setInspectorOpen(false);
      }
    };
    sync();
    mq?.addEventListener("change", sync);
    window.addEventListener("resize", sync);
    return () => {
      mq?.removeEventListener("change", sync);
      window.removeEventListener("resize", sync);
    };
  }, []);

  // Track prefers-color-scheme changes for "system" theme mode.
  useEffect(() => {
    if (typeof window === "undefined" || !window.matchMedia) return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = (ev: MediaQueryListEvent) => {
      setSystemTheme(ev.matches ? "dark" : "light");
    };
    setSystemTheme(mq.matches ? "dark" : "light");
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  // Apply resolved theme class + persist mode in localStorage.
  useEffect(() => {
    const root = document.documentElement;
    root.classList.remove("dark", "light");
    root.classList.add(resolvedTheme);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, themeMode);
    } catch {
      // Ignore storage errors.
    }
  }, [resolvedTheme, themeMode]);

  // Listen for hash token changes in browser CLI mode.
  useEffect(() => {
    if (isTauri) return;
    const onHash = () => setToken(readArbiterToken());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [isTauri]);

  // Initialize Tauri backend state on launch.
  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    getActiveBackend()
      .then((res) => {
        if (cancelled) return;
        setRecentRepos(res.recent_repos ?? []);
        if (res.active) {
          activeBackendRef.current = {
            baseUrl: res.active.base_url,
            token: res.active.token,
          };
          setApiRuntimeConfig({
            baseUrl: res.active.base_url,
            token: res.active.token,
            repoPath: res.active.repo_path,
          });
          setToken(res.active.token);
          setActiveRepoPath(res.active.repo_path);
          setActiveRepoIsWorkbench(Boolean(res.active.is_workbench));
          setBackendEpoch((e) => e + 1);
        } else {
          activeBackendRef.current = { baseUrl: "", token: null };
          setApiRuntimeConfig({ baseUrl: "", token: null, repoPath: null });
          setActiveRepoPath(null);
          setActiveRepoIsWorkbench(false);
        }
        setDesktopReady(true);
      })
      .catch((err) => {
        if (cancelled) return;
        toast.error(t("desktop.repoOpenFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        setDesktopReady(true);
      });
    return () => {
      cancelled = true;
    };
  }, [isTauri, t]);

  const refreshProjects = useCallback(async () => {
    if (!hasBackendConnection) return;
    const repoEpoch = backendEpochRef.current;
    try {
      const data = await fetchProjects(undefined, token);
      if (repoEpoch !== backendEpochRef.current) return;
      setProjects(data.projects ?? []);
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) return;
    }
  }, [hasBackendConnection, token]);

  const refreshUnifiedInbox = useCallback(async () => {
    if (!hasBackendConnection) return;
    const repoEpoch = backendEpochRef.current;
    try {
      const data = await fetchUnifiedInbox(undefined, token);
      if (repoEpoch !== backendEpochRef.current) return;
      setUnifiedInbox(data);
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) return;
    }
  }, [hasBackendConnection, token]);

  const switchActiveRepo = useCallback(
    (
      repoPath: string,
      opts?: {
        baseUrl?: string;
        nextToken?: string | null;
        recent?: string[];
        resetServerPrefs?: boolean;
      },
    ) => {
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
      const nextBase = opts?.baseUrl ?? activeBackendRef.current.baseUrl;
      const nextToken =
        opts?.nextToken !== undefined
          ? opts.nextToken
          : activeBackendRef.current.token;
      activeBackendRef.current = { baseUrl: nextBase, token: nextToken };
      setApiRuntimeConfig({
        baseUrl: nextBase,
        token: nextToken,
        repoPath,
      });
      if (opts?.nextToken !== undefined) {
        setToken(opts.nextToken);
      }
      if (opts?.recent) {
        setRecentRepos(opts.recent);
      }
      setActiveRepoPath(repoPath);
      setActiveRepoIsWorkbench(false);
      setGitInitPath(null);

      // Invalidate all in-flight reads and clear repo-scoped UI state cleanly.
      hasAutoSelectedRef.current = false;
      if (opts?.resetServerPrefs) {
        hasAppliedServerPrefsRef.current = false;
      }
      lastCursorRef.current = -1;
      setViews(null);
      setPanoramaData(null);
      setPanoramaError(null);
      setPanoramaVisited(false);
      setDagFocusWorkItemId(null);
      chatStateRef.current = null;
      setChatState(null);
      setDrafts({});
      setActiveChannelId("superagent");
      setActiveBotSessionId(null);
      setLoadError(null);
      setSelectedWorkItemId(null);
      setSelectedAttemptId(null);
      setVerifyMergeTarget(null);
      setComposing(true);
      setComposerDeps([]);
      setLiveDiff(null);
      setBackendEpoch((e) => e + 1);
    },
    [],
  );

  const handleOpenRepository = useCallback(
    async (repoPath: string, autoInit = false): Promise<boolean> => {
      if (!isTauri) return false;
      setOpeningRepoPath(repoPath);
      if (autoInit) setGitInitBusy(true);
      try {
        const res = await openRepository({ path: repoPath, autoInit });
        const sameBackend =
          activeBackendRef.current.baseUrl === res.base_url &&
          activeBackendRef.current.token === res.token &&
          res.base_url.length > 0;
        if (sameBackend) {
          try {
            await selectProject(res.token, { repo_path: res.repo_path });
          } catch (err) {
            if (!(err instanceof ApiError && err.status === 404)) {
              throw err;
            }
          }
        }
        switchActiveRepo(res.repo_path, {
          baseUrl: res.base_url,
          nextToken: res.token,
          recent: res.recent_repos ?? [],
          resetServerPrefs: !sameBackend,
        });
        if (!sameBackend) {
          setActiveView("chat");
        }

        toast.success(
          autoInit
            ? t("desktop.repoInitialized", { name: basename(res.repo_path) })
            : t("desktop.repoOpened", { name: basename(res.repo_path) }),
        );
        return true;
      } catch (err) {
        if (!autoInit && isNeedsGitInitError(err) !== null) {
          setGitInitPath(repoPath);
          return false;
        }
        toast.error(t("desktop.repoOpenFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        return false;
      } finally {
        setOpeningRepoPath(null);
        setGitInitBusy(false);
      }
    },
    [isTauri, switchActiveRepo, t],
  );

  const handleSwitchRepo = useCallback(
    async (repoPath: string): Promise<boolean> => {
      if (projects.some((p) => p.repo_path === repoPath) && token) {
        try {
          await selectProject(token, { repo_path: repoPath });
          switchActiveRepo(repoPath);
          return true;
        } catch (err) {
          if (!(err instanceof ApiError && err.status === 404)) {
            toast.error(t("desktop.repoOpenFailed"), {
              description: err instanceof Error ? err.message : String(err),
            });
            return false;
          }
        }
      }
      return handleOpenRepository(repoPath, false);
    },
    [projects, token, switchActiveRepo, handleOpenRepository, t],
  );

  const handlePickRepositoryFolder = useCallback(async () => {
    if (!isTauri) return;
    try {
      const picked = await pickRepositoryFolder();
      if (picked) {
        await handleOpenRepository(picked, false);
      }
    } catch (err) {
      toast.error(t("desktop.repoOpenFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    }
  }, [isTauri, handleOpenRepository, t]);

  const handleRemoveRecentRepo = useCallback(
    async (repoPath: string) => {
      if (!isTauri) return;
      try {
        const next = await removeRecentRepo(repoPath);
        setRecentRepos(next);
      } catch (err) {
        toast.error(t("desktop.repoOpenFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [isTauri, t],
  );

  const handleNewThread = useCallback((deps: number[] = []) => {
    setComposerDeps(deps);
    setActiveView("threads");
    setComposing(true);
    if (!getIsDesktop()) setSidebarOpen(false);
  }, []);

  // Global keyboard shortcuts: Cmd+K, Cmd+N, Cmd+B, Cmd+,, Cmd+O (desktop)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
      const key = e.key.toLowerCase();
      if (key === "k") {
        e.preventDefault();
        setSettingsOpen(false);
        setPaletteOpen((prev) => !prev);
      } else if (key === ",") {
        e.preventDefault();
        setPaletteOpen(false);
        setSettingsOpen((prev) => !prev);
      } else if (key === "n") {
        e.preventDefault();
        setPaletteOpen(false);
        setSettingsOpen(false);
        handleNewThread([]);
      } else if (key === "b") {
        e.preventDefault();
        setSidebarOpen((prev) => !prev);
      } else if (key === "o" && isTauri) {
        e.preventDefault();
        void handlePickRepositoryFolder();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleNewThread, isTauri, handlePickRepositoryFolder]);

  // Native macOS menu events via Tauri IPC.
  useEffect(() => {
    if (!isTauri) return;
    let cleanup: (() => void) | undefined;
    void listenDesktopMenuEvents({
      onNewThread: () => {
        setPaletteOpen(false);
        setSettingsOpen(false);
        handleNewThread([]);
      },
      onOpenRepo: () => {
        void handlePickRepositoryFolder();
      },
      onSettings: () => {
        setPaletteOpen(false);
        setSettingsOpen((prev) => !prev);
      },
      onToggleSidebar: () => setSidebarOpen((prev) => !prev),
      onToggleInspector: () => setInspectorOpen((prev) => !prev),
      onCommandPalette: () => {
        setSettingsOpen(false);
        setPaletteOpen((prev) => !prev);
      },
    }).then((unlisten) => {
      cleanup = unlisten;
    });
    return () => cleanup?.();
  }, [isTauri, handleNewThread, handlePickRepositoryFolder]);

  // Fetch settings from backend.
  const refreshSettings = useCallback(async () => {
    if (!hasBackendConnection) return;
    try {
      const data = await fetchSettings(token);
      setSettings(data.settings);
      setSettingsPath(data.settings_path);
      setSettingsClis(data.installed_clis);
      setInstalledCliPaths(data.installed_cli_paths ?? {});
      if (data.ready_api_providers) {
        setReadyApiProviders(data.ready_api_providers);
      }
      if (data.api_provider_status) {
        setApiProviderStatus(data.api_provider_status);
      }
      if (data.tracker_status) {
        setTrackerStatus(data.tracker_status);
      }
      if (data.effective_cli_proxy) {
        setEffectiveCliProxy(data.effective_cli_proxy);
      }
      if (data.effective_api_proxy) {
        setEffectiveApiProxy(data.effective_api_proxy);
      }
      setDetectedEditors(data.detected_editors);
      setKernelLocks(data.kernel_locks);

      if (!hasAppliedServerPrefsRef.current) {
        hasAppliedServerPrefsRef.current = true;
        try {
          const savedLang = window.localStorage.getItem(LANG_STORAGE_KEY);
          if (!savedLang && isLanguageSetting(data.settings.language)) {
            setLanguageSetting(data.settings.language);
          }
          const savedTheme = window.localStorage.getItem(THEME_STORAGE_KEY);
          if (
            !savedTheme &&
            (data.settings.theme === "dark" ||
              data.settings.theme === "light" ||
              data.settings.theme === "system")
          ) {
            setThemeMode(data.settings.theme);
          }
        } catch {
          // Ignore storage errors.
        }
      }
    } catch {
      // Non-fatal: UI still operates with local defaults.
    }
  }, [hasBackendConnection, token, setLanguageSetting]);

  // Fetch views snapshot.
  const refreshViews = useCallback(async () => {
    if (!hasBackendConnection) return;
    const repoEpoch = backendEpochRef.current;
    try {
      const data = await fetchViews();
      if (repoEpoch !== backendEpochRef.current) return;
      lastCursorRef.current = data.cursor;
      setViews(data);
      setLoadError(null);

      if (!hasAutoSelectedRef.current) {
        hasAutoSelectedRef.current = true;
        const summaries = buildThreadSummaries(data);
        if (summaries.length > 0) {
          const first = summaries[0];
          setSelectedWorkItemId(first.workItemId);
          setSelectedAttemptId(getPrimaryAttemptId(data, first.workItemId));
          setComposing(false);
        }
      }
    } catch (err) {
      if (repoEpoch !== backendEpochRef.current) return;
      const msg = err instanceof Error ? err.message : String(err);
      setLoadError(msg);
    }
  }, [hasBackendConnection]);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimerRef.current !== null) return;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      void refreshViews();
    }, 120);
  }, [refreshViews]);

  useEffect(() => {
    if (!hasBackendConnection) return;
    void refreshViews();
    return () => {
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
    };
  }, [hasBackendConnection, backendEpoch, refreshViews]);

  useEffect(() => {
    if (activeView === "panorama") {
      setPanoramaVisited(true);
    }
  }, [activeView]);

  const panoramaCursor = views?.cursor ?? null;
  useEffect(() => {
    if (!hasBackendConnection || panoramaCursor === null) return;
    const repoEpoch = backendEpochRef.current;
    const controller = new AbortController();
    void getPanorama(activeRepoPath, controller.signal)
      .then((data) => {
        if (controller.signal.aborted || repoEpoch !== backendEpochRef.current) {
          return;
        }
        setPanoramaData(data);
        setPanoramaError(null);
      })
      .catch((err) => {
        if (controller.signal.aborted || repoEpoch !== backendEpochRef.current) {
          return;
        }
        setPanoramaError(err instanceof Error ? err.message : String(err));
      });
    return () => controller.abort();
  }, [
    hasBackendConnection,
    backendEpoch,
    activeRepoPath,
    panoramaCursor,
    panoramaRetryTick,
  ]);

  useEffect(() => {
    if (!hasBackendConnection) return;
    void refreshSettings();
  }, [hasBackendConnection, backendEpoch, refreshSettings]);

  useEffect(() => {
    if (!hasBackendConnection) return;
    void refreshProjects();
    void refreshUnifiedInbox();
  }, [hasBackendConnection, backendEpoch, refreshProjects, refreshUnifiedInbox]);

  const refreshChatState = useCallback(async () => {
    if (!hasBackendConnection) return;
    const reqEpoch = ++chatReqEpochRef.current;
    const repoEpoch = backendEpochRef.current;
    try {
      const data = await getChatState(token);
      if (
        reqEpoch < chatReqEpochRef.current ||
        repoEpoch !== backendEpochRef.current
      ) {
        return;
      }
      chatStateRef.current = data;
      setChatState(data);
    } catch {
      // Non-fatal: chat retries on next WS event or manual action.
    }
  }, [hasBackendConnection, token]);

  useEffect(() => {
    if (!hasBackendConnection) return;
    void refreshChatState();
  }, [hasBackendConnection, backendEpoch, refreshChatState]);

  // WebSocket /ws/readonly with exponential backoff (1s -> 2s -> 5s).
  useEffect(() => {
    if (!hasBackendConnection) return;
    let cancelled = false;
    let ws: WebSocket | null = null;
    let retryTimer: number | null = null;
    let retryAttempt = 0;

    const connect = () => {
      if (cancelled) return;
      setWsStatus("reconnecting");
      try {
        ws = new WebSocket(wsReadonlyUrl(activeRepoPath));
      } catch {
        setWsStatus("offline");
        scheduleReconnect();
        return;
      }

      ws.onopen = () => {
        if (cancelled) return;
        retryAttempt = 0;
        setWsStatus("connected");
        scheduleRefresh();
        void refreshChatState();
      };

      ws.onmessage = (ev) => {
        if (cancelled) return;
        try {
          const msg = JSON.parse(String(ev.data)) as Record<string, unknown>;
          if (msg.type === "chat_updated" || msg.kind === "chat_updated") {
            void refreshChatState();
            if (msg.settings === true) void refreshSettings();
            return;
          }
          if (msg.kind === "log_update") {
            scheduleRefresh();
            return;
          }
          if (
            typeof msg.cursor === "number" &&
            msg.cursor > lastCursorRef.current
          ) {
            scheduleRefresh();
            return;
          }
          scheduleRefresh();
        } catch {
          scheduleRefresh();
        }
      };

      ws.onerror = () => {
        if (cancelled) return;
        setWsStatus("offline");
      };

      ws.onclose = () => {
        if (cancelled) return;
        setWsStatus("reconnecting");
        scheduleReconnect();
      };
    };

    const scheduleReconnect = () => {
      if (cancelled || retryTimer !== null) return;
      const delay = BACKOFF_MS[Math.min(retryAttempt, BACKOFF_MS.length - 1)];
      retryAttempt += 1;
      retryTimer = window.setTimeout(() => {
        retryTimer = null;
        connect();
      }, delay);
    };

    connect();

    return () => {
      cancelled = true;
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      if (ws) {
        ws.onopen = null;
        ws.onmessage = null;
        ws.onerror = null;
        ws.onclose = null;
        ws.close();
      }
    };
  }, [
    hasBackendConnection,
    backendEpoch,
    activeRepoPath,
    scheduleRefresh,
    refreshChatState,
    refreshSettings,
  ]);

  const threads = useMemo(() => buildThreadSummaries(views), [views]);

  const effectiveAttemptId = useMemo(() => {
    if (selectedWorkItemId === null) return selectedAttemptId;
    return getPrimaryAttemptId(views, selectedWorkItemId, selectedAttemptId);
  }, [views, selectedWorkItemId, selectedAttemptId]);

  const effectiveDriverState = useMemo(
    () =>
      effectiveAttemptId !== null
        ? getAttemptDriverState(views, effectiveAttemptId)
        : "Unknown",
    [views, effectiveAttemptId],
  );

  const effectiveWorkspaceId = useMemo(
    () =>
      effectiveAttemptId !== null
        ? getAttemptWorkspaceId(views, effectiveAttemptId)
        : null,
    [views, effectiveAttemptId],
  );

  const effectiveAttemptTerminal = useMemo(() => {
    if (effectiveAttemptId === null) return false;
    const diff = getAttemptDiff(views, effectiveAttemptId);
    return diff ? isTerminalState(diff.state) : false;
  }, [views, effectiveAttemptId]);

  // Fetch live diff only while workspace exists and attempt is non-terminal.
  useEffect(() => {
    if (
      !hasBackendConnection ||
      !inspectorOpen ||
      effectiveAttemptId === null ||
      effectiveWorkspaceId === null ||
      effectiveAttemptTerminal
    ) {
      setLiveDiff(null);
      setLiveDiffLoading(false);
      return;
    }
    let cancelled = false;
    const controller = new AbortController();

    const load = async () => {
      setLiveDiffLoading(true);
      try {
        const d = await fetchLiveDiff(effectiveAttemptId, controller.signal);
        if (!cancelled) setLiveDiff(d);
      } catch {
        // Non-fatal: snapshot diff remains available.
      } finally {
        if (!cancelled) setLiveDiffLoading(false);
      }
    };

    void load();

    let poll: number | null = null;
    if (effectiveDriverState === "Running") {
      poll = window.setInterval(() => void load(), 4000);
    }

    return () => {
      cancelled = true;
      controller.abort();
      if (poll !== null) window.clearInterval(poll);
    };
  }, [
    hasBackendConnection,
    inspectorOpen,
    effectiveAttemptId,
    effectiveWorkspaceId,
    effectiveAttemptTerminal,
    effectiveDriverState,
    views?.cursor,
  ]);

  // Apply global UI scale (90% / 100% / 110% / 125%) via Tauri webview zoom (fallback CSS zoom).
  useEffect(() => {
    const scale = settings?.ui_scale ?? 100;
    void setWebviewZoom(scale / 100);
  }, [settings?.ui_scale]);

  // Prevent dropping files outside the composer from navigating the webview away.
  useEffect(() => {
    const preventNav = (e: DragEvent) => {
      if (e.dataTransfer?.types?.includes("Files")) {
        e.preventDefault();
      }
    };
    window.addEventListener("dragover", preventNav);
    window.addEventListener("drop", preventNav);
    return () => {
      window.removeEventListener("dragover", preventNav);
      window.removeEventListener("drop", preventNav);
    };
  }, []);

  // Self-heal leaked `body { pointer-events: none }` if any Radix layer unmounts out of order.
  useEffect(() => {
    if (typeof document === "undefined") return;
    const OPEN_MODAL_SELECTOR =
      '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"], [role="menu"][data-state="open"], [role="listbox"][data-state="open"]';
    const hasOpenModal = () =>
      document.querySelector(OPEN_MODAL_SELECTOR) !== null;
    const healNow = () => {
      if (document.body.style.pointerEvents === "none" && !hasOpenModal()) {
        document.body.style.pointerEvents = "";
      }
    };

    let timer: number | null = null;
    const clearTimer = () => {
      if (timer !== null) {
        window.clearTimeout(timer);
        timer = null;
      }
    };

    const observer = new MutationObserver(() => {
      if (document.body.style.pointerEvents === "none" && !hasOpenModal()) {
        if (timer === null) {
          timer = window.setTimeout(() => {
            timer = null;
            healNow();
          }, 220);
        }
      } else {
        clearTimer();
      }
    });
    observer.observe(document.body, {
      attributes: true,
      attributeFilter: ["style"],
      childList: true,
    });

    document.addEventListener("pointerdown", healNow, true);
    return () => {
      observer.disconnect();
      clearTimer();
      document.removeEventListener("pointerdown", healNow, true);
    };
  }, []);

  const hasToken = Boolean(token);

  const blockingAttentionItems = useMemo(
    () =>
      getVisiblePendingAttentionItems(views).filter(
        (item) => item.attention.blocking,
      ),
    [views],
  );
  const blockingAttentionCount = blockingAttentionItems.length;
  // Counts tasks, like the member badges do, plus requests that belong to no listed task.
  const pendingHumanCount = useMemo(() => {
    const workItemIds = new Set(threads.map((th) => th.workItemId));
    const attemptIds = new Set(threads.flatMap((th) => th.attemptIds));
    const orphans = getVisiblePendingAttentionItems(views).filter((item) => {
      const { work_item_id, attempt_id } = item.attention;
      return (
        classifyAttention(views, item) !== "result" &&
        !(work_item_id !== undefined && workItemIds.has(work_item_id)) &&
        !(attempt_id !== undefined && attemptIds.has(attempt_id))
      );
    });
    return threads.filter((th) => th.needsAttention).length + orphans.length;
  }, [threads, views]);
  const runningThreadCount = useMemo(
    () => threads.filter((th) => th.isRunning || th.isReviewing).length,
    [threads],
  );

  // Sync macOS Dock badge & fire one-shot notifications for NEW blocking items when unfocused.
  useEffect(() => {
    if (!isTauri) return;
    void setDockBadge(blockingAttentionCount);
  }, [isTauri, blockingAttentionCount]);

  useEffect(() => {
    if (!views) return;
    const currentKeys = new Set(
      blockingAttentionItems.map((item) => item.attention.dedupe_key),
    );
    if (!hasSeededBlockingRef.current) {
      hasSeededBlockingRef.current = true;
      seenBlockingKeysRef.current = currentKeys;
      return;
    }
    const newlyAdded = blockingAttentionItems.filter(
      (item) => !seenBlockingKeysRef.current.has(item.attention.dedupe_key),
    );
    for (const k of currentKeys) seenBlockingKeysRef.current.add(k);
    if (isTauri && newlyAdded.length > 0 && !document.hasFocus()) {
      const first = newlyAdded[0];
      const body =
        newlyAdded.length === 1
          ? stripMarkdown(stripAttentionPrefix(first.attention.summary)) ||
            t("inbox.needsDecision")
          : t("desktop.blockingNotificationMany", {
              count: newlyAdded.length,
            });
      void sendDesktopNotification(t("desktop.blockingNotificationTitle"), body);
    }
  }, [isTauri, views, blockingAttentionItems, t]);

  const handleToggleTheme = useCallback(() => {
    setThemeMode(resolvedTheme === "dark" ? "light" : "dark");
  }, [resolvedTheme]);

  const handleSaveSettings = useCallback(
    async (next: UserSettings): Promise<boolean> => {
      setSavingSettings(true);
      let ok = false;
      const run = async () => {
        try {
          // F-07 & N2: Merge latest server-synced chat org fields and omit preset-owned fields
          // so Settings Save never clobbers presets or extra writable dirs updated via the menu.
          const latestChat = chatStateRef.current;
          const baseSettings: UserSettings = latestChat
            ? {
                ...next,
                superagent_router_mode: latestChat.superagent_router_mode,
                superagent_auto_dispatch: latestChat.superagent_auto_dispatch,
                chat_categories: latestChat.chat_categories,
                chat_groups: latestChat.chat_groups,
                bot_category_map: latestChat.bot_category_map,
                pinned_channel_ids: latestChat.pinned_channel_ids,
              }
            : next;
          const merged = { ...baseSettings } as Record<string, unknown>;
          delete merged.default_permission_preset;
          delete merged.extra_writable_dirs;
          const res = await saveSettings(token, merged as unknown as UserSettings);
          settingsRef.current = res.settings;
          setSettings(res.settings);
          if (res.ready_api_providers) {
            setReadyApiProviders(res.ready_api_providers);
          }
          if (res.api_provider_status) {
            setApiProviderStatus(res.api_provider_status);
          }
          if (res.tracker_status) {
            setTrackerStatus(res.tracker_status);
          }
          if (res.effective_cli_proxy) {
            setEffectiveCliProxy(res.effective_cli_proxy);
          }
          if (res.effective_api_proxy) {
            setEffectiveApiProxy(res.effective_api_proxy);
          }
          setLanguageSetting(res.settings.language);
          setThemeMode(res.settings.theme);
          ok = true;
        } catch (err) {
          toast.error(t("settings.settingsSaveFailed"), {
            description: err instanceof Error ? err.message : String(err),
          });
        } finally {
          setSavingSettings(false);
        }
      };
      const queued = settingsQueueRef.current.then(run, run);
      settingsQueueRef.current = queued;
      await queued;
      return ok;
    },
    [token, setLanguageSetting, t],
  );

  const handleToggleBotSkill = useCallback(
    async (
      botId: string,
      skillName: string,
      nextEnabled: boolean,
      builtin: boolean,
    ) => {
      const run = async () => {
        const latestSettings = settingsRef.current;
        if (!latestSettings) return;
        const currentBots =
          latestSettings.bots && latestSettings.bots.length > 0
            ? latestSettings.bots
            : getAvailableBots(latestSettings);
        const updatedBots = currentBots.map((b) =>
          b.id === botId ? withBotSkill(b, skillName, nextEnabled, builtin) : b,
        );
        const latestChat = chatStateRef.current;
        const merged: UserSettings = latestChat
          ? {
              ...latestSettings,
              bots: updatedBots,
              superagent_router_mode: latestChat.superagent_router_mode,
              superagent_auto_dispatch: latestChat.superagent_auto_dispatch,
              chat_categories: latestChat.chat_categories,
              chat_groups: latestChat.chat_groups,
              bot_category_map: latestChat.bot_category_map,
              pinned_channel_ids: latestChat.pinned_channel_ids,
            }
          : { ...latestSettings, bots: updatedBots };
        const res = await saveSettings(token, merged);
        settingsRef.current = res.settings;
        setSettings(res.settings);
      };
      const next = settingsQueueRef.current.then(run, run);
      settingsQueueRef.current = next;
      await next;
    },
    [token],
  );

  const handleRedetect = useCallback(async () => {
    setRedetecting(true);
    try {
      const res = await redetectSettings(token);
      setSettingsClis(res.installed_clis);
      setInstalledCliPaths(res.installed_cli_paths ?? {});
      setDetectedEditors(res.detected_editors);
      toast.success(t("settings.redetectDone"));
    } catch (err) {
      toast.error(t("settings.redetectFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setRedetecting(false);
    }
  }, [token, t]);

  const handleCreateTask = useCallback(
    async (body: CreateTaskBody) => {
      addBusyKey("create-task");
      try {
        const res = await createTask(token, body);
        const description =
          res.attempt_ids.length > 0
            ? t("toast.attemptsList", {
                list: res.attempt_ids.map((id) => `#${id}`).join(", "),
              })
            : undefined;
        if (res.status === "blocked") {
          toast.warning(t("toast.taskBlocked", { id: res.work_item_id }), {
            description,
          });
        } else {
          toast.success(t("toast.taskStarted", { id: res.work_item_id }), {
            description,
          });
        }
        setSelectedWorkItemId(res.work_item_id);
        setSelectedAttemptId(res.attempt_ids[0] ?? null);
        setComposing(false);
        setComposerDeps([]);
        setActiveView("threads");
        if (settings?.auto_open_diff && window.innerWidth >= 1100) {
          setInspectorOpen(true);
        }
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.taskFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        throw err;
      } finally {
        removeBusyKey("create-task");
      }
    },
    [token, refreshViews, settings?.auto_open_diff, t, addBusyKey, removeBusyKey],
  );

  const handleDispatchExternalIssue = useCallback(
    async (issue: ExternalIssue, bot: BotProfile) => {
      const promptLines = [
        `[${issue.provider.toUpperCase()} ${issue.key}] ${issue.title}`,
        issue.url ? `Link: ${issue.url}` : "",
        issue.description?.trim() ? `\n${issue.description.trim()}` : "",
      ].filter(Boolean);
      setTaskPlatform("tomo");
      await handleCreateTask({
        title: `${issue.key}: ${issue.title}`.slice(0, 120),
        prompt: promptLines.join("\n"),
        driver: bot.driver,
        bot_ids: [bot.id],
        best_of_n: 1,
        sandbox_tier:
          bot.sandbox_tier || settings?.default_sandbox_tier || "native",
        external_source: `${issue.provider}:${issue.key}`,
      });
    },
    [handleCreateTask, settings?.default_sandbox_tier],
  );

  const handleSelectView = useCallback(
    (v: WorkspaceView) => {
      setActiveView(v);
      if (taskTabs.some((tab) => tab === v)) {
        setTaskPlatform("tomo");
      }
      if (v === "dag") {
        setDagFocusWorkItemId(null);
      }
      if (
        v === "panorama" ||
        v === "board" ||
        v === "plugins" ||
        v === "schedule" ||
        v === "inbox"
      ) {
        setInspectorOpen(false);
      }
      if (v === "threads" && selectedWorkItemId === null) {
        setComposing(true);
      }
      setSidebarOpen(
        getIsDesktop() && !rail.autoHide && v !== "schedule" && v !== "inbox",
      );
    },
    [selectedWorkItemId, rail.autoHide],
  );

  const handleOpenPanoramaThread = useCallback(
    (workItemId: number, attemptId: number | null) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(attemptId ?? getPrimaryAttemptId(views, workItemId));
      setComposing(false);
      setTaskPlatform("tomo");
      setActiveView("threads");
      if (settings?.auto_open_diff && window.innerWidth >= 1100) {
        setInspectorOpen(true);
      }
      if (!getIsDesktop()) setSidebarOpen(false);
    },
    [views, settings?.auto_open_diff],
  );

  const handleOpenPanoramaLineage = useCallback((workItemId: number) => {
    setDagFocusWorkItemId(workItemId);
    setTaskPlatform("tomo");
    setActiveView("dag");
    setInspectorOpen(false);
  }, []);

  const handleSelectThread = useCallback(
    (workItemId: number) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(getPrimaryAttemptId(views, workItemId));
      setComposing(false);
      setActiveView("threads");
      if (settings?.auto_open_diff && window.innerWidth >= 1100) {
        setInspectorOpen(true);
      }
      if (!getIsDesktop()) setSidebarOpen(false);
    },
    [views, settings?.auto_open_diff],
  );

  const handleOpenAttempt = useCallback(
    (workItemId: number, attemptId: number) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(attemptId);
      setComposing(false);
      setActiveView("threads");
      if (settings?.auto_open_diff && window.innerWidth >= 1100) {
        setInspectorOpen(true);
      }
      if (!getIsDesktop()) setSidebarOpen(false);
    },
    [settings?.auto_open_diff],
  );

  const handleCreateFullstackDag = useCallback(
    async (stage1: CreateTaskBody, stage2: CreateTaskBody) => {
      addBusyKey("create-task");
      try {
        const first = await createTask(token, stage1);
        const second = await createTask(token, {
          ...stage2,
          depends_on: [first.work_item_id],
        });
        toast.success(
          t("toast.dagStarted", {
            first: first.work_item_id,
            second: second.work_item_id,
          }),
          { description: t("toast.dagDetail") },
        );
        setSelectedWorkItemId(first.work_item_id);
        setSelectedAttemptId(first.attempt_ids[0] ?? null);
        setComposing(false);
        setComposerDeps([]);
        setActiveView("threads");
        if (settings?.auto_open_diff && window.innerWidth >= 1100) {
          setInspectorOpen(true);
        }
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.taskFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        throw err;
      } finally {
        removeBusyKey("create-task");
      }
    },
    [token, refreshViews, settings?.auto_open_diff, t, addBusyKey, removeBusyKey],
  );

  const handleFollowUp = useCallback(
    async (attemptId: number, prompt: string) => {
      const busyKey = `followup-${attemptId}`;
      addBusyKey(busyKey);
      try {
        const res = await sendFollowUp(token, attemptId, { prompt });
        await refreshViews();
        if (res.reopened && typeof res.work_item_id === "number") {
          toast.success(t("toast.reopenedTask", { id: res.work_item_id }));
          setSelectedWorkItemId(res.work_item_id);
          setSelectedAttemptId(res.attempt_id);
          if (activeView === "chat") {
            setActiveBotSessionId(res.work_item_id);
            void refreshChatState();
          }
        }
      } catch (err) {
        toast.error(t("toast.followUpFailed", { id: attemptId }), {
          description: err instanceof Error ? err.message : String(err),
        });
        // ThreadView restores the draft when this rejects.
        throw err;
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [
      token,
      refreshViews,
      refreshChatState,
      activeView,
      t,
      addBusyKey,
      removeBusyKey,
    ],
  );

  const handleReview = useCallback(
    async (
      attemptId: number,
      reviewerDriver?: string,
      reviewerBotId?: string,
    ) => {
      const busyKey = `review-${attemptId}`;
      addBusyKey(busyKey);
      try {
        const res = await requestReview(
          token,
          attemptId,
          reviewerDriver,
          reviewerBotId,
        );
        toast.success(t("toast.reviewStarted", { id: attemptId }), {
          description: t("toast.reviewerDetail", {
            driver: res.reviewer_driver,
          }),
        });
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.reviewFailed", { id: attemptId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [token, refreshViews, t, addBusyKey, removeBusyKey],
  );

  const openVerifyMerge = useCallback(
    (attemptId: number) => {
      // R1-09: Capture authoritative attempt revision & repository binding when opening the dialog.
      setVerifyMergeTarget({
        attemptId,
        expectedRevision:
          views?.attempt_revisions?.[String(attemptId)] ??
          getAttemptMeta(views, attemptId)?.state_revision ??
          undefined,
        repoPath: views?.repo_path ?? null,
      });
    },
    [views],
  );

  const closeVerifyMerge = useCallback((attemptId: number) => {
    setVerifyMergeTarget((cur) => (cur?.attemptId === attemptId ? null : cur));
  }, []);

  const handleVerifyMerge = useCallback(
    async (
      attemptId: number,
      opts: { verify_recipe?: VerifyRecipeBody },
      expectedRevision?: number,
      repoPath?: string | null,
    ) => {
      const busyKey = `verify-${attemptId}`;
      addBusyKey(busyKey);
      try {
        const res = await verifyAndMerge(
          token,
          attemptId,
          {
            ...opts,
            expected_revision: expectedRevision,
          },
          repoPath ?? views?.repo_path ?? null,
        );
        const outcomeKey = VERIFY_OUTCOME_KEYS[res.outcome];
        const outcome = outcomeKey
          ? t(outcomeKey)
          : translateState(t, res.outcome);
        const description =
          res.detail?.slice(0, MAX_TOAST_DETAIL_CHARS) ||
          (res.backup_ref
            ? t("toast.backupRef", { ref: res.backup_ref })
            : undefined);
        if (res.ok && res.outcome === "Passed") {
          toast.success(t("toast.verifyResult", { outcome }), { description });
        } else {
          const notify =
            res.outcome === "Flaky" || res.outcome === "Invalidated"
              ? toast.warning
              : toast.error;
          notify(t("toast.verifyNotMerged", { id: attemptId, outcome }), {
            description,
          });
        }
        closeVerifyMerge(attemptId);
        await refreshViews();
      } catch (err) {
        // The dialog stays open so another recipe can be chosen.
        toast.error(t("toast.verifyFailed", { id: attemptId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [token, views?.repo_path, refreshViews, closeVerifyMerge, t, addBusyKey, removeBusyKey],
  );

  const handleAdoptDecision = useCallback(
    async (attemptId: number, expectedRevision?: number): Promise<void> => {
      const workItemId =
        getAttemptDiff(views, attemptId)?.work_item_id ??
        getAttemptMeta(views, attemptId)?.work_item_id;
      if (!views || workItemId === undefined) {
        toast.error(t("thread.adoptFailed"));
        return;
      }
      const busyKey = `adopt-${attemptId}`;
      addBusyKey(busyKey);
      try {
        const rev =
          expectedRevision ??
          views?.attempt_revisions?.[String(attemptId)] ??
          getAttemptMeta(views, attemptId)?.state_revision ??
          undefined;
        await adoptWorkItemOption(
          token,
          workItemId,
          attemptId,
          views.repo_path,
          true,
          { expectedRepoPath: views.repo_path, expectedRevision: rev },
        );
        toast.success(t("thread.adoptedToast", { id: workItemId }));
        closeVerifyMerge(attemptId);
        await Promise.all([refreshViews(), refreshChatState()]);
      } catch (err) {
        toast.error(t("thread.adoptFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [token, views, refreshViews, refreshChatState, closeVerifyMerge, t, addBusyKey, removeBusyKey],
  );

  const handleInterruption = useCallback(
    async (
      fact: InterruptionFact,
      kind: "ResumeInterrupted" | "AbandonInterrupted",
    ) => {
      const boundRepo = views?.repo_path ?? null;
      const resume = kind === "ResumeInterrupted";
      const id = fact.attempt_id;
      const busyKey = `interruption-${id}`;
      addBusyKey(busyKey);
      try {
        await sendCommand(
          token,
          {
            kind,
            attempt_id: id,
            interruption_id: fact.interruption_id,
            attempt_epoch: fact.attempt_epoch,
          },
          boundRepo,
        );
        toast.success(
          resume
            ? t("interruption.toastResumed", { id })
            : t("interruption.toastAbandoned", { id }),
        );
      } catch (err) {
        toast.error(
          resume
            ? t("interruption.toastResumeFailed", { id })
            : t("interruption.toastAbandonFailed", { id }),
          { description: err instanceof Error ? err.message : String(err) },
        );
      } finally {
        // A refused command usually means that the shown fact is out of date.
        await refreshViews();
        removeBusyKey(busyKey);
      }
    },
    [token, views?.repo_path, refreshViews, t, addBusyKey, removeBusyKey],
  );
  const handleResumeInterrupted = useCallback(
    (fact: InterruptionFact) =>
      void handleInterruption(fact, "ResumeInterrupted"),
    [handleInterruption],
  );
  const handleAbandonInterrupted = useCallback(
    (fact: InterruptionFact) =>
      void handleInterruption(fact, "AbandonInterrupted"),
    [handleInterruption],
  );

  const handleAbort = useCallback(
    async (attemptId: number, reason?: string) => {
      const boundRepo = views?.repo_path ?? null;
      const busyKey = `abort-${attemptId}`;
      addBusyKey(busyKey);
      try {
        const res = await sendCommand(
          token,
          {
            kind: "Abort",
            attempt_id: attemptId,
            reason: reason?.trim() || "Aborted by user",
          },
          boundRepo,
        );
        if ((res as { already_terminal?: boolean } | null)?.already_terminal) {
          toast.info(t("toast.alreadyTerminal", { id: attemptId }));
        } else {
          toast.info(t("toast.abortSent", { id: attemptId }));
        }
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.abortFailed", { id: attemptId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [token, views?.repo_path, refreshViews, t, addBusyKey, removeBusyKey],
  );

  const handleCancelTask = useCallback(
    async (workItemId: number) => {
      // R1-05: Snapshot the repository binding for the whole batch abort loop so switching
      // repositories mid-loop can never send an Abort against another repo's attempt ID.
      const boundRepo = views?.repo_path ?? null;
      const busyKey = `cancel-task-${workItemId}`;
      addBusyKey(busyKey);
      try {
        let stoppedAny = false;
        for (const attemptId of getAllAttemptIds(views, workItemId)) {
          const res = await sendCommand(
            token,
            {
              kind: "Abort",
              attempt_id: attemptId,
              reason: "Task cancelled by user",
            },
            boundRepo,
          );
          // The kernel ignores attempts that already finished.
          if (res.already_terminal !== true) stoppedAny = true;
        }
        if (stoppedAny) {
          toast.info(t("sidebar.taskCancelled", { id: workItemId }));
        } else {
          toast.warning(t("sidebar.taskCancelFailed", { id: workItemId }));
        }
      } catch (err) {
        toast.error(t("sidebar.taskCancelFailed", { id: workItemId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
        void refreshViews();
      }
    },
    [token, views, refreshViews, t, addBusyKey, removeBusyKey],
  );

  const handleGcTaskWorkspaces = useCallback(
    async (workItemId: number) => {
      try {
        const res = await gcWorkItemWorkspaces(
          token,
          workItemId,
          activeRepoPath,
        );
        if (res.skipped.length > 0) {
          toast.warning(t("toast.gcDone", { count: res.reclaimed }), {
            description: res.skipped.join("\n"),
          });
        } else if (res.reclaimed === 0) {
          toast.info(t("sidebar.taskCleanupNothing", { id: workItemId }));
        } else {
          toast.success(t("toast.gcDone", { count: res.reclaimed }));
        }
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.gcFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [token, activeRepoPath, refreshViews, t],
  );

  const handleDeleteTask = useCallback(
    async (workItemId: number) => {
      const boundRepo = views?.repo_path ?? activeRepoPath;
      try {
        await deleteWorkItemRecord(token, workItemId, boundRepo);
        if (selectedWorkItemId === workItemId) {
          setSelectedWorkItemId(null);
          setSelectedAttemptId(null);
        }
        toast.success(t("sidebar.taskDeleted", { id: workItemId }));
        await refreshViews();
      } catch (err) {
        toast.error(t("sidebar.taskDeleteFailed", { id: workItemId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [token, views?.repo_path, activeRepoPath, selectedWorkItemId, refreshViews, t],
  );

  const handleApprove = useCallback((item: InboxItem) => {
    const { attempt_id: attemptId, request_id: requestId } = item.attention;
    if (typeof attemptId === "number" && typeof requestId === "number") {
      setApprovalTarget({ attemptId, requestId });
    }
  }, []);

  const handleRejectSubmit = useCallback(
    async (target: RejectTarget, comment: string) => {
      const rejectKey = `reject-${target.attemptId}`;
      addBusyKey(rejectKey);
      try {
        if (
          typeof target.attemptId === "number" &&
          typeof target.requestId === "number"
        ) {
          await sendCommand(token, {
            kind: "CommentAndReject",
            attempt_id: target.attemptId,
            request_id: target.requestId,
            comment,
            fail_attempt: false,
          });
          toast.info(t("toast.rejected"));
        } else if (typeof target.attemptId === "number") {
          await sendCommand(token, {
            kind: "Abort",
            attempt_id: target.attemptId,
            reason: comment.trim() || "Dismissed from Inbox",
          });
          toast.info(t("toast.abortSent", { id: target.attemptId }));
        }
        setRejectTarget(null);
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.rejectFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(rejectKey);
      }
    },
    [token, refreshViews, t, addBusyKey, removeBusyKey],
  );

  const handleEditorAction = useCallback(
    async (
      workspaceId: number,
      action: "read_only" | "take_over" | "return",
    ) => {
      const busyKey = `editor-${workspaceId}`;
      addBusyKey(busyKey);
      try {
        if (action === "return") {
          await sendCommand(token, {
            kind: "ReturnWorkspace",
            workspace_id: workspaceId,
            human_id: "arbiter",
          });
          toast.info(t("toast.workspaceReturned", { id: workspaceId }));
        } else {
          await openEditor(token, workspaceId, action);
          toast.success(
            action === "take_over"
              ? t("toast.workspaceTakenOver", { id: workspaceId })
              : t("toast.workspaceOpenedReadOnly", { id: workspaceId }),
          );
        }
        await refreshViews();
      } catch (err) {
        toast.error(t("toast.editorFailed", { id: workspaceId }), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        removeBusyKey(busyKey);
      }
    },
    [token, refreshViews, t, addBusyKey, removeBusyKey],
  );

  const handleLiveLanguageChange = useCallback(
    (lang: LanguageSetting) => {
      setLanguageSetting(lang);
    },
    [setLanguageSetting],
  );

  const handleUpdateChatOrg = useCallback(
    (
      patchOrUpdater:
        | UpdateChatOrganizationBody
        | ((
            latest: ChatStateResponse | null,
          ) => UpdateChatOrganizationBody | null),
    ): Promise<boolean> => {
      if (!hasToken) return Promise.resolve(false);
      const repoEpoch = backendEpochRef.current;
      return new Promise<boolean>((resolve) => {
        orgQueueRef.current = orgQueueRef.current.then(async () => {
          if (repoEpoch !== backendEpochRef.current) {
            resolve(false);
            return;
          }
          const patch =
            typeof patchOrUpdater === "function"
              ? patchOrUpdater(chatStateRef.current)
              : patchOrUpdater;
          if (!patch) {
            resolve(false);
            return;
          }
          setChatOrgBusy(true);
          // F-12: Reserve monotonic request epoch before PUT so slower responses cannot overwrite newer GET snapshots.
          const reqEpoch = ++chatReqEpochRef.current;
          try {
            const next = await updateChatOrganization(token, patch);
            if (
              repoEpoch === backendEpochRef.current &&
              reqEpoch >= chatReqEpochRef.current
            ) {
              chatStateRef.current = next;
              setChatState(next);
            }
            resolve(true);
          } catch (err) {
            toast.error(t("chat.orgSaveFailed"), {
              description: err instanceof Error ? err.message : String(err),
            });
            resolve(false);
          } finally {
            setChatOrgBusy(false);
          }
        });
      });
    },
    [hasToken, token, t],
  );

  const resolveChatTargetRepo = useCallback(
    (channelId: string): string | null => {
      if (channelId.startsWith("bot:")) {
        const liveSettings = settingsRef.current ?? settings;
        // F-01: When settings are not loaded yet, omit explicit repo headers so the
        // server remains the single source of truth for bot.default_repo_path.
        if (!liveSettings) return null;
        const botId = channelId.slice(4);
        const bot = getAvailableBots(liveSettings).find((b) => b.id === botId);
        const defaultRepo = bot?.default_repo_path?.trim();
        return defaultRepo || null;
      }
      return activeRepoPath;
    },
    [settings, activeRepoPath],
  );

  const activeChatTargetRepo = useMemo(
    () => resolveChatTargetRepo(activeChannelId),
    [resolveChatTargetRepo, activeChannelId],
  );

  const handleSendChatMessage = useCallback(
    async (
      channelId: string,
      content: string,
      attachments?: ChatAttachmentRef[],
    ) => {
      if (!hasToken) return false;
      const targetRepo = resolveChatTargetRepo(channelId);
      const lastMessageId = lastChannelMessageId(
        chatStateRef.current,
        channelId,
      );
      const inFlight: InFlightChatSend = {
        controller: new AbortController(),
        clientRequestId: createClientRequestId(),
        repoPath: targetRepo,
        cancellation: null,
      };

      /** Reports a stopped send. Resolves to `true` when the kernel had already accepted it. */
      const settleStopped = async (
        cancellation: Promise<boolean | null>,
      ): Promise<boolean> => {
        const cancelled = await cancellation;
        let delivered = false;
        // Restoring the draft of an accepted message would invite sending it twice.
        if (targetRepo && targetRepo !== activeRepoPath) {
          // Each repository has its own chat store, so the message is not visible from here.
          delivered = cancelled === false;
        } else if (cancelled !== true) {
          try {
            const latest = await getChatState(token);
            delivered =
              lastChannelMessageId(latest, channelId) > lastMessageId;
          } catch {
            // Unknown. Keep the draft rather than lose it.
          }
        }
        if (delivered) {
          if (cancelled === false) toast.warning(t("chat.stopFailed"));
        } else if (cancelled !== null) {
          toast.info(t("chat.stopped"));
        }
        await Promise.all([refreshChatState(), refreshViews()]);
        return delivered;
      };

      const sendScopeKey = `${targetRepo ?? ""}::${channelId}`;
      inFlightChatRef.current.set(sendScopeKey, inFlight);
      setSendingChannels((prev) => ({ ...prev, [sendScopeKey]: true }));
      try {
        const res = await sendChatMessage(
          token,
          channelId,
          {
            content,
            router_mode: chatState?.superagent_router_mode ?? "auto",
            auto_dispatch: chatState?.superagent_auto_dispatch ?? false,
            attachments,
            repo_path: targetRepo ?? undefined,
            client_request_id: inFlight.clientRequestId,
          },
          targetRepo,
          inFlight.controller.signal,
        );
        // The kernel answers a cancelled request normally and flags it.
        if ((res as { cancelled?: boolean }).cancelled) {
          return await settleStopped(Promise.resolve(true));
        }
        await Promise.all([refreshChatState(), refreshViews()]);
        return true;
      } catch (err) {
        if (inFlight.cancellation) {
          return await settleStopped(inFlight.cancellation);
        }
        toast.error(t("chat.sendFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        return false;
      } finally {
        if (inFlightChatRef.current.get(sendScopeKey) === inFlight) {
          inFlightChatRef.current.delete(sendScopeKey);
        }
        setSendingChannels((prev) => ({ ...prev, [sendScopeKey]: false }));
      }
    },
    [
      hasToken,
      token,
      chatState,
      activeRepoPath,
      resolveChatTargetRepo,
      refreshChatState,
      refreshViews,
      t,
    ],
  );

  const handleStopMessage = useCallback(
    (channelId: string) => {
      const targetRepo = resolveChatTargetRepo(channelId);
      const sendScopeKey = `${targetRepo ?? ""}::${channelId}`;
      const inFlight = inFlightChatRef.current.get(sendScopeKey);
      if (!inFlight || inFlight.cancellation) return;
      inFlight.cancellation = cancelChatMessage(
        token,
        channelId,
        inFlight.clientRequestId,
        inFlight.repoPath,
      ).then(
        (res) => res.cancelled === true,
        (err) => {
          toast.error(t("chat.stopFailed"), {
            description: err instanceof Error ? err.message : String(err),
          });
          return null;
        },
      );
      inFlight.controller.abort();
    },
    [token, resolveChatTargetRepo, t],
  );

  const handleConfirmChatDispatch = useCallback(
    async (messageId: number) => {
      if (!hasToken) return;
      setConfirmingIds((prev) => ({ ...prev, [messageId]: true }));
      try {
        await confirmChatDispatch(token, messageId);
        await Promise.all([refreshChatState(), refreshViews()]);
      } catch (err) {
        toast.error(t("chat.confirmFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        setConfirmingIds((prev) => ({ ...prev, [messageId]: false }));
      }
    },
    [hasToken, token, refreshChatState, refreshViews, t],
  );

  /** Runs a request that returns the new chat state, and applies that state. */
  const runChatMutation = useCallback(
    async <T extends { chat_state: ChatStateResponse }>(
      request: () => Promise<T>,
    ): Promise<T> => {
      const repoEpoch = backendEpochRef.current;
      const reqEpoch = ++chatReqEpochRef.current;
      try {
        const res = await request();
        if (repoEpoch === backendEpochRef.current) {
          if (reqEpoch >= chatReqEpochRef.current) {
            chatStateRef.current = res.chat_state;
            setChatState(res.chat_state);
          } else {
            void refreshChatState();
          }
        }
        return res;
      } catch (err) {
        // The epoch bump may have dropped a pending refresh, and a failed proposal stores its error.
        void refreshChatState();
        throw err;
      }
    },
    [refreshChatState],
  );

  const handleCompactChannel = useCallback(
    async (channelId: string) => {
      try {
        const res = await runChatMutation(() =>
          compactChatChannel(token, channelId, true),
        );
        if (res.compacted_now > 0) {
          toast.success(t("chat.compactDone"), {
            description: t("chat.compactResult", {
              count: res.compacted_now,
              before: formatTokenCount(res.tokens_before),
              after: formatTokenCount(res.tokens_after),
            }),
          });
        } else {
          toast.info(t("chat.compactNothing"));
        }
      } catch (err) {
        toast.error(t("chat.compactFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [token, runChatMutation, t],
  );

  const reportContextError = useCallback(
    (err: unknown, fallbackKey: TranslationKey) => {
      // A stale repo binding also returns 409, and `/stop` would not help there.
      if (
        err instanceof ApiError &&
        err.status === 409 &&
        err.body.includes("still generating")
      ) {
        toast.warning(t("chat.contextBusy"));
        return;
      }
      toast.error(t(fallbackKey), {
        description: err instanceof Error ? err.message : String(err),
      });
    },
    [t],
  );

  const handleResetChannel = useCallback(
    async (channelId: string, command: ContextResetCommand) => {
      try {
        await runChatMutation(() => resetChatChannel(token, channelId, command));
      } catch (err) {
        reportContextError(err, "chat.resetFailed");
      }
    },
    [token, runChatMutation, reportContextError],
  );

  const handleRestoreContext = useCallback(
    async (channelId: string, messageId: number) => {
      try {
        await runChatMutation(() =>
          restoreChatContext(token, channelId, messageId),
        );
      } catch (err) {
        reportContextError(err, "chat.restoreFailed");
      }
    },
    [token, runChatMutation, reportContextError],
  );

  const handleRememberNote = useCallback(
    async (
      botId: string,
      note: string,
      channelId: string,
    ): Promise<boolean> => {
      try {
        await appendBotMemory(botId, note, token, channelId);
      } catch (err) {
        toast.error(t("chat.rememberFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
        return false;
      }
      await refreshChatState();
      return true;
    },
    [token, refreshChatState, t],
  );

  const handleUpdateBotModel = useCallback(
    async (
      botId: string,
      model: string,
      effort: "" | ReasoningEffort,
    ): Promise<boolean> => {
      const latest = settingsRef.current;
      if (!latest) return false;
      const bots = getAvailableBots(latest);
      const ok = await handleSaveSettings({
        ...latest,
        bots: bots.map((b) =>
          b.id === botId
            ? { ...b, model_override: model, reasoning_effort: effort }
            : b,
        ),
      });
      if (ok) {
        toast.success(
          t("chat.modelUpdated", {
            bot: bots.find((b) => b.id === botId)?.name ?? botId,
          }),
        );
        // Context usage depends on the model's window.
        void refreshChatState();
      }
      return ok;
    },
    [handleSaveSettings, refreshChatState, t],
  );

  const handleConfirmActionProposal = useCallback(
    async (proposalId: string) => {
      try {
        await runChatMutation(() => confirmActionProposal(token, proposalId));
        toast.success(t("chat.proposalConfirmed"));
        void refreshViews();
      } catch (err) {
        toast.error(t("chat.proposalConfirmFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [token, runChatMutation, refreshViews, t],
  );

  const handleDismissActionProposal = useCallback(
    async (proposalId: string) => {
      try {
        await runChatMutation(() => dismissActionProposal(token, proposalId));
        toast.info(t("chat.proposalDismissed"));
      } catch (err) {
        toast.error(t("chat.proposalDismissFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [token, runChatMutation, t],
  );

  const handleSelectChannel = useCallback(
    (channelId: string) => {
      setActiveChannelId(channelId);
      setActiveBotSessionId(null);
      setActiveView("chat");
      if (!getIsDesktop() || rail.autoHide) setSidebarOpen(false);
    },
    [rail.autoHide],
  );

  const handleSelectChannelSession = useCallback(
    (channelId: string, workItemId: number | null) => {
      setActiveChannelId(channelId);
      setActiveBotSessionId(workItemId);
      setActiveView("chat");
      if (workItemId !== null) {
        setSelectedWorkItemId(workItemId);
        setSelectedAttemptId(getPrimaryAttemptId(views, workItemId));
        setComposing(false);
      }
      if (!getIsDesktop() || rail.autoHide) setSidebarOpen(false);
    },
    [rail.autoHide, views],
  );

  const handleOpenWorkItemFromChat = useCallback(
    (workItemId: number, attemptId?: number) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(attemptId ?? getPrimaryAttemptId(views, workItemId));
      setComposing(false);
      setActiveView("threads");
      setRightSidebarTab("diff");
      if (window.innerWidth >= 1100) {
        setInspectorOpen(true);
      }
      if (!getIsDesktop()) setSidebarOpen(false);
    },
    [views],
  );

  const handleSaveGroup = useCallback(
    async (group: ChatGroup, pinned: boolean): Promise<boolean> => {
      const cid = `group:${group.id}`;
      let wasNew = false;
      const ok = await handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const existing = latest.chat_groups;
        const exists = existing.some((g) => g.id === group.id);
        wasNew = !exists;
        const nextGroups = exists
          ? existing.map((g) => (g.id === group.id ? group : g))
          : [...existing, group];
        const existingPins = latest.pinned_channel_ids;
        const nextPins = pinned
          ? Array.from(new Set([...existingPins, cid]))
          : existingPins.filter((id) => id !== cid);
        return {
          chat_groups: nextGroups,
          pinned_channel_ids: nextPins,
        };
      });
      if (ok && wasNew) {
        setActiveChannelId(cid);
        setActiveView("chat");
      }
      return ok;
    },
    [handleUpdateChatOrg],
  );

  const handleDeleteGroup = useCallback(
    async (groupId: string) => {
      const cid = `group:${groupId}`;
      const ok = await handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        return {
          chat_groups: latest.chat_groups.filter((g) => g.id !== groupId),
          pinned_channel_ids: latest.pinned_channel_ids.filter(
            (id) => id !== cid,
          ),
        };
      });
      if (ok && activeChannelId === cid) {
        setActiveChannelId("superagent");
      }
    },
    [activeChannelId, handleUpdateChatOrg],
  );

  const handleDeleteBot = useCallback(
    async (botId: string) => {
      const latest = settingsRef.current;
      if (!latest) return;
      const ok = await handleSaveSettings({
        ...latest,
        bots: getAvailableBots(latest).filter((b) => b.id !== botId),
      });
      if (ok && activeChannelId === `bot:${botId}`) {
        setActiveChannelId("superagent");
        setActiveBotSessionId(null);
      }
    },
    [activeChannelId, handleSaveSettings],
  );

  const handleSaveCategory = useCallback(
    async (category: ChatCategory): Promise<boolean> => {
      return handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const existing = latest.chat_categories;
        const exists = existing.some((c) => c.id === category.id);
        return {
          chat_categories: exists
            ? existing.map((c) => (c.id === category.id ? category : c))
            : [...existing, category],
        };
      });
    },
    [handleUpdateChatOrg],
  );

  const handleDeleteCategory = useCallback(
    async (categoryId: string) => {
      await handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const nextCats = latest.chat_categories.filter(
          (c) => c.id !== categoryId,
        );
        const nextGroups = latest.chat_groups.map((g) =>
          g.category_id === categoryId ? { ...g, category_id: null } : g,
        );
        const nextBotMap = { ...latest.bot_category_map };
        for (const [k, v] of Object.entries(nextBotMap)) {
          if (v === categoryId) delete nextBotMap[k];
        }
        return {
          chat_categories: nextCats,
          chat_groups: nextGroups,
          bot_category_map: nextBotMap,
        };
      });
    },
    [handleUpdateChatOrg],
  );

  const handleToggleCategoryCollapse = useCallback(
    (categoryId: string) => {
      void handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        return {
          chat_categories: latest.chat_categories.map((c) =>
            c.id === categoryId ? { ...c, collapsed: !c.collapsed } : c,
          ),
        };
      });
    },
    [handleUpdateChatOrg],
  );

  const handleTogglePinChannel = useCallback(
    (channelId: string) => {
      void handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const existing = latest.pinned_channel_ids;
        const nextPins = existing.includes(channelId)
          ? existing.filter((id) => id !== channelId)
          : [...existing, channelId];
        if (channelId.startsWith("group:")) {
          const gid = channelId.slice(6);
          const nowPinned = nextPins.includes(channelId);
          return {
            chat_groups: latest.chat_groups.map((g) =>
              g.id === gid ? { ...g, pinned: nowPinned } : g,
            ),
            pinned_channel_ids: nextPins,
          };
        }
        return { pinned_channel_ids: nextPins };
      });
    },
    [handleUpdateChatOrg],
  );

  const handleReorderCategories = useCallback(
    (orderedCategoryIds: string[]) => {
      void handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const byId = new Map(latest.chat_categories.map((c) => [c.id, c]));
        const reordered: ChatCategory[] = [];
        for (const id of orderedCategoryIds) {
          const cat = byId.get(id);
          if (cat) {
            reordered.push(cat);
            byId.delete(id);
          }
        }
        for (const leftover of byId.values()) reordered.push(leftover);
        return {
          chat_categories: reordered.map((c, idx) => ({ ...c, order: idx })),
        };
      });
    },
    [handleUpdateChatOrg],
  );

  const handleMoveAndReorderChannel = useCallback(
    (
      channelId: string,
      categoryId: string | null,
      targetChannelId: string | null,
      position: "before" | "after" | null,
      unpin = false,
    ) => {
      void handleUpdateChatOrg((latest) => {
        if (!latest) return null;
        const nextPins = unpin
          ? latest.pinned_channel_ids.filter((id) => id !== channelId)
          : latest.pinned_channel_ids;
        if (channelId.startsWith("group:")) {
          const gid = channelId.slice(6);
          const updated = latest.chat_groups.map((g) =>
            g.id === gid
              ? {
                  ...g,
                  category_id: categoryId,
                  ...(unpin ? { pinned: false } : {}),
                }
              : g,
          );
          let nextGroups = updated;
          if (targetChannelId?.startsWith("group:") && position) {
            const targetGid = targetChannelId.slice(6);
            if (targetGid !== gid) {
              const moving = updated.find((g) => g.id === gid);
              if (moving) {
                const rest = updated.filter((g) => g.id !== gid);
                const tIdx = rest.findIndex((g) => g.id === targetGid);
                if (tIdx >= 0) {
                  rest.splice(position === "after" ? tIdx + 1 : tIdx, 0, moving);
                  nextGroups = rest;
                }
              }
            }
          }
          return {
            chat_groups: nextGroups,
            ...(unpin ? { pinned_channel_ids: nextPins } : {}),
          };
        }
        if (channelId === "superagent") {
          const nextBotMap = { ...(latest?.bot_category_map ?? {}) };
          if (categoryId) {
            nextBotMap.superagent = categoryId;
          } else {
            delete nextBotMap.superagent;
          }
          return {
            bot_category_map: nextBotMap,
            ...(unpin ? { pinned_channel_ids: nextPins } : {}),
          };
        }
        if (channelId.startsWith("bot:")) {
          const bid = channelId.slice(4);
          const nextBotMap = { ...(latest?.bot_category_map ?? {}) };
          if (categoryId) {
            nextBotMap[bid] = categoryId;
          } else {
            delete nextBotMap[bid];
          }
          let botOrder: string[] | undefined;
          if (targetChannelId?.startsWith("bot:") && position && settings) {
            const targetBid = targetChannelId.slice(4);
            if (targetBid !== bid) {
              const currentIds = getAvailableBots(settings).map((b) => b.id);
              const without = currentIds.filter((id) => id !== bid);
              const tIdx = without.indexOf(targetBid);
              if (tIdx >= 0) {
                without.splice(position === "after" ? tIdx + 1 : tIdx, 0, bid);
                botOrder = without;
                // Optimistically update local settings.bots order so zero visual flicker
                setSettings((prev) => {
                  if (!prev) return prev;
                  const existing = prev.bots ?? [];
                  const byId = new Map(existing.map((b) => [b.id, b]));
                  const nextBots: typeof existing = [];
                  for (const id of without) {
                    const b = byId.get(id);
                    if (b) {
                      nextBots.push(b);
                      byId.delete(id);
                    }
                  }
                  for (const rest of byId.values()) nextBots.push(rest);
                  return { ...prev, bots: nextBots };
                });
              }
            }
          }
          return {
            bot_category_map: nextBotMap,
            ...(botOrder ? { bot_order: botOrder } : {}),
            ...(unpin ? { pinned_channel_ids: nextPins } : {}),
          };
        }
        return null;
      });
    },
    [handleUpdateChatOrg, settings],
  );

  const handleMoveChannelToCategory = useCallback(
    (channelId: string, categoryId: string | null, unpin = false) => {
      handleMoveAndReorderChannel(channelId, categoryId, null, null, unpin);
    },
    [handleMoveAndReorderChannel],
  );

  const openDraft = (brief: string, forUi = false) => {
    const channel =
      forUi &&
      getAvailableBots(settings).some(
        (bot) => bot.id === "bot-ui" && bot.enabled,
      )
        ? "bot:bot-ui"
        : "superagent";
    setDrafts((prev) => ({
      ...prev,
      [channel]: [prev[channel], brief].filter(Boolean).join("\n\n"),
    }));
    handleSelectChannel(channel);
    setSidebarOpen(isDesktop && !rail.autoHide);
  };

  // Memoized because App re-renders on every composer keystroke.
  const attachmentChatState = token ? chatState : null;
  const threadAttachments = useMemo(
    () =>
      collectThreadAttachments(
        attachmentChatState,
        views,
        selectedWorkItemId,
        effectiveAttemptId,
      ),
    [attachmentChatState, views, selectedWorkItemId, effectiveAttemptId],
  );
  const sessionAttachments = useMemo(
    () =>
      collectThreadAttachments(
        attachmentChatState,
        views,
        activeBotSessionId,
        effectiveAttemptId,
      ),
    [attachmentChatState, views, activeBotSessionId, effectiveAttemptId],
  );

  const sharedThreadProps = {
    token,
    repoPath: activeRepoPath,
    bots: settings?.bots,
    installedClis,
    readyApiProviders: effectiveReadyApiProviders,
    onOpenVerifyMerge: openVerifyMerge,
    onAdoptDecision: handleAdoptDecision,
    onResumeInterrupted: handleResumeInterrupted,
    onAbandonInterrupted: handleAbandonInterrupted,
    onDecided: () => void refreshViews(),
  };

  const activeSendingChannels = useMemo(() => {
    const prefix = `${activeChatTargetRepo ?? ""}::`;
    const out: Record<string, boolean> = {};
    for (const [key, val] of Object.entries(sendingChannels)) {
      if (val && key.startsWith(prefix)) {
        out[key.slice(prefix.length)] = true;
      }
    }
    return out;
  }, [sendingChannels, activeChatTargetRepo]);

  const verifyMergeMeta =
    verifyMergeTarget !== null
      ? getAttemptMeta(views, verifyMergeTarget.attemptId)
      : null;
  const verifyMergeRecipe: VerifyRecipeBody | null =
    verifyMergeMeta?.verify_program
      ? {
          program: verifyMergeMeta.verify_program,
          args: verifyMergeMeta.verify_args,
        }
      : null;

  const openPluginHub = useCallback(() => {
    pluginHost.openHub();
    handleSelectView("plugins");
  }, [pluginHost, handleSelectView]);

  const openPluginView = useCallback(
    (pluginId: string) => {
      if (pluginHost.openPlugin(pluginId)) {
        handleSelectView("plugins");
      }
    },
    [pluginHost, handleSelectView],
  );

  const sidebarElement = (
    <Sidebar
      key={activeView === "chat" ? "channels" : "queue"}
      views={views}
      settings={settings}
      chatState={chatState}
      activeChannelId={activeChannelId}
      hasToken={hasToken}
      activeView={activeView}
      selectedWorkItemId={selectedWorkItemId}
      selectedAttemptId={effectiveAttemptId}
      composing={composing}
      threads={threads}
      isTauri={isTauri}
      activeRepoPath={activeRepoIsWorkbench ? null : activeRepoPath}
      recentRepos={recentRepos}
      onSwitchRepo={(p) => void handleSwitchRepo(p)}
      onOpenRepoPicker={() => void handlePickRepositoryFolder()}
      onRemoveRecentRepo={(p) => void handleRemoveRecentRepo(p)}
      onCreateBot={() => openCreateBotModal(null)}
      onEditBot={() => openSettings("team")}
      onOpenSuperagentSettings={() => openSettings("team")}
      onDeleteBot={(botId) => void handleDeleteBot(botId)}
      onOpenChannelWorkspace={(channelId) => {
        handleSelectChannel(channelId);
        setRightSidebarTab("workspace");
        setInspectorOpen(true);
      }}
      onSelectChannel={handleSelectChannel}
      activeSessionWorkItemId={activeBotSessionId}
      onSelectChannelSession={handleSelectChannelSession}
      onCreateGroup={() => {
        setEditingGroup(null);
        setGroupDialogOpen(true);
      }}
      onEditGroup={(group) => {
        setEditingGroup(group);
        setGroupDialogOpen(true);
      }}
      onDeleteGroup={handleDeleteGroup}
      onCreateCategory={() => {
        setEditingCategory(null);
        setCategoryDialogOpen(true);
      }}
      onRenameCategory={(cat) => {
        setEditingCategory(cat);
        setCategoryDialogOpen(true);
      }}
      onDeleteCategory={handleDeleteCategory}
      onToggleCategoryCollapse={handleToggleCategoryCollapse}
      onReorderCategories={handleReorderCategories}
      onTogglePinChannel={handleTogglePinChannel}
      onMoveChannelToCategory={handleMoveChannelToCategory}
      onMoveAndReorderChannel={handleMoveAndReorderChannel}
      chatOrgBusy={chatOrgBusy}
      onSelectThread={handleSelectThread}
      onAbortAttempt={(aid) => void handleAbort(aid)}
      onOpenTaskEditor={(wsId) => void handleEditorAction(wsId, "read_only")}
      onCancelTask={(wid) => void handleCancelTask(wid)}
      onGcTaskWorkspaces={(wid) => void handleGcTaskWorkspaces(wid)}
      onDeleteTask={(wid) => void handleDeleteTask(wid)}
      onCollapse={() => setSidebarOpen(false)}
    />
  );

  const inspectorElement = (
    <RightSidebar
      activeTab={rightSidebarTab}
      onTabChange={setRightSidebarTab}
      channelId={activeChannelId}
      chatState={chatState}
      views={views}
      settings={settings}
      installedClis={installedClis}
      readyApiProviders={effectiveReadyApiProviders}
      threads={threads}
      attemptId={effectiveAttemptId}
      liveDiff={liveDiff}
      liveDiffLoading={liveDiffLoading}
      token={token}
      hasToken={hasToken}
      onSaveSettings={handleSaveSettings}
      onToggleBotSkill={handleToggleBotSkill}
      onClose={() => setInspectorOpen(false)}
      onSelectChannel={handleSelectChannel}
      onOpenWorkItem={handleOpenWorkItemFromChat}
      onEditGroup={(group) => {
        setEditingGroup(group);
        setGroupDialogOpen(true);
      }}
      onOpenSettingsTab={(tab) => openSettings(tab)}
    />
  );

  // Keep the stream mounted across channel changes. Drafts also survive view changes.
  const activeContentKey =
    activeView === "chat"
      ? "chat"
      : !views && !loadError
        ? "loading"
        : activeView === "threads"
          ? composing || selectedWorkItemId === null
            ? "composer"
            : `thread-${selectedWorkItemId}`
          : activeView;

  const mainContentElement = (
    <main
      onClick={() => {
        if (rail.autoHide && isDesktop && sidebarOpen) setSidebarOpen(false);
      }}
      className="flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-bg-base"
    >
      {/* Compact top utility bar when sidebar is collapsed (browser/mobile only; macOS owns titlebar) */}
      {!sidebarOpen && !isTauri && (
        <div className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border bg-bg-surface px-3">
          <div className="flex items-center gap-1.5" data-no-drag>
            <Tip label={t("sidebar.expand")} side="bottom">
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => setSidebarOpen(true)}
                aria-label={t("sidebar.expand")}
              >
                <SidebarSimple className="h-4 w-4" />
              </Button>
            </Tip>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => handleNewThread([])}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("common.new")}
            </Button>
          </div>
          <div className="flex items-center gap-1" data-no-drag>
            <Tip label={t("sidebar.paletteShortcut")} side="bottom">
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => setPaletteOpen(true)}
                aria-label={t("sidebar.openPalette")}
              >
                <Command className="h-4 w-4" />
              </Button>
            </Tip>
            <Tip label={t("sidebar.toggleDiffDrawer")} side="bottom">
              <Button
                variant={inspectorOpen ? "secondary" : "ghost"}
                size="icon-sm"
                onClick={() => setInspectorOpen((p) => !p)}
                aria-label={t("sidebar.toggleDiffDrawer")}
              >
                <GitDiff className="h-4 w-4" />
              </Button>
            </Tip>
          </div>
        </div>
      )}

      {taskTabs.some((tab) => tab === activeView) && (
        <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 overflow-x-auto border-b border-border/50 px-4 py-2">
          <Tabs
            value={taskPlatform}
            onValueChange={(value) => {
              const next = value as "tomo" | TrackerProviderId;
              setTaskPlatform(next);
              if (next === "tomo" && !taskTabs.some((tab) => tab === activeView)) {
                setActiveView("panorama");
              }
            }}
          >
            <TabsList
              aria-label={t("trackers.platformLabel")}
              className="rounded-xl border-transparent bg-muted p-1"
            >
              <TabsTrigger
                value="tomo"
                className="rounded-lg border-none px-3 text-xs data-[state=active]:bg-background data-[state=active]:shadow-sm"
              >
                {t("trackers.platformTomo")}
              </TabsTrigger>
              <TabsTrigger
                value="linear"
                className="rounded-lg border-none px-3 text-xs data-[state=active]:bg-background data-[state=active]:shadow-sm"
              >
                Linear
              </TabsTrigger>
              <TabsTrigger
                value="github"
                className="rounded-lg border-none px-3 text-xs data-[state=active]:bg-background data-[state=active]:shadow-sm"
              >
                GitHub
              </TabsTrigger>
            </TabsList>
          </Tabs>

          {taskPlatform === "tomo" && (
            <div className="flex items-center gap-1.5">
              <Tabs
                value={
                  activeView === "panorama" || activeView === "threads"
                    ? activeView
                    : ""
                }
                onValueChange={(value) => {
                  if (value === "panorama" || value === "threads") {
                    handleSelectView(value);
                  }
                }}
              >
                <TabsList
                  aria-label={t("rail.tasks")}
                  className="rounded-xl border-transparent bg-muted p-1"
                >
                  <TabsTrigger
                    value="panorama"
                    className="rounded-lg border-none px-3 text-xs data-[state=active]:bg-background data-[state=active]:shadow-sm"
                  >
                    {t("sidebar.navPanorama")}
                  </TabsTrigger>
                  <TabsTrigger
                    value="threads"
                    className="rounded-lg border-none px-3 text-xs data-[state=active]:bg-background data-[state=active]:shadow-sm"
                  >
                    {t("sidebar.navThreads")}
                  </TabsTrigger>
                </TabsList>
              </Tabs>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant={
                      activeView === "board" ||
                      activeView === "dag" ||
                      activeView === "timeline"
                        ? "secondary"
                        : "ghost"
                    }
                    size="sm"
                    className="h-8 gap-1 px-2.5 text-xs"
                  >
                    {activeView === "board"
                      ? t("sidebar.navBoard")
                      : activeView === "dag"
                        ? t("sidebar.navDag")
                        : activeView === "timeline"
                          ? t("sidebar.navTimeline")
                          : t("tasks.moreViews")}
                    <CaretDown className="h-3.5 w-3.5" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => handleSelectView("board")}>
                    {t("sidebar.navBoard")}
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => handleSelectView("dag")}>
                    {t("sidebar.navDag")}
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    onSelect={() => handleSelectView("timeline")}
                  >
                    {t("sidebar.navTimeline")}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          )}
        </div>
      )}

      {/* Error banner if initial/refresh fetch fails */}
      {loadError && activeView !== "schedule" && (
        <Alert
          variant="danger"
          className="shrink-0 items-center justify-between rounded-none border-x-0 border-t-0 py-2"
        >
          <AlertDescription className="mt-0 truncate font-mono text-xs">
            {loadError}
          </AlertDescription>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void refreshViews()}
          >
            {t("common.retry")}
          </Button>
        </Alert>
      )}

      {/* Keep PanoramaView mounted via Activity so filters survive opening a thread or lineage and returning. */}
      {(panoramaVisited || activeView === "panorama") && hasBackendConnection && (
        <Activity
          key={`panorama-${backendEpoch}`}
          mode={
            activeView === "panorama" &&
            taskPlatform === "tomo" &&
            (views !== null ||
              loadError !== null ||
              panoramaData !== null ||
              panoramaError !== null)
              ? "visible"
              : "hidden"
          }
        >
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <PanoramaView
              data={panoramaData}
              loadError={panoramaError}
              settings={settings}
              onOpenThread={handleOpenPanoramaThread}
              onOpenLineage={handleOpenPanoramaLineage}
              onRetry={() => setPanoramaRetryTick((n) => n + 1)}
            />
          </div>
        </Activity>
      )}

      {/* Views fade in at once. An exit animation would delay the click, so there is none. */}
      {!(
        activeView === "panorama" &&
        taskPlatform === "tomo" &&
        (views !== null ||
          loadError !== null ||
          panoramaData !== null ||
          panoramaError !== null)
      ) && (
        <motion.div
          key={activeContentKey}
          initial={activeView === "chat" ? false : { opacity: 0, y: 5 }}
          animate={{ opacity: 1, y: 0 }}
          transition={VIEW_TRANSITION}
          className="flex min-h-0 flex-1 flex-col overflow-hidden"
        >
          {activeView === "schedule" ? (
            <ScheduleView
              {...schedule}
              token={token}
              hasToken={hasToken}
              bots={getAvailableBots(settings)}
              projects={projects}
              onDraft={openDraft}
              onOpenWorkItem={(wid, repo) => {
                if (repo && repo !== activeRepoPath) {
                  void handleSwitchRepo(repo).then((ok) => {
                    if (ok) handleOpenWorkItemFromChat(wid);
                  });
                } else {
                  handleOpenWorkItemFromChat(wid);
                }
              }}
            />
          ) : activeView !== "chat" && !views && !loadError ? (
            <div className="flex flex-1 items-center justify-center gap-2 text-xs text-fg-muted">
              <SpinnerGap className="h-4 w-4 animate-spin text-accent" />
              {t("common.connecting")}
            </div>
          ) : activeView === "chat" ? (
            <ChatView
              channelId={activeChannelId}
              drafts={drafts}
              setDrafts={setDrafts}
              chatState={chatState}
              views={views}
              settings={settings}
              installedClis={installedClis}
              readyApiProviders={effectiveReadyApiProviders}
              onOpenProviderSettings={() => openSettings("models")}
              onOpenPalette={() => setPaletteOpen(true)}
              token={token}
              repoPath={activeChatTargetRepo}
              hasToken={hasToken}
              sendingChannels={activeSendingChannels}
              confirmingIds={confirmingIds}
              busyKeys={busyKeys}
              chatOrgBusy={chatOrgBusy}
              onSendMessage={handleSendChatMessage}
              onStopMessage={handleStopMessage}
              onConfirmDispatch={handleConfirmChatDispatch}
              onToggleAutoDispatch={(next) =>
                void handleUpdateChatOrg({ superagent_auto_dispatch: next })
              }
              onCompactChannel={handleCompactChannel}
              onResetChannel={handleResetChannel}
              onRestoreContext={handleRestoreContext}
              onRememberNote={handleRememberNote}
              onUpdateBotModel={handleUpdateBotModel}
              onConfirmActionProposal={handleConfirmActionProposal}
              onDismissActionProposal={handleDismissActionProposal}
              onChangeRouterMode={(mode) =>
                void handleUpdateChatOrg({ superagent_router_mode: mode })
              }
              onProposalConfirmed={() => {
                void refreshChatState();
                void refreshSettings();
              }}
              onEditGroup={(group) => {
                setEditingGroup(group);
                setGroupDialogOpen(true);
              }}
              onOpenWorkItem={handleOpenWorkItemFromChat}
              onApprove={handleApprove}
              onVerifyMerge={openVerifyMerge}
              onOpenVerifyMerge={openVerifyMerge}
              onAdoptDecision={handleAdoptDecision}
              onResumeInterrupted={handleResumeInterrupted}
              onAbandonInterrupted={handleAbandonInterrupted}
              onRefreshViews={() => void refreshViews()}
              threads={threads}
              activeSessionWorkItemId={activeBotSessionId}
              onSelectSession={(wid) =>
                handleSelectChannelSession(activeChannelId, wid)
              }
              activeSessionNode={
                activeBotSessionId !== null ? (
                  <ThreadView
                    embedded
                    {...sharedThreadProps}
                    {...sessionAttachments}
                    views={views}
                    settings={settings}
                    workItemId={activeBotSessionId}
                    selectedAttemptId={effectiveAttemptId}
                    hasToken={hasToken}
                    inspectorOpen={inspectorOpen}
                    busyKeys={busyKeys}
                    onSelectAttempt={setSelectedAttemptId}
                    onToggleInspector={() => setInspectorOpen((p) => !p)}
                    onFollowUp={handleFollowUp}
                    onReview={(aid, d, botId) =>
                      void handleReview(aid, d, botId)
                    }
                    onVerifyMerge={openVerifyMerge}
                    onAbort={(aid) => void handleAbort(aid)}
                    onEditorAction={(wsId, act) =>
                      void handleEditorAction(wsId, act)
                    }
                    onApprove={handleApprove}
                    onOpenReject={setRejectTarget}
                  />
                ) : null
              }
              rightSidebarOpen={inspectorOpen}
              onToggleRightSidebar={() => setInspectorOpen((prev) => !prev)}
            />
          ) : taskTabs.some((tab) => tab === activeView) &&
            taskPlatform !== "tomo" ? (
            <ExternalTicketsView
              provider={taskPlatform}
              token={token}
              hasToken={hasToken}
              settings={settings}
              trackerStatus={trackerStatus}
              onOpenTrackerSettings={() => openSettings("trackers")}
              onDispatchIssue={handleDispatchExternalIssue}
            />
          ) : activeView === "threads" ? (
            composing || selectedWorkItemId === null ? (
              <Composer
                views={views}
                settings={settings}
                hasToken={hasToken}
                token={token}
                busy={isBusyKey(busyKeys, "create-task")}
                initialDependsOn={composerDeps}
                onSubmit={handleCreateTask}
                onSubmitFullstackDag={handleCreateFullstackDag}
              />
            ) : (
              <ThreadView
                {...sharedThreadProps}
                {...threadAttachments}
                views={views}
                settings={settings}
                workItemId={selectedWorkItemId}
                selectedAttemptId={effectiveAttemptId}
                hasToken={hasToken}
                inspectorOpen={inspectorOpen}
                busyKeys={busyKeys}
                onSelectAttempt={setSelectedAttemptId}
                onToggleInspector={() => setInspectorOpen((p) => !p)}
                onFollowUp={handleFollowUp}
                onReview={(aid, d, botId) => void handleReview(aid, d, botId)}
                onVerifyMerge={openVerifyMerge}
                onAbort={(aid) => void handleAbort(aid)}
                onEditorAction={(wsId, act) =>
                  void handleEditorAction(wsId, act)
                }
                onApprove={handleApprove}
                onOpenReject={setRejectTarget}
              />
            )
          ) : activeView === "inbox" ? (
            <InboxView
              activity={activity}
              pendingCount={pendingHumanCount}
              settings={settings}
              hasToken={hasToken}
              busyKeys={busyKeys}
              token={token}
              repoPath={activeRepoPath}
              onDecided={() => void refreshViews()}
              onOpenAttempt={handleOpenAttempt}
              onOpenWorkItem={handleSelectThread}
              onApprove={handleApprove}
              onOpenReject={setRejectTarget}
              onOpenRules={() => openSettings("rules")}
              onVerifyMerge={openVerifyMerge}
              onOpenVerifyMerge={openVerifyMerge}
              onAdoptDecision={handleAdoptDecision}
              onAbort={(aid) => void handleAbort(aid)}
              onResumeInterrupted={handleResumeInterrupted}
              onAbandonInterrupted={handleAbandonInterrupted}
            />
          ) : activeView === "board" ? (
            <BoardView
              views={views}
              settings={settings}
              onSelectThread={handleSelectThread}
            />
          ) : activeView === "dag" ? (
            <DagView
              views={views}
              settings={settings}
              chatState={chatState}
              hasToken={hasToken}
              busyKeys={busyKeys}
              focusWorkItemId={dagFocusWorkItemId}
              onExitFocus={() => {
                setDagFocusWorkItemId(null);
                setTaskPlatform("tomo");
                setActiveView("panorama");
                setInspectorOpen(false);
              }}
              onOpenAttempt={handleOpenAttempt}
              onSelectThread={handleSelectThread}
              onAddDependentTask={(parentId) => handleNewThread([parentId])}
              onJumpToChat={handleSelectChannel}
              onApprove={handleApprove}
              onOpenVerifyMerge={openVerifyMerge}
              onAdoptDecision={handleAdoptDecision}
            />
          ) : (
            <TimelineView
              views={views}
              settings={settings}
              chatState={chatState}
              onOpenAttempt={handleOpenAttempt}
              onSelectThread={handleSelectThread}
              onJumpToChat={handleSelectChannel}
            />
          )}
        </motion.div>
      )}
    </main>
  );

  // Git init confirmation dialog shared across WelcomeView and active workspace.
  const gitInitDialog = (
    <Dialog
      open={gitInitPath !== null}
      onOpenChange={(open) => {
        if (!open && !gitInitBusy) setGitInitPath(null);
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <GitBranch className="h-4 w-4 text-accent" />
            {t("desktop.gitInitTitle")}
          </DialogTitle>
          <DialogDescription>
            {t("desktop.gitInitDescription")}
          </DialogDescription>
        </DialogHeader>
        {gitInitPath && (
          <div className="px-4 py-3">
            <div className="break-all rounded-md border border-border bg-bg-base px-3 py-2 font-mono text-[11px] text-fg-muted">
              {gitInitPath}
            </div>
          </div>
        )}
        <DialogFooter>
          <Button
            variant="ghost"
            disabled={gitInitBusy}
            onClick={() => setGitInitPath(null)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            variant="default"
            disabled={gitInitBusy || !gitInitPath}
            onClick={() => {
              if (gitInitPath) {
                void handleOpenRepository(gitInitPath, true);
              }
            }}
          >
            {gitInitBusy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {gitInitBusy
              ? t("desktop.gitInitBusy")
              : t("desktop.gitInitConfirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );

  return (
    <MotionConfig reducedMotion="user">
      <TooltipProvider delayDuration={250} skipDelayDuration={300}>
        {isTauri && !desktopReady ? (
          <div className="flex h-full w-full items-center justify-center bg-bg-base text-xs text-fg-muted">
            <SpinnerGap className="mr-2 h-4 w-4 animate-spin text-accent" />
            {t("common.connecting")}
          </div>
        ) : isTauri && activeRepoPath === null ? (
          <div className="h-full w-full overflow-hidden bg-bg-base text-fg">
            <WelcomeView
              recentRepos={recentRepos}
              openingPath={openingRepoPath}
              onPickFolder={() => void handlePickRepositoryFolder()}
              onOpenRepo={(p) => void handleOpenRepository(p, false)}
              onRemoveRecent={(p) => void handleRemoveRecentRepo(p)}
            />
            {gitInitDialog}
            <Toaster theme={resolvedTheme} />
          </div>
        ) : !onboardingPrefs.completed ? (
          <div className="h-full w-full overflow-hidden bg-bg-base text-fg">
            <OnboardingView
              installedClis={installedClis}
              readyApiProviders={effectiveReadyApiProviders}
              onComplete={() => setOnboardingPrefs({ completed: true })}
              onOpenModelsSettings={() => {
                setOnboardingPrefs({ completed: true });
                openSettings("models");
              }}
            />
            <Toaster theme={resolvedTheme} />
          </div>
        ) : (
          <div className="flex h-full w-full flex-col overflow-hidden bg-bg-base text-fg">
            {isTauri && (
              <header
                data-tauri-drag-region
                data-testid="macos-titlebar"
                className="flex h-[38px] w-full shrink-0 select-none items-center justify-between gap-2 border-b border-border/60 bg-bg-surface/95 pl-[78px] pr-3"
              >
                <div className="flex items-center gap-2" data-no-drag>
                  <Tip
                    label={
                      sidebarOpen ? t("sidebar.collapse") : t("sidebar.expand")
                    }
                    side="bottom"
                  >
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className="h-7 w-7 text-fg-muted hover:text-fg"
                      onClick={() => setSidebarOpen((open) => !open)}
                      aria-label={
                        sidebarOpen
                          ? t("sidebar.collapse")
                          : t("sidebar.expand")
                      }
                    >
                      <SidebarSimple className="h-4 w-4" />
                    </Button>
                  </Tip>
                  <span className="pointer-events-none select-none text-xs font-medium tracking-tight text-fg-muted">
                    {runningThreadCount > 0 || blockingAttentionCount > 0
                      ? t("desktop.titlebarPulse", {
                          running: runningThreadCount,
                          waiting: blockingAttentionCount,
                        })
                      : "TOMO"}
                  </span>
                </div>
              </header>
            )}
            <div className="flex min-h-0 flex-1 overflow-hidden">
            <IconRail
              view={activeView}
              prefs={rail}
              onPrefs={(next) => {
                if (next.autoHide !== rail.autoHide)
                  setSidebarOpen(isDesktop && !next.autoHide);
                setRail(next);
              }}
              onNavigate={(view) => {
                if (view === "plugins") {
                  openPluginHub();
                } else if (view === activeView && view !== "schedule") {
                  setSidebarOpen((open) => !open);
                } else {
                  handleSelectView(view);
                }
              }}
              pinnedPlugins={pluginHost.pinnedPlugins}
              activePluginId={pluginHost.effectiveActivePluginId}
              onOpenPlugin={(pluginId) => {
                if (
                  activeView === "plugins" &&
                  pluginHost.effectiveActivePluginId === pluginId
                ) {
                  setSidebarOpen((open) => !open);
                } else {
                  openPluginView(pluginId);
                }
              }}
              unread={pendingHumanCount}
              theme={resolvedTheme}
              onTheme={handleToggleTheme}
              onSettings={() => openSettings("general")}
            />
            {activeView === "plugins" &&
              pluginHost.effectiveActivePluginId === null && (
                <PluginHubView
                  host={pluginHost}
                  onOpenPlugin={openPluginView}
                />
              )}
            {/* Keep opened plugins mounted in memory (LRU-bounded) until the repository changes. */}
            {pluginHost.alivePlugins.map((plugin) => {
              const PluginComponent = plugin.component;
              const visible =
                activeView === "plugins" &&
                pluginHost.effectiveActivePluginId === plugin.id;
              return (
                <Activity
                  key={`${backendEpoch}-${plugin.id}`}
                  mode={visible ? "visible" : "hidden"}
                >
                  <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                    <PluginComponent
                      host={{
                        pluginId: plugin.id,
                        env: { isDesktop, isTauri },
                        panel: {
                          open: sidebarOpen,
                          setOpen: setSidebarOpen,
                          autoHide: rail.autoHide,
                        },
                        dispatch: (brief) => openDraft(brief, true),
                        storage: getPluginStorage(plugin.id),
                      }}
                    />
                  </div>
                </Activity>
              );
            })}
            {activeView === "plugins" ? null : isDesktop ? (
              <ResizablePanelGroup className="flex-1" orientation="horizontal">
                {sidebarOpen && (
                  <>
                    <ResizablePanel
                      id="sidebar"
                      defaultSize="260px"
                      minSize="210px"
                      maxSize="380px"
                    >
                      {sidebarElement}
                    </ResizablePanel>
                    <ResizableHandle />
                  </>
                )}

                <ResizablePanel id="main" minSize="360px">
                  {mainContentElement}
                </ResizablePanel>

                {inspectorOpen && (
                  <>
                    <ResizableHandle />
                    <ResizablePanel
                      id="inspector"
                      defaultSize="380px"
                      minSize="300px"
                      maxSize="580px"
                    >
                      {inspectorElement}
                    </ResizablePanel>
                  </>
                )}
              </ResizablePanelGroup>
            ) : (
              <>
                {mainContentElement}

                <Sheet open={sidebarOpen} onOpenChange={setSidebarOpen}>
                  <SheetContent side="left" className="w-[260px] p-0">
                    <SheetTitle className="sr-only">
                      {t("sidebar.primaryViews")}
                    </SheetTitle>
                    <SheetDescription className="sr-only">
                      {t("sidebar.brand")}
                    </SheetDescription>
                    {sidebarElement}
                  </SheetContent>
                </Sheet>

                <Sheet open={inspectorOpen} onOpenChange={setInspectorOpen}>
                  <SheetContent
                    side="right"
                    className="w-[min(380px,100vw)] p-0"
                  >
                    <SheetTitle className="sr-only">
                      {t("inspector.title")}
                    </SheetTitle>
                    <SheetDescription className="sr-only">
                      {t("inspector.tabDiff")}
                    </SheetDescription>
                    {inspectorElement}
                  </SheetContent>
                </Sheet>
              </>
            )}
            </div>

            <CommandPalette
              open={paletteOpen}
              onOpenChange={setPaletteOpen}
              token={token}
              threads={threads}
              bots={getEnabledBots(settings)}
              selectedAttemptId={effectiveAttemptId}
              hasToken={hasToken}
              resolvedTheme={resolvedTheme}
              isTauri={isTauri}
              onOpenRepo={() => void handlePickRepositoryFolder()}
              onSelectView={(view) => {
                if (view === "plugins") openPluginHub();
                else handleSelectView(view);
              }}
              enabledPlugins={pluginHost.enabledPlugins}
              onOpenPlugin={openPluginView}
              onSelectBot={(botId) => handleSelectChannel(`bot:${botId}`)}
              onSelectSearchHit={(hit: GlobalSearchHit) => {
                if (hit.kind === "work_item" && hit.work_item_id) {
                  handleSelectThread(hit.work_item_id);
                } else if (hit.kind === "bot_file" && hit.bot_id) {
                  handleSelectChannel(`bot:${hit.bot_id}`);
                  setRightSidebarTab("workspace");
                  setInspectorOpen(true);
                } else if (hit.channel_id) {
                  handleSelectChannel(hit.channel_id);
                }
              }}
              onSelectThread={handleSelectThread}
              onNewThread={() => handleNewThread([])}
              onToggleInspector={() => setInspectorOpen((p) => !p)}
              onOpenSettings={() => openSettings("general")}
              onToggleTheme={handleToggleTheme}
              onVerifyMerge={openVerifyMerge}
              onOpenVerifyMerge={openVerifyMerge}
              onAdoptDecision={handleAdoptDecision}
              views={views}
              onReview={(aid) => void handleReview(aid)}
              onAbort={(aid) => void handleAbort(aid)}
            />

            <SettingsDialog
              token={token}
              open={settingsOpen}
              initialTab={settingsInitialTab}
              initialModelsSubTab={settingsModelsSubTab}
              onOpenChange={setSettingsOpen}
              hasToken={hasToken}
              settings={settings}
              settingsPath={settingsPath}
              installedClis={installedClis}
              readyApiProviders={effectiveReadyApiProviders}
              apiProviderStatus={apiProviderStatus}
              trackerStatus={trackerStatus}
              effectiveCliProxy={effectiveCliProxy}
              effectiveApiProxy={effectiveApiProxy}
              installedCliPaths={installedCliPaths}
              detectedEditors={detectedEditors}
              projects={projects}
              kernelLocks={kernelLocks}
              saving={savingSettings}
              redetecting={redetecting}
              currentLanguage={languageSetting}
              currentTheme={themeMode}
              onLiveLanguageChange={handleLiveLanguageChange}
              onLiveThemeChange={setThemeMode}
              onSave={handleSaveSettings}
              onRedetect={handleRedetect}
              onRequestCreateBot={() => openCreateBotModal(null)}
              onReplayOnboarding={() => {
                setSettingsOpen(false);
                setOnboardingPrefs({ completed: false });
              }}
            />

            <CreateBotDialog
              open={activeBotModal === "create"}
              initialDraft={createBotSeed}
              apiProviders={settings?.api_providers}
              token={token}
              hasToken={hasToken}
              defaultDriver={
                settings?.default_driver === "compare"
                  ? "claude"
                  : (settings?.default_driver ?? "claude")
              }
              defaultSandboxTier={settings?.default_sandbox_tier ?? "native"}
              projects={projects}
              installedClis={installedClis}
              readyApiProviders={effectiveReadyApiProviders}
              onOpenProviderSettings={() => openSettings("models")}
              onOpenChange={(open) => {
                if (!open) setActiveBotModal(null);
              }}
              onOpenTemplates={openBotTemplatesModal}
              onCreateBot={async (bot) => {
                if (!settings) return false;
                try {
                  const nextBots = [...(settings.bots ?? []), bot];
                  await handleSaveSettings({ ...settings, bots: nextBots });
                  handleSelectChannel(`bot:${bot.id}`);
                  toast.success(t("createBot.created"));
                  return true;
                } catch (err) {
                  toast.error(t("bot.uploadError"), {
                    description:
                      err instanceof Error ? err.message : String(err),
                  });
                  return false;
                }
              }}
            />

            <BotTemplatesDialog
              open={activeBotModal === "templates"}
              onOpenChange={(open) => {
                if (!open) setActiveBotModal(null);
              }}
              onSelectTemplate={(preset: BotRolePreset) => {
                const chosenDriver = isBotProviderAvailable(
                  preset.defaultDriver,
                  installedClis,
                )
                  ? preset.defaultDriver
                  : (pickPreferredProvider(installedClis) ??
                    preset.defaultDriver);
                openCreateBotModal({
                  name: t(preset.nameKey as TranslationKey),
                  role: t(preset.roleKey as TranslationKey),
                  avatar: preset.avatar,
                  driver: chosenDriver,
                  persona_prompt: preset.personaPrompt,
                });
              }}
              onCreateBlank={() => openCreateBotModal(null)}
            />

            <GroupDialog
              open={groupDialogOpen}
              onOpenChange={setGroupDialogOpen}
              initial={editingGroup}
              bots={getAvailableBots(settings)}
              categories={chatState?.chat_categories ?? []}
              initialPinned={
                editingGroup
                  ? (chatState?.pinned_channel_ids ?? []).includes(
                      `group:${editingGroup.id}`,
                    )
                  : false
              }
              onSave={handleSaveGroup}
            />

            <CategoryDialog
              open={categoryDialogOpen}
              onOpenChange={setCategoryDialogOpen}
              initial={editingCategory}
              existingCategories={chatState?.chat_categories ?? []}
              nextOrder={
                (chatState?.chat_categories ?? []).reduce(
                  (m, c) => Math.max(m, c.order),
                  -1,
                ) + 1
              }
              onSave={handleSaveCategory}
            />

            <VerifyMergeDialog
              open={verifyMergeTarget !== null}
              onOpenChange={(open) => {
                if (!open) setVerifyMergeTarget(null);
              }}
              attemptId={verifyMergeTarget?.attemptId ?? null}
              currentRecipe={verifyMergeRecipe}
              presets={views?.verify_presets}
              isNoCode={
                verifyMergeTarget !== null &&
                isNoCodeAttempt(
                  getAttemptDiff(views, verifyMergeTarget.attemptId),
                )
              }
              isSubmitting={
                verifyMergeTarget !== null &&
                (isBusyKey(busyKeys, `verify-${verifyMergeTarget.attemptId}`) ||
                  isBusyKey(busyKeys, `adopt-${verifyMergeTarget.attemptId}`))
              }
              onConfirm={(opts) => {
                if (verifyMergeTarget !== null) {
                  return handleVerifyMerge(
                    verifyMergeTarget.attemptId,
                    opts,
                    verifyMergeTarget.expectedRevision,
                    verifyMergeTarget.repoPath,
                  );
                }
              }}
              onAdopt={() => {
                if (verifyMergeTarget !== null) {
                  return handleAdoptDecision(
                    verifyMergeTarget.attemptId,
                    verifyMergeTarget.expectedRevision,
                  );
                }
              }}
            />

            <ApprovalDialog
              target={approvalTarget}
              token={token}
              repoPath={views?.repo_path}
              botName={(id) => botDisplayName(t, settings, id)}
              onClose={() => setApprovalTarget(null)}
              onDecided={async () => {
                await refreshViews();
              }}
              onReject={(target) => {
                setApprovalTarget(null);
                setRejectTarget({ ...target, summary: "" });
              }}
            />

            <RejectDialog
              target={rejectTarget}
              busy={
                rejectTarget !== null &&
                isBusyKey(busyKeys, `reject-${rejectTarget.attemptId}`)
              }
              onOpenChange={(open) => {
                if (!open) setRejectTarget(null);
              }}
              onSubmit={(target, comment) =>
                void handleRejectSubmit(target, comment)
              }
            />

            {gitInitDialog}
            <Toaster theme={resolvedTheme} />
          </div>
        )}
      </TooltipProvider>
    </MotionConfig>
  );
}
export default App;
