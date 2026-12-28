import {
  fetchLogsTail,
  openLogsDir,
  openSettingsDir,
  testApiProvider,
  testMcpServer,
  testTrackerProvider,
  uploadCustomAvatar,
} from "@/lib/api";
import {
  openExternalLink,
  type ExternalLinkTarget,
} from "@/lib/desktop";
import { toast } from "@/components/ui/sonner";
import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowsClockwise,
  ArrowSquareOut,
  CaretDown,
  Check,
  Cpu,
  Eye,
  EyeSlash,
  FileText,
  FlowArrow,
  FolderOpen,
  Globe,
  LinkSimple,
  Lock,
  MagnifyingGlass,
  PencilSimple,
  PlugCharging,
  Plus,
  ShieldCheck,
  SlidersHorizontal,
  SpinnerGap,
  Trash,
  Users,
  WarningCircle,
} from "@phosphor-icons/react";
import {
  API_KEY_CLEAR_SENTINEL,
  type ApiConnectionTestResult,
  type ApiProviderConfig,
  type ApiProviderStatus,
  type ApiProvidersSettings,
  type ApiVendorId,
  type BotAvatarId,
  type BotProfile,
  type DetectedEditor,
  type DriverChoice,
  type KernelLocks,
  type LanguageSetting,
  type McpProbeResult,
  type McpServerEntry,
  type McpTransport,
  type ProjectSummary,
  type ReasoningEffort,
  type ReviewDriverChoice,
  type SandboxChoice,
  type SuperAgentRouterMode,
  type ThemeMode,
  type TrackerIntegrationsSettings,
  type TrackerProviderId,
  type TrackerScopeOption,
  type TrackerStatus,
  type TrackerTestResult,
  type UserSettings,
  type WorkflowMode,
  type WorkflowPreset,
} from "@/lib/types";
import {
  SUPPORTED_LOCALES,
  translateDriver,
  useI18n,
} from "@/lib/i18n";
import {
  API_PROVIDER_IDS,
  CLI_PROVIDER_IDS,
  DEFAULT_BOTS,
  getInstalledRealProviders,
  isBotProviderAvailable,
} from "@/lib/bots";
import {
  SOFT_CONTEXT_BUDGET_OPTIONS,
  driverSupportsOffReasoning,
  driverSupportsReasoningEffort,
  formatContextK,
  isValidModelIdInput,
  resolveModelContextWindow,
} from "@/lib/models";
import { BotModelPicker } from "./BotModelPicker";
import { BotAvatar } from "./BotAvatar";
import { AvatarStudioPanel } from "./AvatarStudioPanel";
import {
  COLLAPSE_TRANSITION,
  SPRING_SMOOTH,
  VIEW_TRANSITION,
} from "@/lib/motion";
import { cn, formatArgs, parseArgs } from "@/lib/utils";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { DriverSelect } from "./DriverSelect";
import { Tip } from "@/components/ui/tooltip";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "@/components/ui/tabs";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";

interface TrackerVerifyEntry {
  checkedKey: string;
  status: "idle" | "checking" | "valid" | "invalid";
  message?: string;
}

const IDLE_TRACKER_VERIFY: TrackerVerifyEntry = {
  checkedKey: "",
  status: "idle",
};

