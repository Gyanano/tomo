import { useMemo, useState } from "react";
import type { WorkspaceView } from "./IconRail";
import {
  CaretDown,
  DotsThree,
  FolderPlus,
  Lock,
  MagnifyingGlass,
  PushPin,
  SidebarSimple,
  SpinnerGap,
  Trash,
  UsersThree,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  BotProfile,
  ChatCategory,
  ChatGroup,
  ChatStateResponse,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { getAvailableBots, resolveBotForAttempt } from "@/lib/bots";
import { formatRelativeTime } from "@/lib/humanize";
import { cn } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tip } from "@/components/ui/tooltip";
import {
  Queue,
  QueueItem,
  QueueItemIndicator,
  QueueList,
  QueueSection,
  QueueSectionContent,
  QueueSectionTrigger,
} from "@/components/ai/queue";

interface SidebarProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  chatState?: ChatStateResponse | null;
  activeChannelId?: string;
  hasToken: boolean;
  activeView: WorkspaceView;
  selectedWorkItemId: number | null;
  composing: boolean;
  threads: ThreadSummary[];
  isTauri?: boolean;
  onSelectChannel?: (channelId: string) => void;
  onCreateGroup?: () => void;
  onEditGroup?: (group: ChatGroup) => void;
  onDeleteGroup?: (groupId: string) => void;
  onCreateCategory?: () => void;
  onRenameCategory?: (category: ChatCategory) => void;
  onDeleteCategory?: (categoryId: string) => void;
  onToggleCategoryCollapse?: (categoryId: string) => void;
  onTogglePinChannel?: (channelId: string) => void;
  onMoveChannelToCategory?: (
    channelId: string,
    categoryId: string | null,
  ) => void;
  chatOrgBusy?: boolean;
  onSelectThread: (workItemId: number) => void;
  onCollapse: () => void;
}

