import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowsClockwise,
  FileText,
  FolderOpen,
  GitBranch,
  GearSix,
  Image as ImageIcon,
  MagnifyingGlass,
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
  ChatRun,
  ChatStateResponse,
  DiscoveredSkill,
  IntegrationSyncStatus,
  LiveDiffResponse,
  ProjectSummary,
  SharedContractDetail,
  SharedContractSummary,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import type { SettingsTab } from "@/components/SettingsDialog";
import { useFadeOnChange } from "@/lib/motion-effects";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import {
  BUILTIN_SKILL_SOURCE,
  getAvailableBots,
  isBotSkillEnabled,
  resolveBotForAttempt,
  withBotSkill,
} from "@/lib/bots";
import { basename, shortRef } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { HandoffCard } from "./HandoffCard";
import { AvatarStudioPanel } from "./AvatarStudioPanel";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { InspectorDrawer } from "./InspectorDrawer";
import { BotInfo, BotProfilePage, type BotPage } from "./BotInfo";
import { DocumentPage, FocusPage } from "./FocusPage";
import type { UpdateBotModel } from "./ModelPicker";
import { TaskPanel } from "./TaskPanel";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { toast } from "@/components/ui/sonner";

/** The sidebar shows one of two panels: the tasks of the chat, or who the chat is with. */
export type RightSidebarTab = "tasks" | "diff" | "overview" | "workspace" | "skills";

