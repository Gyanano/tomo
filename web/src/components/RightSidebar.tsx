import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowsClockwise,
  Brain,
  FileText,
  FolderOpen,
  GitBranch,
  GearSix,
  Image as ImageIcon,
  MagnifyingGlass,
  PencilSimple,
  Plus,
  SpinnerGap,
  Trash,
  Wrench,
  X,
} from "@phosphor-icons/react";
import {
  ApiError,
  deleteBotWorkspaceFile,
  fetchBotMemory,
  fetchBotWorkspace,
  fetchBotWorkspaceFile,
  getIntegrationSyncStatus,
  getSharedContract,
  listSharedContracts,
  listSkills,
  openBotWorkspaceDir,
  saveBotMemory,
  saveBotWorkspaceFile,
  saveSharedContract,
  searchBotWorkspace,
  syncIntegrationToMain,
  uploadCustomAvatar,
} from "@/lib/api";
import type {
  BotAvatarId,
  BotProfile,
  BotWorkspaceFileContent,
  BotWorkspaceFileEntry,
  BotWorkspaceSearchHit,
  ChatGroup,
  ChatStateResponse,
  DiscoveredSkill,
  IntegrationSyncStatus,
  LiveDiffResponse,
  SharedContractDetail,
  SharedContractSummary,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import type { SettingsTab } from "@/components/SettingsDialog";
import { useI18n } from "@/lib/i18n";
import {
  BUILTIN_SKILL_SOURCE,
  getAvailableBots,
  isBotProviderAvailable,
  isBotSkillEnabled,
  resolveBotForAttempt,
  withBotSkill,
} from "@/lib/bots";
import { basename, driverLabel, shortRef } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { HandoffCard } from "./HandoffCard";
import { AvatarStudioPanel } from "./AvatarStudioPanel";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { InspectorDrawer } from "./InspectorDrawer";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";
import { toast } from "@/components/ui/sonner";
import {
  EFFORT_LABELS,
  formatModelDisplayLabel,
  normalizeBotEffort,
  resolveBotModel,
} from "@/lib/models";
import { BotModelPicker } from "./BotModelPicker";

export type RightSidebarTab = "overview" | "workspace" | "skills" | "diff";

interface RightSidebarProps {
  activeTab: RightSidebarTab;
  onTabChange: (tab: RightSidebarTab) => void;
  channelId: string;
  chatState: ChatStateResponse | null;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  installedClis: string[];
  readyApiProviders?: string[];
  threads: ThreadSummary[];
  attemptId: number | null;
  liveDiff: LiveDiffResponse | null;
  liveDiffLoading: boolean;
  token?: string | null;
  hasToken?: boolean;
  onSaveSettings?: (next: UserSettings) => Promise<boolean | void>;
  onToggleBotSkill?: (
    botId: string,
    skillName: string,
    enabled: boolean,
    builtin: boolean,
  ) => Promise<void>;
  onClose: () => void;
  onSelectChannel: (channelId: string) => void;
  onOpenWorkItem: (workItemId: number, attemptId?: number) => void;
  onEditGroup: (group: ChatGroup) => void;
  onOpenSettingsTab: (tab: SettingsTab) => void;
}

export function RightSidebar({
  activeTab,
  onTabChange,
  channelId,
  chatState,
  views,
  settings,
  installedClis,
  readyApiProviders = [],
  threads,
  attemptId,
  liveDiff,
  liveDiffLoading,
  token = null,
  hasToken = false,
  onSaveSettings,
  onToggleBotSkill,
  onClose,
  onSelectChannel,
  onOpenWorkItem,
  onEditGroup,
  onOpenSettingsTab,
}: RightSidebarProps) {
  const { t } = useI18n();

  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const botById = useMemo(
    () => new Map(allBots.map((b) => [b.id, b])),
    [allBots],
  );

  const isSuperAgent = channelId === "superagent";
  const isGroup = channelId.startsWith("group:");
  const isBotDm = channelId.startsWith("bot:");

  const activeBot: BotProfile | null = isBotDm
    ? (botById.get(channelId.slice(4)) ?? null)
    : null;

  const activeEffort = activeBot && normalizeBotEffort(
    activeBot.driver,
    resolveBotModel(activeBot.driver, activeBot.model_override, settings?.api_providers),
    activeBot.reasoning_effort,
  );

  const activeGroup: ChatGroup | null = isGroup
    ? (chatState?.chat_groups.find((g) => `group:${g.id}` === channelId) ??
      null)
    : null;

  const groupMembers = useMemo(
    () =>
      activeGroup
        ? (activeGroup.member_bot_ids ?? [])
            .map((id) => botById.get(id))
            .filter((b): b is BotProfile => Boolean(b))
        : [],
    [activeGroup, botById],
  );

  const botThreads = useMemo(() => {
    if (!activeBot) return [];
    return threads.filter((th) =>
      th.attemptIds.some(
        (aid) => resolveBotForAttempt(views, settings, aid)?.id === activeBot.id,
      ),
    );
  }, [activeBot, threads, views, settings]);

  // Scope diff tab strictly to the active Bot when viewing a Bot DM
  const scopedAttemptId = useMemo(() => {
    if (!isBotDm || !activeBot) return attemptId;
    if (
      attemptId !== null &&
      resolveBotForAttempt(views, settings, attemptId)?.id === activeBot.id
    ) {
      return attemptId;
    }
    const allIds = botThreads
      .flatMap((th) => th.attemptIds)
      .filter(
        (aid) => resolveBotForAttempt(views, settings, aid)?.id === activeBot.id,
      );
    return allIds.length > 0 ? Math.max(...allIds) : null;
  }, [isBotDm, activeBot, attemptId, views, settings, botThreads]);

  const attemptsList = useMemo(() => {
    const entries = Object.values(views?.diffs.attempts ?? {});
    return entries.sort((a, b) => b.attempt_id - a.attempt_id).slice(0, 12);
  }, [views]);

  const workflows = settings?.workflows ?? [];

  const [localSkills, setLocalSkills] = useState<DiscoveredSkill[]>([]);
  const [syncStatus, setSyncStatus] = useState<IntegrationSyncStatus | null>(
    null,
  );
  const [syncingMain, setSyncingMain] = useState(false);

  useEffect(() => {
    if (!views?.repo_path) {
      setSyncStatus(null);
      return;
    }
    let cancelled = false;
    getIntegrationSyncStatus(token, views.repo_path)
      .then((res) => {
        if (!cancelled) setSyncStatus(res);
      })
      .catch(() => {
        if (!cancelled) setSyncStatus(null);
      });
    return () => {
      cancelled = true;
    };
  }, [token, views?.repo_path, views?.cursor]);

  const handleSyncToMain = useCallback(async () => {
    if (!views?.repo_path || !hasToken) return;
    setSyncingMain(true);
    try {
      const res = await syncIntegrationToMain(token, views.repo_path, {
        expected_integration_oid: syncStatus?.integration_oid,
        expected_main_oid: syncStatus?.main_oid,
      });
      if (res.already_synced) {
        toast.info(t("handoff.syncAlreadyUpToDate"));
      } else if (res.ok) {
        toast.success(t("handoff.syncSuccess"));
      } else {
        toast.error(t("handoff.syncFailed"), {
          description: res.detail || res.outcome,
        });
      }
      const next = await getIntegrationSyncStatus(token, views.repo_path);
      setSyncStatus(next);
    } catch (err) {
      toast.error(t("handoff.syncFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSyncingMain(false);
    }
  }, [
    token,
    views?.repo_path,
    hasToken,
    t,
    syncStatus?.integration_oid,
    syncStatus?.main_oid,
  ]);
  const [skillsLoading, setSkillsLoading] = useState(false);
  const [skillsError, setSkillsError] = useState<string | null>(null);
  const [savingSkill, setSavingSkill] = useState<string | null>(null);
  const [openingFolder, setOpeningFolder] = useState(false);
  const [editingAvatar, setEditingAvatar] = useState(false);
  const [savingAvatar, setSavingAvatar] = useState(false);
  const [uploadingAvatar, setUploadingAvatar] = useState(false);

  useEffect(() => {
    setEditingAvatar(false);
  }, [activeBot?.id, activeTab]);

  const handleUploadBotAvatar = async (
    file: File,
  ): Promise<BotAvatarId | null> => {
    if (!token || uploadingAvatar) return null;
    setUploadingAvatar(true);
    const notice = toast.loading(t("bot.uploading"));
    try {
      const res = await uploadCustomAvatar(token, file);
      if (
        !res.ok ||
        !/^custom:[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(res.avatar_id)
      ) {
        throw new Error(t("bot.uploadError"));
      }
      toast.success(t("bot.uploaded"));
      return res.avatar_id as BotAvatarId;
    } catch (err) {
      toast.error(t("bot.uploadError"), {
        description: err instanceof Error ? err.message : String(err),
      });
      return null;
    } finally {
      toast.dismiss(notice);
      setUploadingAvatar(false);
    }
  };

  const handleSaveBotAvatar = async (nextAvatar: BotAvatarId) => {
    if (!activeBot || !settings || !onSaveSettings) return;
    setSavingAvatar(true);
    try {
      const updatedBots = (settings.bots ?? []).map((b) =>
        b.id === activeBot.id ? { ...b, avatar: nextAvatar } : b,
      );
      await onSaveSettings({ ...settings, bots: updatedBots });
      toast.success(t("avatarStudio.saved"));
      setEditingAvatar(false);
    } catch (err) {
      toast.error(t("bot.uploadError"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSavingAvatar(false);
    }
  };

  useEffect(() => {
    if (activeTab !== "skills") return;
    const controller = new AbortController();
    let cancelled = false;
    setSkillsLoading(true);
    setSkillsError(null);
    listSkills(controller.signal, token, activeBot?.id ?? null)
      .then((res) => {
        if (cancelled) return;
        setLocalSkills(res.skills ?? []);
      })
      .catch((err) => {
        if (cancelled || controller.signal.aborted) return;
        if (err instanceof ApiError && err.status === 404) {
          setLocalSkills([]);
          setSkillsError(null);
        } else {
          setSkillsError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setSkillsLoading(false);
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeTab, token, activeBot?.id]);

  const skillQueueRef = useRef<Promise<void>>(Promise.resolve());
  const settingsRef = useRef(settings);
  settingsRef.current = settings;

  const handleToggleBotSkill = async (
    skillName: string,
    nextEnabled: boolean,
    builtin: boolean,
  ) => {
    if (!hasToken || !activeBot) return;
    const botId = activeBot.id;
    setSavingSkill(skillName);
    const run = async () => {
      try {
        if (onToggleBotSkill) {
          await onToggleBotSkill(botId, skillName, nextEnabled, builtin);
          return;
        }
        const latest = settingsRef.current;
        if (!latest || !onSaveSettings) return;
        const currentBots =
          latest.bots && latest.bots.length > 0 ? latest.bots : allBots;
        const updatedBots = currentBots.map((b) =>
          b.id === botId ? withBotSkill(b, skillName, nextEnabled, builtin) : b,
        );
        await onSaveSettings({ ...latest, bots: updatedBots });
      } catch (err) {
        toast.error(t("rightSidebar.skillSaveFailed"), {
          description: err instanceof Error ? err.message : String(err),
        });
      } finally {
        setSavingSkill((curr) => (curr === skillName ? null : curr));
      }
    };
    const next = skillQueueRef.current.then(run, run);
    skillQueueRef.current = next;
    await next;
  };

  const builtinSkills = localSkills.filter(
    (skill) => skill.source === BUILTIN_SKILL_SOURCE,
  );
  const userSkills = localSkills.filter(
    (skill) => skill.source !== BUILTIN_SKILL_SOURCE,
  );

  const renderSkillCard = (skill: DiscoveredSkill) => {
    const builtin = skill.source === BUILTIN_SKILL_SOURCE;
    return (
      <Card
        key={skill.name}
        data-testid={`skill-card-${skill.name}`}
        className="flex flex-col gap-1.5 p-2.5"
      >
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <span className="truncate font-mono text-xs font-medium text-fg">
              {skill.name}
            </span>
            <Badge
              variant={skill.source === "bot" ? "info" : "neutral"}
              className="text-[9px]"
            >
              {builtin ? t("skills.builtinBadge") : skill.source}
            </Badge>
          </div>
          {activeBot && (
            <Switch
              checked={isBotSkillEnabled(activeBot, skill.name, builtin)}
              disabled={
                !hasToken ||
                !settings ||
                !onSaveSettings ||
                savingSkill === skill.name
              }
              aria-label={skill.name}
              onCheckedChange={(checked) =>
                void handleToggleBotSkill(skill.name, checked, builtin)
              }
            />
          )}
        </div>
        {skill.description && (
          <p className="line-clamp-2 text-[10px] leading-relaxed text-fg-muted">
            {skill.description}
          </p>
        )}
      </Card>
    );
  };

  const handleOpenBotFolder = async () => {
    if (!hasToken || !activeBot || openingFolder) return;
    setOpeningFolder(true);
    try {
      await openBotWorkspaceDir(token, activeBot.id);
    } catch (err) {
      toast.error(t("rightSidebar.workspaceOpenFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOpeningFolder(false);
    }
  };

  return (
    <aside
      data-testid="right-sidebar"
      className="flex h-full w-full min-w-0 flex-col border-l border-border/60 bg-bg-surface"
    >
      {/* Header with 4 extensible tabs + close */}
      <div className="flex h-11 shrink-0 items-center justify-between gap-1.5 border-b border-border/60 px-2.5">
        <Tabs
          value={activeTab}
          onValueChange={(v) => onTabChange(v as RightSidebarTab)}
          className="min-w-0 flex-1"
        >
          <TabsList className="h-7 w-full justify-start gap-0.5 rounded-lg bg-muted/70 p-0.5">
            {(
              [
                [
                  "overview",
                  isBotDm && activeBot
                    ? "rightSidebar.botHome"
                    : "rightSidebar.overview",
                ],
                [
                  "workspace",
                  isBotDm && activeBot
                    ? "rightSidebar.botWorkspace"
                    : "rightSidebar.workspace",
                ],
                ["skills", "rightSidebar.skills"],
                ["diff", "rightSidebar.diff"],
              ] as const
            ).map(([val, labelKey]) => (
              <TabsTrigger
                key={val}
                value={val}
                data-testid={`right-tab-${val}`}
                className="h-6 flex-1 rounded-md px-1.5 text-[11px] font-medium data-[state=active]:bg-background data-[state=active]:shadow-sm"
              >
                {t(labelKey)}
              </TabsTrigger>
            ))}
          </TabsList>
        </Tabs>
        <Button
          variant="ghost"
          size="icon-sm"
          className="h-7 w-7 shrink-0"
          onClick={onClose}
          aria-label={t("common.close")}
        >
          <X className="h-3.5 w-3.5" />
        </Button>
      </div>

      {activeTab === "diff" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <InspectorDrawer
            embedded
            views={views}
            attemptId={scopedAttemptId}
            liveDiff={scopedAttemptId === attemptId ? liveDiff : null}
            liveDiffLoading={
              scopedAttemptId === attemptId ? liveDiffLoading : false
            }
            onClose={onClose}
          />
        </div>
      ) : (
        <ScrollArea
          className="min-h-0 flex-1 px-3 py-3"
          viewportClassName="[&>div]:!block"
        >
          {activeTab === "overview" && (
            <div className="flex flex-col gap-3">
              {isBotDm && activeBot ? (
                editingAvatar ? (
                  <AvatarStudioPanel
                    key={activeBot.id}
                    compact
                    botName={activeBot.name}
                    initialAvatar={activeBot.avatar}
                    saving={savingAvatar}
                    uploading={uploadingAvatar}
                    canUpload={hasToken}
                    onUploadCustom={handleUploadBotAvatar}
                    onSave={handleSaveBotAvatar}
                    onCancel={() => setEditingAvatar(false)}
                  />
                ) : (
                <>
                  <Card className="flex flex-col gap-3 p-3">
                    <div className="flex items-center gap-3">
                      <Tip label={t("avatarStudio.clickToEdit")} side="top">
                        <Button
                          data-no-press-scale
                          variant="ghost"
                          type="button"
                          disabled={!hasToken}
                          onClick={() => setEditingAvatar(true)}
                          aria-label={t("avatarStudio.clickToEdit")}
                          className="group/av relative h-10 w-10 shrink-0 rounded-xl p-0 hover:bg-transparent"
                        >
                          <BotAvatar
                            avatar={activeBot.avatar}
                            size={40}
                            label={activeBot.name}
                          />
                          <span className="pointer-events-none absolute inset-0 flex items-center justify-center rounded-xl bg-black/55 text-white opacity-0 transition-opacity group-hover/av:opacity-100">
                            <PencilSimple className="h-4 w-4" />
                          </span>
                        </Button>
                      </Tip>
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-sm font-semibold text-fg">
                          {activeBot.name}
                        </div>
                        <div className="truncate text-[11px] text-fg-muted">
                          {activeBot.role}
                        </div>
                      </div>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {isBotProviderAvailable(
                        activeBot.driver,
                        installedClis,
                        readyApiProviders,
                      ) ? (
                        <Badge variant="neutral">
                          {driverLabel(activeBot.driver)}
                        </Badge>
                      ) : (
                        <Tip
                          label={t("settings.driverUnavailableHint", {
                            driver: driverLabel(activeBot.driver),
                          })}
                        >
                          <span className="inline-flex">
                            <Badge variant="warn">
                              {t("settings.driverUnavailable", {
                                driver: driverLabel(activeBot.driver),
                              })}
                            </Badge>
                          </span>
                        </Tip>
                      )}
                      {activeBot.model_override?.trim() && (
                        <Badge
                          variant="neutral"
                          className="max-w-full truncate text-[10px]"
                        >
                          {formatModelDisplayLabel(activeBot.driver, activeBot.model_override)}
                        </Badge>
                      )}
                      {activeEffort && (
                        <Badge variant="neutral">
                          {t("settings.apiThinkingLabel")} · {t(EFFORT_LABELS[activeEffort])}
                        </Badge>
                      )}
                      <Badge variant="neutral">{activeBot.sandbox_tier}</Badge>
                      {activeBot.default_repo_path && (
                        <Badge variant="info" className="max-w-full truncate">
                          {basename(activeBot.default_repo_path)}
                        </Badge>
                      )}
                    </div>
                    {activeBot.driver !== "mock" &&
                      settings &&
                      onSaveSettings && (
                        <div className="flex flex-col gap-1">
                          <span className="text-[10px] font-medium text-fg-subtle">
                            {t("settings.botModelOverride")}
                          </span>
                          <BotModelPicker
                            key={`${activeBot.id}:${activeBot.driver}`}
                            driver={activeBot.driver}
                            value={activeBot.model_override ?? ""}
                            compact
                            commitMode="blur"
                            disabled={!hasToken}
                            onChange={(nextModel) => {
                              const latest = settingsRef.current;
                              if (!latest) return;
                              const nextBots = (latest.bots ?? []).map((b) =>
                                b.id === activeBot.id
                                  ? {
                                      ...b,
                                      model_override: nextModel,
                                      reasoning_effort: normalizeBotEffort(
                                        b.driver,
                                        resolveBotModel(b.driver, nextModel, latest.api_providers),
                                        b.reasoning_effort,
                                      ),
                                    }
                                  : b,
                              );
                              void Promise.resolve(
                                onSaveSettings({
                                  ...latest,
                                  bots: nextBots,
                                }),
                              )
                                .then((ok) => {
                                  if (ok === false) {
                                    toast.error(
                                      t("settings.settingsSaveFailed"),
                                    );
                                  }
                                })
                                .catch((err) => {
                                  toast.error(
                                    t("settings.settingsSaveFailed"),
                                    {
                                      description:
                                        err instanceof Error
                                          ? err.message
                                          : String(err),
                                    },
                                  );
                                });
                            }}
                          />
                        </div>
                      )}
                    {activeBot.persona_prompt && (
                      <p className="text-[11px] leading-relaxed text-fg-muted">
                        {activeBot.persona_prompt}
                      </p>
                    )}
                    <div className="grid grid-cols-2 gap-1.5">
                      <Button
                        variant="outline"
                        size="sm"
                        className="w-full gap-1.5 text-xs"
                        onClick={() => onOpenSettingsTab("team")}
                      >
                        <GearSix className="h-3.5 w-3.5" />
                        {t("rightSidebar.editBot")}
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        className="w-full gap-1.5 text-xs"
                        disabled={!hasToken || openingFolder}
                        onClick={() => void handleOpenBotFolder()}
                      >
                        <FolderOpen className="h-3.5 w-3.5" />
                        {t("rightSidebar.openBotFolder")}
                      </Button>
                    </div>
                  </Card>

                  <BotMemoryCard
                    key={activeBot.id}
                    botId={activeBot.id}
                    token={token}
                    hasToken={hasToken}
                  />

                  <div className="flex flex-col gap-1.5">
                    <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                      {t("rightSidebar.activeTasks")}
                    </div>
                    {botThreads.length === 0 ? (
                      <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
                        {t("rightSidebar.noActiveTasks")}
                      </div>
                    ) : (
                      botThreads.map((th) => (
                        <Button
                          key={th.workItemId}
                          variant="ghost"
                          onClick={() =>
                            onOpenWorkItem(
                              th.workItemId,
                              th.attemptIds[th.attemptIds.length - 1],
                            )
                          }
                          className="h-auto w-full justify-between gap-2 rounded-lg border border-border bg-card px-2.5 py-2 text-left"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-xs font-medium text-fg">
                              {th.title}
                            </div>
                            <div className="font-mono text-[10px] text-fg-subtle">
                              #{th.workItemId} · {th.changedFilesCount}f
                            </div>
                          </div>
                          <ArrowRight className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                        </Button>
                      ))
                    )}
                  </div>
                </>
                )
              ) : isGroup && activeGroup ? (
                <>
                  <Card className="flex flex-col gap-3 p-3">
                    <div className="flex items-center gap-3">
                      <GroupAvatarMosaic bots={groupMembers} size={36} />
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-sm font-semibold text-fg">
                          {activeGroup.name}
                        </div>
                        {activeGroup.description && (
                          <div className="line-clamp-2 text-[11px] text-fg-muted">
                            {activeGroup.description}
                          </div>
                        )}
                      </div>
                    </div>
                    <Button
                      variant="outline"
                      size="sm"
                      className="w-full text-xs"
                      onClick={() => onEditGroup(activeGroup)}
                    >
                      {t("chat.editGroup")}
                    </Button>
                  </Card>

                  <div className="flex flex-col gap-1">
                    <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                      {t("chat.botsSection")} ({groupMembers.length})
                    </div>
                    {groupMembers.map((bot) => (
                      <Button
                        key={bot.id}
                        variant="ghost"
                        onClick={() => onSelectChannel(`bot:${bot.id}`)}
                        className="h-auto w-full justify-start gap-2 rounded-md px-2 py-1.5 text-left"
                      >
                        <BotAvatar avatar={bot.avatar} size={22} />
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium text-fg">
                            {bot.name}
                          </div>
                          <div className="truncate text-[10px] text-fg-subtle">
                            {bot.role}
                          </div>
                        </div>
                      </Button>
                    ))}
                  </div>
                </>
              ) : (
                <>
                  {syncStatus && syncStatus.ahead_count > 0 && (
                    <HandoffCard
                      variant="sync"
                      count={syncStatus.ahead_count}
                      hasToken={hasToken}
                      busy={syncingMain}
                      onSync={() => void handleSyncToMain()}
                    />
                  )}
                  <Card className="flex flex-col gap-3 p-3">
                    <div className="flex items-center gap-3">
                      <TomoLogo size={32} />
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-sm font-semibold text-fg">
                          {t("chat.superagentTitle")}
                        </div>
                        <div className="truncate text-[11px] text-fg-muted">
                          {chatState?.superagent_auto_dispatch
                            ? t("chat.superagentSubtitleAuto")
                            : t("chat.superagentSubtitleManual")}
                        </div>
                      </div>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <Badge variant="neutral">
                        {isSuperAgent
                          ? chatState?.superagent_router_mode === "rule_only"
                            ? t("chat.routerRule")
                            : t("chat.routerHybrid")
                          : t("chat.navTab")}
                      </Badge>
                      <Badge variant="neutral">
                        {t("rightSidebar.activeTasks")}:{" "}
                        {threads.filter((th) => th.isRunning).length}
                      </Badge>
                    </div>
                  </Card>

                  <div className="flex flex-col gap-1">
                    <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                      {t("chat.botsSection")}
                    </div>
                    {allBots
                      .filter((b) => b.enabled)
                      .map((bot) => (
                        <Button
                          key={bot.id}
                          variant="ghost"
                          onClick={() => onSelectChannel(`bot:${bot.id}`)}
                          className="h-auto w-full justify-start gap-2 rounded-md px-2 py-1.5 text-left"
                        >
                          <BotAvatar avatar={bot.avatar} size={22} />
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-xs font-medium text-fg">
                              {bot.name}
                            </div>
                            <div className="truncate text-[10px] text-fg-subtle">
                              {bot.role}
                            </div>
                          </div>
                        </Button>
                      ))}
                  </div>
                </>
              )}
            </div>
          )}

          {activeTab === "workspace" &&
            (isBotDm && activeBot ? (
              <div className="flex flex-col gap-3">
                <BotWorkspacePanel
                  key={activeBot.id}
                  bot={activeBot}
                  token={token}
                  hasToken={hasToken}
                  onOpenFolder={handleOpenBotFolder}
                />
                <Separator />
                <SharedContractsPanel
                  key={views?.repo_path ?? "none"}
                  token={token}
                  repoPath={views?.repo_path ?? null}
                  hasToken={hasToken}
                />
              </div>
            ) : (
              <div className="flex flex-col gap-3">
                {views ? (
                  <Card className="flex flex-col gap-1.5 p-3">
                    <div className="flex items-center gap-2">
                      <GitBranch className="h-4 w-4 shrink-0 text-fg-subtle" />
                      <span className="truncate text-xs font-semibold text-fg">
                        {basename(views.repo_path)}
                      </span>
                      <Badge
                        variant="neutral"
                        className="ml-auto font-mono text-[10px]"
                      >
                        {shortRef(views.default_target_ref)}
                      </Badge>
                    </div>
                    <div className="break-all font-mono text-[10px] text-fg-subtle">
                      {views.repo_path}
                    </div>
                  </Card>
                ) : (
                  <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
                    {t("common.connecting")}
                  </div>
                )}

                <Separator />

                <SharedContractsPanel
                  key={views?.repo_path ?? "none"}
                  token={token}
                  repoPath={views?.repo_path ?? null}
                  hasToken={hasToken}
                />

                <Separator />

                <div className="flex flex-col gap-1.5">
                  <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                    {t("rightSidebar.activeTasks")}
                  </div>
                  {attemptsList.length === 0 ? (
                    <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
                      {t("rightSidebar.noActiveTasks")}
                    </div>
                  ) : (
                    attemptsList.map((att) => (
                      <Button
                        key={att.attempt_id}
                        variant="ghost"
                        onClick={() => {
                          if (att.work_item_id !== undefined) {
                            onOpenWorkItem(att.work_item_id, att.attempt_id);
                          }
                          onTabChange("diff");
                        }}
                        className="h-auto w-full justify-between gap-2 rounded-lg border border-border bg-card px-2.5 py-2 text-left"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span className="font-mono text-[11px] font-medium text-fg">
                              Attempt #{att.attempt_id}
                            </span>
                            <Badge variant="neutral" className="text-[9px]">
                              {att.state}
                            </Badge>
                          </div>
                          <div className="font-mono text-[10px] text-fg-subtle">
                            #{att.work_item_id} · {att.changed_paths.length}f
                          </div>
                        </div>
                        <ArrowRight className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                      </Button>
                    ))
                  )}
                </div>
              </div>
            ))}

          {activeTab === "skills" && (
            <div className="flex flex-col gap-3">
              <div
                data-testid="local-skills-section"
                className="flex flex-col gap-1.5"
              >
                <div className="flex items-center justify-between gap-2 px-0.5">
                  <span className="text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                    {t("rightSidebar.localSkills")}
                  </span>
                  {isBotDm && activeBot && (
                    <span className="text-[10px] text-fg-subtle">
                      {activeBot.name}
                    </span>
                  )}
                </div>
                {skillsLoading ? (
                  <div className="flex items-center gap-2 rounded-lg border border-dashed border-border px-3 py-3 text-[11px] text-fg-subtle">
                    <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                    {t("common.connecting")}
                  </div>
                ) : skillsError ? (
                  <div className="rounded-md border border-status-danger/30 bg-status-danger-soft px-2.5 py-2 text-[11px] text-status-danger">
                    {t("rightSidebar.localSkillsLoadFailed")}: {skillsError}
                  </div>
                ) : userSkills.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
                    {t("rightSidebar.noLocalSkills")}
                  </div>
                ) : (
                  userSkills.map(renderSkillCard)
                )}
              </div>

              {!skillsLoading && !skillsError && builtinSkills.length > 0 && (
                <div
                  data-testid="builtin-skills-section"
                  className="flex flex-col gap-1.5"
                >
                  <span className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                    {t("skills.builtinTitle")}
                  </span>
                  {builtinSkills.map(renderSkillCard)}
                </div>
              )}

              <Separator />

              <div className="flex flex-col gap-1.5">
                <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                  {t("rightSidebar.skills")}
                </div>
                {workflows.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
                    {t("rightSidebar.noSkills")}
                  </div>
                ) : (
                  workflows.map((wf) => (
                    <Card key={wf.id} className="flex flex-col gap-1 p-2.5">
                      <div className="flex items-center gap-1.5">
                        <Wrench className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                        <span className="truncate text-xs font-medium text-fg">
                          {wf.name}
                        </span>
                      </div>
                      {wf.prompt_prefix && (
                        <p className="line-clamp-2 text-[10px] text-fg-muted">
                          {wf.prompt_prefix}
                        </p>
                      )}
                      {wf.verify_program && (
                        <div className="font-mono text-[10px] text-fg-subtle">
                          {wf.verify_program} {wf.verify_args.join(" ")}
                        </div>
                      )}
                    </Card>
                  ))
                )}
              </div>

              <Button
                variant="outline"
                size="sm"
                className="w-full gap-1.5 text-xs"
                onClick={() => onOpenSettingsTab("workflows")}
              >
                <GearSix className="h-3.5 w-3.5" />
                {t("rightSidebar.manageSkills")}
              </Button>
            </div>
          )}
        </ScrollArea>
      )}
    </aside>
  );
}

function BotWorkspacePanel({
  bot,
  token,
  hasToken,
  onOpenFolder,
}: {
  bot: BotProfile;
  token: string | null;
  hasToken: boolean;
  onOpenFolder: () => Promise<void>;
}) {
  const { t } = useI18n();
  const [files, setFiles] = useState<BotWorkspaceFileEntry[]>([]);
  const [rootPath, setRootPath] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<BotWorkspaceSearchHit[] | null>(
    null,
  );
  const [searching, setSearching] = useState(false);

  const [activeFile, setActiveFile] = useState<BotWorkspaceFileContent | null>(
    null,
  );
  const [fileLoading, setFileLoading] = useState(false);
  const [editContent, setEditContent] = useState("");
  const [savingFile, setSavingFile] = useState(false);
  const [deletingFile, setDeletingFile] = useState(false);

  const [creatingNote, setCreatingNote] = useState(false);
  const [newNoteName, setNewNoteName] = useState("");
  const botIdRef = useRef(bot.id);
  botIdRef.current = bot.id;

  const loadListing = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await fetchBotWorkspace(bot.id, token);
      if (botIdRef.current !== bot.id) return;
      setFiles(res.files ?? []);
      setRootPath(res.root_path ?? "");
    } catch (err) {
      if (botIdRef.current !== bot.id) return;
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (botIdRef.current === bot.id) setLoading(false);
    }
  }, [bot.id, token]);

  useEffect(() => {
    void loadListing();
  }, [loadListing]);

  useEffect(() => {
    const q = searchQuery.trim();
    if (!q) {
      setSearchHits(null);
      return;
    }
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      setSearching(true);
      searchBotWorkspace(bot.id, q, token, controller.signal)
        .then((res) => {
          if (botIdRef.current !== bot.id) return;
          setSearchHits(res.hits ?? []);
        })
        .catch(() => {
          if (botIdRef.current === bot.id && !controller.signal.aborted) {
            setSearchHits([]);
          }
        })
        .finally(() => {
          if (botIdRef.current === bot.id) setSearching(false);
        });
    }, 220);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [bot.id, searchQuery, token]);

  const openFile = async (relPath: string) => {
    setFileLoading(true);
    try {
      const res = await fetchBotWorkspaceFile(bot.id, relPath, token);
      if (botIdRef.current !== bot.id) return;
      setActiveFile(res);
      setEditContent(res.content ?? "");
    } catch (err) {
      toast.error(t("rightSidebar.memoryLoadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === bot.id) setFileLoading(false);
    }
  };

  const handleSaveFile = async () => {
    if (!hasToken || !activeFile || !activeFile.is_text || savingFile) return;
    if (activeFile.category === "skills") return;
    setSavingFile(true);
    try {
      const res = await saveBotWorkspaceFile(
        token,
        bot.id,
        activeFile.rel_path,
        editContent,
      );
      if (botIdRef.current !== bot.id) return;
      setActiveFile(res);
      setEditContent(res.content ?? editContent);
      toast.success(t("rightSidebar.memorySaved"));
      void loadListing();
    } catch (err) {
      toast.error(t("rightSidebar.memorySaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === bot.id) setSavingFile(false);
    }
  };

  const handleDeleteFile = async () => {
    if (
      !hasToken ||
      !activeFile ||
      (activeFile.category !== "memory" &&
        activeFile.category !== "artifacts") ||
      deletingFile
    )
      return;
    setDeletingFile(true);
    try {
      await deleteBotWorkspaceFile(token, bot.id, activeFile.rel_path);
      if (botIdRef.current !== bot.id) return;
      setActiveFile(null);
      setEditContent("");
      toast.success(t("rightSidebar.noteDeleted"));
      void loadListing();
    } catch (err) {
      toast.error(t("rightSidebar.memorySaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === bot.id) setDeletingFile(false);
    }
  };

  const handleCreateNote = async () => {
    if (!hasToken) return;
    const raw = newNoteName
      .trim()
      .replace(/\.md$/i, "")
      .replace(/[^a-zA-Z0-9._-\u4e00-\u9fa5]/g, "-");
    if (!raw) return;
    const relPath = `memory/${raw}.md`;
    setSavingFile(true);
    try {
      const res = await saveBotWorkspaceFile(
        token,
        bot.id,
        relPath,
        `# ${raw}\n\n`,
      );
      if (botIdRef.current !== bot.id) return;
      setNewNoteName("");
      setCreatingNote(false);
      setActiveFile(res);
      setEditContent(res.content ?? "");
      void loadListing();
    } catch (err) {
      toast.error(t("rightSidebar.memorySaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === bot.id) setSavingFile(false);
    }
  };

  if (fileLoading) {
    return (
      <div className="flex items-center justify-center gap-2 py-8 text-xs text-fg-subtle">
        <SpinnerGap className="h-4 w-4 animate-spin" />
        {t("common.connecting")}
      </div>
    );
  }

  if (activeFile) {
    const canEdit = activeFile.is_text && activeFile.category !== "skills";
    const canDelete =
      activeFile.category === "memory" || activeFile.category === "artifacts";
    const isDirty = editContent !== (activeFile.content ?? "");
    return (
      <div
        data-testid="bot-workspace-editor"
        className="flex flex-col gap-2.5"
      >
        <div className="flex items-center justify-between gap-2">
          <Button
            variant="ghost"
            size="sm"
            className="gap-1 px-1.5 text-xs"
            onClick={() => setActiveFile(null)}
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            {t("rightSidebar.backToFiles")}
          </Button>
          {canDelete && (
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={!hasToken || deletingFile}
              aria-label={t("common.delete")}
              onClick={() => void handleDeleteFile()}
            >
              <Trash className="h-3.5 w-3.5 text-status-danger" />
            </Button>
          )}
        </div>

        <div className="flex items-center justify-between gap-2 px-0.5">
          <span className="truncate font-mono text-[11px] font-medium text-fg">
            {activeFile.rel_path}
          </span>
          <Badge variant="neutral" className="font-mono text-[9px]">
            {t("rightSidebar.memoryBytes", { bytes: activeFile.bytes })}
          </Badge>
        </div>

        {activeFile.is_image && activeFile.data_url ? (
          <div className="overflow-hidden rounded-lg border border-border bg-bg-base p-2">
            <img
              src={activeFile.data_url}
              alt={activeFile.name}
              className="max-h-80 w-full rounded object-contain"
            />
          </div>
        ) : (
          <Textarea
            rows={14}
            value={editContent}
            disabled={!hasToken || !canEdit || savingFile}
            onChange={(e) => setEditContent(e.target.value)}
            className="font-mono text-[11px] leading-relaxed"
          />
        )}

        {canEdit && (
          <div className="flex justify-end gap-2">
            <Button
              variant="default"
              size="sm"
              disabled={!hasToken || savingFile || !isDirty}
              onClick={() => void handleSaveFile()}
            >
              {savingFile && <SpinnerGap className="h-3 w-3 animate-spin" />}
              {t("rightSidebar.memorySave")}
            </Button>
          </div>
        )}
      </div>
    );
  }

  const coreFiles = files.filter((f) => f.category === "core");
  const memoryFiles = files.filter((f) => f.category === "memory");
  const artifactFiles = files.filter((f) => f.category === "artifacts");

  const renderFileRow = (file: BotWorkspaceFileEntry) => (
    <Button
      key={file.rel_path}
      variant="ghost"
      onClick={() => void openFile(file.rel_path)}
      className="h-auto w-full justify-between gap-2 rounded-md border border-transparent px-2 py-1.5 text-left hover:border-border hover:bg-card"
    >
      <div className="flex min-w-0 items-center gap-2">
        {file.is_image ? (
          <ImageIcon className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
        ) : (
          <FileText className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
        )}
        <span className="truncate font-mono text-[11px] text-fg">
          {file.name}
        </span>
      </div>
      <span className="shrink-0 font-mono text-[9px] text-fg-subtle">
        {file.bytes > 0 ? `${Math.max(1, Math.round(file.bytes / 1024))}K` : "0"}
      </span>
    </Button>
  );

  return (
    <div data-testid="bot-workspace-panel" className="flex flex-col gap-3">
      <Card className="flex flex-col gap-2 p-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <BotAvatar avatar={bot.avatar} size={20} label={bot.name} />
            <span className="truncate text-xs font-semibold text-fg">
              {bot.name}
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            <Button
              variant="ghost"
              size="icon-sm"
              className="h-6 w-6"
              disabled={!hasToken}
              aria-label={t("rightSidebar.openBotFolder")}
              onClick={() => void onOpenFolder()}
            >
              <FolderOpen className="h-3.5 w-3.5" />
            </Button>
            <Button
              variant="ghost"
              size="icon-sm"
              className="h-6 w-6"
              disabled={loading}
              aria-label={t("common.refresh")}
              onClick={() => void loadListing()}
            >
              <ArrowsClockwise
                className={loading ? "h-3.5 w-3.5 animate-spin" : "h-3.5 w-3.5"}
              />
            </Button>
          </div>
        </div>
        {rootPath && (
          <div className="truncate font-mono text-[9px] text-fg-subtle">
            {rootPath}
          </div>
        )}
      </Card>

      <div className="relative">
        <MagnifyingGlass className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-fg-subtle" />
        <Input
          value={searchQuery}
          onChange={(e) => setSearchQuery(e.target.value)}
          placeholder={t("rightSidebar.searchWorkspace")}
          className="h-7 pl-8 text-[11px]"
        />
      </div>

      {error && (
        <div className="rounded-md border border-status-danger/30 bg-status-danger-soft px-2.5 py-2 text-[11px] text-status-danger">
          {error}
        </div>
      )}

      {searchHits !== null ? (
        <div className="flex flex-col gap-1">
          <div className="flex items-center justify-between px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
            <span>{t("rightSidebar.searchResults")}</span>
            {searching && <SpinnerGap className="h-3 w-3 animate-spin" />}
          </div>
          {searchHits.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-fg-subtle">
              {t("rightSidebar.noSearchHits")}
            </div>
          ) : (
            searchHits.map((hit, idx) => (
              <Button
                key={`${hit.rel_path}:${hit.line}:${idx}`}
                variant="ghost"
                onClick={() => void openFile(hit.rel_path)}
                className="h-auto w-full flex-col items-start gap-0.5 rounded-md border border-border bg-card px-2.5 py-1.5 text-left"
              >
                <span className="font-mono text-[10px] font-medium text-fg">
                  {hit.rel_path}:{hit.line}
                </span>
                <span className="line-clamp-2 w-full text-[10px] text-fg-muted">
                  {hit.snippet}
                </span>
              </Button>
            ))
          )}
        </div>
      ) : (
        <>
          <div className="flex flex-col gap-1">
            <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
              {t("rightSidebar.coreFiles")}
            </div>
            {coreFiles.map(renderFileRow)}
          </div>

          <Separator />

          <div className="flex flex-col gap-1">
            <div className="flex items-center justify-between px-0.5">
              <span className="text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                {t("rightSidebar.notesAndLogs")}
              </span>
              <Button
                variant="ghost"
                size="icon-sm"
                className="h-5 w-5"
                disabled={!hasToken}
                aria-label={t("rightSidebar.newNote")}
                onClick={() => setCreatingNote((v) => !v)}
              >
                <Plus className="h-3 w-3" />
              </Button>
            </div>
            {creatingNote && (
              <div className="flex items-center gap-1.5 pb-1">
                <Input
                  value={newNoteName}
                  onChange={(e) => setNewNoteName(e.target.value)}
                  placeholder={t("rightSidebar.newNotePlaceholder")}
                  className="h-7 text-[11px]"
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void handleCreateNote();
                    }
                  }}
                />
                <Button
                  variant="outline"
                  size="sm"
                  className="h-7 shrink-0 px-2 text-[11px]"
                  disabled={!hasToken || !newNoteName.trim() || savingFile}
                  onClick={() => void handleCreateNote()}
                >
                  {t("schedule.create")}
                </Button>
              </div>
            )}
            {memoryFiles.length === 0 ? (
              <div className="rounded-lg border border-dashed border-border px-3 py-3 text-center text-[11px] text-fg-subtle">
                {t("rightSidebar.noNotes")}
              </div>
            ) : (
              memoryFiles.map(renderFileRow)
            )}
          </div>

          <Separator />

          <div className="flex flex-col gap-1">
            <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
              {t("rightSidebar.artifacts")}
            </div>
            {artifactFiles.length === 0 ? (
              <div className="rounded-lg border border-dashed border-border px-3 py-3 text-center text-[11px] text-fg-subtle">
                {t("rightSidebar.noArtifacts")}
              </div>
            ) : (
              artifactFiles.map(renderFileRow)
            )}
          </div>
        </>
      )}
    </div>
  );
}

function BotMemoryCard({
  botId,
  token,
  hasToken,
}: {
  botId: string;
  token: string | null;
  hasToken: boolean;
}) {
  const { t } = useI18n();
  const [content, setContent] = useState("");
  const [baseline, setBaseline] = useState("");
  const [bytes, setBytes] = useState(0);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [savedFlag, setSavedFlag] = useState(false);
  const botIdRef = useRef(botId);
  botIdRef.current = botId;

  useEffect(() => {
    const controller = new AbortController();
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    setSavedFlag(false);
    fetchBotMemory(botId, token, controller.signal)
      .then((res) => {
        if (cancelled || botIdRef.current !== botId) return;
        setContent(res.content ?? "");
        setBaseline(res.content ?? "");
        setBytes(res.bytes ?? 0);
      })
      .catch((err) => {
        if (
          cancelled ||
          controller.signal.aborted ||
          botIdRef.current !== botId
        )
          return;
        setLoadError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled && botIdRef.current === botId) setLoading(false);
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [botId, token]);

  const isDirty = content !== baseline;

  const handleSave = async () => {
    if (!hasToken || saving || loading || Boolean(loadError) || !isDirty)
      return;
    const targetBotId = botId;
    setSaving(true);
    setSavedFlag(false);
    try {
      const res = await saveBotMemory(token, targetBotId, content);
      if (botIdRef.current !== targetBotId) return;
      setContent(res.content ?? content);
      setBaseline(res.content ?? content);
      setBytes(res.bytes ?? content.length);
      setSavedFlag(true);
      toast.success(t("rightSidebar.memorySaved"));
    } catch (err) {
      if (botIdRef.current !== targetBotId) return;
      toast.error(t("rightSidebar.memorySaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === targetBotId) setSaving(false);
    }
  };

  return (
    <Card data-testid="bot-memory-card" className="flex flex-col gap-2 p-3">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-semibold text-fg">
          <Brain className="h-3.5 w-3.5 text-fg-subtle" />
          <span>{t("rightSidebar.memory")}</span>
        </div>
        <Badge variant="neutral" className="font-mono text-[9px]">
          {t("rightSidebar.memoryBytes", { bytes })}
        </Badge>
      </div>
      {loadError ? (
        <div className="rounded-md border border-status-danger/30 bg-status-danger-soft px-2 py-1.5 text-[11px] text-status-danger">
          {t("rightSidebar.memoryLoadFailed")}: {loadError}
        </div>
      ) : (
        <Textarea
          rows={4}
          value={content}
          disabled={loading || saving || !hasToken}
          onChange={(e) => {
            setContent(e.target.value);
            if (savedFlag) setSavedFlag(false);
          }}
          placeholder={t("rightSidebar.memoryPlaceholder")}
          className="text-[11px] leading-relaxed"
        />
      )}
      <div className="flex items-center justify-between gap-2">
        <span className="text-[10px] text-fg-subtle">
          {loading
            ? t("common.connecting")
            : savedFlag
              ? t("rightSidebar.memorySaved")
              : ""}
        </span>
        <Button
          variant="outline"
          size="sm"
          disabled={
            !hasToken || saving || loading || Boolean(loadError) || !isDirty
          }
          onClick={() => void handleSave()}
        >
          {saving && <SpinnerGap className="h-3 w-3 animate-spin" />}
          {t("rightSidebar.memorySave")}
        </Button>
      </div>
    </Card>
  );
}

function SharedContractsPanel({
  token,
  repoPath,
  hasToken,
}: {
  token: string | null;
  repoPath: string | null;
  hasToken: boolean;
}) {
  const { t } = useI18n();
  const [contracts, setContracts] = useState<SharedContractSummary[]>([]);
  const [loading, setLoading] = useState(false);
  const [active, setActive] = useState<SharedContractDetail | null>(null);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const activeRepoRef = useRef<string | null>(repoPath);
  const reqSeqRef = useRef(0);
  // m6: Preserve unsaved drafts WITH their original baseSha256 so reopening after an
  // intervening server handoff triggers a real 409 Conflict instead of silent overwrite.
  const draftCacheRef = useRef<
    Map<string, { draft: string; baseSha256: string | null }>
  >(new Map());
  const draftBaseShaRef = useRef<string | null>(null);

  useEffect(() => {
    activeRepoRef.current = repoPath;
  }, [repoPath]);

  const draftKey = (rp: string, id: string) => `${rp}::${id}`;

  const refresh = useCallback(async () => {
    // M16: Never list contracts without an explicit repository identity.
    if (!hasToken || !repoPath) {
      setContracts([]);
      setLoadError(null);
      return;
    }
    const seq = ++reqSeqRef.current;
    const targetRepo = repoPath;
    setLoading(true);
    setLoadError(null);
    try {
      const res = await listSharedContracts(token, targetRepo);
      if (seq !== reqSeqRef.current || activeRepoRef.current !== targetRepo) {
        return;
      }
      setContracts(res.contracts ?? []);
    } catch (err) {
      if (seq !== reqSeqRef.current || activeRepoRef.current !== targetRepo) {
        return;
      }
      setLoadError(err instanceof Error ? err.message : String(err));
    } finally {
      if (seq === reqSeqRef.current && activeRepoRef.current === targetRepo) {
        setLoading(false);
      }
    }
  }, [hasToken, token, repoPath]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const openContract = async (id: string) => {
    if (!hasToken || !repoPath) return;
    const targetRepo = repoPath;
    const seq = ++reqSeqRef.current;
    try {
      const detail = await getSharedContract(token, id, targetRepo);
      if (seq !== reqSeqRef.current || activeRepoRef.current !== targetRepo) {
        return;
      }
      setActive(detail);
      const cached = draftCacheRef.current.get(draftKey(targetRepo, id));
      if (cached !== undefined) {
        setDraft(cached.draft);
        draftBaseShaRef.current = cached.baseSha256;
      } else {
        setDraft(detail.content);
        draftBaseShaRef.current = detail.content_sha256 ?? null;
      }
    } catch (err) {
      if (seq !== reqSeqRef.current || activeRepoRef.current !== targetRepo) {
        return;
      }
      toast.error(t("rightSidebar.contractLoadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleSave = async () => {
    if (!active || !hasToken || !repoPath || saving) return;
    const targetRepo = repoPath;
    if (activeRepoRef.current !== targetRepo) return;
    setSaving(true);
    try {
      // M9 / m6: Send the original draft baseSha256 so concurrent updates fail cleanly with 409.
      const updated = await saveSharedContract(
        token,
        active.id,
        draft,
        targetRepo,
        draftBaseShaRef.current ?? active.content_sha256 ?? null,
      );
      if (activeRepoRef.current !== targetRepo) return;
      draftCacheRef.current.delete(draftKey(targetRepo, active.id));
      draftBaseShaRef.current = updated.content_sha256 ?? null;
      setActive(updated);
      setDraft(updated.content);
      setContracts((prev) =>
        prev.map((c) =>
          c.id === updated.id
            ? {
                ...c,
                title: updated.title,
                bytes: updated.bytes,
                updated_at_ms: updated.updated_at_ms,
              }
            : c,
        ),
      );
      toast.success(t("rightSidebar.contractSaved"));
    } catch (err) {
      toast.error(t("rightSidebar.contractSaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSaving(false);
    }
  };

  const isDirty = active !== null && draft !== active.content;

  return (
    <Card
      data-testid="shared-contracts-panel"
      className="flex flex-col gap-2 p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-semibold text-fg">
          <FileText className="h-3.5 w-3.5 text-fg-subtle" />
          <span>{t("rightSidebar.contracts")}</span>
          {contracts.length > 0 && (
            <Badge variant="neutral" className="font-mono text-[9px]">
              {contracts.length}
            </Badge>
          )}
        </div>
        <div className="flex items-center gap-1">
          {active && (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => setActive(null)}
            >
              <ArrowLeft className="h-3 w-3" />
              {t("rightSidebar.contractBack")}
            </Button>
          )}
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t("rightSidebar.contracts")}
            disabled={loading || !hasToken || !repoPath}
            onClick={() => void refresh()}
          >
            <ArrowsClockwise
              className={loading ? "h-3.5 w-3.5 animate-spin" : "h-3.5 w-3.5"}
            />
          </Button>
        </div>
      </div>

      {loadError ? (
        <div className="rounded-md border border-status-danger/30 bg-status-danger-soft px-2 py-1.5 text-[11px] text-status-danger">
          {t("rightSidebar.contractLoadFailed")}: {loadError}
        </div>
      ) : active ? (
        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate font-mono text-[10px] text-fg-subtle">
              {active.id}.md
            </span>
            <Badge variant="neutral" className="font-mono text-[9px]">
              {t("rightSidebar.memoryBytes", { bytes: active.bytes })}
            </Badge>
          </div>
          <Textarea
            rows={10}
            value={draft}
            disabled={saving || !hasToken}
            onChange={(e) => {
              const next = e.target.value;
              setDraft(next);
              if (active && repoPath) {
                const key = draftKey(repoPath, active.id);
                if (next === active.content) {
                  draftCacheRef.current.delete(key);
                } else {
                  draftCacheRef.current.set(key, {
                    draft: next,
                    baseSha256: draftBaseShaRef.current,
                  });
                }
              }
            }}
            className="font-mono text-[11px] leading-relaxed"
          />
          <div className="flex items-center justify-end gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={!hasToken || saving || !isDirty}
              onClick={() => void handleSave()}
            >
              {saving && <SpinnerGap className="h-3 w-3 animate-spin" />}
              {t("rightSidebar.contractSave")}
            </Button>
          </div>
        </div>
      ) : contracts.length === 0 ? (
        <div className="rounded-lg border border-dashed border-border px-3 py-3 text-center text-[11px] text-fg-subtle">
          {t("rightSidebar.contractsEmpty")}
        </div>
      ) : (
        <ScrollArea className="max-h-48">
          <div className="flex flex-col gap-1">
            {contracts.map((c) => (
              <Button
                key={c.id}
                variant="ghost"
                size="sm"
                className="h-auto w-full justify-between gap-2 px-2 py-1.5 text-left"
                onClick={() => void openContract(c.id)}
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate text-[11px] font-medium text-fg">
                    {c.title}
                  </div>
                  <div className="truncate font-mono text-[9px] text-fg-subtle">
                    {c.id}
                  </div>
                </div>
                <Badge variant="neutral" className="shrink-0 font-mono text-[9px]">
                  {c.work_item_ids.length > 0
                    ? `${c.work_item_ids.length}`
                    : `${Math.max(1, Math.ceil(c.bytes / 1024))}K`}
                </Badge>
              </Button>
            ))}
          </div>
        </ScrollArea>
      )}
    </Card>
  );
}
