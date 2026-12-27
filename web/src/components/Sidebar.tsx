import { useMemo, useState, type DragEvent } from "react";
import type { WorkspaceView } from "./IconRail";
import {
  ArrowDown,
  ArrowUp,
  CaretDown,
  Check,
  DotsSixVertical,
  DotsThree,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Lock,
  MagnifyingGlass,
  Plus,
  PushPin,
  SidebarSimple,
  SpinnerGap,
  Trash,
  UserPlus,
  UsersThree,
  WarningCircle,
  X,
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
import { basename, cn, shortRef } from "@/lib/utils";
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
import { Separator } from "@/components/ui/separator";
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

type DragPayload =
  | { kind: "category"; id: string }
  | { kind: "channel"; id: string; pinned: boolean };

type DropTarget =
  | { kind: "category-reorder"; id: string; position: "before" | "after" }
  | { kind: "category-drop"; id: string | null }
  | { kind: "pinned" };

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
  activeRepoPath?: string | null;
  recentRepos?: string[];
  onSwitchRepo?: (path: string) => void;
  onOpenRepoPicker?: () => void;
  onRemoveRecentRepo?: (path: string) => void;
  onCreateBot?: () => void;
  onSelectChannel?: (channelId: string) => void;
  onCreateGroup?: () => void;
  onEditGroup?: (group: ChatGroup) => void;
  onDeleteGroup?: (groupId: string) => void;
  onCreateCategory?: () => void;
  onRenameCategory?: (category: ChatCategory) => void;
  onDeleteCategory?: (categoryId: string) => void;
  onToggleCategoryCollapse?: (categoryId: string) => void;
  onReorderCategories?: (orderedCategoryIds: string[]) => void;
  onTogglePinChannel?: (channelId: string) => void;
  onMoveChannelToCategory?: (
    channelId: string,
    categoryId: string | null,
    unpin?: boolean,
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
  activeRepoPath = null,
  recentRepos = [],
  onSwitchRepo,
  onOpenRepoPicker,
  onRemoveRecentRepo,
  onCreateBot,
  onSelectChannel,
  onCreateGroup,
  onEditGroup,
  onDeleteGroup,
  onCreateCategory,
  onRenameCategory,
  onDeleteCategory,
  onToggleCategoryCollapse,
  onReorderCategories,
  onTogglePinChannel,
  onMoveChannelToCategory,
  chatOrgBusy = false,
  onSelectThread,
  onCollapse,
}: SidebarProps) {
  const { t } = useI18n();
  const [membersPaneOpen, setMembersPaneOpen] = useState(true);
  const [projectsPaneOpen, setProjectsPaneOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [channelQuery, setChannelQuery] = useState("");
  const [groupsCollapsed, setGroupsCollapsed] = useState(false);
  const [botsCollapsed, setBotsCollapsed] = useState(false);
  const [dragPayload, setDragPayload] = useState<DragPayload | null>(null);
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null);

  const canOrganize = hasToken && !chatOrgBusy && Boolean(chatState);
  const effectiveRepoPath = activeRepoPath || views?.repo_path || "";
  const activeBranch = views ? shortRef(views.default_target_ref) : "main";

  const projectPaths = useMemo(() => {
    const out: string[] = [];
    const seen = new Set<string>();
    const add = (p?: string | null) => {
      const trimmed = p?.trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      out.push(trimmed);
    };
    add(effectiveRepoPath);
    for (const p of recentRepos) add(p);
    return out;
  }, [effectiveRepoPath, recentRepos]);

  const allBots = useMemo(() => getAvailableBots(settings), [settings]);
  const botById = useMemo(
    () => new Map(allBots.map((b) => [b.id, b])),
    [allBots],
  );

  // Per-bot attention / active thread counts (inspired by Orca's numeric badge on Bot rows)
  const botCounts = useMemo(() => {
    const counts = new Map<string, { attention: number; active: number }>();
    for (const th of threads) {
      const isAttn = th.group === "attention" || th.needsAttention;
      const isAct = th.group === "active" || th.isRunning || th.isReviewing;
      if (!isAttn && !isAct) continue;
      const seenBots = new Set<string>();
      for (const aid of th.attemptIds) {
        const bot = resolveBotForAttempt(views, settings, aid);
        if (!bot || seenBots.has(bot.id)) continue;
        seenBots.add(bot.id);
        const cur = counts.get(bot.id) ?? { attention: 0, active: 0 };
        if (isAttn) cur.attention += 1;
        else if (isAct) cur.active += 1;
        counts.set(bot.id, cur);
      }
    }
    return counts;
  }, [threads, views, settings]);

  const grouped = {
    attention: threads.filter((th) => th.group === "attention"),
    active: threads.filter((th) => th.group === "active"),
    completed: threads.filter((th) => th.group === "completed"),
  };

  const runningWorkers = threads.filter(
    (th) => th.isRunning || th.isReviewing,
  ).length;

  const categories = chatState?.chat_categories ?? [];
  const sortedCategories = useMemo(
    () => [...categories].sort((a, b) => (a.order ?? 0) - (b.order ?? 0)),
    [categories],
  );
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
    (g) =>
      !g.category_id || !sortedCategories.some((c) => c.id === g.category_id),
  );
  const uncatBots = unpinnedBots.filter(
    (b) =>
      !botCatMap[b.id] ||
      !sortedCategories.some((c) => c.id === botCatMap[b.id]),
  );

  const clearDrag = () => {
    setDragPayload(null);
    setDropTarget(null);
  };

  const handleChannelDragStart = (
    e: DragEvent<HTMLElement>,
    channelId: string,
    pinned: boolean,
  ) => {
    if (!canOrganize) {
      e.preventDefault();
      return;
    }
    e.stopPropagation();
    setDragPayload({ kind: "channel", id: channelId, pinned });
    e.dataTransfer.setData("text/plain", channelId);
    e.dataTransfer.effectAllowed = "move";
  };

  const handleCategoryDragStart = (
    e: DragEvent<HTMLElement>,
    categoryId: string,
  ) => {
    if (!canOrganize) {
      e.preventDefault();
      return;
    }
    e.stopPropagation();
    setDragPayload({ kind: "category", id: categoryId });
    e.dataTransfer.setData("text/plain", `category:${categoryId}`);
    e.dataTransfer.effectAllowed = "move";
  };

  const moveCategoryByOffset = (categoryId: string, delta: -1 | 1) => {
    const idx = sortedCategories.findIndex((c) => c.id === categoryId);
    const nextIdx = idx + delta;
    if (idx < 0 || nextIdx < 0 || nextIdx >= sortedCategories.length) return;
    const ids = sortedCategories.map((c) => c.id);
    const [moved] = ids.splice(idx, 1);
    ids.splice(nextIdx, 0, moved);
    onReorderCategories?.(ids);
  };

  const handleCategoryDragOver = (
    e: DragEvent<HTMLElement>,
    categoryId: string,
  ) => {
    if (!dragPayload || !canOrganize) return;
    if (dragPayload.kind === "category" && dragPayload.id === categoryId) {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "move";
    if (dragPayload.kind === "category") {
      const rect = e.currentTarget.getBoundingClientRect();
      const position =
        e.clientY < rect.top + rect.height / 2 ? "before" : "after";
      setDropTarget({ kind: "category-reorder", id: categoryId, position });
    } else {
      setDropTarget({ kind: "category-drop", id: categoryId });
    }
  };

  const handleCategoryDrop = (
    e: DragEvent<HTMLElement>,
    categoryId: string,
  ) => {
    if (!dragPayload || !canOrganize) return;
    e.preventDefault();
    e.stopPropagation();
    if (dragPayload.kind === "category") {
      if (dragPayload.id !== categoryId) {
        const rect = e.currentTarget.getBoundingClientRect();
        const insertAfter = e.clientY >= rect.top + rect.height / 2;
        const ids = sortedCategories
          .map((c) => c.id)
          .filter((id) => id !== dragPayload.id);
        const targetIdx = ids.indexOf(categoryId);
        if (targetIdx >= 0) {
          ids.splice(insertAfter ? targetIdx + 1 : targetIdx, 0, dragPayload.id);
          onReorderCategories?.(ids);
        }
      }
    } else {
      onMoveChannelToCategory?.(dragPayload.id, categoryId, dragPayload.pinned);
    }
    clearDrag();
  };

  const handlePinnedZoneDragOver = (e: DragEvent<HTMLElement>) => {
    if (!dragPayload || dragPayload.kind !== "channel" || !canOrganize) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "move";
    setDropTarget({ kind: "pinned" });
  };

  const handlePinnedZoneDrop = (e: DragEvent<HTMLElement>) => {
    if (!dragPayload || dragPayload.kind !== "channel" || !canOrganize) return;
    e.preventDefault();
    e.stopPropagation();
    if (!dragPayload.pinned) {
      onTogglePinChannel?.(dragPayload.id);
    }
    clearDrag();
  };

  const handleUncatDragOver = (e: DragEvent<HTMLElement>) => {
    if (!dragPayload || dragPayload.kind !== "channel" || !canOrganize) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "move";
    setDropTarget({ kind: "category-drop", id: null });
  };

  const handleUncatDrop = (e: DragEvent<HTMLElement>) => {
    if (!dragPayload || dragPayload.kind !== "channel" || !canOrganize) return;
    e.preventDefault();
    e.stopPropagation();
    onMoveChannelToCategory?.(dragPayload.id, null, dragPayload.pinned);
    clearDrag();
  };

  const renderGroupRow = (group: ChatGroup, pinnedCard = false) => {
    const cid = `group:${group.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const members = (group.member_bot_ids ?? [])
      .map((id) => botById.get(id))
      .filter((b): b is BotProfile => Boolean(b));
    const last = lastMessageFor(cid);
    const isPinned = group.pinned || pinnedSet.has(cid);
    const isDragging = dragPayload?.kind === "channel" && dragPayload.id === cid;

    return (
      <div
        key={group.id}
        data-testid={pinnedCard ? `pinned-group-${group.id}` : `group-${group.id}`}
        draggable={canOrganize}
        onDragStart={(e) => handleChannelDragStart(e, cid, isPinned)}
        onDragEnd={clearDrag}
        className={cn(
          "group/ch relative flex items-center gap-2 border transition-colors",
          pinnedCard ? "rounded-lg px-2.5 py-2" : "rounded-md px-2 py-1.5",
          canOrganize && "cursor-grab active:cursor-grabbing",
          isDragging && "opacity-50",
          selected
            ? "border-transparent bg-sidebar-accent text-fg"
            : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
        )}
      >
        <Button
          variant="ghost"
          type="button"
          onClick={() => onSelectChannel?.(cid)}
          className={cn(
            "h-auto min-w-0 flex-1 items-center justify-start whitespace-normal p-0 text-left flex",
            pinnedCard ? "gap-2.5" : "gap-2",
          )}
        >
          <GroupAvatarMosaic bots={members} size={pinnedCard ? 26 : 24} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span
                className={cn(
                  "truncate text-xs text-fg",
                  pinnedCard ? "font-semibold" : "font-medium",
                )}
              >
                {group.name}
              </span>
              {pinnedCard ? (
                <PushPin
                  weight="fill"
                  className="h-3 w-3 shrink-0 text-fg-subtle/70"
                />
              ) : last ? (
                <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle">
                  {formatRelativeTime(last.created_at_ms, t)}
                </span>
              ) : null}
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
            {sortedCategories.length > 0 && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>
                  {t("chat.moveToCategory")}
                </DropdownMenuLabel>
                <DropdownMenuItem
                  onSelect={() => onMoveChannelToCategory?.(cid, null, isPinned)}
                >
                  {t("chat.noCategory")}
                </DropdownMenuItem>
                {sortedCategories.map((cat) => (
                  <DropdownMenuItem
                    key={cat.id}
                    onSelect={() =>
                      onMoveChannelToCategory?.(cid, cat.id, isPinned)
                    }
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

  const renderBotRow = (bot: BotProfile, pinnedCard = false) => {
    const cid = `bot:${bot.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const last = lastMessageFor(cid);
    const isPinned = pinnedSet.has(cid);
    const countInfo = botCounts.get(bot.id);
    const attentionCount = countInfo?.attention ?? 0;
    const activeCount = countInfo?.active ?? 0;
    const isDragging = dragPayload?.kind === "channel" && dragPayload.id === cid;

    return (
      <div
        key={bot.id}
        data-testid={pinnedCard ? `pinned-bot-${bot.id}` : `bot-${bot.id}`}
        draggable={canOrganize}
        onDragStart={(e) => handleChannelDragStart(e, cid, isPinned)}
        onDragEnd={clearDrag}
        className={cn(
          "group/ch relative flex items-center gap-2 border transition-colors",
          pinnedCard ? "rounded-lg px-2.5 py-2" : "rounded-md px-2 py-1.5",
          canOrganize && "cursor-grab active:cursor-grabbing",
          isDragging && "opacity-50",
          selected
            ? "border-transparent bg-sidebar-accent text-fg"
            : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
        )}
      >
        <Button
          variant="ghost"
          type="button"
          onClick={() => onSelectChannel?.(cid)}
          className={cn(
            "h-auto min-w-0 flex-1 items-center justify-start whitespace-normal p-0 text-left flex",
            pinnedCard ? "gap-2.5" : "gap-2",
          )}
        >
          <BotAvatar avatar={bot.avatar} size={pinnedCard ? 26 : 24} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span
                className={cn(
                  "truncate text-xs text-fg",
                  pinnedCard ? "font-semibold" : "font-medium",
                )}
              >
                {bot.name}
              </span>
              {attentionCount > 0 ? (
                <Badge
                  variant="warn"
                  className="h-4 min-w-4 justify-center px-1 py-0 font-mono text-[10px] tabular-nums"
                >
                  {attentionCount}
                </Badge>
              ) : activeCount > 0 ? (
                <Badge
                  variant="neutral"
                  className="h-4 min-w-4 justify-center px-1 py-0 font-mono text-[10px] tabular-nums"
                >
                  {activeCount}
                </Badge>
              ) : pinnedCard ? (
                <PushPin
                  weight="fill"
                  className="h-3 w-3 shrink-0 text-fg-subtle/70"
                />
              ) : last ? (
                <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle">
                  {formatRelativeTime(last.created_at_ms, t)}
                </span>
              ) : null}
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
            {sortedCategories.length > 0 && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>
                  {t("chat.moveToCategory")}
                </DropdownMenuLabel>
                <DropdownMenuItem
                  onSelect={() => onMoveChannelToCategory?.(cid, null, isPinned)}
                >
                  {t("chat.noCategory")}
                </DropdownMenuItem>
                {sortedCategories.map((cat) => (
                  <DropdownMenuItem
                    key={cat.id}
                    onSelect={() =>
                      onMoveChannelToCategory?.(cid, cat.id, isPinned)
                    }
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

  const renderCategoryHeader = (cat: ChatCategory, index: number) => {
    const catGroups = unpinnedGroups.filter((g) => g.category_id === cat.id);
    const catBots = unpinnedBots.filter((b) => botCatMap[b.id] === cat.id);
    const collapsed = Boolean(cat.collapsed);
    const canMoveUp = index > 0;
    const canMoveDown = index < sortedCategories.length - 1;
    return (
      <div
        draggable={canOrganize}
        onDragStart={(e) => handleCategoryDragStart(e, cat.id)}
        onDragEnd={clearDrag}
        className={cn(
          "group/cat flex items-center justify-between gap-1 px-1",
          canOrganize && "cursor-grab active:cursor-grabbing",
        )}
      >
        <Button
          variant="ghost"
          type="button"
          aria-expanded={!collapsed}
          onClick={() => onToggleCategoryCollapse?.(cat.id)}
          className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-1 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle hover:text-fg-muted"
        >
          {canOrganize && (
            <DotsSixVertical
              className="h-3 w-3 shrink-0 text-fg-subtle/40 opacity-0 transition-opacity group-hover/cat:opacity-100"
              weight="bold"
            />
          )}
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
            <DropdownMenuItem
              disabled={!canMoveUp || !canOrganize}
              onSelect={() => moveCategoryByOffset(cat.id, -1)}
            >
              <ArrowUp className="h-3.5 w-3.5" />
              {t("chat.moveCategoryUp")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={!canMoveDown || !canOrganize}
              onSelect={() => moveCategoryByOffset(cat.id, 1)}
            >
              <ArrowDown className="h-3.5 w-3.5" />
              {t("chat.moveCategoryDown")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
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

  const toggleSearch = () => {
    setSearchOpen((prev) => {
      if (prev) setChannelQuery("");
      return !prev;
    });
  };

  if (activeView !== "chat") {
    return (
      <aside className="flex h-full w-full min-w-0 flex-col bg-bg-surface">
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border/60 px-3">
          <span className="truncate text-xs font-semibold tracking-tight text-fg">
            {t("rail.tasks")}
          </span>
          <Tip label={t("sidebar.collapse")} side="bottom">
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={onCollapse}
              aria-label={t("sidebar.collapse")}
            >
              <SidebarSimple className="h-4 w-4" />
            </Button>
          </Tip>
        </div>
        <ScrollArea
          className="min-h-0 flex-1 px-2 pt-2.5"
          viewportClassName="[&>div]:!block"
        >
          <div className="flex flex-col gap-1 pb-3">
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
        </ScrollArea>
      </aside>
    );
  }

  return (
    <aside className="flex h-full w-full min-w-0 flex-col bg-bg-surface">
      {/* Pane 1 Header: Members + Search + Create Menu + Collapse */}
      <div className="flex h-11 shrink-0 items-center justify-between gap-1 border-b border-border/60 px-2.5">
        <Button
          variant="ghost"
          type="button"
          aria-expanded={membersPaneOpen}
          onClick={() => setMembersPaneOpen((prev) => !prev)}
          className="h-7 gap-1 px-1.5 text-xs font-semibold tracking-tight text-fg hover:bg-bg-hover"
        >
          <span className="truncate">{t("sidebar.membersPane")}</span>
          <CaretDown
            className={cn(
              "h-3 w-3 shrink-0 text-fg-subtle transition-transform duration-150",
              !membersPaneOpen && "-rotate-90",
            )}
          />
        </Button>

        <div className="flex shrink-0 items-center gap-0.5">
          <Tip label={t("sidebar.searchToggle")} side="bottom">
            <Button
              variant={searchOpen ? "secondary" : "ghost"}
              size="icon-sm"
              className="h-7 w-7"
              onClick={toggleSearch}
              aria-label={t("sidebar.searchToggle")}
              aria-pressed={searchOpen}
            >
              <MagnifyingGlass className="h-3.5 w-3.5" />
            </Button>
          </Tip>

          <DropdownMenu>
            <Tip label={t("sidebar.createMenuTip")} side="bottom">
              <DropdownMenuTrigger asChild>
                <Button
                  variant="secondary"
                  size="icon-sm"
                  className="h-7 w-7 rounded-md"
                  aria-label={t("sidebar.createMenuTip")}
                >
                  <Plus className="h-3.5 w-3.5" weight="bold" />
                </Button>
              </DropdownMenuTrigger>
            </Tip>
            <DropdownMenuContent align="end" className="w-44">
              <DropdownMenuItem
                disabled={!hasToken}
                onSelect={() => onCreateBot?.()}
              >
                <UserPlus className="h-3.5 w-3.5" />
                {t("sidebar.newMember")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={!hasToken || !chatState || chatOrgBusy}
                onSelect={() => onCreateGroup?.()}
              >
                <UsersThree className="h-3.5 w-3.5" />
                {t("chat.newGroup")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={!hasToken || !chatState || chatOrgBusy}
                onSelect={() => onCreateCategory?.()}
              >
                <FolderPlus className="h-3.5 w-3.5" />
                {t("chat.newCategory")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>

          <Tip label={t("sidebar.collapse")} side="bottom">
            <Button
              variant="ghost"
              size="icon-sm"
              className="h-7 w-7"
              onClick={onCollapse}
              aria-label={t("sidebar.collapse")}
            >
              <SidebarSimple className="h-4 w-4" />
            </Button>
          </Tip>
        </div>
      </div>

      {/* Pane 1 Body: Members (unified pinned zone + draggable in-place folders) */}
      {membersPaneOpen && (
        <div className="flex min-h-0 flex-1 flex-col">
          {!hasToken && (
            <div className="px-2.5 pt-2">
              <div className="flex items-center gap-1.5 rounded-md border border-status-warn/30 bg-status-warn-soft px-2.5 py-1.5 text-[11px] text-status-warn">
                <Lock className="h-3.5 w-3.5 shrink-0" />
                <span className="min-w-0 truncate">
                  {t("sidebar.readonlyBanner")}
                </span>
              </div>
            </div>
          )}

          {(searchOpen || channelQuery.length > 0) && (
            <div className="px-2.5 pt-2">
              <div className="relative flex items-center">
                <MagnifyingGlass className="pointer-events-none absolute left-2 h-3 w-3 text-fg-subtle" />
                <Input
                  autoFocus
                  value={channelQuery}
                  onChange={(e) => setChannelQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      setChannelQuery("");
                      setSearchOpen(false);
                    }
                  }}
                  placeholder={t("chat.searchChannels")}
                  className="h-7 pl-6 pr-6 text-[11px]"
                />
                {channelQuery && (
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    onClick={() => setChannelQuery("")}
                    aria-label={t("common.close")}
                    className="absolute right-0.5 h-6 w-6 text-fg-subtle hover:text-fg"
                  >
                    <X className="h-3 w-3" />
                  </Button>
                )}
              </div>
            </div>
          )}

          <ScrollArea
            className="min-h-0 flex-1 px-2 pt-2"
            viewportClassName="[&>div]:!block"
          >
            <div className="flex flex-col gap-2.5 pb-3">
              {/* Unified Pinned Zone above all folders/groups */}
              <div
                data-testid="pinned-zone"
                onDragOver={handlePinnedZoneDragOver}
                onDrop={handlePinnedZoneDrop}
                className={cn(
                  "flex flex-col gap-1 rounded-lg transition-colors",
                  dropTarget?.kind === "pinned" &&
                    "bg-sidebar-accent/35 ring-1 ring-primary/50",
                )}
              >
                <div
                  data-testid="pinned-superagent"
                  className={cn(
                    "relative flex items-center gap-2 rounded-lg border px-2.5 py-2 transition-colors",
                    activeChannelId === "superagent"
                      ? "border-transparent bg-sidebar-accent text-fg"
                      : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
                  )}
                >
                  <Button
                    variant="ghost"
                    type="button"
                    onClick={() => onSelectChannel?.("superagent")}
                    className="h-auto min-w-0 flex-1 items-center justify-start gap-2.5 whitespace-normal p-0 text-left flex"
                  >
                    <TomoLogo size={26} />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="truncate text-xs font-semibold text-fg">
                          {t("chat.superagentTitle")}
                        </span>
                        {runningWorkers > 0 ? (
                          <Badge
                            variant="info"
                            className="gap-1 py-0 text-[9px] font-mono"
                          >
                            <SpinnerGap className="h-2.5 w-2.5 animate-spin" />
                            {runningWorkers}
                          </Badge>
                        ) : (
                          <PushPin
                            weight="fill"
                            className="h-3 w-3 shrink-0 text-fg-subtle/70"
                          />
                        )}
                      </div>
                      <div className="truncate text-[10px] text-fg-subtle">
                        {chatState?.superagent_auto_dispatch
                          ? t("chat.superagentSubtitleAuto")
                          : t("chat.superagentSubtitleManual")}
                      </div>
                    </div>
                  </Button>
                </div>

                {pinnedGroups.map((g) => renderGroupRow(g, true))}
                {pinnedBots.map((b) => renderBotRow(b, true))}
              </div>

              <Separator className="my-0.5 opacity-60" />

              {/* Custom Categories (draggable reorder + drop target for channels, strictly in-place) */}
              {sortedCategories.map((cat, idx) => {
                const catGroups = unpinnedGroups.filter(
                  (g) => g.category_id === cat.id,
                );
                const catBots = unpinnedBots.filter(
                  (b) => botCatMap[b.id] === cat.id,
                );
                const isCatDragging =
                  dragPayload?.kind === "category" && dragPayload.id === cat.id;
                const isDropTarget =
                  dropTarget?.kind === "category-drop" &&
                  dropTarget.id === cat.id;
                const reorderBefore =
                  dropTarget?.kind === "category-reorder" &&
                  dropTarget.id === cat.id &&
                  dropTarget.position === "before";
                const reorderAfter =
                  dropTarget?.kind === "category-reorder" &&
                  dropTarget.id === cat.id &&
                  dropTarget.position === "after";

                return (
                  <div
                    key={cat.id}
                    data-testid={`category-${cat.id}`}
                    onDragOver={(e) => handleCategoryDragOver(e, cat.id)}
                    onDrop={(e) => handleCategoryDrop(e, cat.id)}
                    className={cn(
                      "flex flex-col gap-0.5 rounded-md transition-all",
                      isCatDragging && "opacity-45",
                      isDropTarget && "bg-sidebar-accent/35 ring-1 ring-primary/60",
                      reorderBefore && "border-t-2 border-primary pt-0.5",
                      reorderAfter && "border-b-2 border-primary pb-0.5",
                    )}
                  >
                    {renderCategoryHeader(cat, idx)}
                    {!cat.collapsed && (
                      <>
                        {catGroups.map((g) => renderGroupRow(g, false))}
                        {catBots.map((b) => renderBotRow(b, false))}
                      </>
                    )}
                  </div>
                );
              })}

              {/* Uncategorized Groups (strictly in-place sequential order) */}
              {uncatGroups.length > 0 && (
                <div
                  onDragOver={handleUncatDragOver}
                  onDrop={handleUncatDrop}
                  className={cn(
                    "flex flex-col gap-0.5 rounded-md transition-colors",
                    dropTarget?.kind === "category-drop" &&
                      dropTarget.id === null &&
                      "bg-sidebar-accent/35 ring-1 ring-primary/60",
                  )}
                >
                  {renderSectionHeader(
                    t("chat.groupsSection"),
                    uncatGroups.length,
                    groupsCollapsed,
                    () => setGroupsCollapsed((prev) => !prev),
                  )}
                  {!groupsCollapsed &&
                    uncatGroups.map((g) => renderGroupRow(g, false))}
                </div>
              )}

              {/* Uncategorized Bot DMs (strictly in-place sequential order) */}
              {uncatBots.length > 0 && (
                <div
                  onDragOver={handleUncatDragOver}
                  onDrop={handleUncatDrop}
                  className={cn(
                    "flex flex-col gap-0.5 rounded-md transition-colors",
                    dropTarget?.kind === "category-drop" &&
                      dropTarget.id === null &&
                      "bg-sidebar-accent/35 ring-1 ring-primary/60",
                  )}
                >
                  {renderSectionHeader(
                    t("chat.botsSection"),
                    uncatBots.length,
                    botsCollapsed,
                    () => setBotsCollapsed((prev) => !prev),
                  )}
                  {!botsCollapsed &&
                    uncatBots.map((b) => renderBotRow(b, false))}
                </div>
              )}
            </div>
          </ScrollArea>
        </div>
      )}

      {/* Keep bottom Projects pane anchored flush when both panes are collapsed */}
      {!membersPaneOpen && !projectsPaneOpen && <div className="flex-1" />}

      {/* Pane 2: Bottom-docked Projects top-level domain pane (Orca Fig. 2 pattern) */}
      <div
        data-testid="projects-pane"
        className={cn(
          "flex flex-col border-t border-border/60 bg-bg-surface",
          projectsPaneOpen
            ? membersPaneOpen
              ? "max-h-[40%] min-h-[140px] shrink-0"
              : "min-h-0 flex-1"
            : "shrink-0",
        )}
      >
        <div className="flex h-10 shrink-0 items-center justify-between gap-1 px-2.5">
          <Button
            variant="ghost"
            type="button"
            aria-expanded={projectsPaneOpen}
            onClick={() => setProjectsPaneOpen((prev) => !prev)}
            className="h-7 gap-1 px-1.5 text-xs font-semibold tracking-tight text-fg-muted hover:bg-bg-hover hover:text-fg"
          >
            <span className="truncate">{t("sidebar.projectsPane")}</span>
            <CaretDown
              className={cn(
                "h-3 w-3 shrink-0 text-fg-subtle transition-transform duration-150",
                !projectsPaneOpen && "-rotate-90",
              )}
            />
            {projectPaths.length > 0 && (
              <span className="ml-0.5 font-mono text-[10px] font-normal text-fg-subtle">
                {projectPaths.length}
              </span>
            )}
          </Button>
          {isTauri && onOpenRepoPicker && (
            <Tip label={t("desktop.openRepository")} side="top">
              <Button
                variant="ghost"
                size="icon-sm"
                className="h-7 w-7 text-fg-subtle hover:text-fg"
                onClick={onOpenRepoPicker}
                aria-label={t("desktop.openRepository")}
              >
                <Plus className="h-3.5 w-3.5" />
              </Button>
            </Tip>
          )}
        </div>

        {projectsPaneOpen && (
          <ScrollArea
            className="min-h-0 flex-1 px-2 pb-2"
            viewportClassName="[&>div]:!block"
          >
            <div className="flex flex-col gap-0.5">
              {projectPaths.length === 0 ? (
                <div className="flex flex-col items-start gap-2 px-2 py-2 text-[11px] text-fg-subtle">
                  <span>{t("desktop.noRecentRepos")}</span>
                  {onOpenRepoPicker && (
                    <Button
                      variant="outline"
                      size="sm"
                      className="h-7 gap-1.5 text-[11px]"
                      onClick={onOpenRepoPicker}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t("desktop.openRepository")}
                    </Button>
                  )}
                </div>
              ) : (
                projectPaths.map((path) => {
                  const isCurrent = path === effectiveRepoPath;
                  return (
                    <div
                      key={path}
                      className={cn(
                        "group/proj flex items-center gap-1 rounded-md px-1.5 py-1 transition-colors",
                        isCurrent
                          ? "bg-sidebar-accent text-fg"
                          : "text-fg-muted hover:bg-bg-hover hover:text-fg",
                      )}
                    >
                      <Button
                        variant="ghost"
                        type="button"
                        disabled={!isTauri && !isCurrent}
                        onClick={() => {
                          if (!isCurrent && isTauri) onSwitchRepo?.(path);
                        }}
                        className="h-auto min-w-0 flex-1 items-center justify-start gap-2 whitespace-normal p-0.5 text-left"
                      >
                        <GitBranch className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium text-fg">
                            {basename(path)}
                          </div>
                          <div className="truncate font-mono text-[10px] text-fg-subtle">
                            {isCurrent ? activeBranch : path}
                          </div>
                        </div>
                        {isCurrent && (
                          <Check className="h-3.5 w-3.5 shrink-0 text-fg" />
                        )}
                      </Button>
                      {onRemoveRecentRepo && !isCurrent && (
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          onClick={(e) => {
                            e.stopPropagation();
                            onRemoveRecentRepo(path);
                          }}
                          aria-label={t("desktop.removeRecent")}
                          className="h-6 w-6 text-fg-subtle opacity-0 hover:text-status-danger group-hover/proj:opacity-100 focus-visible:opacity-100"
                        >
                          <Trash className="h-3 w-3" />
                        </Button>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </ScrollArea>
        )}
      </div>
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