export function isTaskTab(tab: RightSidebarTab): boolean {
  return tab === "tasks" || tab === "diff";
}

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
  projects: ProjectSummary[];
  activeRunId: number | null;
  onOpenRun: (run: ChatRun) => void;
  onOpenSchedules: () => void;
  onTasksChanged: () => void;
  onUpdateBotModel: UpdateBotModel;
  onTogglePin: (channelId: string) => void;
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
  projects,
  activeRunId,
  onOpenRun,
  onOpenSchedules,
  onTasksChanged,
  onUpdateBotModel,
  onTogglePin,
}: RightSidebarProps) {
  const { t } = useI18n();

  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const botById = useMemo(
    () => new Map(allBots.map((b) => [b.id, b])),
    [allBots],
  );

  const isGroup = channelId.startsWith("group:");
  const isBotDm = channelId.startsWith("bot:");

  const activeBot: BotProfile | null = isBotDm
    ? (botById.get(channelId.slice(4)) ?? null)
    : null;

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
  const [page, setPage] = useState<BotPage | { file: string } | null>(null);
  const [avatarChanged, setAvatarChanged] = useState(false);
  const [savingAvatar, setSavingAvatar] = useState(false);
  const [uploadingAvatar, setUploadingAvatar] = useState(false);

  useEffect(() => {
    setPage(null);
  }, [activeBot?.id, activeTab]);

  /** The settings hold the instructions too, so the two best known files open on their own pages. */
  const openBotFile = (relPath: string) =>
    setPage(
      relPath === "SOUL.md" ? "persona" : relPath === "MEMORY.md" ? "memory" : { file: relPath },
    );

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
      setPage("profile");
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

  const handleChangeBot = async (change: Partial<BotProfile>): Promise<boolean> => {
    const latest = settingsRef.current;
    if (!latest || !activeBot || !onSaveSettings) return false;
    const bots = (latest.bots ?? []).map((b) =>
      b.id === activeBot.id ? { ...b, ...change } : b,
    );
    const saved = await Promise.resolve(onSaveSettings({ ...latest, bots })).catch(
      () => false,
    );
    if (saved === false) toast.error(t("settings.settingsSaveFailed"));
    return saved !== false;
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

  const back = () => setPage(null);
  const botPage = (bot: BotProfile) => {
    const leave = { onBack: back, onClose };
    if (page === "profile") {
      return (
        <BotProfilePage
          bot={bot}
          onChange={handleChangeBot}
          onEditAvatar={() => setPage("avatar")}
          {...leave}
        />
      );
    }
    if (page === "avatar") {
      return (
        <FocusPage
          title={t("botInfo.changeAvatar")}
          unsaved={avatarChanged}
          onBack={() => setPage("profile")}
          onClose={onClose}
        >
          <ScrollArea className="min-h-0 flex-1 px-3 py-3" viewportClassName="[&>div]:!block">
            <AvatarStudioPanel
              compact
              botName={bot.name}
              initialAvatar={bot.avatar}
              saving={savingAvatar}
              uploading={uploadingAvatar}
              canUpload={hasToken}
              onUploadCustom={handleUploadBotAvatar}
              onSave={handleSaveBotAvatar}
              onCancel={() => setPage("profile")}
              onChanged={setAvatarChanged}
            />
          </ScrollArea>
        </FocusPage>
      );
    }
    if (page === "persona") {
      return (
        <DocumentPage
          id={`${bot.id}/persona`}
          title={t("settings.botPersona")}
          text={bot.persona_prompt}
          emptyText={t("botInfo.personaHint")}
          placeholder={t("settings.botPersonaPlaceholder")}
          editable={hasToken}
          onSave={(text) => handleChangeBot({ persona_prompt: text.trim() })}
          {...leave}
        />
      );
    }
    const shared = { botId: bot.id, token, hasToken, ...leave };
    if (page === "memory") return <BotMemoryPage {...shared} />;
    return page ? <BotFilePage key={page.file} relPath={page.file} {...shared} /> : null;
  };
  const panelRef = useFadeOnChange<HTMLDivElement>(`${channelId}/${activeTab}`);
  // Changes belong to a task, so they appear next to the tasks once one is open.
  const isBot = isBotDm && activeBot !== null;
  const tabs: Array<[RightSidebarTab, TranslationKey]> = isTaskTab(activeTab)
    ? activeRunId !== null || activeTab === "diff"
      ? [
          ["tasks", "rightSidebar.allTasks"],
          ["diff", "rightSidebar.diff"],
        ]
      : [["tasks", "rightSidebar.tasks"]]
    : [
        ["overview", isBot ? "rightSidebar.botHome" : "rightSidebar.overview"],
        ["skills", "rightSidebar.skills"],
        ["workspace", isBot ? "rightSidebar.botWorkspace" : "rightSidebar.workspace"],
      ];

  return (
    <aside
      data-testid="right-sidebar"
      className="flex h-full w-full min-w-0 flex-col border-l border-border/60 bg-bg-surface"
    >
      {page !== null && activeBot && isBotDm && !isTaskTab(activeTab) ? (
        botPage(activeBot)
      ) : (
      <>
      {/* Title or tabs, and close */}
      <div className="flex h-11 shrink-0 items-center justify-between gap-1.5 border-b border-border/60 px-2.5">
        {tabs.length === 1 ? (
          <h2 className="px-1 text-xs font-semibold text-fg">{t(tabs[0][1])}</h2>
        ) : (
          <Tabs
            value={activeTab}
            onValueChange={(v) => onTabChange(v as RightSidebarTab)}
            className="min-w-0 flex-1"
          >
            <TabsList className="h-7 w-full justify-start gap-0.5 rounded-lg bg-muted/70 p-0.5">
              {tabs.map(([val, labelKey]) => (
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
        )}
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

      <div ref={panelRef} className="flex min-h-0 flex-1 flex-col">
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
      ) : activeTab === "tasks" ? (
        <TaskPanel
          key={channelId}
          channelId={channelId}
          chatState={chatState}
          projects={projects}
          token={token}
          hasToken={hasToken}
          activeRunId={activeRunId}
          onOpenRun={onOpenRun}
          onOpenSchedules={onOpenSchedules}
          onChanged={onTasksChanged}
        />
      ) : (
        <ScrollArea
          className="min-h-0 flex-1 px-3 py-3"
          viewportClassName="[&>div]:!block"
        >
          {activeTab === "overview" && (
            <div className="flex flex-col gap-3">
              {isBotDm && activeBot ? (
                <BotInfo
                  key={activeBot.id}
                  bot={activeBot}
                  settings={settings}
                  installedClis={installedClis}
                  readyApiProviders={readyApiProviders}
                  pinned={chatState?.pinned_channel_ids?.includes(channelId) ?? false}
                  token={token}
                  hasToken={hasToken}
                  openingFolder={openingFolder}
                  onOpenPage={setPage}
                  onUpdateModel={onUpdateBotModel}
                  onTogglePin={() => onTogglePin(channelId)}
                  onOpenFolder={() => void handleOpenBotFolder()}
                  onOpenSettings={() => onOpenSettingsTab("team")}
                />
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
                  onOpenFile={openBotFile}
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
      </div>
      </>
      )}
    </aside>
  );
}

function BotWorkspacePanel({
  bot,
  token,
  hasToken,
  onOpenFile,
  onOpenFolder,
}: {
  bot: BotProfile;
  token: string | null;
  hasToken: boolean;
  onOpenFile: (relPath: string) => void;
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

  const [savingFile, setSavingFile] = useState(false);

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
      await saveBotWorkspaceFile(token, bot.id, relPath, `# ${raw}\n\n`);
      if (botIdRef.current !== bot.id) return;
      setNewNoteName("");
      setCreatingNote(false);
      onOpenFile(relPath);
    } catch (err) {
      toast.error(t("rightSidebar.memorySaveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      if (botIdRef.current === bot.id) setSavingFile(false);
    }
  };

  const coreFiles = files.filter((f) => f.category === "core");
  const memoryFiles = files.filter((f) => f.category === "memory");
  const artifactFiles = files.filter((f) => f.category === "artifacts");

  const renderFileRow = (file: BotWorkspaceFileEntry) => (
    <Button
      key={file.rel_path}
      variant="ghost"
      onClick={() => onOpenFile(file.rel_path)}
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
                onClick={() => onOpenFile(hit.rel_path)}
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

/** Memory of a Bot on a page of its own. */
function BotMemoryPage({
  botId,
  token,
  hasToken,
  onBack,
  onClose,
}: {
  botId: string;
  token: string | null;
  hasToken: boolean;
  onBack: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    fetchBotMemory(botId, token, controller.signal).then(
      (memory) => setText(memory.content ?? ""),
      (err) => {
        if (!controller.signal.aborted) {
          setError(`${t("rightSidebar.memoryLoadFailed")}: ${err instanceof Error ? err.message : String(err)}`);
        }
      },
    );
    return () => controller.abort();
  }, [botId, token, t]);
  return (
    <DocumentPage
      id={`${botId}/memory`}
      title={t("botInfo.memory")}
      text={text}
      loadError={error}
      emptyText={t("botInfo.memoryHint")}
      placeholder={t("rightSidebar.memoryPlaceholder")}
      editable={hasToken}
      onSave={async (next) => {
        try {
          const saved = await saveBotMemory(token, botId, next);
          setText(saved.content ?? next);
          return true;
        } catch (err) {
          toast.error(t("rightSidebar.memorySaveFailed"), {
            description: err instanceof Error ? err.message : String(err),
          });
          return false;
        }
      }}
      onBack={onBack}
      onClose={onClose}
    />
  );
}

/** A file from the folder of a Bot on a page of its own. */
function BotFilePage({
  botId,
  relPath,
  token,
  hasToken,
  onBack,
  onClose,
}: {
  botId: string;
  relPath: string;
  token: string | null;
  hasToken: boolean;
  onBack: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [file, setFile] = useState<BotWorkspaceFileContent | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);
  useEffect(() => {
    let over = false;
    fetchBotWorkspaceFile(botId, relPath, token).then(
      (found) => !over && setFile(found),
      (err) =>
        !over &&
        setError(`${t("rightSidebar.memoryLoadFailed")}: ${err instanceof Error ? err.message : String(err)}`),
    );
    return () => {
      over = true;
    };
  }, [botId, relPath, token, t]);
  const failed = (err: unknown) =>
    toast.error(t("rightSidebar.memorySaveFailed"), {
      description: err instanceof Error ? err.message : String(err),
    });
  const remove = async () => {
    setDeleting(true);
    try {
      await deleteBotWorkspaceFile(token, botId, relPath);
      toast.success(t("rightSidebar.noteDeleted"));
      onBack();
    } catch (err) {
      failed(err);
      setDeleting(false);
    }
  };
  const name = relPath.split("/").at(-1) ?? relPath;
  const canDelete = file?.category === "memory" || file?.category === "artifacts";
  const trash = canDelete && (
    <Button
      variant="ghost"
      size="icon-sm"
      className="h-7 w-7 shrink-0"
      disabled={!hasToken || deleting}
      aria-label={t("common.delete")}
      onClick={() => void remove()}
    >
      <Trash className="h-3.5 w-3.5 text-status-danger" />
    </Button>
  );
  if (file?.is_image && file.data_url) {
    return (
      <FocusPage title={name} actions={trash} onBack={onBack} onClose={onClose}>
        <div className="flex min-h-0 flex-1 items-center justify-center p-3">
          <img src={file.data_url} alt={name} className="max-h-full max-w-full rounded object-contain" />
        </div>
      </FocusPage>
    );
  }
  return (
    <DocumentPage
      id={`${botId}/file/${relPath}`}
      title={name}
      text={file ? (file.content ?? "") : null}
      loadError={error}
      emptyText={t("botInfo.fileEmpty")}
      editable={hasToken && file?.is_text === true && file.category !== "skills"}
      plain={!/\.md$/i.test(name)}
      extra={trash}
      onSave={async (next) => {
        try {
          setFile(await saveBotWorkspaceFile(token, botId, relPath, next));
          return true;
        } catch (err) {
          failed(err);
          return false;
        }
      }}
      onBack={onBack}
      onClose={onClose}
    />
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
