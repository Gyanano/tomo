import { useMemo } from "react";
import {
  ArrowRight,
  GitBranch,
  GearSix,
  Wrench,
  X,
} from "@phosphor-icons/react";
import type {
  BotProfile,
  ChatGroup,
  ChatStateResponse,
  LiveDiffResponse,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import type { SettingsTab } from "@/components/SettingsDialog";
import { useI18n } from "@/lib/i18n";
import { getAvailableBots, resolveBotForAttempt } from "@/lib/bots";
import { basename, driverLabel, shortRef } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { InspectorDrawer } from "./InspectorDrawer";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";

export type RightSidebarTab = "overview" | "workspace" | "skills" | "diff";

interface RightSidebarProps {
  activeTab: RightSidebarTab;
  onTabChange: (tab: RightSidebarTab) => void;
  channelId: string;
  chatState: ChatStateResponse | null;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  installedClis: string[];
  threads: ThreadSummary[];
  attemptId: number | null;
  liveDiff: LiveDiffResponse | null;
  liveDiffLoading: boolean;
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
  threads,
  attemptId,
  liveDiff,
  liveDiffLoading,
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

  const attemptsList = useMemo(() => {
    const entries = Object.values(views?.diffs.attempts ?? {});
    return entries.sort((a, b) => b.attempt_id - a.attempt_id).slice(0, 12);
  }, [views]);

  const workflows = settings?.workflows ?? [];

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
                ["overview", "rightSidebar.overview"],
                ["workspace", "rightSidebar.workspace"],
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
            attemptId={attemptId}
            liveDiff={liveDiff}
            liveDiffLoading={liveDiffLoading}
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
                <>
                  <Card className="flex flex-col gap-3 p-3">
                    <div className="flex items-center gap-3">
                      <BotAvatar
                        avatar={activeBot.avatar}
                        size={38}
                        label={activeBot.name}
                      />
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
                      <Badge variant="neutral">
                        {driverLabel(activeBot.driver)}
                      </Badge>
                      <Badge variant="neutral">{activeBot.sandbox_tier}</Badge>
                    </div>
                    {activeBot.persona_prompt && (
                      <p className="text-[11px] leading-relaxed text-fg-muted">
                        {activeBot.persona_prompt}
                      </p>
                    )}
                    <Button
                      variant="outline"
                      size="sm"
                      className="w-full gap-1.5 text-xs"
                      onClick={() => onOpenSettingsTab("team")}
                    >
                      <GearSix className="h-3.5 w-3.5" />
                      {t("rightSidebar.editBot")}
                    </Button>
                  </Card>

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

          {activeTab === "workspace" && (
            <div className="flex flex-col gap-3">
              {views ? (
                <Card className="flex flex-col gap-1.5 p-3">
                  <div className="flex items-center gap-2">
                    <GitBranch className="h-4 w-4 shrink-0 text-fg-subtle" />
                    <span className="truncate text-xs font-semibold text-fg">
                      {basename(views.repo_path)}
                    </span>
                    <Badge variant="neutral" className="ml-auto font-mono text-[10px]">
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
          )}

          {activeTab === "skills" && (
            <div className="flex flex-col gap-3">
              <div className="flex flex-col gap-1.5">
                <div className="px-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                  CLI
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {(["claude", "codex"] as const).map((cli) => {
                    const installed = installedClis.some(
                      (c) => c.toLowerCase() === cli,
                    );
                    return (
                      <Badge
                        key={cli}
                        variant={installed ? "ok" : "neutral"}
                        className="text-[10px]"
                      >
                        {driverLabel(cli)}
                      </Badge>
                    );
                  })}
                </div>
              </div>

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