export function Sidebar({
  views,
  settings = null,
  chatState = null,
  activeChannelId = "superagent",
  hasToken,
  activeView,
  selectedWorkItemId,
  composing,
  threads,
  isTauri = false,
  onSelectChannel,
  onCreateGroup,
  onEditGroup,
  onDeleteGroup,
  onCreateCategory,
  onRenameCategory,
  onDeleteCategory,
  onToggleCategoryCollapse,
  onTogglePinChannel,
  onMoveChannelToCategory,
  chatOrgBusy = false,
  onSelectThread,
  onCollapse,
}: SidebarProps) {
  const { t } = useI18n();
  const [channelQuery, setChannelQuery] = useState("");
  const [groupsCollapsed, setGroupsCollapsed] = useState(false);
  const [botsCollapsed, setBotsCollapsed] = useState(false);

  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const botById = useMemo(
    () => new Map(allBots.map((b) => [b.id, b])),
    [allBots],
  );

  const grouped = {
    attention: threads.filter((th) => th.group === "attention"),
    active: threads.filter((th) => th.group === "active"),
    completed: threads.filter((th) => th.group === "completed"),
  };

  const runningWorkers = threads.filter(
    (th) => th.isRunning || th.isReviewing,
  ).length;

  const categories = chatState?.chat_categories ?? [];
  const groups = chatState?.chat_groups ?? [];
  const botCatMap = chatState?.bot_category_map ?? {};
  const pinnedSet = useMemo(
    () => new Set(chatState?.pinned_channel_ids ?? []),
    [chatState?.pinned_channel_ids],
  );

  const q = channelQuery.trim().toLowerCase();

  const lastMessageFor = (cid: string) => {
    const list = chatState?.messages[cid];
    if (!list || list.length === 0) return null;
    return list[list.length - 1];
  };

  const filteredGroups = groups.filter((g) => {
    if (!q) return true;
    return `${g.name} ${g.description ?? ""}`.toLowerCase().includes(q);
  });

  const filteredBots = allBots.filter((b) => {
    if (!b.enabled) return false;
    if (!q) return true;
    return `${b.name} ${b.role}`.toLowerCase().includes(q);
  });

  const pinnedGroups = filteredGroups.filter(
    (g) => g.pinned || pinnedSet.has(`group:${g.id}`),
  );
  const pinnedBots = filteredBots.filter((b) => pinnedSet.has(`bot:${b.id}`));

  const unpinnedGroups = filteredGroups.filter(
    (g) => !g.pinned && !pinnedSet.has(`group:${g.id}`),
  );
  const unpinnedBots = filteredBots.filter(
    (b) => !pinnedSet.has(`bot:${b.id}`),
  );

  const uncatGroups = unpinnedGroups.filter(
    (g) => !g.category_id || !categories.some((c) => c.id === g.category_id),
  );
  const uncatBots = unpinnedBots.filter(
    (b) =>
      !botCatMap[b.id] || !categories.some((c) => c.id === botCatMap[b.id]),
  );

  const expandedCategories = categories.filter((c) => !c.collapsed);
  const collapsedCategories = categories.filter((c) => Boolean(c.collapsed));

  const renderGroupRow = (group: ChatGroup) => {
    const cid = `group:${group.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const members = (group.member_bot_ids ?? [])
      .map((id) => botById.get(id))
      .filter((b): b is BotProfile => Boolean(b));
    const last = lastMessageFor(cid);
    const isPinned = group.pinned || pinnedSet.has(cid);

    return (
      <div
        key={group.id}
        className={cn(
          "group/ch relative flex items-center gap-2 rounded-md border px-2 py-1.5 transition-colors",
          selected
            ? "border-transparent bg-sidebar-accent text-fg"
            : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
        )}
      >
        <Button
          variant="ghost"
          type="button"
          onClick={() => onSelectChannel?.(cid)}
          className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-2 text-left"
        >
          <GroupAvatarMosaic bots={members} size={24} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span className="truncate text-xs font-medium text-fg">
                {group.name}
              </span>
              {last && (
                <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle">
                  {formatRelativeTime(last.created_at_ms, t)}
                </span>
              )}
            </div>
            <div className="flex items-center gap-1.5 text-[10px] text-fg-subtle">
              <span className="truncate">
                {last
                  ? last.content
                  : `${members.length} ${t("chat.groupsSection")}`}
              </span>
            </div>
          </div>
        </Button>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={chatOrgBusy}
              className="h-6 w-6 opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100"
              aria-label={group.name}
            >
              <DotsThree className="h-4 w-4" weight="bold" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-44">
            <DropdownMenuItem onSelect={() => onTogglePinChannel?.(cid)}>
              <PushPin className="h-3.5 w-3.5" />
              {isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => onEditGroup?.(group)}>
              <UsersThree className="h-3.5 w-3.5" />
              {t("chat.editGroup")}
            </DropdownMenuItem>
            {categories.length > 0 && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>
                  {t("chat.moveToCategory")}
                </DropdownMenuLabel>
                <DropdownMenuItem
                  onSelect={() => onMoveChannelToCategory?.(cid, null)}
                >
                  {t("chat.noCategory")}
                </DropdownMenuItem>
                {categories.map((cat) => (
                  <DropdownMenuItem
                    key={cat.id}
                    onSelect={() => onMoveChannelToCategory?.(cid, cat.id)}
                  >
                    {cat.name}
                  </DropdownMenuItem>
                ))}
              </>
            )}
            <DropdownMenuSeparator />
            <DropdownMenuItem
              onSelect={() => onDeleteGroup?.(group.id)}
              className="text-status-danger focus:text-status-danger"
            >
              <Trash className="h-3.5 w-3.5" />
              {t("chat.deleteGroup")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    );
  };

  const renderBotRow = (bot: BotProfile) => {
    const cid = `bot:${bot.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const last = lastMessageFor(cid);
    const isPinned = pinnedSet.has(cid);

    return (
      <div
        key={bot.id}
        className={cn(
          "group/ch relative flex items-center gap-2 rounded-md border px-2 py-1.5 transition-colors",
          selected
            ? "border-transparent bg-sidebar-accent text-fg"
            : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
        )}
      >
        <Button
          variant="ghost"
          type="button"
          onClick={() => onSelectChannel?.(cid)}
          className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-2 text-left"
        >
          <BotAvatar avatar={bot.avatar} size={24} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span className="truncate text-xs font-medium text-fg">
                {bot.name}
              </span>
              {last && (
                <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle">
                  {formatRelativeTime(last.created_at_ms, t)}
                </span>
              )}
            </div>
            <div className="truncate text-[10px] text-fg-subtle">
              {last ? last.content : bot.role}
            </div>
          </div>
        </Button>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={chatOrgBusy}
              className="h-6 w-6 opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100"
              aria-label={bot.name}
            >
              <DotsThree className="h-4 w-4" weight="bold" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-44">
            <DropdownMenuItem onSelect={() => onTogglePinChannel?.(cid)}>
              <PushPin className="h-3.5 w-3.5" />
              {isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
            </DropdownMenuItem>
            {categories.length > 0 && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>
                  {t("chat.moveToCategory")}
                </DropdownMenuLabel>
                <DropdownMenuItem
                  onSelect={() => onMoveChannelToCategory?.(cid, null)}
                >
                  {t("chat.noCategory")}
                </DropdownMenuItem>
                {categories.map((cat) => (
                  <DropdownMenuItem
                    key={cat.id}
                    onSelect={() => onMoveChannelToCategory?.(cid, cat.id)}
                  >
                    {cat.name}
                  </DropdownMenuItem>
                ))}
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    );
  };

  const renderCategoryHeader = (cat: ChatCategory) => {
    const catGroups = unpinnedGroups.filter((g) => g.category_id === cat.id);
    const catBots = unpinnedBots.filter((b) => botCatMap[b.id] === cat.id);
    const collapsed = Boolean(cat.collapsed);
    return (
      <div className="group/cat flex items-center justify-between gap-1 px-1.5">
        <Button
          variant="ghost"
          type="button"
          aria-expanded={!collapsed}
          onClick={() => onToggleCategoryCollapse?.(cat.id)}
          className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-1 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle hover:text-fg-muted"
        >
          <CaretDown
            className={cn(
              "h-3 w-3 shrink-0 transition-transform duration-150",
              collapsed && "-rotate-90",
            )}
          />
          <span className="truncate">{cat.name}</span>
          <span className="ml-1 font-mono font-normal">
            {catGroups.length + catBots.length}
          </span>
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon-sm"
              className="h-5 w-5 opacity-0 group-hover/cat:opacity-100 focus-visible:opacity-100"
              aria-label={cat.name}
            >
              <DotsThree className="h-3.5 w-3.5" weight="bold" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-36">
            <DropdownMenuItem onSelect={() => onRenameCategory?.(cat)}>
              {t("chat.renameCategory")}
            </DropdownMenuItem>
            <DropdownMenuItem
              onSelect={() => onDeleteCategory?.(cat.id)}
              className="text-status-danger focus:text-status-danger"
            >
              {t("chat.deleteCategory")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    );
  };

  const renderSectionHeader = (
    label: string,
    count: number,
    collapsed: boolean,
    onToggle: () => void,
  ) => (
    <Button
      variant="ghost"
      type="button"
      aria-expanded={!collapsed}
      onClick={onToggle}
      className="h-auto justify-start whitespace-normal p-0 flex w-full items-center gap-1 rounded px-1.5 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle hover:bg-bg-hover/60 hover:text-fg-muted"
    >
      <CaretDown
        className={cn(
          "h-3 w-3 shrink-0 transition-transform duration-150",
          collapsed && "-rotate-90",
        )}
      />
      <span className="truncate">{label}</span>
      <span className="ml-1 font-mono font-normal">{count}</span>
    </Button>
  );

  const hasBottomDocked =
    activeView === "chat" &&
    (collapsedCategories.length > 0 ||
      (uncatGroups.length > 0 && groupsCollapsed) ||
      (uncatBots.length > 0 && botsCollapsed));

  return (
    <aside className="flex h-full w-full min-w-0 flex-col bg-bg-surface">
      {isTauri && (
        <div
          data-tauri-drag-region
          className="h-9 w-full shrink-0"
          aria-hidden="true"
        />
      )}

      {/* Minimal Agent Team header */}
      <div
        data-tauri-drag-region={isTauri ? "" : undefined}
        className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border/60 px-3"
      >
        <span className="truncate text-xs font-semibold tracking-tight text-fg">
          {activeView === "chat" ? t("chat.navTab") : t("rail.tasks")}
        </span>
        <Tip label={t("sidebar.collapse")} side="bottom">
          <Button
            variant="ghost"
            size="icon-sm"
            data-no-drag
            onClick={onCollapse}
            aria-label={t("sidebar.collapse")}
          >
            <SidebarSimple className="h-4 w-4" />
          </Button>
        </Tip>
      </div>

      {/* Read-only indicator when no session token */}
      {!hasToken && (
        <div className="px-3 pt-2.5">
          <div className="flex items-center gap-1.5 rounded-md border border-status-warn/30 bg-status-warn-soft px-2.5 py-1.5 text-[11px] text-status-warn">
            <Lock className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 truncate">
              {t("sidebar.readonlyBanner")}
            </span>
          </div>
        </div>
      )}

      {/* Upper Scrollable Area */}
      <ScrollArea
        className="min-h-0 flex-1 px-2 pt-2.5"
        viewportClassName="[&>div]:!block"
      >
        <div className="flex flex-col gap-3 pb-3">
          {activeView === "chat" ? (
            <>
              {/* Pinned TOMO SuperAgent entry */}
              <div className="flex flex-col gap-1.5">
                <Button
                  variant="ghost"
                  type="button"
                  onClick={() => onSelectChannel?.("superagent")}
                  className={cn(
                    "h-auto justify-start whitespace-normal p-0 press-scale flex w-full items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left",
                    activeChannelId === "superagent"
                      ? "border-transparent bg-sidebar-accent text-fg"
                      : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
                  )}
                >
                  <TomoLogo size={24} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center justify-between gap-1.5">
                      <span className="truncate text-xs font-semibold text-fg">
                        {t("chat.superagentTitle")}
                      </span>
                      {runningWorkers > 0 && (
                        <Badge
                          variant="info"
                          className="gap-1 py-0 text-[9px] font-mono"
                        >
                          <SpinnerGap className="h-2.5 w-2.5 animate-spin" />
                          {runningWorkers}
                        </Badge>
                      )}
                    </div>
                    <div className="truncate text-[10px] text-fg-subtle">
                      {chatState?.superagent_auto_dispatch
                        ? t("chat.superagentSubtitleAuto")
                        : t("chat.superagentSubtitleManual")}
                    </div>
                  </div>
                </Button>

                {/* Compact Search + +Group / +Category */}
                <div className="flex flex-wrap items-center gap-1 px-0.5">
                  <div className="relative w-full">
                    <MagnifyingGlass className="pointer-events-none absolute left-2 top-1/2 h-3 w-3 -translate-y-1/2 text-fg-subtle" />
                    <Input
                      value={channelQuery}
                      onChange={(e) => setChannelQuery(e.target.value)}
                      placeholder={t("chat.searchChannels")}
                      className="h-7 pl-6 pr-2 text-[11px]"
                    />
                  </div>
                  <Tip label={t("chat.newGroup")}>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className="h-7 w-auto min-w-0 flex-1 gap-1 text-[11px]"
                      disabled={!hasToken || !chatState || chatOrgBusy}
                      onClick={onCreateGroup}
                      aria-label={t("chat.newGroup")}
                    >
                      <UsersThree className="h-3.5 w-3.5" />
                      <span className="truncate">{t("chat.newGroup")}</span>
                    </Button>
                  </Tip>
                  <Tip label={t("chat.newCategory")}>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className="h-7 w-auto min-w-0 flex-1 gap-1 text-[11px]"
                      disabled={!hasToken || !chatState || chatOrgBusy}
                      onClick={onCreateCategory}
                      aria-label={t("chat.newCategory")}
                    >
                      <FolderPlus className="h-3.5 w-3.5" />
                      <span className="truncate">{t("chat.newCategory")}</span>
                    </Button>
                  </Tip>
                </div>
              </div>

              {/* Pinned Channels */}
              {(pinnedGroups.length > 0 || pinnedBots.length > 0) && (
                <div className="flex flex-col gap-0.5">
                  <div className="px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                    {t("chat.pinnedSection")}
                  </div>
                  {pinnedGroups.map(renderGroupRow)}
                  {pinnedBots.map(renderBotRow)}
                </div>
              )}

              {/* Expanded Custom Categories */}
              {expandedCategories.map((cat) => {
                const catGroups = unpinnedGroups.filter(
                  (g) => g.category_id === cat.id,
                );
                const catBots = unpinnedBots.filter(
                  (b) => botCatMap[b.id] === cat.id,
                );
                return (
                  <div key={cat.id} className="flex flex-col gap-0.5">
                    {renderCategoryHeader(cat)}
                    {catGroups.map(renderGroupRow)}
                    {catBots.map(renderBotRow)}
                  </div>
                );
              })}

              {/* Expanded Uncategorized Groups */}
              {uncatGroups.length > 0 && !groupsCollapsed && (
                <div className="flex flex-col gap-0.5">
                  {renderSectionHeader(
                    t("chat.groupsSection"),
                    uncatGroups.length,
                    false,
                    () => setGroupsCollapsed(true),
                  )}
                  {uncatGroups.map(renderGroupRow)}
                </div>
              )}

              {/* Expanded Uncategorized Bot DMs */}
              {uncatBots.length > 0 && !botsCollapsed && (
                <div className="flex flex-col gap-0.5">
                  {renderSectionHeader(
                    t("chat.botsSection"),
                    uncatBots.length,
                    false,
                    () => setBotsCollapsed(true),
                  )}
                  {uncatBots.map(renderBotRow)}
                </div>
              )}
            </>
          ) : (
            /* Tasks View Queue (shown only outside Chat view) */
            <div className="flex flex-col gap-1">
              {threads.length === 0 ? (
                <div className="px-2.5 py-3 text-center text-[11px] text-fg-subtle">
                  {t("sidebar.emptyThreads")}
                </div>
              ) : (
                <Queue>
                  <ThreadGroup
                    label={t("sidebar.groupAttention")}
                    reviewBadgeLabel={t("sidebar.reviewBadge")}
                    tone="warn"
                    views={views}
                    settings={settings}
                    items={grouped.attention}
                    selectedId={
                      activeView === "threads" && !composing
                        ? selectedWorkItemId
                        : null
                    }
                    onSelect={onSelectThread}
                  />
                  <ThreadGroup
                    label={t("sidebar.groupActive")}
                    reviewBadgeLabel={t("sidebar.reviewBadge")}
                    tone="info"
                    views={views}
                    settings={settings}
                    items={grouped.active}
                    selectedId={
                      activeView === "threads" && !composing
                        ? selectedWorkItemId
                        : null
                    }
                    onSelect={onSelectThread}
                  />
                  <ThreadGroup
                    label={t("sidebar.groupCompleted")}
                    reviewBadgeLabel={t("sidebar.reviewBadge")}
                    tone="ok"
                    defaultOpen={
                      grouped.active.length === 0 &&
                      grouped.attention.length === 0
                    }
                    views={views}
                    settings={settings}
                    items={grouped.completed}
                    selectedId={
                      activeView === "threads" && !composing
                        ? selectedWorkItemId
                        : null
                    }
                    onSelect={onSelectThread}
                  />
                </Queue>
              )}
            </div>
          )}
        </div>
      </ScrollArea>

      {/* Bottom-docked collapsed categories */}
      {hasBottomDocked && (
        <div
          data-testid="collapsed-categories-dock"
          className="mt-auto flex shrink-0 flex-col gap-0.5 border-t border-border/60 bg-sidebar/40 px-2 py-1.5"
        >
          {collapsedCategories.map((cat) => (
            <div key={cat.id} className="flex flex-col">
              {renderCategoryHeader(cat)}
            </div>
          ))}
          {uncatGroups.length > 0 &&
            groupsCollapsed &&
            renderSectionHeader(
              t("chat.groupsSection"),
              uncatGroups.length,
              true,
              () => setGroupsCollapsed(false),
            )}
          {uncatBots.length > 0 &&
            botsCollapsed &&
            renderSectionHeader(
              t("chat.botsSection"),
              uncatBots.length,
              true,
              () => setBotsCollapsed(false),
            )}
        </div>
      )}
    </aside>
  );
}

function ThreadGroup({
  label,
  reviewBadgeLabel,
  tone,
  defaultOpen = true,
  views,
  settings,
  items,
  selectedId,
  onSelect,
}: {
  label: string;
  reviewBadgeLabel: string;
  tone: "ok" | "warn" | "info" | "neutral";
  defaultOpen?: boolean;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  items: ThreadSummary[];
  selectedId: number | null;
  onSelect: (workItemId: number) => void;
}) {
  if (items.length === 0) return null;

  return (
    <QueueSection defaultOpen={defaultOpen}>
      <QueueSectionTrigger label={label} count={items.length} />
      <QueueSectionContent>
        <QueueList>
          {items.map((thread) => {
            const selected = selectedId === thread.workItemId;
            const bots = thread.attemptIds
              .slice(0, 2)
              .map((aid) => resolveBotForAttempt(views, settings, aid));
            const primaryBot = bots[0];
            const secondaryBot =
              bots.length > 1 && bots[1].id !== primaryBot.id ? bots[1] : null;
            return (
              <QueueItem
                key={thread.workItemId}
                selected={selected}
                onClick={() => onSelect(thread.workItemId)}
              >
                <div className="flex min-w-0 items-center gap-1.5">
                  {primaryBot ? (
                    <BotAvatar
                      avatar={primaryBot.avatar}
                      size={18}
                      label={primaryBot.name}
                    />
                  ) : (
                    <QueueItemIndicator tone={tone} />
                  )}
                  <span className="truncate text-xs font-medium text-fg">
                    {thread.title}
                  </span>
                  {(thread.isRunning || thread.isReviewing) && (
                    <SpinnerGap className="ml-auto h-3 w-3 shrink-0 animate-spin text-fg-muted" />
                  )}
                  {!thread.isRunning &&
                    !thread.isReviewing &&
                    thread.needsAttention && (
                      <WarningCircle className="ml-auto h-3.5 w-3.5 shrink-0 text-status-warn" />
                    )}
                </div>
                <div className="flex items-center justify-between gap-1.5 pl-6">
                  <div className="flex min-w-0 flex-wrap items-center gap-1">
                    {primaryBot && (
                      <span className="inline-flex items-center gap-1 text-[10px] text-fg-subtle">
                        <span>{primaryBot.name}</span>
                        {secondaryBot && (
                          <>
                            <span>→</span>
                            <span>{secondaryBot.name}</span>
                          </>
                        )}
                      </span>
                    )}
                    {thread.isReviewing && (
                      <span className="rounded border border-border-strong bg-bg-elevated px-1 py-px text-[9px] text-fg-muted">
                        {reviewBadgeLabel}
                      </span>
                    )}
                  </div>
                  {thread.changedFilesCount > 0 && (
                    <span className="shrink-0 font-mono text-[10px] text-fg-subtle">
                      {thread.changedFilesCount}f
                    </span>
                  )}
                </div>
              </QueueItem>
            );
          })}
        </QueueList>
      </QueueSectionContent>
    </QueueSection>
  );
}
