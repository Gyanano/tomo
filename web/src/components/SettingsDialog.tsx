import { uploadCustomAvatar } from "@/lib/api";
import { toast } from "@/components/ui/sonner";
import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowsClockwise,
  Check,
  Cpu,
  FlowArrow,
  Globe,
  Lock,
  PencilSimple,
  Plus,
  ShieldCheck,
  SlidersHorizontal,
  Trash,
  Upload,
  Users,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  BotAvatarId,
  BotProfile,
  DetectedEditor,
  DriverChoice,
  KernelLocks,
  LanguageSetting,
  ProjectSummary,
  ReviewDriverChoice,
  SandboxChoice,
  SuperAgentRouterMode,
  ThemeMode,
  UserSettings,
  WorkflowMode,
  WorkflowPreset,
} from "@/lib/types";
import { SUPPORTED_LOCALES, translateDriver, useI18n } from "@/lib/i18n";
import { BOT_AVATAR_OPTIONS, DEFAULT_BOTS } from "@/lib/bots";
import { BotAvatar } from "./BotAvatar";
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
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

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
    bots: (s.bots && s.bots.length > 0 ? s.bots : DEFAULT_BOTS).map((b) => ({
      ...b,
    })),
  };
}

interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initialTab?: SettingsTab;
  token: string | null;
  hasToken: boolean;
  settings: UserSettings | null;
  settingsPath: string;
  installedClis: string[];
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
  onSave: (next: UserSettings) => Promise<void>;
  onRedetect: () => Promise<void>;
}