function TrackerScopeMultiSelect({
  options,
  selected,
  onChange,
  placeholder,
  allSelectedLabel,
  countSummaryLabel,
  emptyLabel,
  selectAllLabel,
  clearAllLabel,
  searchPlaceholder,
  disabled = false,
  loading = false,
  onOpenNeedLoad,
}: {
  options: TrackerScopeOption[];
  selected: string[];
  onChange: (next: string[]) => void;
  placeholder: string;
  allSelectedLabel: (count: number) => string;
  countSummaryLabel: (first: string, more: number) => string;
  emptyLabel: string;
  selectAllLabel: string;
  clearAllLabel: string;
  searchPlaceholder: string;
  disabled?: boolean;
  loading?: boolean;
  onOpenNeedLoad?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");

  const mergedOptions = useMemo(() => {
    const map = new Map<string, TrackerScopeOption>();
    for (const opt of options) {
      map.set(opt.id, opt);
    }
    for (const id of selected) {
      if (!map.has(id)) {
        map.set(id, { id, label: id });
      }
    }
    return Array.from(map.values());
  }, [options, selected]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return mergedOptions;
    return mergedOptions.filter(
      (o) =>
        o.label.toLowerCase().includes(q) ||
        o.id.toLowerCase().includes(q) ||
        (o.detail ?? "").toLowerCase().includes(q),
    );
  }, [mergedOptions, query]);

  const selectedSet = useMemo(() => new Set(selected), [selected]);
  const allSelected =
    mergedOptions.length > 0 &&
    mergedOptions.every((opt) => selectedSet.has(opt.id));

  const summary = useMemo(() => {
    if (selected.length === 0) return placeholder;
    if (mergedOptions.length > 1 && allSelected) {
      return allSelectedLabel(selected.length);
    }
    const firstOpt = mergedOptions.find((o) => o.id === selected[0]);
    const firstLabel = firstOpt?.label ?? selected[0];
    if (selected.length === 1) return firstLabel;
    return countSummaryLabel(firstLabel, selected.length - 1);
  }, [
    selected,
    mergedOptions,
    allSelected,
    placeholder,
    allSelectedLabel,
    countSummaryLabel,
  ]);

  const toggleItem = (id: string) => {
    if (selectedSet.has(id)) {
      onChange(selected.filter((x) => x !== id));
    } else {
      onChange([...selected, id]);
    }
  };

  const toggleAll = () => {
    if (allSelected) {
      onChange([]);
    } else {
      onChange(mergedOptions.map((o) => o.id));
    }
  };

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) {
          onOpenNeedLoad?.();
        } else {
          setQuery("");
        }
      }}
    >
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          disabled={disabled}
          aria-expanded={open}
          data-no-press-scale
          className="h-8 w-full justify-between px-2.5 text-left font-mono text-[11px] font-normal"
        >
          <span
            className={cn(
              "min-w-0 truncate",
              selected.length === 0 && "font-sans text-fg-subtle",
            )}
          >
            {summary}
          </span>
          {loading ? (
            <SpinnerGap className="ml-2 h-3.5 w-3.5 shrink-0 animate-spin text-fg-muted" />
          ) : (
            <CaretDown
              className={cn(
                "ml-2 h-3.5 w-3.5 shrink-0 text-fg-muted transition-transform duration-150",
                open && "rotate-180",
              )}
            />
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        className="w-[var(--radix-popover-trigger-width)] min-w-[260px] p-2"
      >
        <div className="flex flex-col gap-2">
          {mergedOptions.length > 0 && (
            <div className="flex items-center justify-between gap-2 px-1">
              <div className="flex items-center gap-2">
                <Checkbox
                  checked={allSelected}
                  onCheckedChange={toggleAll}
                  aria-label={selectAllLabel}
                />
                <span
                  onClick={toggleAll}
                  className="cursor-pointer select-none text-[11px] font-medium text-fg"
                >
                  {selectAllLabel}
                </span>
              </div>
              {selected.length > 0 && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => onChange([])}
                  className="h-6 px-1.5 text-[10px] text-fg-muted hover:text-fg"
                >
                  {clearAllLabel}
                </Button>
              )}
            </div>
          )}

          {mergedOptions.length > 6 && (
            <div className="relative flex items-center">
              <MagnifyingGlass className="pointer-events-none absolute left-2 h-3 w-3 text-fg-subtle" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={searchPlaceholder}
                className="h-7 pl-6 text-[11px]"
              />
            </div>
          )}

          {mergedOptions.length > 0 && <Separator />}

          {loading ? (
            <div className="flex items-center justify-center gap-2 py-4 text-[11px] text-fg-muted">
              <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
              <span>{placeholder}</span>
            </div>
          ) : filtered.length === 0 ? (
            <div className="px-2 py-4 text-center text-[11px] text-fg-subtle">
              {emptyLabel}
            </div>
          ) : (
            <ScrollArea
              className="max-h-56"
              viewportClassName="max-h-56 [&>div]:!block"
            >
              <div className="flex flex-col gap-0.5 pr-1">
                {filtered.map((opt) => {
                  const checked = selectedSet.has(opt.id);
                  return (
                    <div
                      key={opt.id}
                      className="flex items-center gap-2 rounded-md px-2 py-1.5 transition-colors hover:bg-bg-hover"
                    >
                      <Checkbox
                        checked={checked}
                        onCheckedChange={() => toggleItem(opt.id)}
                        aria-label={opt.label}
                      />
                      <div
                        onClick={() => toggleItem(opt.id)}
                        className="flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2"
                      >
                        <span className="min-w-0 truncate font-mono text-[11px] text-fg">
                          {opt.label}
                        </span>
                        {opt.detail && (
                          <Badge
                            variant="neutral"
                            className="shrink-0 px-1.5 py-0 text-[9px]"
                          >
                            {opt.detail}
                          </Badge>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </ScrollArea>
          )}
        </div>
      </PopoverContent>
    </Popover>
  );
}

const CUSTOM_MODEL_VALUE = "__custom_model__";

const API_VENDORS: ReadonlyArray<{
  id: ApiVendorId;
  driverId: DriverChoice;
  name: string;
  envVar: string;
  defaultModel: string;
  models: ReadonlyArray<string>;
}> = [
  {
    id: "openai",
    driverId: "openai_api",
    name: "OpenAI",
    envVar: "OPENAI_API_KEY",
    defaultModel: "gpt-5.4",
    models: ["gpt-5.4", "gpt-5.4-mini", "o3", "o4-mini", "gpt-4.1"],
  },
  {
    id: "anthropic",
    driverId: "anthropic_api",
    name: "Anthropic",
    envVar: "ANTHROPIC_API_KEY",
    defaultModel: "claude-sonnet-4-6",
    models: [
      "claude-opus-4-6",
      "claude-sonnet-4-6",
      "claude-haiku-4-5",
    ],
  },
  {
    id: "gemini",
    driverId: "gemini_api",
    name: "Gemini",
    envVar: "GEMINI_API_KEY",
    defaultModel: "gemini-2.5-pro",
    models: [
      "gemini-2.5-pro",
      "gemini-2.5-flash",
      "gemini-2.5-flash-lite",
    ],
  },
  {
    id: "deepseek",
    driverId: "deepseek_api",
    name: "DeepSeek",
    envVar: "DEEPSEEK_API_KEY",
    defaultModel: "deepseek-reasoner",
    models: ["deepseek-reasoner", "deepseek-chat"],
  },
];

function defaultApiProviders(): ApiProvidersSettings {
  return {
    openai: {
      enabled: false,
      api_key: "",
      base_url: "",
      model: "gpt-5.4",
      reasoning_effort: "medium",
    },
    anthropic: {
      enabled: false,
      api_key: "",
      base_url: "",
      model: "claude-sonnet-4-6",
      reasoning_effort: "medium",
    },
    gemini: {
      enabled: false,
      api_key: "",
      base_url: "",
      model: "gemini-2.5-pro",
      reasoning_effort: "medium",
    },
    deepseek: {
      enabled: false,
      api_key: "",
      base_url: "",
      model: "deepseek-reasoner",
      reasoning_effort: "medium",
    },
  };
}

function ensureApiProviders(
  raw?: Partial<ApiProvidersSettings>,
): ApiProvidersSettings {
  const base = defaultApiProviders();
  if (!raw) return base;
  return {
    openai: { ...base.openai, ...(raw.openai ?? {}) },
    anthropic: { ...base.anthropic, ...(raw.anthropic ?? {}) },
    gemini: { ...base.gemini, ...(raw.gemini ?? {}) },
    deepseek: { ...base.deepseek, ...(raw.deepseek ?? {}) },
  };
}

const PROVIDER_CARDS = [
  {
    id: "claude",
    name: "Claude Code",
    vendor: "Anthropic",
    defaultBin: "claude",
    binKey: "claude_bin",
    mcpKey: "claude_keep_user_mcp",
  },
  {
    id: "codex",
    name: "OpenAI Codex",
    vendor: "OpenAI",
    defaultBin: "codex",
    binKey: "codex_bin",
    mcpKey: "codex_keep_user_mcp",
  },
  {
    id: "gemini",
    name: "Gemini CLI",
    vendor: "Google",
    defaultBin: "gemini",
    binKey: "gemini_bin",
    mcpKey: "gemini_keep_user_mcp",
  },
  {
    id: "opencode",
    name: "OpenCode",
    vendor: "SST",
    defaultBin: "opencode",
    binKey: "opencode_bin",
    mcpKey: "opencode_keep_user_mcp",
  },
  {
    id: "pi",
    name: "Pi",
    vendor: "Pi Coding Agent",
    defaultBin: "pi",
    binKey: "pi_bin",
    mcpKey: "pi_keep_user_mcp",
  },
  {
    id: "cursor",
    name: "Cursor Agent",
    vendor: "Cursor",
    defaultBin: "cursor-agent",
    binKey: "cursor_bin",
    mcpKey: "cursor_keep_user_mcp",
  },
] as const;

export type SettingsTab =
  | "general"
  | "models"
  | "mcp"
  | "trackers"
  | "network"
  | "sandbox"
  | "workflows"
  | "team";

const CUSTOM_EDITOR_VALUE = "__custom__";

const DEFAULT_KERNEL_LOCKS: KernelLocks = {
  untrusted_min_sandbox: "native",
  zero_verify_merge_forbidden: true,
  offline_verify_no_proxy: true,
};

function makeFallbackSettings(
  lang: LanguageSetting,
  theme: ThemeMode,
): UserSettings {
  return {
    language: lang,
    theme,
    editor: "code",
    auto_open_diff: true,
    default_driver: "claude",
    default_review_driver: "auto",
    default_sandbox_tier: "native",
    max_concurrency: 4,
    claude_bin: "",
    codex_bin: "",
    gemini_bin: "",
    opencode_bin: "",
    pi_bin: "",
    cursor_bin: "",
    claude_keep_user_mcp: false,
    codex_keep_user_mcp: false,
    gemini_keep_user_mcp: false,
    opencode_keep_user_mcp: false,
    pi_keep_user_mcp: false,
    cursor_keep_user_mcp: false,
    mcp_servers: [],
    auto_compact_enabled: true,
    context_compaction_threshold: 75,
    auto_system_proxy: true,
    http_proxy: "",
    https_proxy: "",
    all_proxy: "",
    no_proxy: "",
    default_verify_program: "",
    default_verify_args: [],
    workflows: [],
    bots: DEFAULT_BOTS.map((b) => ({ ...b })),
  };
}

function cloneSettings(s: UserSettings): UserSettings {
  return {
    ...s,
    default_verify_args: [...s.default_verify_args],
    workflows: s.workflows.map((w) => ({
      ...w,
      verify_args: [...w.verify_args],
    })),
    bots: (Array.isArray(s.bots) ? s.bots : DEFAULT_BOTS).map((b) => ({
      ...b,
    })),
    mcp_servers: (Array.isArray(s.mcp_servers) ? s.mcp_servers : []).map(
      (m) => ({
        ...m,
        args: [...(m.args ?? [])],
        env: { ...(m.env ?? {}) },
        allowed_bots: [...(m.allowed_bots ?? [])],
      }),
    ),
  };
}

interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initialTab?: SettingsTab;
  initialModelsSubTab?: "cli" | "api";
  token: string | null;
  hasToken: boolean;
  settings: UserSettings | null;
  settingsPath: string;
  installedClis: string[];
  readyApiProviders?: string[];
  apiProviderStatus?: Record<string, ApiProviderStatus>;
  trackerStatus?: Record<string, TrackerStatus>;
  effectiveCliProxy?: string;
  effectiveApiProxy?: string;
  detectedEditors: DetectedEditor[];
  projects?: ProjectSummary[];
  kernelLocks: KernelLocks | null;
  saving: boolean;
  redetecting: boolean;
  currentLanguage: LanguageSetting;
  currentTheme: ThemeMode;
  superagentAutoDispatch?: boolean;
  superagentRouterMode?: SuperAgentRouterMode;
  onSuperagentAutoDispatchChange?: (next: boolean) => void;
  onSuperagentRouterModeChange?: (mode: SuperAgentRouterMode) => void;
  onLiveLanguageChange: (lang: LanguageSetting) => void;
  onLiveThemeChange: (theme: ThemeMode) => void;
  onSave: (next: UserSettings) => Promise<boolean | void>;
  onRedetect: () => Promise<void>;
  onRequestCreateBot?: () => void;
  onReplayOnboarding?: () => void;
}

export function SettingsDialog({
  open,
  onOpenChange,
  initialTab = "general",
  initialModelsSubTab = "cli",
  token,
  hasToken,
  settings,
  settingsPath: _settingsPath,
  installedClis,
  readyApiProviders = [],
  apiProviderStatus = {},
  trackerStatus = {},
  effectiveCliProxy = "direct",
  effectiveApiProxy = "direct",
  detectedEditors,
  projects = [],
  kernelLocks,
  saving,
  redetecting,
  currentLanguage,
  currentTheme,
  superagentAutoDispatch = false,
  superagentRouterMode = "auto",
  onSuperagentAutoDispatchChange,
  onSuperagentRouterModeChange,
  onLiveLanguageChange,
  onLiveThemeChange,
  onSave,
  onRedetect,
  onRequestCreateBot,
  onReplayOnboarding,
}: SettingsDialogProps) {
  const { t } = useI18n();
  const [uploading, setUploading] = useState(false);
  const uploadEpoch = useRef(0);
  const wasOpenRef = useRef(false);
  const pendingSyncAfterSaveRef = useRef(false);
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [modelsSubTab, setModelsSubTab] = useState<"cli" | "api">(initialModelsSubTab);
  const [pendingSandboxDowngrade, setPendingSandboxDowngrade] = useState(false);
  const [draft, setDraft] = useState<UserSettings>(() =>
    settings
      ? cloneSettings(settings)
      : makeFallbackSettings(currentLanguage, currentTheme),
  );
  const [verifyArgsText, setVerifyArgsText] = useState(() =>
    formatArgs(settings?.default_verify_args ?? []),
  );
  const [useCustomEditor, setUseCustomEditor] = useState(false);
  const [editingWorkflowId, setEditingWorkflowId] = useState<string | null>(
    null,
  );
  const [editingBotId, setEditingBotId] = useState<string | null>(null);
  const [avatarEditingBotId, setAvatarEditingBotId] = useState<string | null>(
    null,
  );
  const [wfArgsDraft, setWfArgsDraft] = useState<Record<string, string>>({});
  const [selectedVendor, setSelectedVendor] = useState<ApiVendorId>("openai");
  const [showKeyMap, setShowKeyMap] = useState<Record<string, boolean>>({});
  const [customModelMode, setCustomModelMode] = useState<
    Record<string, boolean>
  >({});
  const [testingVendor, setTestingVendor] = useState<ApiVendorId | null>(null);
  const [testResults, setTestResults] = useState<
    Partial<Record<ApiVendorId, ApiConnectionTestResult>>
  >({});
  const [selectedTracker, setSelectedTracker] =
    useState<TrackerProviderId>("linear");
  const [testingTracker, setTestingTracker] =
    useState<TrackerProviderId | null>(null);
  const [trackerTestRes, setTrackerTestRes] = useState<
    Partial<Record<TrackerProviderId, TrackerTestResult>>
  >({});
  const [trackerVerifyState, setTrackerVerifyState] = useState<
    Record<TrackerProviderId, TrackerVerifyEntry>
  >({
    linear: IDLE_TRACKER_VERIFY,
    github: IDLE_TRACKER_VERIFY,
  });
  const [trackerScopes, setTrackerScopes] = useState<
    Record<TrackerProviderId, TrackerScopeOption[]>
  >({
    linear: [],
    github: [],
  });
  const trackerVerifySeqRef = useRef<Record<TrackerProviderId, number>>({
    linear: 0,
    github: 0,
  });
  const githubAutoLoadedRef = useRef(false);
  const [testingMcpId, setTestingMcpId] = useState<string | null>(null);
  const [mcpTestRes, setMcpTestRes] = useState<Record<string, McpProbeResult>>({});
  const mcpList = draft.mcp_servers ?? [];

  const updateMcpServer = (id: string, patch: Partial<McpServerEntry>) => {
    setDraft((prev) => ({
      ...prev,
      mcp_servers: (prev.mcp_servers ?? []).map((s) =>
        s.id === id ? { ...s, ...patch } : s,
      ),
    }));
  };

  const handleAddMcpServer = () => {
    const id = `mcp-${Date.now().toString(36).slice(-5)}`;
    const next: McpServerEntry = {
      id,
      name: id,
      transport: "stdio",
      enabled: true,
      command: "npx",
      args: [],
      url: "",
      env: {},
      allowed_bots: [],
    };
    setDraft((prev) => ({
      ...prev,
      mcp_servers: [...(prev.mcp_servers ?? []), next],
    }));
  };

  const handleDeleteMcpServer = (id: string) => {
    setDraft((prev) => ({
      ...prev,
      mcp_servers: (prev.mcp_servers ?? []).filter((s) => s.id !== id),
    }));
  };

  const handleTestMcp = async (srv: McpServerEntry) => {
    if (!hasToken || testingMcpId) return;
    setTestingMcpId(srv.id);
    try {
      const res = await testMcpServer(token, {
        id: srv.id,
        name: srv.name,
        transport: srv.transport,
        command: srv.command,
        args: srv.args,
        url: srv.url,
        env: srv.env,
      });
      setMcpTestRes((prev) => ({ ...prev, [srv.id]: res }));
    } catch (err) {
      setMcpTestRes((prev) => ({
        ...prev,
        [srv.id]: {
          ok: false,
          latency_ms: 0,
          tools: [],
          message: err instanceof Error ? err.message : String(err),
        },
      }));
    } finally {
      setTestingMcpId(null);
    }
  };
  const [confirmDiscardOpen, setConfirmDiscardOpen] = useState(false);
  const [pendingAction, setPendingAction] = useState<"close" | "createBot" | null>(
    null,
  );
  const [logsDialogOpen, setLogsDialogOpen] = useState(false);
  const [logLines, setLogLines] = useState<string[]>([]);
  const [logsDir, setLogsDir] = useState("");
  const [logsLoading, setLogsLoading] = useState(false);

  const trackers: TrackerIntegrationsSettings = useMemo(
    () => ({
      linear: {
        enabled: false,
        api_key: "",
        team_key: "",
        team_keys: [],
        ...(draft.trackers?.linear ?? {}),
      },
      github: {
        enabled: false,
        token: "",
        default_repo: "",
        repos: [],
        ...(draft.trackers?.github ?? {}),
      },
    }),
    [draft.trackers],
  );

  const effectiveLinearTeams = useMemo(() => {
    const list = (trackers.linear.team_keys ?? []).map((x) => x.trim()).filter(Boolean);
    if (list.length > 0) return list;
    const single = trackers.linear.team_key.trim();
    return single ? [single] : [];
  }, [trackers.linear.team_keys, trackers.linear.team_key]);

  const effectiveGithubRepos = useMemo(() => {
    const list = (trackers.github.repos ?? [])
      .map((x) => x.trim().replace(/^\/+|\/+$/g, ""))
      .filter(Boolean);
    if (list.length > 0) return list;
    const single = trackers.github.default_repo.trim().replace(/^\/+|\/+$/g, "");
    return single ? [single] : [];
  }, [trackers.github.repos, trackers.github.default_repo]);

  const updateTracker = (
    provider: TrackerProviderId,
    patch: Partial<TrackerIntegrationsSettings["linear"]> &
      Partial<TrackerIntegrationsSettings["github"]>,
  ) => {
    setDraft((prev) => {
      const lin = {
        enabled: false,
        api_key: "",
        team_key: "",
        team_keys: [],
        ...(prev.trackers?.linear ?? {}),
      };
      const gh = {
        enabled: false,
        token: "",
        default_repo: "",
        repos: [],
        ...(prev.trackers?.github ?? {}),
      };
      return {
        ...prev,
        trackers:
          provider === "linear"
            ? { linear: { ...lin, ...patch }, github: gh }
            : { linear: lin, github: { ...gh, ...patch } },
      };
    });
  };

  const handleOpenExternalLink = async (target: ExternalLinkTarget) => {
    try {
      const opened = await openExternalLink(target);
      if (!opened) {
        toast.info(
          target === "linear_api_key"
            ? "linear.app/settings/api"
            : "github.com/settings/personal-access-tokens",
        );
      }
    } catch {
      toast.info(
        target === "linear_api_key"
          ? "linear.app/settings/api"
          : "github.com/settings/personal-access-tokens",
      );
    }
  };

  const runTrackerVerify = async (
    provider: TrackerProviderId,
    overrideKey?: string,
  ) => {
    if (!hasToken) return;
    const rawKey = (
      overrideKey !== undefined
        ? overrideKey
        : provider === "linear"
          ? trackers.linear.api_key
          : trackers.github.token
    ).trim();
    const seq = ++trackerVerifySeqRef.current[provider];
    setTrackerVerifyState((prev) => ({
      ...prev,
      [provider]: { checkedKey: rawKey, status: "checking" },
    }));
    setTestingTracker(provider);
    try {
      const res = await testTrackerProvider(token, {
        provider,
        api_key: rawKey,
        team_or_repo: "",
      });
      if (trackerVerifySeqRef.current[provider] !== seq) return;
      setTrackerTestRes((prev) => ({ ...prev, [provider]: res }));
      if (res.ok) {
        setTrackerVerifyState((prev) => ({
          ...prev,
          [provider]: { checkedKey: rawKey, status: "valid", message: res.message },
        }));
        setTrackerScopes((prev) => ({
          ...prev,
          [provider]: res.scopes ?? [],
        }));
      } else {
        setTrackerVerifyState((prev) => ({
          ...prev,
          [provider]: { checkedKey: rawKey, status: "invalid", message: res.message },
        }));
        if (rawKey.length > 0 && rawKey !== API_KEY_CLEAR_SENTINEL) {
          setTrackerScopes((prev) => ({ ...prev, [provider]: [] }));
        }
      }
    } catch (err) {
      if (trackerVerifySeqRef.current[provider] !== seq) return;
      const msg = err instanceof Error ? err.message : String(err);
      setTrackerTestRes((prev) => ({
        ...prev,
        [provider]: {
          ok: false,
          latency_ms: 0,
          message: msg,
          count: 0,
          scopes: [],
        },
      }));
      setTrackerVerifyState((prev) => ({
        ...prev,
        [provider]: { checkedKey: rawKey, status: "invalid", message: msg },
      }));
      if (rawKey.length > 0 && rawKey !== API_KEY_CLEAR_SENTINEL) {
        setTrackerScopes((prev) => ({ ...prev, [provider]: [] }));
      }
    } finally {
      if (trackerVerifySeqRef.current[provider] === seq) {
        setTestingTracker((cur) => (cur === provider ? null : cur));
      }
    }
  };

  const handleTestTracker = (provider: TrackerProviderId) =>
    runTrackerVerify(provider);

  const isTrackerKeyBlocked = (provider: TrackerProviderId): boolean => {
    const raw = (
      provider === "linear" ? trackers.linear.api_key : trackers.github.token
    ).trim();
    if (raw === "" || raw === API_KEY_CLEAR_SENTINEL) return false;
    const st = trackerVerifyState[provider];
    return !(st.status === "valid" && st.checkedKey === raw);
  };

  const linearKeyBlocked = isTrackerKeyBlocked("linear");
  const githubKeyBlocked = isTrackerKeyBlocked("github");
  const anyTrackerKeyBlocked = linearKeyBlocked || githubKeyBlocked;
  const anyBotModelInvalid = (draft.bots ?? []).some(
    (b) => b.driver !== "mock" && !isValidModelIdInput(b.model_override ?? ""),
  );

  const handleOpenLogs = async () => {
    setLogsDialogOpen(true);
    setLogsLoading(true);
    try {
      const res = await fetchLogsTail(token, 200);
      setLogLines(res.lines);
      setLogsDir(res.logs_dir);
    } catch (err) {
      setLogLines([err instanceof Error ? err.message : String(err)]);
    } finally {
      setLogsLoading(false);
    }
  };

  // Sync draft ONLY when modal transitions from closed -> open (D4: never wipe dirty edits!).
  useEffect(() => {
    uploadEpoch.current++;
    setUploading(false);
    if (!open) {
      wasOpenRef.current = false;
      pendingSyncAfterSaveRef.current = false;
      return;
    }
    if (wasOpenRef.current) return;
    wasOpenRef.current = true;
    setTab(initialTab);
    setModelsSubTab(initialModelsSubTab);
    const base = settings
      ? cloneSettings(settings)
      : makeFallbackSettings(currentLanguage, currentTheme);
    base.language = currentLanguage;
    base.theme = currentTheme;
    setDraft(base);
    setVerifyArgsText(formatArgs(base.default_verify_args));
    const matchesDetected = detectedEditors.some(
      (ed) => ed.command === base.editor,
    );
    setUseCustomEditor(detectedEditors.length === 0 || !matchesDetected);
    setEditingWorkflowId(null);
    setEditingBotId(null);
    setAvatarEditingBotId(null);
    setShowKeyMap({});
    setTestResults({});
    setTrackerTestRes({});
    const argsMap: Record<string, string> = {};
    for (const wf of base.workflows) {
      argsMap[wf.id] = formatArgs(wf.verify_args);
    }
    setWfArgsDraft(argsMap);
    trackerVerifySeqRef.current = { linear: 0, github: 0 };
    githubAutoLoadedRef.current = false;
    setTrackerVerifyState({
      linear: IDLE_TRACKER_VERIFY,
      github: IDLE_TRACKER_VERIFY,
    });
    setTrackerScopes({ linear: [], github: [] });
    setTrackerTestRes({});
  }, [open, settings, initialTab]);

  // Re-sync draft from the redacted server-returned settings right after a successful Save
  // so `isDirty` returns to false immediately while preserving loaded tracker scopes/badges.
  useEffect(() => {
    if (!open || !pendingSyncAfterSaveRef.current || !settings) return;
    pendingSyncAfterSaveRef.current = false;
    const base = cloneSettings(settings);
    base.language = currentLanguage;
    base.theme = currentTheme;
    setDraft(base);
    setVerifyArgsText(formatArgs(base.default_verify_args));
    const argsMap: Record<string, string> = {};
    for (const wf of base.workflows) {
      argsMap[wf.id] = formatArgs(wf.verify_args);
    }
    setWfArgsDraft(argsMap);
  }, [open, settings, currentLanguage, currentTheme]);

  // Auto-verify GitHub token after 2.5s of idle (since GitHub needs repo discovery).
  useEffect(() => {
    if (!open || tab !== "trackers" || selectedTracker !== "github" || !hasToken) {
      return;
    }
    const raw = trackers.github.token.trim();
    if (raw === "" || raw === API_KEY_CLEAR_SENTINEL) {
      if (
        !githubAutoLoadedRef.current &&
        (trackerStatus.github?.source === "saved" ||
          trackerStatus.github?.source === "env") &&
        trackerScopes.github.length === 0
      ) {
        githubAutoLoadedRef.current = true;
        void runTrackerVerify("github", "");
      }
      return;
    }
    const st = trackerVerifyState.github;
    if (
      st.checkedKey === raw &&
      (st.status === "valid" || st.status === "invalid" || st.status === "checking")
    ) {
      return;
    }
    const timer = window.setTimeout(() => {
      void runTrackerVerify("github", raw);
    }, 2500);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    open,
    tab,
    selectedTracker,
    trackers.github.token,
    hasToken,
    trackerStatus.github?.source,
  ]);

  const effectiveBaseline = useMemo<UserSettings>(() => {
    return settings ?? makeFallbackSettings(currentLanguage, currentTheme);
  }, [settings, currentLanguage, currentTheme]);

  const normalizedDraft = useMemo<UserSettings>(() => {
    return {
      ...draft,
      default_verify_args: parseArgs(verifyArgsText),
      workflows: draft.workflows.map((wf) => ({
        ...wf,
        verify_args:
          wfArgsDraft[wf.id] !== undefined
            ? parseArgs(wfArgsDraft[wf.id])
            : wf.verify_args,
      })),
    };
  }, [draft, verifyArgsText, wfArgsDraft]);

  const isDirty = useMemo(() => {
    return (
      JSON.stringify(normalizedDraft) !== JSON.stringify(effectiveBaseline)
    );
  }, [normalizedDraft, effectiveBaseline]);

  const cliSet = useMemo(
    () => new Set(installedClis.map((c) => c.toLowerCase())),
    [installedClis],
  );

  const apiProviders = useMemo(
    () => ensureApiProviders(draft.api_providers),
    [draft.api_providers],
  );

  const readyApiCount = useMemo(
    () =>
      API_VENDORS.filter((v) => {
        const st = apiProviderStatus[v.id];
        if (st?.ready) return true;
        return readyApiProviders.includes(v.driverId);
      }).length,
    [apiProviderStatus, readyApiProviders],
  );

  const updateApiVendor = (
    vendor: ApiVendorId,
    patch: Partial<ApiProviderConfig>,
  ) => {
    setDraft((prev) => {
      const current = ensureApiProviders(prev.api_providers);
      return {
        ...prev,
        api_providers: {
          ...current,
          [vendor]: { ...current[vendor], ...patch },
        },
      };
    });
  };

  const handleTestApiVendor = async (vendorMeta: (typeof API_VENDORS)[number]) => {
    if (!hasToken || testingVendor) return;
    setTestingVendor(vendorMeta.id);
    const cfg = apiProviders[vendorMeta.id];
    try {
      const res = await testApiProvider(token, {
        vendor: vendorMeta.id,
        api_key: cfg.api_key,
        base_url: cfg.base_url,
        model: cfg.model,
        reasoning_effort: cfg.reasoning_effort,
      });
      setTestResults((prev) => ({ ...prev, [vendorMeta.id]: res }));
    } catch (err) {
      setTestResults((prev) => ({
        ...prev,
        [vendorMeta.id]: {
          ok: false,
          latency_ms: 0,
          message: err instanceof Error ? err.message : String(err),
          model: cfg.model,
        },
      }));
    } finally {
      setTestingVendor(null);
    }
  };

  const locks = kernelLocks ?? DEFAULT_KERNEL_LOCKS;

  const updateDraft = <K extends keyof UserSettings>(
    key: K,
    value: UserSettings[K],
  ) => {
    setDraft((prev) => ({ ...prev, [key]: value }));
  };

  const handleLanguageChange = (value: LanguageSetting) => {
    updateDraft("language", value);
    onLiveLanguageChange(value);
  };

  const handleThemeChange = (value: ThemeMode) => {
    updateDraft("theme", value);
    onLiveThemeChange(value);
  };

  const handleEditorSelect = (value: string) => {
    if (value === CUSTOM_EDITOR_VALUE) {
      setUseCustomEditor(true);
    } else {
      setUseCustomEditor(false);
      updateDraft("editor", value);
    }
  };

  const handleReset = () => {
    const base = cloneSettings(effectiveBaseline);
    setDraft(base);
    setVerifyArgsText(formatArgs(base.default_verify_args));
    const matchesDetected = detectedEditors.some(
      (ed) => ed.command === base.editor,
    );
    setUseCustomEditor(detectedEditors.length === 0 || !matchesDetected);
    const argsMap: Record<string, string> = {};
    for (const wf of base.workflows) {
      argsMap[wf.id] = formatArgs(wf.verify_args);
    }
    setWfArgsDraft(argsMap);
    onLiveLanguageChange(base.language);
    onLiveThemeChange(base.theme);
    setEditingWorkflowId(null);
    setEditingBotId(null);
    trackerVerifySeqRef.current = { linear: 0, github: 0 };
    githubAutoLoadedRef.current = false;
    setTrackerVerifyState({
      linear: IDLE_TRACKER_VERIFY,
      github: IDLE_TRACKER_VERIFY,
    });
    setTrackerScopes({ linear: [], github: [] });
    setTrackerTestRes({});
  };

  const handleSave = async () => {
    if (!hasToken || uploading) return;
    if (anyTrackerKeyBlocked) {
      toast.error(t("settings.trackerVerifyRequired"));
      return;
    }
    if (anyBotModelInvalid) {
      toast.error(t("settings.settingsSaveFailed"));
      return;
    }
    pendingSyncAfterSaveRef.current = true;
    const ok = await onSave(normalizedDraft);
    if (ok === false) {
      pendingSyncAfterSaveRef.current = false;
      return;
    }
    setEditingWorkflowId(null);
    setEditingBotId(null);
  };

  const patchInstant = <K extends keyof UserSettings>(key: K, value: UserSettings[K]) => {
    // Only merge the changed key into effectiveBaseline so unsaved card drafts (e.g. cleared API key) are NEVER flushed implicitly.
    setDraft((prev) => ({ ...prev, [key]: value }));
    if (!hasToken) return;
    void onSave({ ...effectiveBaseline, [key]: value });
  };

  const handleAddWorkflow = () => {
    const id = `custom-${Date.now().toString(36)}`;
    const next: WorkflowPreset = {
      id,
      name: t("settings.wfCustomDefaultName"),
      description: "",
      enabled: true,
      builtin: false,
      mode: "single",
      driver: draft.default_driver,
      auto_review: false,
      prompt_prefix: "",
      second_stage_title: "",
      second_stage_prompt_prefix: "",
      verify_program: "",
      verify_args: [],
    };
    setDraft((prev) => ({ ...prev, workflows: [...prev.workflows, next] }));
    setWfArgsDraft((prev) => ({ ...prev, [id]: "" }));
    setEditingWorkflowId(id);
  };

  const updateWorkflow = (
    id: string,
    patch: Partial<WorkflowPreset>,
  ) => {
    setDraft((prev) => ({
      ...prev,
      workflows: prev.workflows.map((wf) =>
        wf.id === id ? { ...wf, ...patch } : wf,
      ),
    }));
  };

  const deleteWorkflow = (id: string) => {
    setDraft((prev) => ({
      ...prev,
      workflows: prev.workflows.filter((wf) => wf.id !== id),
    }));
    setWfArgsDraft((prev) => {
      const copy = { ...prev };
      delete copy[id];
      return copy;
    });
    if (editingWorkflowId === id) {
      setEditingWorkflowId(null);
    }
  };

  const draftBots = draft.bots ?? DEFAULT_BOTS;

  const updateBot = (id: string, patch: Partial<BotProfile>) => {
    setDraft((prev) => ({
      ...prev,
      bots: (prev.bots ?? DEFAULT_BOTS).map((b) =>
        b.id === id ? { ...b, ...patch } : b,
      ),
    }));
  };

  const uploadAvatarFile = async (file: File): Promise<BotAvatarId | null> => {
    if (!token || uploading) return null;
    const epoch = uploadEpoch.current;
    const notice = toast.loading(t("bot.uploading"));
    setUploading(true);
    try {
      const res = await uploadCustomAvatar(token, file);
      if (epoch !== uploadEpoch.current) return null;
      if (!res.ok || !/^custom:[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(res.avatar_id)) {
        throw new Error(t("bot.uploadError"));
      }
      toast.success(t("bot.uploaded"));
      return res.avatar_id as BotAvatarId;
    } catch (error) {
      toast.error(t("bot.uploadError"), { description: String(error) });
      return null;
    } finally {
      toast.dismiss(notice);
      if (epoch === uploadEpoch.current) setUploading(false);
    }
  };

  const deleteBot = (id: string) => {
    setDraft((prev) => ({
      ...prev,
      bots: (prev.bots ?? DEFAULT_BOTS).filter((b) => b.id !== id),
    }));
    if (editingBotId === id) {
      setEditingBotId(null);
    }
  };

  const navItems: Array<{
    id: SettingsTab;
    label: string;
    icon: typeof SlidersHorizontal;
  }> = [
    { id: "general", label: t("settings.tabGeneral"), icon: SlidersHorizontal },
    { id: "models", label: t("settings.tabModels"), icon: Cpu },
    { id: "mcp", label: t("settings.tabMcp"), icon: PlugCharging },
    { id: "trackers", label: t("settings.tabTrackers"), icon: LinkSimple },
    { id: "network", label: t("settings.tabNetwork"), icon: Globe },
    { id: "sandbox", label: t("settings.tabSandbox"), icon: ShieldCheck },
    { id: "workflows", label: t("settings.tabWorkflows"), icon: FlowArrow },
    { id: "team", label: t("settings.tabTeam"), icon: Users },
  ];

  const editorSelectValue = useCustomEditor
    ? CUSTOM_EDITOR_VALUE
    : detectedEditors.some((ed) => ed.command === draft.editor)
      ? draft.editor
      : CUSTOM_EDITOR_VALUE;

  const canEditServerFields = hasToken;

  const handleRequestOpenChange = (nextOpen: boolean) => {
    if (!nextOpen && isDirty) {
      setPendingAction("close");
      setConfirmDiscardOpen(true);
      return;
    }
    onOpenChange(nextOpen);
  };

  void superagentAutoDispatch;
  void superagentRouterMode;
  void onSuperagentAutoDispatchChange;
  void onSuperagentRouterModeChange;

  return (
    <>
    <Dialog open={open} onOpenChange={handleRequestOpenChange}>
      <DialogContent className="flex h-[min(640px,calc(100vh-2rem))] max-w-[820px] flex-col overflow-hidden p-0">
        {/* Header */}
        <div className="flex flex-col gap-1 border-b border-border px-5 py-4 pr-12 shrink-0">
          <DialogTitle className="text-[15px] font-semibold text-fg pr-0">
            {t("settings.title")}
          </DialogTitle>
          <DialogDescription className="text-xs text-fg-muted">
            {t("settings.description")}
          </DialogDescription>
        </div>

        {/* Read-only notice */}
        {!hasToken && (
          <div className="flex items-center gap-2 border-b border-status-warn/30 bg-status-warn-soft px-5 py-2 text-[11px] text-status-warn shrink-0">
            <Lock className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 break-words">
              {t("settings.readonlyNote")}
            </span>
          </div>
        )}

        {/* Body: 2-column on >=720px, stacked scrollable tabs on narrow */}
        <div className="flex min-h-0 flex-1 flex-col min-[720px]:flex-row overflow-hidden">
          <nav
            aria-label={t("settings.title")}
            className="flex shrink-0 flex-row gap-1 overflow-x-auto border-b border-border bg-bg-base/50 px-3 py-2 min-[720px]:w-[216px] min-[720px]:flex-col min-[720px]:overflow-x-visible min-[720px]:overflow-y-auto min-[720px]:border-b-0 min-[720px]:border-r min-[720px]:p-3 thin-scroll"
          >
            {navItems.map((item) => {
              const Icon = item.icon;
              const active = tab === item.id;
              return (
                <Button variant="ghost"
                  key={item.id}
                  type="button"
                  onClick={() => setTab(item.id)}
                  className={cn(
                    "h-auto justify-start whitespace-normal p-0 press-scale relative flex h-8 shrink-0 items-center gap-2 rounded-md border px-2.5 text-left text-xs font-medium whitespace-nowrap min-[720px]:w-full",
                    active
                      ? "border-transparent text-fg"
                      : "border-transparent text-fg-muted hover:bg-bg-hover/70 hover:text-fg",
                  )}
                >
                  {active && (
                    <motion.span
                      layoutId="settings-tab-active"
                      transition={SPRING_SMOOTH}
                      className="absolute inset-0 rounded-md border border-border-strong bg-bg-elevated"
                    />
                  )}
                  <Icon className="relative z-10 h-3.5 w-3.5 shrink-0" />
                  <span className="relative z-10 truncate">{item.label}</span>
                </Button>
              );
            })}
          </nav>

          {/* Right scrollable pane */}
          <div className="min-h-0 min-w-0 flex-1 overflow-y-auto thin-scroll p-5">
            <AnimatePresence mode="wait" initial={false}>
            <motion.div
              key={tab}
              initial={{ opacity: 0, y: 5 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -3 }}
              transition={VIEW_TRANSITION}
            >
            {tab === "general" && (
              <div className="flex flex-col gap-5">
                <SettingRow
                  label={t("settings.language")}
                  description={t("settings.languageDesc")}
                >
                  <div className="w-full min-[520px]:w-[210px]">
                    <Select
                      value={draft.language}
                      onValueChange={(v) => {
                        const lang = v as LanguageSetting;
                        handleLanguageChange(lang);
                        if (hasToken) void onSave({ ...normalizedDraft, language: lang });
                      }}
                    >
                      <SelectTrigger aria-label={t("settings.language")}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="auto">
                          {t("settings.languageAuto")}
                        </SelectItem>
                        {SUPPORTED_LOCALES.map((loc) => (
                          <SelectItem key={loc.code} value={loc.code}>
                            {loc.nativeName}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                </SettingRow>

                <SettingRow
                  label={t("settings.theme")}
                  description={t("settings.themeDesc")}
                >
                  <div className="inline-flex items-center rounded-md border border-border bg-bg-base p-0.5">
                    {(
                      [
                        ["dark", t("settings.themeDark")],
                        ["light", t("settings.themeLight")],
                        ["system", t("settings.themeSystem")],
                      ] as const
                    ).map(([mode, label]) => {
                      const active = draft.theme === mode;
                      return (
                        <Button variant="ghost"
                          key={mode}
                          type="button"
                          onClick={() => {
                            handleThemeChange(mode);
                            if (hasToken) void onSave({ ...normalizedDraft, theme: mode });
                          }}
                          className={cn(
                            "h-auto justify-start whitespace-normal p-0 press-scale relative rounded px-2.5 py-1 text-xs font-medium whitespace-nowrap",
                            active
                              ? "text-fg"
                              : "text-fg-muted hover:text-fg",
                          )}
                        >
                          {active && (
                            <motion.span
                              layoutId="theme-pill-active"
                              transition={SPRING_SMOOTH}
                              className="absolute inset-0 rounded border border-border-strong bg-bg-elevated"
                            />
                          )}
                          <span className="relative z-10">{label}</span>
                        </Button>
                      );
                    })}
                  </div>
                </SettingRow>

                <SettingRow
                  label={t("settings.uiScaleLabel")}
                  description={t("settings.uiScaleDesc")}
                >
                  <div className="inline-flex items-center rounded-md border border-border bg-bg-base p-0.5">
                    {([90, 100, 110, 125] as const).map((scale) => {
                      const active = (draft.ui_scale ?? 100) === scale;
                      return (
                        <Button
                          variant="ghost"
                          key={scale}
                          type="button"
                          onClick={() => patchInstant("ui_scale", scale)}
                          className={cn(
                            "h-auto whitespace-nowrap px-2.5 py-1 text-xs font-medium tabular-nums",
                            active
                              ? "rounded border border-border-strong bg-bg-elevated text-fg"
                              : "text-fg-muted hover:text-fg",
                          )}
                        >
                          {scale}%
                        </Button>
                      );
                    })}
                  </div>
                </SettingRow>

                <SettingRow
                  label={t("settings.defaultProjectsRootLabel")}
                  description={t("settings.defaultProjectsRootDesc")}
                >
                  <Input
                    value={draft.default_projects_root ?? "~/TomoProjects"}
                    disabled={!canEditServerFields}
                    onChange={(e) =>
                      updateDraft("default_projects_root", e.target.value)
                    }
                    onBlur={() => {
                      if (
                        canEditServerFields &&
                        (draft.default_projects_root ?? "") !==
                          (effectiveBaseline.default_projects_root ?? "")
                      ) {
                        void onSave(normalizedDraft);
                      }
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && canEditServerFields) {
                        void onSave(normalizedDraft);
                      } else if (e.key === "Escape") {
                        updateDraft(
                          "default_projects_root",
                          effectiveBaseline.default_projects_root ?? "~/TomoProjects",
                        );
                      }
                    }}
                    className="h-8 w-full min-[520px]:w-[220px] font-mono text-[11px]"
                    placeholder="~/TomoProjects"
                  />
                </SettingRow>

                <div className="flex flex-col gap-2 border-t border-border pt-5">
                  <div className="flex flex-col gap-1 min-[520px]:flex-row min-[520px]:items-start min-[520px]:justify-between min-[520px]:gap-4">
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-fg">
                        {t("settings.defaultEditor")}
                      </div>
                      <div className="mt-0.5 text-[11px] text-fg-muted">
                        {t("settings.defaultEditorDesc")}
                      </div>
                    </div>
                    <div className="w-full min-[520px]:w-[210px] shrink-0">
                      <Select
                        value={editorSelectValue}
                        disabled={!canEditServerFields}
                        onValueChange={handleEditorSelect}
                      >
                        <SelectTrigger aria-label={t("settings.defaultEditor")}>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {detectedEditors.map((ed) => (
                            <SelectItem key={ed.id} value={ed.command}>
                              {ed.label}
                            </SelectItem>
                          ))}
                          <SelectItem value={CUSTOM_EDITOR_VALUE}>
                            {t("settings.editorCustomOption")}
                          </SelectItem>
                        </SelectContent>
                      </Select>
                    </div>
                  </div>
                  {(useCustomEditor ||
                    !detectedEditors.some(
                      (ed) => ed.command === draft.editor,
                    )) && (
                    <Input
                      value={draft.editor}
                      disabled={!canEditServerFields}
                      onChange={(e) => updateDraft("editor", e.target.value)}
                      placeholder={t("settings.editorCustomPlaceholder")}
                      className="font-mono"
                    />
                  )}
                  <div className="font-mono text-[10px] text-fg-subtle break-all">
                    {t("settings.editorActiveCommand", {
                      cmd: draft.editor || "-",
                    })}
                  </div>
                </div>

                <SettingRow
                  className="border-t border-border pt-5"
                  label={t("settings.autoOpenDiff")}
                  description={t("settings.autoOpenDiffDesc")}
                >
                  <Switch
                    checked={draft.auto_open_diff}
                    disabled={!canEditServerFields}
                    onCheckedChange={(checked) =>
                      patchInstant("auto_open_diff", checked)
                    }
                    aria-label={t("settings.autoOpenDiff")}
                  />
                </SettingRow>

                <SettingRow
                  label={t("settings.autoCompactLabel")}
                  description={t("settings.autoCompactDesc")}
                >
                  <div className="flex items-center gap-2">
                    <Select
                      value={String(draft.context_compaction_threshold ?? 75)}
                      disabled={!canEditServerFields || draft.auto_compact_enabled === false}
                      onValueChange={(v) =>
                        patchInstant("context_compaction_threshold", Number(v))
                      }
                    >
                      <SelectTrigger className="h-8 w-[88px] text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="60">60%</SelectItem>
                        <SelectItem value="75">75%</SelectItem>
                        <SelectItem value="85">85%</SelectItem>
                      </SelectContent>
                    </Select>
                    <Switch
                      checked={draft.auto_compact_enabled !== false}
                      disabled={!canEditServerFields}
                      onCheckedChange={(checked) =>
                        patchInstant("auto_compact_enabled", checked)
                      }
                      aria-label={t("settings.autoCompactLabel")}
                    />
                  </div>
                </SettingRow>

                <div className="flex flex-col gap-3 border-t border-border pt-5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-fg">
                        {t("settings.diagnosticsLogsTitle")}
                      </div>
                      <div className="mt-0.5 text-[11px] text-fg-muted">
                        {t("settings.diagnosticsLogsDesc")}
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!hasToken}
                        onClick={() => void handleOpenLogs()}
                      >
                        <FileText className="h-3.5 w-3.5" />
                        {t("settings.viewLogs")}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={!hasToken}
                        onClick={() => void openLogsDir(token)}
                      >
                        <FolderOpen className="h-3.5 w-3.5" />
                        {t("settings.openLogsFolder")}
                      </Button>
                    </div>
                  </div>
                  <div className="flex items-center justify-between gap-2 border-t border-border/60 pt-3">
                    <span className="text-xs text-fg-muted">
                      {t("settings.configFileLabel")}
                    </span>
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={!hasToken}
                      onClick={() => void openSettingsDir(token)}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t("settings.revealInFinder")}
                    </Button>
                  </div>
                  {onReplayOnboarding && (
                    <div className="flex items-center justify-between gap-2 border-t border-border/60 pt-3">
                      <span className="text-xs text-fg-muted">
                        {t("settings.replayOnboardingLabel")}
                      </span>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          onOpenChange(false);
                          onReplayOnboarding();
                        }}
                      >
                        {t("settings.replayOnboardingBtn")}
                      </Button>
                    </div>
                  )}
                </div>
              </div>
            )}

            {tab === "mcp" && (
              <div className="flex flex-col gap-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <p className="max-w-md text-xs leading-relaxed text-fg-muted">
                    {t("settings.mcpDesc")}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!canEditServerFields}
                    onClick={handleAddMcpServer}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t("settings.mcpAdd")}
                  </Button>
                </div>
                {mcpList.length === 0 ? (
                  <Card className="p-5 text-center text-xs text-fg-muted">
                    {t("settings.mcpEmpty")}
                  </Card>
                ) : (
                  mcpList.map((srv) => {
                    const testRes = mcpTestRes[srv.id];
                    const envText = Object.entries(srv.env ?? {})
                      .map(([k, v]) => `${k}=${v}`)
                      .join("\n");
                    return (
                      <Card key={srv.id} className="flex flex-col gap-3 p-4">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-2">
                            <Input
                              value={srv.name}
                              disabled={!canEditServerFields}
                              onChange={(e) =>
                                updateMcpServer(srv.id, { name: e.target.value })
                              }
                              className="h-8 w-40 text-xs font-medium"
                              placeholder={t("settings.mcpNamePlaceholder")}
                            />
                            <Badge variant="neutral" className="font-mono text-[10px]">
                              {srv.id}
                            </Badge>
                          </div>
                          <div className="flex items-center gap-2">
                            <Switch
                              checked={srv.enabled}
                              disabled={!canEditServerFields}
                              onCheckedChange={(checked) =>
                                updateMcpServer(srv.id, { enabled: checked })
                              }
                              aria-label={srv.name}
                            />
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              disabled={!canEditServerFields}
                              aria-label={t("common.delete")}
                              onClick={() => handleDeleteMcpServer(srv.id)}
                            >
                              <Trash className="h-3.5 w-3.5" />
                            </Button>
                          </div>
                        </div>

                        <div className="grid grid-cols-1 gap-2 min-[540px]:grid-cols-3">
                          <div className="flex flex-col gap-1">
                            <span className="text-[11px] text-fg-muted">
                              {t("settings.mcpTransport")}
                            </span>
                            <Select
                              value={srv.transport}
                              disabled={!canEditServerFields}
                              onValueChange={(v) =>
                                updateMcpServer(srv.id, {
                                  transport: v as McpTransport,
                                })
                              }
                            >
                              <SelectTrigger className="h-8 text-xs">
                                <SelectValue />
                              </SelectTrigger>
                              <SelectContent>
                                <SelectItem value="stdio">stdio</SelectItem>
                                <SelectItem value="http">HTTP / SSE</SelectItem>
                              </SelectContent>
                            </Select>
                          </div>
                          {srv.transport === "stdio" ? (
                            <>
                              <div className="flex flex-col gap-1">
                                <span className="text-[11px] text-fg-muted">
                                  {t("settings.mcpCommand")}
                                </span>
                                <Input
                                  value={srv.command}
                                  disabled={!canEditServerFields}
                                  onChange={(e) =>
                                    updateMcpServer(srv.id, {
                                      command: e.target.value,
                                    })
                                  }
                                  placeholder="npx"
                                  className="h-8 font-mono text-[11px]"
                                />
                              </div>
                              <div className="flex flex-col gap-1">
                                <span className="text-[11px] text-fg-muted">
                                  {t("settings.mcpArgs")}
                                </span>
                                <Input
                                  value={formatArgs(srv.args ?? [])}
                                  disabled={!canEditServerFields}
                                  onChange={(e) =>
                                    updateMcpServer(srv.id, {
                                      args: parseArgs(e.target.value),
                                    })
                                  }
                                  placeholder="-y @org/mcp-server"
                                  className="h-8 font-mono text-[11px]"
                                />
                              </div>
                            </>
                          ) : (
                            <div className="flex flex-col gap-1 min-[540px]:col-span-2">
                              <span className="text-[11px] text-fg-muted">
                                {t("settings.mcpUrl")}
                              </span>
                              <Input
                                value={srv.url}
                                disabled={!canEditServerFields}
                                onChange={(e) =>
                                  updateMcpServer(srv.id, {
                                    url: e.target.value,
                                  })
                                }
                                placeholder="mcp.example.com/mcp"
                                className="h-8 font-mono text-[11px]"
                              />
                            </div>
                          )}
                        </div>

                        <div className="flex flex-col gap-1">
                          <span className="text-[11px] text-fg-muted">
                            {t("settings.mcpEnvHint")}
                          </span>
                          <Textarea
                            value={envText}
                            disabled={!canEditServerFields}
                            onChange={(e) => {
                              const nextEnv: Record<string, string> = {};
                              for (const line of e.target.value.split(/\r?\n/)) {
                                const eq = line.indexOf("=");
                                if (eq <= 0) continue;
                                const k = line.slice(0, eq).trim();
                                const v = line.slice(eq + 1);
                                if (k) nextEnv[k] = v;
                              }
                              updateMcpServer(srv.id, { env: nextEnv });
                            }}
                            rows={2}
                            placeholder="API_KEY="
                            className="font-mono text-[11px]"
                          />
                        </div>

                        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2.5">
                          <div className="flex flex-wrap items-center gap-2">
                            <Button
                              variant="outline"
                              size="sm"
                              disabled={!hasToken || testingMcpId === srv.id}
                              onClick={() => void handleTestMcp(srv)}
                            >
                              {testingMcpId === srv.id
                                ? t("settings.apiTesting")
                                : t("settings.mcpTestBtn")}
                            </Button>
                            {testRes && (
                              <Badge
                                variant={testRes.ok ? "ok" : "warn"}
                                className="max-w-[320px] truncate text-[10px]"
                              >
                                {testRes.ok
                                  ? t("settings.mcpToolsFound", {
                                      count: testRes.tools.length,
                                    })
                                  : testRes.message}
                              </Badge>
                            )}
                          </div>
                          <div className="flex items-center gap-1.5">
                            {isDirty && (
                              <Button
                                variant="ghost"
                                size="sm"
                                disabled={saving || uploading}
                                onClick={handleReset}
                              >
                                {t("settings.reset")}
                              </Button>
                            )}
                            <Button
                              variant={isDirty ? "default" : "secondary"}
                              size="sm"
                              disabled={!hasToken || saving || uploading || !isDirty}
                              onClick={() => void handleSave()}
                            >
                              {saving ? t("settings.saving") : t("settings.save")}
                            </Button>
                          </div>
                        </div>
                      </Card>
                    );
                  })
                )}
              </div>
            )}

            {tab === "trackers" && (
              <div className="flex flex-col gap-4">
                <p className="text-xs leading-relaxed text-fg-muted">
                  {t("settings.trackersDesc")}
                </p>
                <div className="grid grid-cols-2 gap-2">
                  {(["linear", "github"] as const).map((prov) => {
                    const st = trackerStatus[prov];
                    const active = selectedTracker === prov;
                    const enabled =
                      prov === "linear"
                        ? trackers.linear.enabled
                        : trackers.github.enabled;
                    const label = prov === "linear" ? "Linear" : "GitHub Issues";
                    return (
                      <Button
                        key={prov}
                        type="button"
                        variant="outline"
                        onClick={() => setSelectedTracker(prov)}
                        className={cn(
                          "flex h-auto flex-col items-start gap-1 rounded-lg p-3 text-left",
                          active
                            ? "border-border-strong bg-bg-elevated ring-1 ring-ring/40"
                            : "border-border bg-bg-base/40",
                        )}
                      >
                        <div className="flex w-full items-center justify-between gap-2">
                          <span className="text-xs font-semibold text-fg">
                            {label}
                          </span>
                          <span
                            className={cn(
                              "h-2 w-2 rounded-full",
                              st?.ready
                                ? "bg-status-ok"
                                : enabled
                                  ? "bg-status-warn"
                                  : "bg-border-strong",
                            )}
                          />
                        </div>
                        <span className="text-[10px] font-normal text-fg-muted">
                          {st?.ready
                            ? t("settings.apiStatusReady")
                            : enabled
                              ? t("settings.apiStatusMissing")
                              : t("settings.apiStatusDisabled")}
                        </span>
                      </Button>
                    );
                  })}
                </div>

                {selectedTracker === "linear" ? (
                  <Card className="flex flex-col gap-3.5 border-border bg-card p-4">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-semibold text-fg">
                          Linear
                        </span>
                        <Badge variant="neutral" className="font-mono text-[10px]">
                          LINEAR_API_KEY
                        </Badge>
                      </div>
                      <Switch
                        checked={trackers.linear.enabled}
                        disabled={!canEditServerFields}
                        onCheckedChange={(checked) =>
                          updateTracker("linear", { enabled: checked })
                        }
                      />
                    </div>
                    <div className="flex flex-col gap-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <label className="text-[11px] font-medium text-fg-muted">
                          {t("settings.apiKeyLabel")}
                        </label>
                        <Button
                          variant="ghost"
                          size="sm"
                          type="button"
                          onClick={() =>
                            void handleOpenExternalLink("linear_api_key")
                          }
                          className="h-6 gap-1 px-1.5 text-[11px] font-normal text-fg-muted hover:text-fg"
                        >
                          <span>{t("settings.linearGetKey")}</span>
                          <ArrowSquareOut className="h-3 w-3" />
                        </Button>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <Input
                          type="password"
                          autoComplete="off"
                          disabled={!canEditServerFields}
                          value={
                            trackers.linear.api_key === API_KEY_CLEAR_SENTINEL
                              ? ""
                              : trackers.linear.api_key
                          }
                          onChange={(e) =>
                            updateTracker("linear", { api_key: e.target.value })
                          }
                          placeholder={
                            trackerStatus.linear?.key_hint
                              ? t("settings.apiKeySavedHint", {
                                  hint: trackerStatus.linear.key_hint,
                                })
                              : "lin_api_..."
                          }
                          className="h-8 flex-1 font-mono text-[11px]"
                        />
                        {trackerStatus.linear?.source === "saved" && (
                          <Button
                            variant="outline"
                            size="sm"
                            className="h-8 px-2 text-[11px]"
                            onClick={() =>
                              updateTracker("linear", {
                                api_key: API_KEY_CLEAR_SENTINEL,
                              })
                            }
                          >
                            {t("settings.apiKeyClear")}
                          </Button>
                        )}
                      </div>
                    </div>
                    <div className="flex flex-col gap-1.5">
                      <label className="text-[11px] font-medium text-fg-muted">
                        {t("settings.linearTeamsLabel")}
                      </label>
                      <TrackerScopeMultiSelect
                        options={trackerScopes.linear}
                        selected={effectiveLinearTeams}
                        onChange={(next) =>
                          updateTracker("linear", {
                            team_keys: next,
                            team_key: next.length === 1 ? next[0] : "",
                          })
                        }
                        disabled={!canEditServerFields}
                        loading={
                          trackerVerifyState.linear.status === "checking"
                        }
                        placeholder={t("settings.linearTeamsPlaceholder")}
                        allSelectedLabel={(count) =>
                          t("settings.linearTeamsAllSelected", { count })
                        }
                        countSummaryLabel={(first, more) =>
                          t("settings.githubReposCount", { first, more })
                        }
                        emptyLabel={t("settings.scopeEmpty")}
                        selectAllLabel={t("settings.scopeSelectAll")}
                        clearAllLabel={t("settings.scopeClearAll")}
                        searchPlaceholder={t("settings.scopeSearchPlaceholder")}
                        onOpenNeedLoad={() => {
                          const raw = trackers.linear.api_key.trim();
                          if (
                            raw === "" &&
                            (trackerStatus.linear?.source === "saved" ||
                              trackerStatus.linear?.source === "env") &&
                            trackerScopes.linear.length === 0 &&
                            trackerVerifyState.linear.status !== "checking"
                          ) {
                            void runTrackerVerify("linear", "");
                          }
                        }}
                      />
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3">
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={!hasToken || testingTracker === "linear"}
                          onClick={() => void handleTestTracker("linear")}
                        >
                          {testingTracker === "linear"
                            ? t("settings.apiTesting")
                            : t("settings.apiTestConnection")}
                        </Button>
                        {trackerVerifyState.linear.status === "checking" ? (
                          <span className="inline-flex items-center gap-1 text-[11px] text-fg-muted">
                            <SpinnerGap className="h-3 w-3 animate-spin" />
                            {t("settings.trackerVerifying")}
                          </span>
                        ) : trackerTestRes.linear ? (
                          <Badge
                            variant={trackerTestRes.linear.ok ? "ok" : "warn"}
                            className="max-w-[280px] truncate text-[10px]"
                          >
                            {trackerTestRes.linear.message}
                          </Badge>
                        ) : linearKeyBlocked ? (
                          <span className="text-[11px] text-status-warn">
                            {t("settings.trackerVerifyRequired")}
                          </span>
                        ) : null}
                      </div>
                      <div className="flex items-center gap-1.5">
                        {isDirty && (
                          <Button variant="ghost" size="sm" disabled={saving} onClick={handleReset}>
                            {t("settings.reset")}
                          </Button>
                        )}
                        <Button
                          variant={isDirty && !linearKeyBlocked ? "default" : "secondary"}
                          size="sm"
                          disabled={!hasToken || saving || !isDirty || linearKeyBlocked}
                          onClick={() => void handleSave()}
                        >
                          {saving ? t("settings.saving") : t("settings.save")}
                        </Button>
                      </div>
                    </div>
                  </Card>
                ) : (
                  <Card className="flex flex-col gap-3.5 border-border bg-card p-4">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-semibold text-fg">
                          GitHub Issues
                        </span>
                        <Badge variant="neutral" className="font-mono text-[10px]">
                          GITHUB_TOKEN
                        </Badge>
                      </div>
                      <Switch
                        checked={trackers.github.enabled}
                        disabled={!canEditServerFields}
                        onCheckedChange={(checked) =>
                          updateTracker("github", { enabled: checked })
                        }
                      />
                    </div>
                    <div className="flex flex-col gap-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <label className="text-[11px] font-medium text-fg-muted">
                          {t("settings.apiKeyLabel")}
                        </label>
                        <Button
                          variant="ghost"
                          size="sm"
                          type="button"
                          onClick={() =>
                            void handleOpenExternalLink("github_token")
                          }
                          className="h-6 gap-1 px-1.5 text-[11px] font-normal text-fg-muted hover:text-fg"
                        >
                          <span>{t("settings.githubGetToken")}</span>
                          <ArrowSquareOut className="h-3 w-3" />
                        </Button>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <Input
                          type="password"
                          autoComplete="off"
                          disabled={!canEditServerFields}
                          value={
                            trackers.github.token === API_KEY_CLEAR_SENTINEL
                              ? ""
                              : trackers.github.token
                          }
                          onChange={(e) =>
                            updateTracker("github", { token: e.target.value })
                          }
                          onBlur={() => {
                            const raw = trackers.github.token.trim();
                            const st = trackerVerifyState.github;
                            if (
                              hasToken &&
                              raw !== "" &&
                              raw !== API_KEY_CLEAR_SENTINEL &&
                              !(
                                st.checkedKey === raw &&
                                (st.status === "valid" ||
                                  st.status === "checking")
                              )
                            ) {
                              void runTrackerVerify("github", raw);
                            }
                          }}
                          placeholder={
                            trackerStatus.github?.key_hint
                              ? t("settings.apiKeySavedHint", {
                                  hint: trackerStatus.github.key_hint,
                                })
                              : "ghp_..."
                          }
                          className="h-8 flex-1 font-mono text-[11px]"
                        />
                        {trackerStatus.github?.source === "saved" && (
                          <Button
                            variant="outline"
                            size="sm"
                            className="h-8 px-2 text-[11px]"
                            onClick={() =>
                              updateTracker("github", {
                                token: API_KEY_CLEAR_SENTINEL,
                              })
                            }
                          >
                            {t("settings.apiKeyClear")}
                          </Button>
                        )}
                      </div>
                    </div>
                    <div className="flex flex-col gap-1.5">
                      <label className="text-[11px] font-medium text-fg-muted">
                        {t("settings.githubReposLabel")}
                      </label>
                      <TrackerScopeMultiSelect
                        options={trackerScopes.github}
                        selected={effectiveGithubRepos}
                        onChange={(next) =>
                          updateTracker("github", {
                            repos: next,
                            default_repo: next[0] ?? "",
                          })
                        }
                        disabled={!canEditServerFields}
                        loading={
                          trackerVerifyState.github.status === "checking"
                        }
                        placeholder={
                          trackerScopes.github.length === 0 &&
                          effectiveGithubRepos.length === 0 &&
                          trackers.github.token.trim() === "" &&
                          !trackerStatus.github?.configured
                            ? t("settings.githubReposNeedToken")
                            : t("settings.githubReposPlaceholder")
                        }
                        allSelectedLabel={(count) =>
                          t("settings.githubReposAllSelected", { count })
                        }
                        countSummaryLabel={(first, more) =>
                          t("settings.githubReposCount", { first, more })
                        }
                        emptyLabel={t("settings.scopeEmpty")}
                        selectAllLabel={t("settings.scopeSelectAll")}
                        clearAllLabel={t("settings.scopeClearAll")}
                        searchPlaceholder={t("settings.scopeSearchPlaceholder")}
                        onOpenNeedLoad={() => {
                          const raw = trackers.github.token.trim();
                          if (
                            raw === "" &&
                            (trackerStatus.github?.source === "saved" ||
                              trackerStatus.github?.source === "env") &&
                            trackerScopes.github.length === 0 &&
                            trackerVerifyState.github.status !== "checking"
                          ) {
                            void runTrackerVerify("github", "");
                          } else if (
                            raw !== "" &&
                            raw !== API_KEY_CLEAR_SENTINEL &&
                            trackerVerifyState.github.status !== "valid" &&
                            trackerVerifyState.github.status !== "checking"
                          ) {
                            void runTrackerVerify("github", raw);
                          }
                        }}
                      />
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3">
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={!hasToken || testingTracker === "github"}
                          onClick={() => void handleTestTracker("github")}
                        >
                          {testingTracker === "github"
                            ? t("settings.apiTesting")
                            : t("settings.apiTestConnection")}
                        </Button>
                        {trackerVerifyState.github.status === "checking" ? (
                          <span className="inline-flex items-center gap-1 text-[11px] text-fg-muted">
                            <SpinnerGap className="h-3 w-3 animate-spin" />
                            {t("settings.trackerVerifying")}
                          </span>
                        ) : trackerTestRes.github ? (
                          <Badge
                            variant={trackerTestRes.github.ok ? "ok" : "warn"}
                            className="max-w-[280px] truncate text-[10px]"
                          >
                            {trackerTestRes.github.message}
                          </Badge>
                        ) : githubKeyBlocked ? (
                          <span className="text-[11px] text-status-warn">
                            {t("settings.trackerVerifyRequired")}
                          </span>
                        ) : null}
                      </div>
                      <div className="flex items-center gap-1.5">
                        {isDirty && (
                          <Button variant="ghost" size="sm" disabled={saving} onClick={handleReset}>
                            {t("settings.reset")}
                          </Button>
                        )}
                        <Button
                          variant={isDirty && !githubKeyBlocked ? "default" : "secondary"}
                          size="sm"
                          disabled={!hasToken || saving || !isDirty || githubKeyBlocked}
                          onClick={() => void handleSave()}
                        >
                          {saving ? t("settings.saving") : t("settings.save")}
                        </Button>
                      </div>
                    </div>
                  </Card>
                )}
              </div>
            )}

            {tab === "models" && (
              <div className="flex flex-col gap-4">
                <div className="grid grid-cols-1 gap-3 rounded-lg border border-border bg-bg-base/50 p-3.5 min-[540px]:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium text-fg">
                      {t("settings.defaultDriver")}
                    </div>
                    <Select
                      value={draft.default_driver}
                      disabled={!canEditServerFields}
                      onValueChange={(v) =>
                        updateDraft("default_driver", v as DriverChoice)
                      }
                    >
                      <SelectTrigger aria-label={t("settings.defaultDriver")}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectGroup>
                          <SelectLabel>{t("settings.groupCli")}</SelectLabel>
                          {CLI_PROVIDER_IDS.map((id) => (
                            <SelectItem key={id} value={id}>
                              {translateDriver(t, id)}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                        <SelectGroup>
                          <SelectLabel>{t("settings.groupApi")}</SelectLabel>
                          {API_PROVIDER_IDS.map((id) => (
                            <SelectItem key={id} value={id}>
                              {translateDriver(t, id)}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                        <SelectItem value="compare">
                          {t("composer.driverCompare")}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                    <p className="text-[11px] text-fg-muted">
                      {t("settings.defaultDriverDesc")}
                    </p>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium text-fg">
                      {t("settings.defaultReviewDriver")}
                    </div>
                    <Select
                      value={draft.default_review_driver}
                      disabled={!canEditServerFields}
                      onValueChange={(v) =>
                        updateDraft(
                          "default_review_driver",
                          v as ReviewDriverChoice,
                        )
                      }
                    >
                      <SelectTrigger
                        aria-label={t("settings.defaultReviewDriver")}
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="auto">
                          {t("settings.reviewAuto")}
                        </SelectItem>
                        <SelectGroup>
                          <SelectLabel>{t("settings.groupCli")}</SelectLabel>
                          {CLI_PROVIDER_IDS.map((id) => (
                            <SelectItem key={id} value={id}>
                              {translateDriver(t, id)}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                        <SelectGroup>
                          <SelectLabel>{t("settings.groupApi")}</SelectLabel>
                          {API_PROVIDER_IDS.map((id) => (
                            <SelectItem key={id} value={id}>
                              {translateDriver(t, id)}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      </SelectContent>
                    </Select>
                    <p className="text-[11px] text-fg-muted">
                      {t("settings.defaultReviewDriverDesc")}
                    </p>
                  </div>
                </div>

                {/* Split CLI Harnesses (default first) vs Direct API */}
                <Tabs
                  value={modelsSubTab}
                  onValueChange={(v) => setModelsSubTab(v as "cli" | "api")}
                  className="flex flex-col gap-3"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <TabsList>
                      <TabsTrigger value="cli" data-testid="tab-cli-harnesses">
                        <span>{t("settings.tabCliHarnesses")}</span>
                        <Badge variant="neutral" className="font-mono text-[9px] px-1 py-0">
                          {t("settings.apiReadyCount", {
                            ready: PROVIDER_CARDS.filter((p) =>
                              cliSet.has(p.id),
                            ).length,
                            total: PROVIDER_CARDS.length,
                          })}
                        </Badge>
                      </TabsTrigger>
                      <TabsTrigger value="api" data-testid="tab-direct-api">
                        <span>{t("settings.tabDirectApi")}</span>
                        <Badge variant="neutral" className="font-mono text-[9px] px-1 py-0">
                          {t("settings.apiReadyCount", {
                            ready: readyApiCount,
                            total: API_VENDORS.length,
                          })}
                        </Badge>
                      </TabsTrigger>
                    </TabsList>
                  </div>

                  <TabsContent value="api" className="mt-0 flex flex-col gap-3">
                    {/* 4-Vendor Selector Strip */}
                    <div
                      data-testid="api-vendor-strip"
                      className="grid grid-cols-2 gap-2 min-[520px]:grid-cols-4"
                    >
                      {API_VENDORS.map((vendor) => {
                        const cfg = apiProviders[vendor.id];
                        const st = apiProviderStatus[vendor.id];
                        const isSelected = selectedVendor === vendor.id;
                        const isClearing = cfg.api_key === API_KEY_CLEAR_SENTINEL;
                        const hasKey =
                          !isClearing &&
                          (cfg.api_key.trim().length > 0 ||
                            Boolean(st?.configured));
                        const isReady = cfg.enabled && hasKey;
                        const badgeText = isReady
                          ? t("settings.apiStatusReady")
                          : st?.source.startsWith("env:") && !isClearing
                            ? t("settings.apiStatusEnv")
                            : !cfg.enabled
                              ? t("settings.apiStatusDisabled")
                              : t("settings.apiStatusMissing");
                        return (
                          <Button
                            key={vendor.id}
                            type="button"
                            variant="outline"
                            data-testid={`api-vendor-tab-${vendor.id}`}
                            onClick={() => setSelectedVendor(vendor.id)}
                            className={cn(
                              "flex h-auto flex-col items-start gap-1.5 rounded-lg p-2.5 text-left transition-colors",
                              isSelected
                                ? "border-border-strong bg-bg-elevated ring-1 ring-ring/40"
                                : "border-border bg-bg-base/40 hover:bg-bg-elevated/60",
                            )}
                          >
                            <div className="flex w-full items-center justify-between gap-1">
                              <span className="truncate text-xs font-semibold text-fg">
                                {vendor.name}
                              </span>
                              <span
                                className={cn(
                                  "h-2 w-2 shrink-0 rounded-full",
                                  isReady
                                    ? "bg-status-ok"
                                    : hasKey
                                      ? "bg-status-warn"
                                      : "bg-border-strong",
                                )}
                              />
                            </div>
                            <span className="text-[10px] font-normal text-fg-muted">
                              {badgeText}
                            </span>
                          </Button>
                        );
                      })}
                    </div>

                    {/* Focused Single-Vendor Configuration Card */}
                    {(() => {
                      const vendor =
                        API_VENDORS.find((v) => v.id === selectedVendor) ??
                        API_VENDORS[0];
                      const cfg = apiProviders[vendor.id];
                      const st = apiProviderStatus[vendor.id];
                      const isClearing = cfg.api_key === API_KEY_CLEAR_SENTINEL;
                      const isCustomModel =
                        customModelMode[vendor.id] ||
                        (cfg.model.trim().length > 0 &&
                          !vendor.models.includes(cfg.model));
                      const showKey = Boolean(showKeyMap[vendor.id]);
                      const hasSavedKey =
                        !isClearing &&
                        st?.source === "saved" &&
                        Boolean(st?.key_hint);
                      const hasEnvKey =
                        !isClearing &&
                        Boolean(st?.source.startsWith("env:"));
                      const testRes = testResults[vendor.id];
                      const keyPlaceholder = isClearing
                        ? t("settings.apiKeyCleared")
                        : hasSavedKey
                          ? t("settings.apiKeySavedHint", {
                              hint: st?.key_hint ?? "",
                            })
                          : hasEnvKey
                            ? t("settings.apiKeyEnvHint", {
                                env: st?.source.slice(4) ?? vendor.envVar,
                              })
                            : t("settings.apiKeyPlaceholder");

                      return (
                        <Card
                          data-testid={`api-vendor-card-${vendor.id}`}
                          className="flex flex-col gap-4 border-border bg-card p-4"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-2">
                              <span className="text-sm font-semibold text-fg">
                                {vendor.name} API
                              </span>
                              <Badge
                                variant="neutral"
                                className="font-mono text-[10px]"
                              >
                                {vendor.envVar}
                              </Badge>
                            </div>
                            <div className="flex items-center gap-2">
                              <span className="text-[11px] text-fg-muted">
                                {t("settings.apiEnableLabel")}
                              </span>
                              <Switch
                                checked={cfg.enabled}
                                disabled={!canEditServerFields}
                                data-testid={`api-vendor-enable-${vendor.id}`}
                                onCheckedChange={(checked) =>
                                  updateApiVendor(vendor.id, {
                                    enabled: checked,
                                  })
                                }
                                aria-label={`${vendor.name} ${t("settings.apiEnableLabel")}`}
                              />
                            </div>
                          </div>

                          <div className="grid grid-cols-1 gap-3 min-[560px]:grid-cols-2">
                            <div className="flex flex-col gap-1.5">
                              <label className="text-[11px] font-medium text-fg-muted">
                                {t("settings.apiModelLabel")}
                              </label>
                              <Select
                                value={
                                  isCustomModel
                                    ? CUSTOM_MODEL_VALUE
                                    : cfg.model || vendor.defaultModel
                                }
                                disabled={!canEditServerFields}
                                onValueChange={(v) => {
                                  if (v === CUSTOM_MODEL_VALUE) {
                                    setCustomModelMode((prev) => ({
                                      ...prev,
                                      [vendor.id]: true,
                                    }));
                                  } else {
                                    setCustomModelMode((prev) => ({
                                      ...prev,
                                      [vendor.id]: false,
                                    }));
                                    updateApiVendor(vendor.id, { model: v });
                                  }
                                }}
                              >
                                <SelectTrigger className="h-8 text-xs font-mono">
                                  <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                  {vendor.models.map((m) => (
                                    <SelectItem
                                      key={m}
                                      value={m}
                                      className="font-mono text-xs"
                                    >
                                      {m}
                                    </SelectItem>
                                  ))}
                                  <SelectItem value={CUSTOM_MODEL_VALUE}>
                                    {t("settings.apiModelCustom")}
                                  </SelectItem>
                                </SelectContent>
                              </Select>
                              {isCustomModel && (
                                <Input
                                  value={cfg.model}
                                  disabled={!canEditServerFields}
                                  onChange={(e) =>
                                    updateApiVendor(vendor.id, {
                                      model: e.target.value,
                                    })
                                  }
                                  placeholder={t(
                                    "settings.apiModelCustomPlaceholder",
                                  )}
                                  className="h-8 font-mono text-[11px]"
                                />
                              )}
                            </div>

                            <div className="flex flex-col gap-1.5">
                              <label className="text-[11px] font-medium text-fg-muted">
                                {t("settings.apiThinkingLabel")}
                              </label>
                              <ToggleGroup
                                type="single"
                                value={cfg.reasoning_effort || "medium"}
                                onValueChange={(v) => {
                                  if (!v) return;
                                  updateApiVendor(vendor.id, {
                                    reasoning_effort: v as ReasoningEffort,
                                  });
                                }}
                                disabled={!canEditServerFields}
                                className="h-8 w-full justify-between"
                              >
                                {(
                                  [
                                    ["off", "settings.apiThinkingOff"],
                                    ["low", "settings.apiThinkingLow"],
                                    ["medium", "settings.apiThinkingMedium"],
                                    ["high", "settings.apiThinkingHigh"],
                                  ] as const
                                ).map(([val, key]) => (
                                  <ToggleGroupItem
                                    key={val}
                                    value={val}
                                    className="flex-1 px-2 text-[11px] data-[state=on]:border-border-strong data-[state=on]:bg-bg-elevated data-[state=on]:text-fg"
                                  >
                                    {t(key)}
                                  </ToggleGroupItem>
                                ))}
                              </ToggleGroup>
                            </div>
                          </div>

                          <div className="flex flex-col gap-1.5">
                            <label className="text-[11px] font-medium text-fg-muted">
                              {t("settings.apiKeyLabel")}
                            </label>
                            <div className="flex items-center gap-1.5">
                              <Input
                                type={showKey ? "text" : "password"}
                                autoComplete="off"
                                disabled={!canEditServerFields}
                                data-testid={`api-vendor-key-${vendor.id}`}
                                value={isClearing ? "" : cfg.api_key}
                                onChange={(e) =>
                                  updateApiVendor(vendor.id, {
                                    api_key: e.target.value,
                                  })
                                }
                                placeholder={keyPlaceholder}
                                className="h-8 flex-1 font-mono text-[11px]"
                              />
                              <Tip
                                label={t(
                                  showKey
                                    ? "settings.apiKeyHide"
                                    : "settings.apiKeyShow",
                                )}
                                side="top"
                              >
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="icon-sm"
                                  className="h-8 w-8 shrink-0"
                                  onClick={() =>
                                    setShowKeyMap((prev) => ({
                                      ...prev,
                                      [vendor.id]: !showKey,
                                    }))
                                  }
                                  aria-label={t(
                                    showKey
                                      ? "settings.apiKeyHide"
                                      : "settings.apiKeyShow",
                                  )}
                                >
                                  {showKey ? (
                                    <EyeSlash className="h-3.5 w-3.5" />
                                  ) : (
                                    <Eye className="h-3.5 w-3.5" />
                                  )}
                                </Button>
                              </Tip>
                              {(hasSavedKey ||
                                (!isClearing && cfg.api_key.length > 0)) && (
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="sm"
                                  disabled={!canEditServerFields}
                                  className="h-8 shrink-0 px-2 text-[11px]"
                                  onClick={() =>
                                    updateApiVendor(vendor.id, {
                                      api_key: hasSavedKey
                                        ? API_KEY_CLEAR_SENTINEL
                                        : "",
                                    })
                                  }
                                >
                                  {t("settings.apiKeyClear")}
                                </Button>
                              )}
                            </div>
                          </div>

                          <div className="flex flex-col gap-1.5">
                            <label className="text-[11px] font-medium text-fg-muted">
                              {t("settings.apiBaseUrlLabel")}
                            </label>
                            <Input
                              disabled={!canEditServerFields}
                              value={cfg.base_url}
                              onChange={(e) =>
                                updateApiVendor(vendor.id, {
                                  base_url: e.target.value,
                                })
                              }
                              placeholder={
                                st?.default_base_url ||
                                t("settings.apiBaseUrlLabel")
                              }
                              className="h-8 font-mono text-[11px]"
                            />
                          </div>

                          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3">
                            <div className="flex min-w-0 items-center gap-2">
                              <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                disabled={!hasToken || testingVendor === vendor.id}
                                data-testid={`api-vendor-test-${vendor.id}`}
                                onClick={() => void handleTestApiVendor(vendor)}
                              >
                                {testingVendor === vendor.id ? (
                                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                                ) : (
                                  <PlugCharging className="h-3.5 w-3.5" />
                                )}
                                {testingVendor === vendor.id
                                  ? t("settings.apiTesting")
                                  : t("settings.apiTestConnection")}
                              </Button>
                              {testRes && (
                                <Badge
                                  variant={testRes.ok ? "ok" : "warn"}
                                  className="max-w-[260px] truncate text-[10px]"
                                >
                                  {testRes.ok
                                    ? t("settings.apiTestOk", {
                                        ms: testRes.latency_ms,
                                      })
                                    : testRes.message ||
                                      t("settings.apiTestFailed")}
                                </Badge>
                              )}
                            </div>
                            <div className="flex items-center gap-2">
                              {!isDirty && (
                                <span className="text-[10px] text-fg-subtle">
                                  {t("settings.apiSecurityNote")}
                                </span>
                              )}
                              {isDirty && (
                                <Button variant="ghost" size="sm" disabled={saving} onClick={handleReset}>
                                  {t("settings.reset")}
                                </Button>
                              )}
                              <Button
                                variant={isDirty ? "default" : "secondary"}
                                size="sm"
                                disabled={!hasToken || saving || !isDirty}
                                onClick={() => void handleSave()}
                              >
                                {saving ? t("settings.saving") : t("settings.save")}
                              </Button>
                            </div>
                          </div>
                        </Card>
                      );
                    })()}
                  </TabsContent>

                  <TabsContent value="cli" className="mt-0 flex flex-col gap-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-semibold text-fg">
                          {t("settings.providersTitle")}
                        </span>
                        <Badge
                          variant="neutral"
                          className="font-mono text-[10px]"
                        >
                          {t("settings.providersDetected", {
                            ready: PROVIDER_CARDS.filter((p) =>
                              cliSet.has(p.id),
                            ).length,
                            total: PROVIDER_CARDS.length,
                          })}
                        </Badge>
                      </div>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!hasToken || redetecting}
                        onClick={() => void onRedetect()}
                      >
                        <ArrowsClockwise
                          className={cn(
                            "h-3.5 w-3.5",
                            redetecting && "animate-spin",
                          )}
                        />
                        {redetecting
                          ? t("settings.redetecting")
                          : t("settings.redetect")}
                      </Button>
                    </div>

                    <div
                      data-testid="provider-grid"
                      className="grid grid-cols-1 gap-3 min-[560px]:grid-cols-2"
                    >
                      {PROVIDER_CARDS.map((provider) => {
                        const available = cliSet.has(provider.id);
                        const binVal = (draft[provider.binKey] ?? "") as string;
                        const mcpVal = Boolean(draft[provider.mcpKey]);
                        return (
                          <Card
                            key={provider.id}
                            data-testid={`provider-card-${provider.id}`}
                            className={cn(
                              "flex flex-col gap-2.5 p-3 transition-colors",
                              available
                                ? "border-border-strong/70 bg-card"
                                : "border-border bg-bg-base/40",
                            )}
                          >
                            <div className="flex items-start justify-between gap-2">
                              <div className="min-w-0">
                                <div className="truncate text-xs font-semibold text-fg">
                                  {provider.name}
                                </div>
                                <div className="truncate text-[10px] text-fg-subtle">
                                  {provider.vendor}
                                </div>
                              </div>
                              <Badge
                                variant={available ? "ok" : "neutral"}
                                className="shrink-0 gap-1 px-1.5 py-0.5 text-[10px]"
                              >
                                {available ? (
                                  <Check className="h-3 w-3" weight="bold" />
                                ) : (
                                  <WarningCircle className="h-3 w-3" />
                                )}
                                {available
                                  ? t("settings.providerInstalled")
                                  : t("settings.providerMissing")}
                              </Badge>
                            </div>

                            <Input
                              id={`settings-${provider.id}-bin`}
                              value={binVal}
                              disabled={!canEditServerFields}
                              onChange={(e) =>
                                updateDraft(provider.binKey, e.target.value)
                              }
                              placeholder={t("settings.providerPathPlaceholder", {
                                bin: provider.defaultBin,
                              })}
                              className="h-8 font-mono text-[11px]"
                            />

                            <div className="flex items-center justify-between gap-2 pt-0.5">
                              <span className="truncate text-[11px] text-fg-muted">
                                {t("settings.providerKeepMcp")}
                              </span>
                              <Switch
                                checked={mcpVal}
                                disabled={!canEditServerFields}
                                onCheckedChange={(checked) =>
                                  patchInstant(provider.mcpKey, checked)
                                }
                                aria-label={`${provider.name} ${t("settings.providerKeepMcp")}`}
                              />
                            </div>
                          </Card>
                        );
                      })}
                    </div>
                  </TabsContent>
                </Tabs>
              </div>
            )}

            {tab === "network" && (
              <div className="flex flex-col gap-5">
                <SettingRow
                  label={t("settings.autoSystemProxy")}
                  description={t("settings.autoSystemProxyDesc")}
                >
                  <Switch
                    checked={draft.auto_system_proxy}
                    disabled={!canEditServerFields}
                    onCheckedChange={(checked) =>
                      patchInstant("auto_system_proxy", checked)
                    }
                    aria-label={t("settings.autoSystemProxy")}
                  />
                </SettingRow>

                <div className="grid grid-cols-1 gap-3 border-t border-border pt-5 min-[520px]:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-http-proxy"
                      className="font-mono text-[11px] font-medium text-fg-muted"
                    >
                      {t("settings.httpProxy")}
                    </label>
                    <Input
                      id="settings-http-proxy"
                      value={draft.http_proxy}
                      disabled={!canEditServerFields}
                      onChange={(e) =>
                        updateDraft("http_proxy", e.target.value)
                      }
                      placeholder={t("settings.proxyPlaceholder")}
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-https-proxy"
                      className="font-mono text-[11px] font-medium text-fg-muted"
                    >
                      {t("settings.httpsProxy")}
                    </label>
                    <Input
                      id="settings-https-proxy"
                      value={draft.https_proxy}
                      disabled={!canEditServerFields}
                      onChange={(e) =>
                        updateDraft("https_proxy", e.target.value)
                      }
                      placeholder={t("settings.proxyPlaceholder")}
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-all-proxy"
                      className="font-mono text-[11px] font-medium text-fg-muted"
                    >
                      {t("settings.allProxy")}
                    </label>
                    <Input
                      id="settings-all-proxy"
                      value={draft.all_proxy}
                      disabled={!canEditServerFields}
                      onChange={(e) => updateDraft("all_proxy", e.target.value)}
                      placeholder="socks5h://127.0.0.1:7890"
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-no-proxy"
                      className="font-mono text-[11px] font-medium text-fg-muted"
                    >
                      {t("settings.noProxy")}
                    </label>
                    <Input
                      id="settings-no-proxy"
                      value={draft.no_proxy}
                      disabled={!canEditServerFields}
                      onChange={(e) => updateDraft("no_proxy", e.target.value)}
                      placeholder={t("settings.noProxyPlaceholder")}
                      className="font-mono"
                    />
                  </div>
                </div>

                <div className="flex flex-col gap-1.5 rounded-lg border border-border bg-bg-base/50 p-3 text-[11px] font-mono text-fg-muted">
                  <div>CLI: {effectiveCliProxy}</div>
                  <div>API: {effectiveApiProxy}</div>
                </div>

                <div className="flex items-start gap-2.5 rounded-lg border border-status-ok/30 bg-status-ok-soft p-3 text-xs text-status-ok">
                  <ShieldCheck className="h-4 w-4 shrink-0 mt-0.5" />
                  <span className="leading-relaxed">
                    {t("settings.offlineProxyNote")}
                  </span>
                </div>
              </div>
            )}

            {tab === "sandbox" && (
              <div className="flex flex-col gap-5">
                <SettingRow
                  label={t("settings.defaultSandbox")}
                  description={t("settings.defaultSandboxDesc")}
                >
                  <div className="w-full min-[520px]:w-[160px]">
                    <Select
                      value={draft.default_sandbox_tier}
                      disabled={!canEditServerFields}
                      onValueChange={(v) => {
                        const nextTier = v as SandboxChoice;
                        if (
                          draft.default_sandbox_tier === "native" &&
                          nextTier === "local"
                        ) {
                          setPendingSandboxDowngrade(true);
                          return;
                        }
                        patchInstant("default_sandbox_tier", nextTier);
                      }}
                    >
                      <SelectTrigger aria-label={t("settings.defaultSandbox")}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="native">
                          {t("settings.sandboxNativeHonest")}
                        </SelectItem>
                        <SelectItem value="local">
                          {t("settings.sandboxLocalHonest")}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                </SettingRow>

                <SettingRow
                  label={t("settings.maxConcurrency")}
                  description={t("settings.maxConcurrencyDesc")}
                >
                  <div className="flex items-center gap-2">
                    <Button
                      variant="outline"
                      size="icon-sm"
                      disabled={
                        !canEditServerFields || draft.max_concurrency <= 1
                      }
                      onClick={() =>
                        updateDraft(
                          "max_concurrency",
                          Math.max(1, draft.max_concurrency - 1),
                        )
                      }
                      aria-label="-"
                    >
                      -
                    </Button>
                    <Input
                      type="number"
                      min={1}
                      max={8}
                      value={draft.max_concurrency}
                      disabled={!canEditServerFields}
                      onChange={(e) => {
                        const num = parseInt(e.target.value, 10);
                        if (Number.isFinite(num)) {
                          updateDraft(
                            "max_concurrency",
                            Math.min(8, Math.max(1, num)),
                          );
                        }
                      }}
                      className="w-16 text-center font-mono"
                      aria-label={t("settings.maxConcurrency")}
                    />
                    <Button
                      variant="outline"
                      size="icon-sm"
                      disabled={
                        !canEditServerFields || draft.max_concurrency >= 8
                      }
                      onClick={() =>
                        updateDraft(
                          "max_concurrency",
                          Math.min(8, draft.max_concurrency + 1),
                        )
                      }
                      aria-label="+"
                    >
                      +
                    </Button>
                  </div>
                </SettingRow>

                <div className="grid grid-cols-1 gap-3 border-t border-border pt-5 min-[520px]:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-verify-program"
                      className="text-xs font-medium text-fg"
                    >
                      {t("settings.defaultVerifyProgram")}
                    </label>
                    <Input
                      id="settings-verify-program"
                      value={draft.default_verify_program}
                      disabled={!canEditServerFields}
                      onChange={(e) =>
                        updateDraft("default_verify_program", e.target.value)
                      }
                      placeholder={t("settings.verifyProgramPlaceholder")}
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label
                      htmlFor="settings-verify-args"
                      className="text-xs font-medium text-fg"
                    >
                      {t("settings.defaultVerifyArgs")}
                    </label>
                    <Input
                      id="settings-verify-args"
                      value={verifyArgsText}
                      disabled={!canEditServerFields}
                      onChange={(e) => setVerifyArgsText(e.target.value)}
                      placeholder={t("settings.verifyArgsPlaceholder")}
                      className="font-mono"
                    />
                  </div>
                </div>

                {/* Read-only Kernel Safety Locks */}
                <div className="flex flex-col gap-2.5 rounded-lg border border-border-strong bg-bg-base/70 p-4">
                  <div className="flex items-center gap-2">
                    <Lock className="h-3.5 w-3.5 text-fg-muted shrink-0" />
                    <div className="text-xs font-semibold text-fg">
                      {t("settings.kernelLocksTitle")}
                    </div>
                  </div>
                  <div className="text-[11px] text-fg-muted">
                    {t("settings.kernelLocksDesc")}
                  </div>
                  <div className="mt-1 flex flex-col gap-1.5">
                    <LockLine
                      label={t("settings.lockUntrusted", {
                        tier:
                          locks.untrusted_min_sandbox.toLowerCase() === "native"
                            ? "Native"
                            : locks.untrusted_min_sandbox,
                      })}
                      active
                    />
                    <LockLine
                      label={t("settings.lockZeroVerify")}
                      active={locks.zero_verify_merge_forbidden}
                    />
                    <LockLine
                      label={t("settings.lockOfflineVerify")}
                      active={locks.offline_verify_no_proxy}
                    />
                  </div>
                </div>
              </div>
            )}

            {tab === "workflows" && (
              <div className="flex flex-col gap-4">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p className="max-w-md text-xs text-fg-muted leading-relaxed">
                    {t("settings.workflowsDesc")}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!canEditServerFields}
                    onClick={handleAddWorkflow}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t("settings.newWorkflow")}
                  </Button>
                </div>

                {draft.workflows.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border bg-bg-base/50 p-6 text-center text-xs text-fg-subtle">
                    {t("settings.noWorkflows")}
                  </div>
                ) : (
                  <div className="flex flex-col gap-2.5">
                    {draft.workflows.map((wf) => {
                      const isEditing = editingWorkflowId === wf.id;
                      const modeLabel =
                        wf.mode === "compare"
                          ? t("settings.modeCompare")
                          : wf.mode === "fullstack_dag"
                            ? t("settings.modeFullstackDag")
                            : t("settings.modeSingle");
                      return (
                        <div
                          key={wf.id}
                          className="rounded-lg border border-border bg-bg-base/60 p-3.5 flex flex-col gap-3"
                        >
                          <div className="flex items-start justify-between gap-3">
                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span className="text-xs font-semibold text-fg truncate">
                                  {wf.name}
                                </span>
                                <Badge variant="neutral">{modeLabel}</Badge>
                                <Badge variant="neutral">
                                  {translateDriver(t, wf.driver)}
                                </Badge>
                                {wf.auto_review && (
                                  <Badge variant="accent">
                                    {t("composer.autoReviewBadge")}
                                  </Badge>
                                )}
                                {wf.builtin && (
                                  <Badge variant="info">
                                    {t("settings.builtin")}
                                  </Badge>
                                )}
                              </div>
                              {wf.description && (
                                <p className="mt-1 text-[11px] text-fg-muted break-words">
                                  {wf.description}
                                </p>
                              )}
                            </div>
                            <div className="flex items-center gap-1.5 shrink-0">
                              <Button
                                variant="ghost"
                                size="icon-sm"
                                disabled={!canEditServerFields}
                                onClick={() =>
                                  setEditingWorkflowId(
                                    isEditing ? null : wf.id,
                                  )
                                }
                                aria-label={t("common.edit")}
                              >
                                <PencilSimple className="h-3.5 w-3.5" />
                              </Button>
                              {!wf.builtin && (
                                <Button
                                  variant="ghost"
                                  size="icon-sm"
                                  disabled={!canEditServerFields}
                                  onClick={() => deleteWorkflow(wf.id)}
                                  aria-label={t("common.delete")}
                                >
                                  <Trash className="h-3.5 w-3.5 text-status-danger" />
                                </Button>
                              )}
                              <Switch
                                checked={wf.enabled}
                                disabled={!canEditServerFields}
                                onCheckedChange={(checked) =>
                                  updateWorkflow(wf.id, { enabled: checked })
                                }
                                aria-label={wf.name}
                              />
                            </div>
                          </div>

                          <AnimatePresence initial={false}>
                          {isEditing && (
                            <motion.div
                              key={`wf-edit-${wf.id}`}
                              initial={{ height: 0, opacity: 0 }}
                              animate={{ height: "auto", opacity: 1 }}
                              exit={{ height: 0, opacity: 0 }}
                              transition={COLLAPSE_TRANSITION}
                              className="overflow-hidden"
                            >
                            <div className="flex flex-col gap-3 border-t border-border px-1.5 pb-1.5 pt-3">
                              <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfName")}
                                  </label>
                                  <Input
                                    value={wf.name}
                                    onChange={(e) =>
                                      updateWorkflow(wf.id, {
                                        name: e.target.value,
                                      })
                                    }
                                  />
                                </div>
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfDescription")}
                                  </label>
                                  <Input
                                    value={wf.description}
                                    onChange={(e) =>
                                      updateWorkflow(wf.id, {
                                        description: e.target.value,
                                      })
                                    }
                                  />
                                </div>
                              </div>

                              <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfMode")}
                                  </label>
                                  <Select
                                    value={wf.mode}
                                    onValueChange={(v) =>
                                      updateWorkflow(wf.id, {
                                        mode: v as WorkflowMode,
                                      })
                                    }
                                  >
                                    <SelectTrigger>
                                      <SelectValue />
                                    </SelectTrigger>
                                    <SelectContent>
                                      <SelectItem value="single">
                                        {t("settings.modeSingle")}
                                      </SelectItem>
                                      <SelectItem value="compare">
                                        {t("settings.modeCompare")}
                                      </SelectItem>
                                      <SelectItem value="fullstack_dag">
                                        {t("settings.modeFullstackDag")}
                                      </SelectItem>
                                    </SelectContent>
                                  </Select>
                                </div>
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfDriver")}
                                  </label>
                                  <DriverSelect
                                    value={wf.driver}
                                    installedClis={installedClis}
                                    readyApiProviders={readyApiProviders}
                                    includeCompare
                                    onValueChange={(v) =>
                                      updateWorkflow(wf.id, {
                                        driver: v as DriverChoice,
                                      })
                                    }
                                  />
                                </div>
                              </div>

                              <div className="flex items-center justify-between gap-2 rounded-md border border-border bg-bg-surface px-3 py-2">
                                <span className="text-xs text-fg">
                                  {t("settings.wfAutoReview")}
                                </span>
                                <Switch
                                  checked={wf.auto_review}
                                  onCheckedChange={(checked) =>
                                    updateWorkflow(wf.id, {
                                      auto_review: checked,
                                    })
                                  }
                                />
                              </div>

                              <div className="flex flex-col gap-1">
                                <label className="text-[11px] font-medium text-fg-muted">
                                  {t("settings.wfPromptPrefix")}
                                </label>
                                <Textarea
                                  rows={2}
                                  value={wf.prompt_prefix}
                                  onChange={(e) =>
                                    updateWorkflow(wf.id, {
                                      prompt_prefix: e.target.value,
                                    })
                                  }
                                />
                              </div>

                              {wf.mode === "fullstack_dag" && (
                                <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                  <div className="flex flex-col gap-1">
                                    <label className="text-[11px] font-medium text-fg-muted">
                                      {t("settings.wfSecondTitle")}
                                    </label>
                                    <Input
                                      value={wf.second_stage_title}
                                      onChange={(e) =>
                                        updateWorkflow(wf.id, {
                                          second_stage_title: e.target.value,
                                        })
                                      }
                                    />
                                  </div>
                                  <div className="flex flex-col gap-1">
                                    <label className="text-[11px] font-medium text-fg-muted">
                                      {t("settings.wfSecondPrefix")}
                                    </label>
                                    <Input
                                      value={wf.second_stage_prompt_prefix}
                                      onChange={(e) =>
                                        updateWorkflow(wf.id, {
                                          second_stage_prompt_prefix:
                                            e.target.value,
                                        })
                                      }
                                    />
                                  </div>
                                </div>
                              )}

                              <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfVerifyProgram")}
                                  </label>
                                  <Input
                                    value={wf.verify_program}
                                    onChange={(e) =>
                                      updateWorkflow(wf.id, {
                                        verify_program: e.target.value,
                                      })
                                    }
                                    placeholder={t(
                                      "settings.verifyProgramPlaceholder",
                                    )}
                                    className="font-mono"
                                  />
                                </div>
                                <div className="flex flex-col gap-1">
                                  <label className="text-[11px] font-medium text-fg-muted">
                                    {t("settings.wfVerifyArgs")}
                                  </label>
                                  <Input
                                    value={wfArgsDraft[wf.id] ?? ""}
                                    onChange={(e) =>
                                      setWfArgsDraft((prev) => ({
                                        ...prev,
                                        [wf.id]: e.target.value,
                                      }))
                                    }
                                    placeholder={t(
                                      "settings.verifyArgsPlaceholder",
                                    )}
                                    className="font-mono"
                                  />
                                </div>
                              </div>

                              <div className="flex items-center justify-end gap-1.5">
                                {isDirty && (
                                  <Button variant="ghost" size="sm" disabled={saving} onClick={handleReset}>
                                    {t("settings.reset")}
                                  </Button>
                                )}
                                <Button
                                  variant={isDirty ? "default" : "secondary"}
                                  size="sm"
                                  disabled={saving}
                                  onClick={() => {
                                    if (isDirty) void handleSave();
                                    else setEditingWorkflowId(null);
                                  }}
                                >
                                  {isDirty ? t("settings.save") : t("settings.wfDone")}
                                </Button>
                              </div>
                            </div>
                            </motion.div>
                          )}
                          </AnimatePresence>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
            {tab === "team" && (() => {
              const avatarTarget = avatarEditingBotId
                ? draftBots.find((b) => b.id === avatarEditingBotId) ?? null
                : null;
              if (avatarTarget) {
                return (
                  <AvatarStudioPanel
                    key={avatarTarget.id}
                    botName={avatarTarget.name}
                    initialAvatar={avatarTarget.avatar}
                    saving={saving}
                    uploading={uploading}
                    canUpload={hasToken && canEditServerFields}
                    saveLabel={t("avatarStudio.useAvatar")}
                    onUploadCustom={uploadAvatarFile}
                    onSave={(nextAvatar) => {
                      updateBot(avatarTarget.id, { avatar: nextAvatar });
                      setAvatarEditingBotId(null);
                    }}
                    onCancel={() => setAvatarEditingBotId(null)}
                  />
                );
              }
              return (
              <div className="flex flex-col gap-4">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p className="max-w-md text-xs leading-relaxed text-fg-muted">
                    {t("settings.teamDesc")}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!canEditServerFields}
                    onClick={() => {
                      if (isDirty) {
                        setPendingAction("createBot");
                        setConfirmDiscardOpen(true);
                        return;
                      }
                      onOpenChange(false);
                      onRequestCreateBot?.();
                    }}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t("settings.addBot")}
                  </Button>
                </div>

                {getInstalledRealProviders(installedClis, readyApiProviders)
                  .length === 0 && (
                  <Alert
                    variant="warn"
                    className="flex flex-wrap items-center justify-between gap-2 py-2.5"
                  >
                    <AlertDescription className="flex min-w-0 flex-1 items-center gap-2 text-xs">
                      <WarningCircle className="h-4 w-4 shrink-0" />
                      <span>{t("provider.noneInstalledDesc")}</span>
                    </AlertDescription>
                    <Button
                      variant="outline"
                      size="sm"
                      type="button"
                      onClick={() => setTab("models")}
                      className="h-7 shrink-0 text-[11px]"
                    >
                      {t("provider.configureBtn")}
                    </Button>
                  </Alert>
                )}

                {draftBots.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border bg-bg-base/50 p-6 text-center text-xs text-fg-subtle">
                    {t("settings.noBots")}
                  </div>
                ) : (
                  <div className="flex flex-col gap-2.5">
                    {draftBots.map((bot) => {
                      const isEditing = editingBotId === bot.id;
                      return (
                        <div
                          key={bot.id}
                          className="flex flex-col gap-3 rounded-lg border border-border bg-bg-base/60 p-3.5"
                        >
                          <div className="flex items-start justify-between gap-3">
                            <div className="flex min-w-0 flex-1 items-center gap-2.5">
                              <Tip label={t("avatarStudio.clickToEdit")} side="top">
                                <Button
                                  data-no-press-scale
                                  variant="ghost"
                                  type="button"
                                  disabled={!canEditServerFields}
                                  onClick={() => setAvatarEditingBotId(bot.id)}
                                  aria-label={t("avatarStudio.clickToEdit")}
                                  className="group/av relative h-9 w-9 shrink-0 rounded-xl p-0 hover:bg-transparent"
                                >
                                  <BotAvatar
                                    avatar={bot.avatar}
                                    size={36}
                                    label={bot.name}
                                  />
                                  <span className="pointer-events-none absolute inset-0 flex items-center justify-center rounded-xl bg-black/55 text-white opacity-0 transition-opacity group-hover/av:opacity-100">
                                    <PencilSimple className="h-3.5 w-3.5" />
                                  </span>
                                </Button>
                              </Tip>
                              <div className="min-w-0 flex-1">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="truncate text-xs font-semibold text-fg">
                                    {bot.name}
                                  </span>
                                  <Badge variant="neutral">{bot.role}</Badge>
                                  <Badge variant="neutral">
                                    {translateDriver(t, bot.driver)}
                                  </Badge>
                                  {!isBotProviderAvailable(
                                    bot.driver,
                                    installedClis,
                                    readyApiProviders,
                                  ) && (
                                    <Badge variant="warn">
                                      {t("provider.missingBadge")}
                                    </Badge>
                                  )}
                                  {bot.builtin && (
                                    <Badge variant="info">
                                      {t("settings.botBuiltin")}
                                    </Badge>
                                  )}
                                </div>
                                {bot.persona_prompt && (
                                  <p className="mt-1 truncate text-[11px] text-fg-muted">
                                    {bot.persona_prompt}
                                  </p>
                                )}
                              </div>
                            </div>

                            <div className="flex shrink-0 items-center gap-1.5">
                              <Button
                                variant="ghost"
                                size="icon-sm"
                                disabled={!canEditServerFields}
                                onClick={() =>
                                  setEditingBotId(isEditing ? null : bot.id)
                                }
                                aria-label={t("common.edit")}
                              >
                                <PencilSimple className="h-3.5 w-3.5" />
                              </Button>
                              <Button
                                variant="ghost"
                                size="icon-sm"
                                disabled={!canEditServerFields}
                                onClick={() => deleteBot(bot.id)}
                                aria-label={t("common.delete")}
                              >
                                <Trash className="h-3.5 w-3.5 text-status-danger" />
                              </Button>
                              <Switch
                                checked={bot.enabled}
                                disabled={!canEditServerFields}
                                onCheckedChange={(checked) =>
                                  updateBot(bot.id, { enabled: checked })
                                }
                                aria-label={bot.name}
                              />
                            </div>
                          </div>

                          <AnimatePresence initial={false}>
                            {isEditing && (
                              <motion.div
                                key={`bot-edit-${bot.id}`}
                                initial={{ height: 0, opacity: 0 }}
                                animate={{ height: "auto", opacity: 1 }}
                                exit={{ height: 0, opacity: 0 }}
                                transition={COLLAPSE_TRANSITION}
                                className="overflow-hidden"
                              >
                                <div className="flex flex-col gap-3 border-t border-border px-1.5 pb-1.5 pt-3">
                                  <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                    <div className="flex flex-col gap-1">
                                      <label className="text-[11px] font-medium text-fg-muted">
                                        {t("settings.botName")}
                                      </label>
                                      <Input
                                        value={bot.name}
                                        onChange={(e) =>
                                          updateBot(bot.id, {
                                            name: e.target.value,
                                          })
                                        }
                                      />
                                    </div>
                                    <div className="flex flex-col gap-1">
                                      <label className="text-[11px] font-medium text-fg-muted">
                                        {t("settings.botRole")}
                                      </label>
                                      <Input
                                        value={bot.role}
                                        onChange={(e) =>
                                          updateBot(bot.id, {
                                            role: e.target.value,
                                          })
                                        }
                                      />
                                    </div>
                                  </div>

                                  <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                    <div className="flex flex-col gap-1">
                                      <label className="text-[11px] font-medium text-fg-muted">
                                        {t("settings.botDriver")}
                                      </label>
                                      <Select
                                        value={bot.driver}
                                        onValueChange={(v) => {
                                          const nextDrv = v as DriverChoice;
                                          updateBot(
                                            bot.id,
                                            nextDrv !== bot.driver
                                              ? {
                                                  driver: nextDrv,
                                                  model_override: "",
                                                  reasoning_effort: "",
                                                  soft_context_budget: null,
                                                }
                                              : { driver: nextDrv },
                                          );
                                        }}
                                      >
                                        <SelectTrigger>
                                          <SelectValue />
                                        </SelectTrigger>
                                        <SelectContent>
                                          <SelectGroup>
                                            <SelectLabel>
                                              {t("settings.groupCli")}
                                            </SelectLabel>
                                            {CLI_PROVIDER_IDS.map((id) => (
                                              <SelectItem key={id} value={id}>
                                                {translateDriver(t, id)}
                                              </SelectItem>
                                            ))}
                                          </SelectGroup>
                                          <SelectGroup>
                                            <SelectLabel>
                                              {t("settings.groupApi")}
                                            </SelectLabel>
                                            {API_PROVIDER_IDS.map((id) => (
                                              <SelectItem key={id} value={id}>
                                                {translateDriver(t, id)}
                                              </SelectItem>
                                            ))}
                                          </SelectGroup>
                                        </SelectContent>
                                      </Select>
                                    </div>
                                    <div className="flex flex-col gap-1">
                                      <label className="text-[11px] font-medium text-fg-muted">
                                        {t("settings.botSandbox")}
                                      </label>
                                      <Select
                                        value={bot.sandbox_tier}
                                        onValueChange={(v) =>
                                          updateBot(bot.id, {
                                            sandbox_tier: v as SandboxChoice,
                                          })
                                        }
                                      >
                                        <SelectTrigger>
                                          <SelectValue />
                                        </SelectTrigger>
                                        <SelectContent>
                                          <SelectItem value="native">
                                            {t("composer.sandboxNative")}
                                          </SelectItem>
                                          <SelectItem value="local">
                                            {t("composer.sandboxLocal")}
                                          </SelectItem>
                                        </SelectContent>
                                      </Select>
                                    </div>
                                  </div>

                                  {bot.driver !== "mock" && (() => {
                                    const providerDefaultModel =
                                      bot.driver === "openai_api"
                                        ? apiProviders.openai?.model
                                        : bot.driver === "anthropic_api"
                                          ? apiProviders.anthropic?.model
                                          : bot.driver === "gemini_api"
                                            ? apiProviders.gemini?.model
                                            : bot.driver === "deepseek_api"
                                              ? apiProviders.deepseek?.model
                                              : "";
                                    const effectiveModel =
                                      bot.model_override?.trim() ||
                                      providerDefaultModel ||
                                      "";
                                    const physicalWindow =
                                      resolveModelContextWindow(
                                        bot.driver,
                                        effectiveModel,
                                      );
                                    const allowedSoftOpts =
                                      SOFT_CONTEXT_BUDGET_OPTIONS.filter(
                                        (n) => n < physicalWindow,
                                      );
                                    const softSelectValue =
                                      bot.soft_context_budget &&
                                      bot.soft_context_budget < physicalWindow
                                        ? String(bot.soft_context_budget)
                                        : "__auto__";
                                    const showEffort =
                                      driverSupportsReasoningEffort(bot.driver);
                                    return (
                                      <div
                                        className={cn(
                                          "grid grid-cols-1 gap-3",
                                          showEffort
                                            ? "min-[520px]:grid-cols-3"
                                            : "min-[520px]:grid-cols-2",
                                        )}
                                      >
                                        <div className="flex flex-col gap-1">
                                          <label className="text-[11px] font-medium text-fg-muted">
                                            {t("settings.botModelOverride")}
                                          </label>
                                          <BotModelPicker
                                            driver={bot.driver}
                                            value={bot.model_override ?? ""}
                                            onChange={(nextModel) =>
                                              updateBot(bot.id, {
                                                model_override: nextModel,
                                              })
                                            }
                                          />
                                        </div>
                                        {showEffort && (
                                          <div className="flex flex-col gap-1">
                                            <label className="text-[11px] font-medium text-fg-muted">
                                              {t(
                                                "settings.botThinkingOverride",
                                              )}
                                            </label>
                                            <Select
                                              value={
                                                bot.reasoning_effort ||
                                                "__inherit__"
                                              }
                                              onValueChange={(v) =>
                                                updateBot(bot.id, {
                                                  reasoning_effort:
                                                    v === "__inherit__"
                                                      ? ""
                                                      : (v as ReasoningEffort),
                                                })
                                              }
                                            >
                                              <SelectTrigger className="h-8 text-xs">
                                                <SelectValue />
                                              </SelectTrigger>
                                              <SelectContent>
                                                <SelectItem value="__inherit__">
                                                  {t(
                                                    "settings.apiThinkingInherit",
                                                  )}
                                                </SelectItem>
                                                {driverSupportsOffReasoning(
                                                  bot.driver,
                                                ) && (
                                                  <SelectItem value="off">
                                                    {t(
                                                      "settings.apiThinkingOff",
                                                    )}
                                                  </SelectItem>
                                                )}
                                                <SelectItem value="low">
                                                  {t("settings.apiThinkingLow")}
                                                </SelectItem>
                                                <SelectItem value="medium">
                                                  {t(
                                                    "settings.apiThinkingMedium",
                                                  )}
                                                </SelectItem>
                                                <SelectItem value="high">
                                                  {t(
                                                    "settings.apiThinkingHigh",
                                                  )}
                                                </SelectItem>
                                              </SelectContent>
                                            </Select>
                                          </div>
                                        )}
                                        <div className="flex flex-col gap-1">
                                          <label className="text-[11px] font-medium text-fg-muted">
                                            {t("settings.botSoftContextBudget")}
                                          </label>
                                          <Select
                                            value={softSelectValue}
                                            onValueChange={(v) =>
                                              updateBot(bot.id, {
                                                soft_context_budget:
                                                  v === "__auto__"
                                                    ? null
                                                    : Number(v),
                                              })
                                            }
                                          >
                                            <SelectTrigger className="h-8 text-xs">
                                              <SelectValue />
                                            </SelectTrigger>
                                            <SelectContent>
                                              <SelectItem value="__auto__">
                                                {t(
                                                  "settings.botSoftContextAuto",
                                                  {
                                                    limit:
                                                      formatContextK(
                                                        physicalWindow,
                                                      ),
                                                  },
                                                )}
                                              </SelectItem>
                                              {allowedSoftOpts.map((n) => (
                                                <SelectItem
                                                  key={n}
                                                  value={String(n)}
                                                >
                                                  {formatContextK(n)}
                                                </SelectItem>
                                              ))}
                                            </SelectContent>
                                          </Select>
                                        </div>
                                      </div>
                                    );
                                  })()}

                                  <div className="flex flex-col gap-1">
                                    <label className="text-[11px] font-medium text-fg-muted">
                                      {t("settings.botDefaultRepo")}
                                    </label>
                                    <Select
                                      value={
                                        bot.default_repo_path &&
                                        bot.default_repo_path.trim().length > 0
                                          ? bot.default_repo_path
                                          : "__none__"
                                      }
                                      onValueChange={(v) =>
                                        updateBot(bot.id, {
                                          default_repo_path:
                                            v === "__none__" ? null : v,
                                        })
                                      }
                                    >
                                      <SelectTrigger>
                                        <SelectValue />
                                      </SelectTrigger>
                                      <SelectContent>
                                        <SelectItem value="__none__">
                                          {t("settings.botDefaultRepoNone")}
                                        </SelectItem>
                                        {projects.map((proj) => (
                                          <SelectItem
                                            key={proj.repo_path}
                                            value={proj.repo_path}
                                          >
                                            {proj.name}
                                          </SelectItem>
                                        ))}
                                        {bot.default_repo_path &&
                                          !projects.some(
                                            (p) =>
                                              p.repo_path ===
                                              bot.default_repo_path,
                                          ) && (
                                            <SelectItem
                                              value={bot.default_repo_path}
                                            >
                                              {bot.default_repo_path}
                                            </SelectItem>
                                          )}
                                      </SelectContent>
                                    </Select>
                                  </div>

                                  <div className="flex flex-col gap-1">
                                    <label className="text-[11px] font-medium text-fg-muted">
                                      {t("settings.botPersona")}
                                    </label>
                                    <Textarea
                                      rows={2}
                                      value={bot.persona_prompt}
                                      onChange={(e) =>
                                        updateBot(bot.id, {
                                          persona_prompt: e.target.value,
                                        })
                                      }
                                      placeholder={t(
                                        "settings.botPersonaPlaceholder",
                                      )}
                                    />
                                  </div>

                                  <div className="flex items-center justify-end gap-1.5">
                                    {isDirty && (
                                      <Button variant="ghost" size="sm" disabled={saving} onClick={handleReset}>
                                        {t("settings.reset")}
                                      </Button>
                                    )}
                                    <Button
                                      variant={isDirty ? "default" : "secondary"}
                                      size="sm"
                                      disabled={
                                        saving ||
                                        uploading ||
                                        (isDirty && anyBotModelInvalid)
                                      }
                                      onClick={() => {
                                        if (isDirty) void handleSave();
                                        else setEditingBotId(null);
                                      }}
                                    >
                                      {isDirty ? t("settings.save") : t("settings.wfDone")}
                                    </Button>
                                  </div>
                                </div>
                              </motion.div>
                            )}
                          </AnimatePresence>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
              );
            })()}
            </motion.div>
            </AnimatePresence>
          </div>
        </div>

        {/* Per-card inline Save/Undo replaces the global bottom bar (Fable 5.2 Ruling B). */}
      </DialogContent>
    </Dialog>

    <AlertDialog
      open={pendingSandboxDowngrade}
      onOpenChange={setPendingSandboxDowngrade}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("settings.sandboxDowngradeTitle")}</AlertDialogTitle>
          <AlertDialogDescription>
            {t("settings.sandboxLocalHonest")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <Button
            variant="danger"
            onClick={() => {
              setPendingSandboxDowngrade(false);
              patchInstant("default_sandbox_tier", "local");
            }}
          >
            {t("settings.sandboxDowngradeConfirm")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>

    <AlertDialog open={confirmDiscardOpen} onOpenChange={setConfirmDiscardOpen}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("settings.unsavedDialogTitle")}</AlertDialogTitle>
          <AlertDialogDescription>
            {t("settings.unsavedDialogDesc")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel onClick={() => setPendingAction(null)}>
            {t("settings.keepEditing")}
          </AlertDialogCancel>
          <Button
            variant="danger"
            onClick={() => {
              const act = pendingAction;
              handleReset();
              setConfirmDiscardOpen(false);
              setPendingAction(null);
              onOpenChange(false);
              if (act === "createBot") onRequestCreateBot?.();
            }}
          >
            {t("settings.discardChanges")}
          </Button>
          <AlertDialogAction
            disabled={anyTrackerKeyBlocked || anyBotModelInvalid}
            onClick={async (e) => {
              if (anyTrackerKeyBlocked) {
                e.preventDefault();
                toast.error(t("settings.trackerVerifyRequired"));
                return;
              }
              if (anyBotModelInvalid) {
                e.preventDefault();
                toast.error(t("settings.settingsSaveFailed"));
                return;
              }
              const act = pendingAction;
              await handleSave();
              setConfirmDiscardOpen(false);
              setPendingAction(null);
              onOpenChange(false);
              if (act === "createBot") onRequestCreateBot?.();
            }}
          >
            {t("settings.saveAndClose")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>

    <Dialog open={logsDialogOpen} onOpenChange={setLogsDialogOpen}>
      <DialogContent className="max-w-3xl">
        <div className="flex flex-col gap-1 pr-8">
          <DialogTitle className="text-sm font-semibold">
            {t("settings.diagnosticsLogsTitle")}
          </DialogTitle>
          {logsDir && (
            <DialogDescription className="font-mono text-[10px] truncate">
              {logsDir}
            </DialogDescription>
          )}
        </div>
        <div className="max-h-[60vh] overflow-auto rounded-lg border border-border bg-bg-base p-3 font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll">
          {logsLoading ? (
            <span>{t("common.loading")}</span>
          ) : logLines.length === 0 ? (
            <span>{t("settings.logsEmpty")}</span>
          ) : (
            logLines.map((line, i) => (
              <div key={i} className="whitespace-pre-wrap break-all">
                {line}
              </div>
            ))
          )}
        </div>
      </DialogContent>
    </Dialog>
    </>
  );
}

function SettingRow({
  label,
  description,
  children,
  className,
}: {
  label: string;
  description: string;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-col gap-2 min-[520px]:flex-row min-[520px]:items-center min-[520px]:justify-between min-[520px]:gap-4",
        className,
      )}
    >
      <div className="min-w-0 flex-1">
        <div className="text-xs font-medium text-fg">{label}</div>
        <div className="mt-0.5 text-[11px] text-fg-muted leading-snug">
          {description}
        </div>
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

function LockLine({ label, active }: { label: string; active: boolean }) {
  return (
    <div className="flex items-center gap-2 text-[11px] text-fg">
      <ShieldCheck
        className={cn(
          "h-3.5 w-3.5 shrink-0",
          active ? "text-status-ok" : "text-fg-subtle",
        )}
      />
      <span className="font-mono">{label}</span>
    </div>
  );
}