export function SettingsDialog({
  open,
  onOpenChange,
  initialTab = "general",
  token,
  hasToken,
  settings,
  settingsPath,
  installedClis,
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
}: SettingsDialogProps) {
  const { t } = useI18n();
  const [uploading, setUploading] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const uploadEpoch = useRef(0);
  const wasOpenRef = useRef(false);
  const [tab, setTab] = useState<SettingsTab>(initialTab);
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
  const [wfArgsDraft, setWfArgsDraft] = useState<Record<string, string>>({});

  // Sync draft when modal opens or server settings arrive cleanly.
  useEffect(() => {
    uploadEpoch.current++;
    setUploading(false);
    if (!open) {
      wasOpenRef.current = false;
      return;
    }
    if (!wasOpenRef.current) {
      wasOpenRef.current = true;
      setTab(initialTab);
    }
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
    const argsMap: Record<string, string> = {};
    for (const wf of base.workflows) {
      argsMap[wf.id] = formatArgs(wf.verify_args);
    }
    setWfArgsDraft(argsMap);
  }, [open, settings, initialTab]);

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
  };

  const handleSave = async () => {
    if (!hasToken || saving || uploading) return;
    await onSave(normalizedDraft);
    setEditingWorkflowId(null);
    setEditingBotId(null);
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

  const handleAddBot = () => {
    const id = `bot-${Date.now().toString(36)}`;
    const nextAvatar: BotAvatarId =
      BOT_AVATAR_OPTIONS[draftBots.length % BOT_AVATAR_OPTIONS.length].id;
    const next: BotProfile = {
      id,
      name: t("settings.botDefaultName"),
      role: t("settings.botDefaultRole"),
      avatar: nextAvatar,
      driver: draft.default_driver === "compare" ? "claude" : draft.default_driver,
      sandbox_tier: draft.default_sandbox_tier,
      persona_prompt: "",
      enabled: true,
      builtin: false,
    };
    setDraft((prev) => ({
      ...prev,
      bots: [...(prev.bots ?? DEFAULT_BOTS), next],
    }));
    setEditingBotId(id);
  };

  const updateBot = (id: string, patch: Partial<BotProfile>) => {
    setDraft((prev) => ({
      ...prev,
      bots: (prev.bots ?? DEFAULT_BOTS).map((b) =>
        b.id === id ? { ...b, ...patch } : b,
      ),
    }));
  };

  const uploadAvatar = async (id: string, file: File) => {
    if (!token || uploading) return;
    const epoch = uploadEpoch.current;
    const notice = toast.loading(t("bot.uploading"));
    setUploading(true);
    try {
      const res = await uploadCustomAvatar(token, file);
      if (epoch !== uploadEpoch.current) return;
      if (!res.ok || !/^custom:[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(res.avatar_id)) {
        throw new Error(t("bot.uploadError"));
      }
      updateBot(id, { avatar: res.avatar_id as BotAvatarId });
      toast.success(t("bot.uploaded"));
    } catch (error) {
      toast.error(t("bot.uploadError"), { description: String(error) });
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

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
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
                      onValueChange={(v) =>
                        handleLanguageChange(v as LanguageSetting)
                      }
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
                          onClick={() => handleThemeChange(mode)}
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
                      updateDraft("auto_open_diff", checked)
                    }
                    aria-label={t("settings.autoOpenDiff")}
                  />
                </SettingRow>

                <div className="flex flex-col gap-4 border-t border-border pt-5">
                  <div className="text-[11px] font-semibold uppercase tracking-wider text-fg-subtle">
                    {t("chat.settingsTitle")}
                  </div>
                  <SettingRow
                    label={t("chat.autoDispatch")}
                    description={t("chat.settingsAutoDesc")}
                  >
                    <Switch
                      checked={superagentAutoDispatch}
                      disabled={!canEditServerFields}
                      onCheckedChange={(checked) =>
                        onSuperagentAutoDispatchChange?.(checked)
                      }
                      aria-label={t("chat.autoDispatch")}
                    />
                  </SettingRow>
                  <SettingRow
                    label={t("chat.settingsRouterMode")}
                    description={t("chat.settingsRouterDesc")}
                  >
                    <div className="inline-flex items-center rounded-md border border-border bg-bg-base p-0.5 text-xs">
                      {(["auto", "rule_only"] as const).map((mode) => {
                        const active = superagentRouterMode === mode;
                        return (
                          <Button variant="ghost"
                            key={mode}
                            type="button"
                            disabled={!canEditServerFields}
                            onClick={() => onSuperagentRouterModeChange?.(mode)}
                            className={cn(
                              "h-auto justify-start whitespace-normal p-0 press-scale rounded px-2.5 py-1 font-medium whitespace-nowrap disabled:opacity-45",
                              active
                                ? "border border-border-strong bg-bg-elevated text-fg"
                                : "border border-transparent text-fg-muted hover:text-fg",
                            )}
                          >
                            {mode === "auto"
                              ? t("chat.routerHybrid")
                              : t("chat.routerRule")}
                          </Button>
                        );
                      })}
                    </div>
                  </SettingRow>
                </div>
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
                        <SelectItem value="claude">
                          {t("composer.driverClaude")}
                        </SelectItem>
                        <SelectItem value="codex">
                          {t("composer.driverCodex")}
                        </SelectItem>
                        <SelectItem value="gemini">
                          {t("composer.driverGemini")}
                        </SelectItem>
                        <SelectItem value="opencode">
                          {t("composer.driverOpenCode")}
                        </SelectItem>
                        <SelectItem value="pi">
                          {t("composer.driverPi")}
                        </SelectItem>
                        <SelectItem value="cursor">
                          {t("composer.driverCursor")}
                        </SelectItem>
                        <SelectItem value="compare">
                          {t("composer.driverCompare")}
                        </SelectItem>
                        <SelectItem value="mock">
                          {t("composer.driverMock")}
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
                        <SelectItem value="claude">
                          {t("composer.driverClaude")}
                        </SelectItem>
                        <SelectItem value="codex">
                          {t("composer.driverCodex")}
                        </SelectItem>
                        <SelectItem value="gemini">
                          {t("composer.driverGemini")}
                        </SelectItem>
                        <SelectItem value="opencode">
                          {t("composer.driverOpenCode")}
                        </SelectItem>
                        <SelectItem value="pi">
                          {t("composer.driverPi")}
                        </SelectItem>
                        <SelectItem value="cursor">
                          {t("composer.driverCursor")}
                        </SelectItem>
                        <SelectItem value="mock">
                          {t("composer.driverMock")}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                    <p className="text-[11px] text-fg-muted">
                      {t("settings.defaultReviewDriverDesc")}
                    </p>
                  </div>
                </div>

                {/* Unified 2-column 6-Provider Matrix */}
                <div className="flex flex-col gap-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="text-xs font-semibold text-fg">
                        {t("settings.providersTitle")}
                      </span>
                      <Badge variant="neutral" className="font-mono text-[10px]">
                        {t("settings.providersDetected", {
                          ready: PROVIDER_CARDS.filter((p) => cliSet.has(p.id))
                            .length,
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

                          <div className="flex flex-wrap gap-1">
                            <Badge variant="neutral" className="text-[9px]">
                              {t("settings.capStreamJson")}
                            </Badge>
                            <Badge variant="neutral" className="text-[9px]">
                              {t("settings.capResume")}
                            </Badge>
                            <Badge variant="neutral" className="text-[9px]">
                              {t("settings.capReadonlyReview")}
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
                                updateDraft(provider.mcpKey, checked)
                              }
                              aria-label={`${provider.name} ${t("settings.providerKeepMcp")}`}
                            />
                          </div>
                        </Card>
                      );
                    })}
                  </div>
                </div>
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
                      updateDraft("auto_system_proxy", checked)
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
                      onValueChange={(v) =>
                        updateDraft("default_sandbox_tier", v as SandboxChoice)
                      }
                    >
                      <SelectTrigger aria-label={t("settings.defaultSandbox")}>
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
                            <div className="flex flex-col gap-3 border-t border-border pt-3">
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
                                  <Select
                                    value={wf.driver}
                                    onValueChange={(v) =>
                                      updateWorkflow(wf.id, {
                                        driver: v as DriverChoice,
                                      })
                                    }
                                  >
                                    <SelectTrigger>
                                      <SelectValue />
                                    </SelectTrigger>
                                    <SelectContent>
                                      <SelectItem value="claude">
                                        {t("composer.driverClaude")}
                                      </SelectItem>
                                      <SelectItem value="codex">
                                        {t("composer.driverCodex")}
                                      </SelectItem>
                                      <SelectItem value="gemini">
                                        {t("composer.driverGemini")}
                                      </SelectItem>
                                      <SelectItem value="opencode">
                                        {t("composer.driverOpenCode")}
                                      </SelectItem>
                                      <SelectItem value="pi">
                                        {t("composer.driverPi")}
                                      </SelectItem>
                                      <SelectItem value="cursor">
                                        {t("composer.driverCursor")}
                                      </SelectItem>
                                      <SelectItem value="compare">
                                        {t("composer.driverCompare")}
                                      </SelectItem>
                                      <SelectItem value="mock">
                                        {t("composer.driverMock")}
                                      </SelectItem>
                                    </SelectContent>
                                  </Select>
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

                              <div className="flex justify-end">
                                <Button
                                  variant="secondary"
                                  size="sm"
                                  onClick={() => setEditingWorkflowId(null)}
                                >
                                  {t("settings.wfDone")}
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
            {tab === "team" && (
              <div className="flex flex-col gap-4">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p className="max-w-md text-xs leading-relaxed text-fg-muted">
                    {t("settings.teamDesc")}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!canEditServerFields}
                    onClick={handleAddBot}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t("settings.addBot")}
                  </Button>
                </div>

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
                              <BotAvatar avatar={bot.avatar} size={32} />
                              <div className="min-w-0 flex-1">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="truncate text-xs font-semibold text-fg">
                                    {bot.name}
                                  </span>
                                  <Badge variant="neutral">{bot.role}</Badge>
                                  <Badge variant="neutral">
                                    {translateDriver(t, bot.driver)}
                                  </Badge>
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
                              {!bot.builtin && (
                                <Button
                                  variant="ghost"
                                  size="icon-sm"
                                  disabled={!canEditServerFields}
                                  onClick={() => deleteBot(bot.id)}
                                  aria-label={t("common.delete")}
                                >
                                  <Trash className="h-3.5 w-3.5 text-status-danger" />
                                </Button>
                              )}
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
                                <div className="flex flex-col gap-3 border-t border-border pt-3">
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

                                  <div className="flex flex-col gap-1.5">
                                    <label className="text-[11px] font-medium text-fg-muted">
                                      {t("settings.botAvatar")}
                                    </label>
                                    <div className="flex flex-wrap items-center gap-2">
                                      {BOT_AVATAR_OPTIONS.map((opt) => {
                                        const selected = bot.avatar === opt.id;
                                        return (
                                          <Button variant="ghost"
                                            key={opt.id}
                                            aria-pressed={selected}
                                            disabled={uploading}
                                            type="button"
                                            title={t(opt.labelKey)}
                                            onClick={() =>
                                              updateBot(bot.id, {
                                                avatar: opt.id,
                                              })
                                            }
                                            className={cn(
                                              "h-auto justify-start whitespace-normal p-0 press-scale inline-flex items-center gap-1.5 rounded-full border p-1 pr-2.5 text-[11px]",
                                              selected
                                                ? "border-accent bg-accent-soft text-fg"
                                                : "border-border bg-bg-surface text-fg-muted hover:border-border-strong",
                                            )}
                                          >
                                            <BotAvatar
                                              avatar={opt.id}
                                              size={26}
                                            />
                                            <span>{t(opt.labelKey)}</span>
                                          </Button>
                                        );
                                      })}
                                      {/* shadcn-file-input */}
                                      <input type="file" accept="image/png,image/jpeg,image/webp" className="hidden"
                                        ref={fileRef} onChange={(e) => {
                                          const file = e.target.files?.[0];
                                          e.target.value = "";
                                          if (file) void uploadAvatar(bot.id, file);
                                        }} />
                                      <Button type="button" variant="outline" className="rounded-full" disabled={!hasToken || uploading || saving}
                                        onClick={() => fileRef.current?.click()}>
                                        <Upload size={14} />
                                        {t(uploading ? "bot.uploading" : "bot.upload")}
                                      </Button>
                                    </div>
                                  </div>

                                  <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
                                    <div className="flex flex-col gap-1">
                                      <label className="text-[11px] font-medium text-fg-muted">
                                        {t("settings.botDriver")}
                                      </label>
                                      <Select
                                        value={bot.driver}
                                        onValueChange={(v) =>
                                          updateBot(bot.id, {
                                            driver: v as DriverChoice,
                                          })
                                        }
                                      >
                                        <SelectTrigger>
                                          <SelectValue />
                                        </SelectTrigger>
                                        <SelectContent>
                                          <SelectItem value="claude">
                                            {t("composer.driverClaude")}
                                          </SelectItem>
                                          <SelectItem value="codex">
                                            {t("composer.driverCodex")}
                                          </SelectItem>
                                          <SelectItem value="gemini">
                                            {t("composer.driverGemini")}
                                          </SelectItem>
                                          <SelectItem value="opencode">
                                            {t("composer.driverOpenCode")}
                                          </SelectItem>
                                          <SelectItem value="pi">
                                            {t("composer.driverPi")}
                                          </SelectItem>
                                          <SelectItem value="cursor">
                                            {t("composer.driverCursor")}
                                          </SelectItem>
                                          <SelectItem value="mock">
                                            {t("composer.driverMock")}
                                          </SelectItem>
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

                                  <div className="flex justify-end">
                                    <Button
                                      variant="secondary"
                                      size="sm"
                                      onClick={() => setEditingBotId(null)}
                                    >
                                      {t("settings.wfDone")}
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
            </motion.div>
            </AnimatePresence>
          </div>
        </div>

        {/* Bottom action bar */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border bg-bg-base/60 px-5 py-3 shrink-0">
          <div className="flex min-w-0 flex-col gap-0.5">
            <span
              className={cn(
                "text-[11px] font-medium",
                isDirty ? "text-status-warn" : "text-fg-subtle",
              )}
            >
              {isDirty ? t("settings.unsaved") : t("settings.savedState")}
            </span>
            {settingsPath && (
              <span
                className="truncate max-w-[300px] font-mono text-[10px] text-fg-subtle"
                title={settingsPath}
              >
                {t("settings.pathLabel", { path: settingsPath })}
              </span>
            )}
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <Button
              variant="ghost"
              size="sm"
              disabled={!isDirty || saving || uploading}
              onClick={handleReset}
            >
              {t("settings.reset")}
            </Button>
            <Button
              variant="default"
              size="sm"
              disabled={!hasToken || !isDirty || saving || uploading}
              onClick={() => void handleSave()}
            >
              {saving ? t("settings.saving") : t("settings.save")}
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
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
