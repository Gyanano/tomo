import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import type { WorkspaceView } from "./IconRail";
import {
  ArrowDown,
  ArrowUp,
  CaretDown,
  Check,
  Code,
  Copy,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Lock,
  MagnifyingGlass,
  PencilSimple,
  Plus,
  PushPin,
  SidebarSimple,
  SlidersHorizontal,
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
import {
  getAttemptDiff,
  getAttemptWorkspaceId,
  isTerminalState,
  type ThreadSummary,
} from "@/lib/selectors";
import { toast } from "@/components/ui/sonner";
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
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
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

interface PendingDrag {
  kind: "category" | "channel";
  id: string;
  label: string;
  pinned: boolean;
  startX: number;
  startY: number;
}

interface ActiveDrag extends PendingDrag {
  x: number;
  y: number;
}

type DropTarget =
  | { kind: "category-reorder"; id: string; position: "before" | "after" }
  | {
      kind: "item-reorder";
      targetId: string;
      categoryId: string | null;
      position: "before" | "after";
    }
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
  selectedAttemptId?: number | null;
  composing: boolean;
  threads: ThreadSummary[];
  isTauri?: boolean;
  activeRepoPath?: string | null;
  recentRepos?: string[];
  onSwitchRepo?: (path: string) => void;
  onOpenRepoPicker?: () => void;
  onRemoveRecentRepo?: (path: string) => void;
  onCreateBot?: () => void;
  onEditBot?: (bot: BotProfile) => void;
  onOpenSuperagentSettings?: () => void;
  onOpenBotWorkspace?: (botId: string) => void;
  onSelectChannel?: (channelId: string) => void;
  activeSessionWorkItemId?: number | null;
  onSelectChannelSession?: (channelId: string, workItemId: number | null) => void;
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
  onMoveAndReorderChannel?: (
    channelId: string,
    categoryId: string | null,
    targetChannelId: string | null,
    position: "before" | "after" | null,
    unpin?: boolean,
  ) => void;
  chatOrgBusy?: boolean;
  onSelectThread: (workItemId: number) => void;
  onAbortAttempt?: (attemptId: number) => void;
  onOpenTaskEditor?: (workspaceId: number) => void;
  onGcTaskWorkspaces?: (workItemId: number) => void;
  onCollapse: () => void;
}

const DRAG_THRESHOLD_PX = 5;

export function Sidebar({
  views,
  settings = null,
  chatState = null,
  activeChannelId = "superagent",
  hasToken,
  activeView,
  selectedWorkItemId,
  selectedAttemptId = null,
  composing,
  threads,
  isTauri = false,
  activeRepoPath = null,
  recentRepos = [],
  onSwitchRepo,
  onOpenRepoPicker,
  onRemoveRecentRepo,
  onCreateBot,
  onEditBot,
  onOpenSuperagentSettings,
  onOpenBotWorkspace,
  onSelectChannel,
  activeSessionWorkItemId: _activeSessionWorkItemId = null,
  onSelectChannelSession: _onSelectChannelSession,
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
  onMoveAndReorderChannel,
  chatOrgBusy = false,
  onSelectThread,
  onAbortAttempt,
  onOpenTaskEditor,
  onGcTaskWorkspaces,
  onCollapse,
}: SidebarProps) {
  const { t } = useI18n();
  const sidebarRef = useRef<HTMLElement | null>(null);
  const pendingDragRef = useRef<PendingDrag | null>(null);
  const activeDragRef = useRef<ActiveDrag | null>(null);
  const dropTargetRef = useRef<DropTarget | null>(null);
  const suppressClickRef = useRef(false);

  const [membersPaneOpen, setMembersPaneOpen] = useState(true);
  const [projectsPaneOpen, setProjectsPaneOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [channelQuery, setChannelQuery] = useState("");
  const [groupsCollapsed, setGroupsCollapsed] = useState(false);
  const [botsCollapsed, setBotsCollapsed] = useState(false);
  const [activeDrag, setActiveDrag] = useState<ActiveDrag | null>(null);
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

  const sortedCategoriesRef = useRef(sortedCategories);
  sortedCategoriesRef.current = sortedCategories;
  const callbacksRef = useRef({
    onReorderCategories,
    onTogglePinChannel,
    onMoveAndReorderChannel,
    onMoveChannelToCategory,
  });
  callbacksRef.current = {
    onReorderCategories,
    onTogglePinChannel,
    onMoveAndReorderChannel,
    onMoveChannelToCategory,
  };

  const updateDropTarget = (next: DropTarget | null) => {
    dropTargetRef.current = next;
    setDropTarget(next);
  };

  useEffect(() => {
    const computeTarget = (
      drag: ActiveDrag,
      clientX: number,
      clientY: number,
    ): DropTarget | null => {
      const root = sidebarRef.current;
      if (!root) return null;
      const rootRect = root.getBoundingClientRect();
      if (
        clientX < rootRect.left - 16 ||
        clientX > rootRect.right + 16 ||
        clientY < rootRect.top - 16 ||
        clientY > rootRect.bottom + 16
      ) {
        return null;
      }

      if (drag.kind === "category") {
        const catEls = Array.from(
          root.querySelectorAll<HTMLElement>("[data-dnd-cat]"),
        );
        if (catEls.length === 0) return null;
        let hit: { id: string; position: "before" | "after" } | null = null;
        let nearestDist = Infinity;
        for (const el of catEls) {
          const cid = el.dataset.dndCat;
          if (!cid) continue;
          const rect = el.getBoundingClientRect();
          const mid = rect.top + rect.height / 2;
          if (clientY >= rect.top && clientY <= rect.bottom) {
            if (cid === drag.id) return null;
            hit = { id: cid, position: clientY < mid ? "before" : "after" };
            break;
          }
          const dist = Math.min(
            Math.abs(clientY - rect.top),
            Math.abs(clientY - rect.bottom),
          );
          if (dist < nearestDist && cid !== drag.id) {
            nearestDist = dist;
            hit = { id: cid, position: clientY < mid ? "before" : "after" };
          }
        }
        return hit
          ? { kind: "category-reorder", id: hit.id, position: hit.position }
          : null;
      }

      // Channel (bot or group) drag hit testing
      const pinnedEl = root.querySelector<HTMLElement>("[data-dnd-pinned='true']");
      if (pinnedEl) {
        const pr = pinnedEl.getBoundingClientRect();
        if (
          clientY >= pr.top &&
          clientY <= pr.bottom &&
          clientX >= pr.left &&
          clientX <= pr.right
        ) {
          return { kind: "pinned" };
        }
      }

      const itemEls = Array.from(
        root.querySelectorAll<HTMLElement>("[data-dnd-item]"),
      );
      const dragKindPrefix = drag.id.split(":")[0];
      for (const el of itemEls) {
        const itemId = el.dataset.dndItem;
        if (!itemId || itemId === drag.id) continue;
        const rect = el.getBoundingClientRect();
        if (clientY >= rect.top && clientY <= rect.bottom) {
          const itemCatRaw = el.dataset.dndItemCat ?? "__uncat__";
          const catId = itemCatRaw === "__uncat__" ? null : itemCatRaw;
          // Only show sibling reorder preview line if same entity kind or superagent with bots
          const isBotLike = (id: string) =>
            id === "superagent" || id.startsWith("bot:");
          const sameKind =
            itemId.split(":")[0] === dragKindPrefix ||
            (isBotLike(itemId) && isBotLike(drag.id));
          if (sameKind) {
            const position =
              clientY < rect.top + rect.height / 2 ? "before" : "after";
            return {
              kind: "item-reorder",
              targetId: itemId,
              categoryId: catId,
              position,
            };
          }
          if (catId !== null) {
            return { kind: "category-drop", id: catId };
          }
        }
      }

      const catEls = Array.from(
        root.querySelectorAll<HTMLElement>("[data-dnd-cat]"),
      );
      for (const el of catEls) {
        const cid = el.dataset.dndCat;
        if (!cid) continue;
        const rect = el.getBoundingClientRect();
        if (clientY >= rect.top && clientY <= rect.bottom) {
          return { kind: "category-drop", id: cid };
        }
      }

      const uncatEls = Array.from(
        root.querySelectorAll<HTMLElement>("[data-dnd-uncat]"),
      );
      for (const el of uncatEls) {
        const rect = el.getBoundingClientRect();
        if (clientY >= rect.top && clientY <= rect.bottom) {
          return { kind: "category-drop", id: null };
        }
      }

      return null;
    };

    const onPointerMove = (e: PointerEvent) => {
      const pending = pendingDragRef.current;
      if (!pending && !activeDragRef.current) return;

      let drag = activeDragRef.current;
      if (!drag && pending) {
        const dist = Math.hypot(
          e.clientX - pending.startX,
          e.clientY - pending.startY,
        );
        if (dist < DRAG_THRESHOLD_PX) return;
        drag = { ...pending, x: e.clientX, y: e.clientY };
        activeDragRef.current = drag;
        pendingDragRef.current = null;
        suppressClickRef.current = true;
      } else if (drag) {
        drag = { ...drag, x: e.clientX, y: e.clientY };
        activeDragRef.current = drag;
      }

      if (drag) {
        setActiveDrag(drag);
        updateDropTarget(computeTarget(drag, e.clientX, e.clientY));
      }
    };

    const onPointerUp = () => {
      const drag = activeDragRef.current;
      const target = dropTargetRef.current;
      pendingDragRef.current = null;
      activeDragRef.current = null;
      setActiveDrag(null);
      updateDropTarget(null);

      if (drag && target) {
        const cbs = callbacksRef.current;
        if (drag.kind === "category" && target.kind === "category-reorder") {
          const ids = sortedCategoriesRef.current
            .map((c) => c.id)
            .filter((id) => id !== drag.id);
          const idx = ids.indexOf(target.id);
          if (idx >= 0) {
            ids.splice(target.position === "after" ? idx + 1 : idx, 0, drag.id);
            cbs.onReorderCategories?.(ids);
          }
        } else if (drag.kind === "channel") {
          if (target.kind === "pinned") {
            if (!drag.pinned) cbs.onTogglePinChannel?.(drag.id);
          } else if (target.kind === "item-reorder") {
            if (cbs.onMoveAndReorderChannel) {
              cbs.onMoveAndReorderChannel(
                drag.id,
                target.categoryId,
                target.targetId,
                target.position,
                drag.pinned,
              );
            } else {
              cbs.onMoveChannelToCategory?.(
                drag.id,
                target.categoryId,
                drag.pinned,
              );
            }
          } else if (target.kind === "category-drop") {
            cbs.onMoveAndReorderChannel?.(
              drag.id,
              target.id,
              null,
              null,
              drag.pinned,
            );
          }
        }
      }

      if (suppressClickRef.current) {
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 60);
      }
    };

    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerUp);
    return () => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onPointerUp);
    };
  }, []);

  const startPointerDrag = (
    e: ReactPointerEvent<HTMLElement>,
    payload: Omit<PendingDrag, "startX" | "startY">,
  ) => {
    if (!canOrganize || e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("[data-no-dnd]") || target?.closest('[role="menu"]')) {
      return;
    }
    pendingDragRef.current = {
      ...payload,
      startX: e.clientX,
      startY: e.clientY,
    };
  };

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

  const isSuperagentPinned = pinnedSet.has("superagent");
  const superagentCategoryId = botCatMap.superagent ?? null;
  const superagentInValidCategory =
    !isSuperagentPinned &&
    superagentCategoryId !== null &&
    sortedCategories.some((c) => c.id === superagentCategoryId);
  const superagentVisible =
    !q ||
    `${t("chat.superagentTitle")} superagent tomobot 总控`
      .toLowerCase()
      .includes(q);
  const showSuperagentPinned = isSuperagentPinned && superagentVisible;
  const showSuperagentInCategory = (catId: string) =>
    superagentVisible && superagentInValidCategory && superagentCategoryId === catId;
  const showSuperagentUncat =
    superagentVisible && !isSuperagentPinned && !superagentInValidCategory;

  const uncatGroups = unpinnedGroups.filter(
    (g) =>
      !g.category_id || !sortedCategories.some((c) => c.id === g.category_id),
  );
  const uncatBots = unpinnedBots.filter(
    (b) =>
      !botCatMap[b.id] ||
      !sortedCategories.some((c) => c.id === botCatMap[b.id]),
  );

  const moveCategoryByOffset = (categoryId: string, delta: -1 | 1) => {
    const idx = sortedCategories.findIndex((c) => c.id === categoryId);
    const nextIdx = idx + delta;
    if (idx < 0 || nextIdx < 0 || nextIdx >= sortedCategories.length) return;
    const ids = sortedCategories.map((c) => c.id);
    const [moved] = ids.splice(idx, 1);
    ids.splice(nextIdx, 0, moved);
    onReorderCategories?.(ids);
  };

  const renderDropLine = () => (
    <div
      data-testid="dnd-preview-line"
      className="pointer-events-none h-0.5 w-full rounded-full bg-primary"
    />
  );

  const renderGroupRow = (
    group: ChatGroup,
    pinnedCard = false,
    categoryId: string | null = null,
  ) => {
    const cid = `group:${group.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const members = (group.member_bot_ids ?? [])
      .map((id) => botById.get(id))
      .filter((b): b is BotProfile => Boolean(b));
    const last = lastMessageFor(cid);
    const isPinned = group.pinned || pinnedSet.has(cid);
    const isDragging = activeDrag?.kind === "channel" && activeDrag.id === cid;
    const lineBefore =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "before";
    const lineAfter =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "after";

    return (
      <div key={group.id} className="flex flex-col gap-0.5">
        {lineBefore && renderDropLine()}
        <ContextMenu>
          <ContextMenuTrigger asChild>
            <div
              data-testid={
                pinnedCard ? `pinned-group-${group.id}` : `group-${group.id}`
              }
              data-dnd-item={pinnedCard ? undefined : cid}
              data-dnd-item-cat={
                pinnedCard ? undefined : (categoryId ?? "__uncat__")
              }
              onPointerDown={(e) =>
                startPointerDrag(e, {
                  kind: "channel",
                  id: cid,
                  label: group.name,
                  pinned: isPinned,
                })
              }
              className={cn(
                "group/ch relative flex select-none items-center gap-2 border transition-colors",
                pinnedCard ? "rounded-lg px-2.5 py-2" : "rounded-md px-2 py-1.5",
                isDragging && "opacity-45",
                selected
                  ? "border-transparent bg-sidebar-accent text-fg"
                  : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
              )}
            >
              <Button
                variant="ghost"
                type="button"
                onClick={() => {
                  if (suppressClickRef.current) return;
                  onSelectChannel?.(cid);
                }}
                className={cn(
                  "h-auto min-w-0 flex-1 items-center justify-start whitespace-normal p-0 text-left flex pr-7",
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
                    {!pinnedCard && last ? (
                      <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle transition-opacity group-hover/ch:opacity-0">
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

              <div className="pointer-events-none absolute inset-y-0 right-1.5 flex items-center">
                <Tip
                  label={isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
                  side="right"
                >
                  <Button
                    data-no-dnd
                    data-no-press-scale
                    data-testid={`quick-pin-group-${group.id}`}
                    variant="ghost"
                    size="icon-sm"
                    disabled={!canOrganize}
                    onClick={(e) => {
                      e.stopPropagation();
                      onTogglePinChannel?.(cid);
                    }}
                    className={cn(
                      "pointer-events-auto h-6 w-6 text-fg-subtle transition-opacity hover:text-fg",
                      isPinned
                        ? "opacity-80 group-hover/ch:opacity-100"
                        : "opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100",
                    )}
                    aria-label={
                      isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")
                    }
                  >
                    <PushPin
                      weight={isPinned ? "fill" : "regular"}
                      className="h-3.5 w-3.5"
                    />
                  </Button>
                </Tip>
              </div>
            </div>
          </ContextMenuTrigger>
          <ContextMenuContent className="w-44">
            <ContextMenuItem
              disabled={!canOrganize}
              onSelect={() => onTogglePinChannel?.(cid)}
            >
              <PushPin
                weight={isPinned ? "fill" : "regular"}
                className="h-3.5 w-3.5"
              />
              {isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
            </ContextMenuItem>
            <ContextMenuItem
              disabled={!canOrganize}
              onSelect={() => onEditGroup?.(group)}
            >
              <UsersThree className="h-3.5 w-3.5" />
              {t("chat.editGroup")}
            </ContextMenuItem>
            {sortedCategories.length > 0 && (
              <ContextMenuSub>
                <ContextMenuSubTrigger disabled={!canOrganize}>
                  <FolderPlus className="h-3.5 w-3.5" />
                  {t("chat.moveToCategory")}
                </ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  <ContextMenuItem
                    disabled={!canOrganize}
                    onSelect={() =>
                      onMoveChannelToCategory?.(cid, null, isPinned)
                    }
                  >
                    {t("chat.noCategory")}
                    {!group.category_id && (
                      <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                    )}
                  </ContextMenuItem>
                  {sortedCategories.map((cat) => (
                    <ContextMenuItem
                      key={cat.id}
                      disabled={!canOrganize}
                      onSelect={() =>
                        onMoveChannelToCategory?.(cid, cat.id, isPinned)
                      }
                    >
                      <span className="truncate">{cat.name}</span>
                      {group.category_id === cat.id && (
                        <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                      )}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem
              disabled={!canOrganize}
              onSelect={() => onDeleteGroup?.(group.id)}
              className="text-status-danger data-[highlighted]:text-status-danger"
            >
              <Trash className="h-3.5 w-3.5" />
              {t("chat.deleteGroup")}
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
        {lineAfter && renderDropLine()}
      </div>
    );
  };

  const renderBotRow = (
    bot: BotProfile,
    pinnedCard = false,
    categoryId: string | null = null,
  ) => {
    const cid = `bot:${bot.id}`;
    const selected = activeView === "chat" && activeChannelId === cid;
    const last = lastMessageFor(cid);
    const isPinned = pinnedSet.has(cid);
    const countInfo = botCounts.get(bot.id);
    const attentionCount = countInfo?.attention ?? 0;
    const activeCount = countInfo?.active ?? 0;
    const badgeCount = attentionCount > 0 ? attentionCount : activeCount;
    const isDragging = activeDrag?.kind === "channel" && activeDrag.id === cid;
    const lineBefore =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "before";
    const lineAfter =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "after";

    return (
      <div key={bot.id} className="flex flex-col gap-0.5">
        {lineBefore && renderDropLine()}
        <ContextMenu>
          <ContextMenuTrigger asChild>
            <div
              data-testid={pinnedCard ? `pinned-bot-${bot.id}` : `bot-${bot.id}`}
              data-dnd-item={pinnedCard ? undefined : cid}
              data-dnd-item-cat={
                pinnedCard ? undefined : (categoryId ?? "__uncat__")
              }
              onPointerDown={(e) =>
                startPointerDrag(e, {
                  kind: "channel",
                  id: cid,
                  label: bot.name,
                  pinned: isPinned,
                })
              }
              className={cn(
                "group/ch relative flex select-none items-center gap-2 border transition-colors",
                pinnedCard ? "rounded-lg px-2.5 py-2" : "rounded-md px-2 py-1.5",
                isDragging && "opacity-45",
                selected
                  ? "border-transparent bg-sidebar-accent text-fg"
                  : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
              )}
            >
              <Button
                variant="ghost"
                type="button"
                onClick={() => {
                  if (suppressClickRef.current) return;
                  onSelectChannel?.(cid);
                }}
                className={cn(
                  "h-auto min-w-0 flex-1 items-center justify-start whitespace-normal p-0 text-left flex pr-7",
                  pinnedCard ? "gap-2.5" : "gap-2",
                )}
              >
                <div className="relative shrink-0">
                  <BotAvatar avatar={bot.avatar} size={pinnedCard ? 26 : 24} />
                  {badgeCount > 0 && (
                    <span
                      data-testid={`bot-badge-${bot.id}`}
                      className={cn(
                        "absolute -right-1 -top-1 flex h-4 min-w-[16px] items-center justify-center rounded-full px-1 font-mono text-[9px] font-semibold leading-none ring-2 ring-bg-surface tabular-nums",
                        attentionCount > 0
                          ? "bg-status-warn text-black"
                          : "bg-muted-foreground text-background",
                      )}
                    >
                      {badgeCount > 99 ? "99+" : badgeCount}
                    </span>
                  )}
                </div>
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
                    {!pinnedCard && last ? (
                      <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle transition-opacity group-hover/ch:opacity-0">
                        {formatRelativeTime(last.created_at_ms, t)}
                      </span>
                    ) : null}
                  </div>
                  <div className="truncate text-[10px] text-fg-subtle">
                    {last ? last.content : bot.role}
                  </div>
                </div>
              </Button>

              <div className="pointer-events-none absolute inset-y-0 right-1.5 flex items-center">
                <Tip
                  label={isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
                  side="right"
                >
                  <Button
                    data-no-dnd
                    data-no-press-scale
                    data-testid={`quick-pin-bot-${bot.id}`}
                    variant="ghost"
                    size="icon-sm"
                    disabled={!canOrganize}
                    onClick={(e) => {
                      e.stopPropagation();
                      onTogglePinChannel?.(cid);
                    }}
                    className={cn(
                      "pointer-events-auto h-6 w-6 text-fg-subtle transition-opacity hover:text-fg",
                      isPinned
                        ? "opacity-80 group-hover/ch:opacity-100"
                        : "opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100",
                    )}
                    aria-label={
                      isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")
                    }
                  >
                    <PushPin
                      weight={isPinned ? "fill" : "regular"}
                      className="h-3.5 w-3.5"
                    />
                  </Button>
                </Tip>
              </div>
            </div>
          </ContextMenuTrigger>
          <ContextMenuContent className="w-44">
            <ContextMenuItem
              disabled={!canOrganize}
              onSelect={() => onTogglePinChannel?.(cid)}
            >
              <PushPin
                weight={isPinned ? "fill" : "regular"}
                className="h-3.5 w-3.5"
              />
              {isPinned ? t("chat.unpinChannel") : t("chat.pinChannel")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => onOpenBotWorkspace?.(bot.id)}>
              <FolderOpen className="h-3.5 w-3.5" />
              {t("chat.openBotWorkspace")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => onEditBot?.(bot)}>
              <SlidersHorizontal className="h-3.5 w-3.5" />
              {t("rightSidebar.editBot")}
            </ContextMenuItem>
            {sortedCategories.length > 0 && (
              <ContextMenuSub>
                <ContextMenuSubTrigger disabled={!canOrganize}>
                  <FolderPlus className="h-3.5 w-3.5" />
                  {t("chat.moveToCategory")}
                </ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  <ContextMenuItem
                    disabled={!canOrganize}
                    onSelect={() =>
                      onMoveChannelToCategory?.(cid, null, isPinned)
                    }
                  >
                    {t("chat.noCategory")}
                    {!botCatMap[bot.id] && (
                      <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                    )}
                  </ContextMenuItem>
                  {sortedCategories.map((cat) => (
                    <ContextMenuItem
                      key={cat.id}
                      disabled={!canOrganize}
                      onSelect={() =>
                        onMoveChannelToCategory?.(cid, cat.id, isPinned)
                      }
                    >
                      <span className="truncate">{cat.name}</span>
                      {botCatMap[bot.id] === cat.id && (
                        <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                      )}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
          </ContextMenuContent>
        </ContextMenu>
        {lineAfter && renderDropLine()}
      </div>
    );
  };

  const renderSuperagentRow = (
    pinnedCard = false,
    categoryId: string | null = null,
  ) => {
    const cid = "superagent";
    const selected = activeView === "chat" && activeChannelId === cid;
    const isDragging = activeDrag?.kind === "channel" && activeDrag.id === cid;
    const lineBefore =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "before";
    const lineAfter =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid &&
      dropTarget.position === "after";

    return (
      <div key="superagent" className="flex flex-col gap-0.5">
        {lineBefore && renderDropLine()}
        <ContextMenu>
          <ContextMenuTrigger asChild>
            <div
              data-testid={pinnedCard ? "pinned-superagent" : "superagent-row"}
              data-dnd-item={pinnedCard ? undefined : cid}
              data-dnd-item-cat={
                pinnedCard ? undefined : (categoryId ?? "__uncat__")
              }
              onPointerDown={(e) =>
                startPointerDrag(e, {
                  kind: "channel",
                  id: cid,
                  label: t("chat.superagentTitle"),
                  pinned: isSuperagentPinned,
                })
              }
              className={cn(
                "group/ch relative flex select-none items-center gap-2 border transition-colors",
                pinnedCard ? "rounded-lg px-2.5 py-2" : "rounded-md px-2 py-1.5",
                isDragging && "opacity-45",
                selected
                  ? "border-transparent bg-sidebar-accent text-fg"
                  : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
              )}
            >
              <Button
                variant="ghost"
                type="button"
                onClick={() => {
                  if (suppressClickRef.current) return;
                  onSelectChannel?.(cid);
                }}
                className={cn(
                  "h-auto min-w-0 flex-1 items-center justify-start whitespace-normal p-0 text-left flex pr-7",
                  pinnedCard ? "gap-2.5" : "gap-2",
                )}
              >
                <TomoLogo size={pinnedCard ? 26 : 24} />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center justify-between gap-1.5">
                    <span
                      className={cn(
                        "truncate text-xs text-fg",
                        pinnedCard ? "font-semibold" : "font-medium",
                      )}
                    >
                      {t("chat.superagentTitle")}
                    </span>
                    {runningWorkers > 0 && (
                      <Badge
                        variant="info"
                        className="shrink-0 gap-1 py-0 text-[9px] font-mono transition-opacity group-hover/ch:opacity-0"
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

              <div className="pointer-events-none absolute inset-y-0 right-1.5 flex items-center">
                <Tip
                  label={
                    isSuperagentPinned
                      ? t("chat.unpinChannel")
                      : t("chat.pinChannel")
                  }
                  side="right"
                >
                  <Button
                    data-no-dnd
                    data-no-press-scale
                    data-testid="quick-pin-superagent"
                    variant="ghost"
                    size="icon-sm"
                    disabled={!canOrganize}
                    onClick={(e) => {
                      e.stopPropagation();
                      onTogglePinChannel?.(cid);
                    }}
                    className={cn(
                      "pointer-events-auto h-6 w-6 text-fg-subtle transition-opacity hover:text-fg",
                      isSuperagentPinned
                        ? "opacity-80 group-hover/ch:opacity-100"
                        : "opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100",
                    )}
                    aria-label={
                      isSuperagentPinned
                        ? t("chat.unpinChannel")
                        : t("chat.pinChannel")
                    }
                  >
                    <PushPin
                      weight={isSuperagentPinned ? "fill" : "regular"}
                      className="h-3.5 w-3.5"
                    />
                  </Button>
                </Tip>
              </div>
            </div>
          </ContextMenuTrigger>
          <ContextMenuContent className="w-44">
            <ContextMenuItem
              disabled={!canOrganize}
              onSelect={() => onTogglePinChannel?.(cid)}
            >
              <PushPin
                weight={isSuperagentPinned ? "fill" : "regular"}
                className="h-3.5 w-3.5"
              />
              {isSuperagentPinned
                ? t("chat.unpinChannel")
                : t("chat.pinChannel")}
            </ContextMenuItem>
            {sortedCategories.length > 0 && (
              <ContextMenuSub>
                <ContextMenuSubTrigger disabled={!canOrganize}>
                  <FolderPlus className="h-3.5 w-3.5" />
                  {t("chat.moveToCategory")}
                </ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  <ContextMenuItem
                    disabled={!canOrganize}
                    onSelect={() =>
                      onMoveChannelToCategory?.(cid, null, isSuperagentPinned)
                    }
                  >
                    {t("chat.noCategory")}
                    {!superagentCategoryId && (
                      <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                    )}
                  </ContextMenuItem>
                  {sortedCategories.map((cat) => (
                    <ContextMenuItem
                      key={cat.id}
                      disabled={!canOrganize}
                      onSelect={() =>
                        onMoveChannelToCategory?.(
                          cid,
                          cat.id,
                          isSuperagentPinned,
                        )
                      }
                    >
                      <span className="truncate">{cat.name}</span>
                      {superagentCategoryId === cat.id && (
                        <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                      )}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem
              onSelect={() => {
                if (onOpenSuperagentSettings) onOpenSuperagentSettings();
                else onCreateBot?.();
              }}
            >
              <SlidersHorizontal className="h-3.5 w-3.5" />
              {t("rightSidebar.editBot")}
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
        {lineAfter && renderDropLine()}
      </div>
    );
  };

  const renderCategoryHeader = (cat: ChatCategory, index: number) => {
    const catGroups = unpinnedGroups.filter((g) => g.category_id === cat.id);
    const catBots = unpinnedBots.filter((b) => botCatMap[b.id] === cat.id);
    const extraSuperagent = showSuperagentInCategory(cat.id) ? 1 : 0;
    const collapsed = Boolean(cat.collapsed);
    const canMoveUp = index > 0;
    const canMoveDown = index < sortedCategories.length - 1;
    return (
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div
            onPointerDown={(e) =>
              startPointerDrag(e, {
                kind: "category",
                id: cat.id,
                label: cat.name,
                pinned: false,
              })
            }
            className="group/cat flex select-none items-center justify-between gap-1 rounded px-1.5 hover:bg-bg-hover/50"
          >
            <Button
              variant="ghost"
              type="button"
              aria-expanded={!collapsed}
              onClick={() => {
                if (suppressClickRef.current) return;
                onToggleCategoryCollapse?.(cat.id);
              }}
              className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-1 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle hover:bg-transparent hover:text-fg-muted"
            >
              <CaretDown
                className={cn(
                  "h-3 w-3 shrink-0 transition-transform duration-150",
                  collapsed && "-rotate-90",
                )}
              />
              <span className="truncate">{cat.name}</span>
              <span className="ml-1 font-mono font-normal">
                {catGroups.length + catBots.length + extraSuperagent}
              </span>
            </Button>
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-40">
          <ContextMenuItem
            disabled={!canMoveUp || !canOrganize}
            onSelect={() => moveCategoryByOffset(cat.id, -1)}
          >
            <ArrowUp className="h-3.5 w-3.5" />
            {t("chat.moveCategoryUp")}
          </ContextMenuItem>
          <ContextMenuItem
            disabled={!canMoveDown || !canOrganize}
            onSelect={() => moveCategoryByOffset(cat.id, 1)}
          >
            <ArrowDown className="h-3.5 w-3.5" />
            {t("chat.moveCategoryDown")}
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem
            disabled={!canOrganize}
            onSelect={() => onRenameCategory?.(cat)}
          >
            <PencilSimple className="h-3.5 w-3.5" />
            {t("chat.renameCategory")}
          </ContextMenuItem>
          <ContextMenuItem
            disabled={!canOrganize}
            onSelect={() => onDeleteCategory?.(cat.id)}
            className="text-status-danger data-[highlighted]:text-status-danger"
          >
            <Trash className="h-3.5 w-3.5" />
            {t("chat.deleteCategory")}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    );
  };

  const renderSectionHeader = (
    label: string,
    count: number,
    collapsed: boolean,
    onToggle: () => void,
  ) => (
    <ContextMenu>
      <ContextMenuTrigger asChild>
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
      </ContextMenuTrigger>
      <ContextMenuContent className="w-44">
        <ContextMenuItem
          disabled={!hasToken}
          onSelect={() => onCreateBot?.()}
        >
          <UserPlus className="h-3.5 w-3.5" />
          {t("sidebar.newMember")}
        </ContextMenuItem>
        <ContextMenuItem
          disabled={!canOrganize}
          onSelect={() => onCreateGroup?.()}
        >
          <UsersThree className="h-3.5 w-3.5" />
          {t("chat.newGroup")}
        </ContextMenuItem>
        <ContextMenuItem
          disabled={!canOrganize}
          onSelect={() => onCreateCategory?.()}
        >
          <FolderPlus className="h-3.5 w-3.5" />
          {t("chat.newCategory")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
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
          {!isTauri && (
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
          )}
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
                  hasToken={hasToken}
                  items={grouped.attention}
                  selectedId={
                    activeView === "threads" && !composing
                      ? selectedWorkItemId
                      : null
                  }
                  selectedAttemptId={selectedAttemptId}
                  onSelect={onSelectThread}
                  onAbortAttempt={onAbortAttempt}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
                />
                <ThreadGroup
                  label={t("sidebar.groupActive")}
                  reviewBadgeLabel={t("sidebar.reviewBadge")}
                  tone="info"
                  views={views}
                  settings={settings}
                  hasToken={hasToken}
                  items={grouped.active}
                  selectedId={
                    activeView === "threads" && !composing
                      ? selectedWorkItemId
                      : null
                  }
                  selectedAttemptId={selectedAttemptId}
                  onSelect={onSelectThread}
                  onAbortAttempt={onAbortAttempt}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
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
                  hasToken={hasToken}
                  items={grouped.completed}
                  selectedId={
                    activeView === "threads" && !composing
                      ? selectedWorkItemId
                      : null
                  }
                  selectedAttemptId={selectedAttemptId}
                  onSelect={onSelectThread}
                  onAbortAttempt={onAbortAttempt}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
                />
              </Queue>
            )}
          </div>
        </ScrollArea>
      </aside>
    );
  }

  return (
    <aside
      ref={sidebarRef}
      onContextMenu={(e) => {
        const target = e.target as HTMLElement | null;
        if (!target?.closest('input,textarea,[contenteditable="true"]')) {
          e.preventDefault();
        }
      }}
      className="flex h-full w-full min-w-0 flex-col bg-bg-surface"
    >
      {/* Pane 1 Header: Members + Search + Create Menu (+ Collapse in browser mode) */}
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

          {!isTauri && (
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
          )}
        </div>
      </div>

      {/* Pane 1 Body: Members (unified pinned zone + pointer-draggable in-place folders) */}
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
              {(showSuperagentPinned ||
                pinnedGroups.length > 0 ||
                pinnedBots.length > 0 ||
                activeDrag?.kind === "channel") && (
                <>
                  <div
                    data-testid="pinned-zone"
                    data-dnd-pinned="true"
                    className={cn(
                      "flex flex-col gap-1 rounded-lg transition-colors",
                      !showSuperagentPinned &&
                        pinnedGroups.length === 0 &&
                        pinnedBots.length === 0 &&
                        "min-h-[36px] border border-dashed border-border-strong/70",
                      dropTarget?.kind === "pinned" &&
                        "bg-sidebar-accent/35 ring-1 ring-primary/50",
                    )}
                  >
                    {showSuperagentPinned &&
                      renderSuperagentRow(true, superagentCategoryId)}
                    {pinnedGroups.map((g) =>
                      renderGroupRow(g, true, g.category_id),
                    )}
                    {pinnedBots.map((b) =>
                      renderBotRow(b, true, botCatMap[b.id] ?? null),
                    )}
                  </div>
                  <Separator className="my-0.5 opacity-60" />
                </>
              )}

              {/* Custom Categories (pointer-draggable reorder + drop target, strictly in-place) */}
              {sortedCategories.map((cat, idx) => {
                const catGroups = unpinnedGroups.filter(
                  (g) => g.category_id === cat.id,
                );
                const catBots = unpinnedBots.filter(
                  (b) => botCatMap[b.id] === cat.id,
                );
                const isCatDragging =
                  activeDrag?.kind === "category" && activeDrag.id === cat.id;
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
                  <div key={cat.id} className="flex flex-col gap-0.5">
                    {reorderBefore && renderDropLine()}
                    <div
                      data-testid={`category-${cat.id}`}
                      data-dnd-cat={cat.id}
                      className={cn(
                        "flex flex-col gap-0.5 rounded-md transition-colors",
                        isCatDragging && "opacity-45",
                        isDropTarget &&
                          "bg-sidebar-accent/35 ring-1 ring-primary/60",
                      )}
                    >
                      {renderCategoryHeader(cat, idx)}
                      {!cat.collapsed && (
                        <>
                          {showSuperagentInCategory(cat.id) &&
                            renderSuperagentRow(false, cat.id)}
                          {catGroups.map((g) => renderGroupRow(g, false, cat.id))}
                          {catBots.map((b) => renderBotRow(b, false, cat.id))}
                        </>
                      )}
                    </div>
                    {reorderAfter && renderDropLine()}
                  </div>
                );
              })}

              {/* Uncategorized Groups */}
              {uncatGroups.length > 0 && (
                <div
                  data-dnd-uncat="true"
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
                    uncatGroups.map((g) => renderGroupRow(g, false, null))}
                </div>
              )}

              {/* Uncategorized Bot DMs */}
              {(uncatBots.length > 0 || showSuperagentUncat) && (
                <div
                  data-dnd-uncat="true"
                  className={cn(
                    "flex flex-col gap-0.5 rounded-md transition-colors",
                    dropTarget?.kind === "category-drop" &&
                      dropTarget.id === null &&
                      "bg-sidebar-accent/35 ring-1 ring-primary/60",
                  )}
                >
                  {renderSectionHeader(
                    t("chat.botsSection"),
                    uncatBots.length + (showSuperagentUncat ? 1 : 0),
                    botsCollapsed,
                    () => setBotsCollapsed((prev) => !prev),
                  )}
                  {!botsCollapsed && (
                    <>
                      {showSuperagentUncat && renderSuperagentRow(false, null)}
                      {uncatBots.map((b) => renderBotRow(b, false, null))}
                    </>
                  )}
                </div>
              )}
            </div>
          </ScrollArea>
        </div>
      )}

      {/* Keep bottom Projects pane anchored flush when both panes are collapsed */}
      {!membersPaneOpen && !projectsPaneOpen && <div className="flex-1" />}

      {/* Pane 2: Bottom-docked Projects top-level domain pane */}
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

      {/* Floating drag ghost pill */}
      {activeDrag && (
        <div
          style={{ left: activeDrag.x + 12, top: activeDrag.y + 12 }}
          className="pointer-events-none fixed z-50 rounded-md border border-border-strong bg-bg-elevated/95 px-2.5 py-1 text-xs font-medium text-fg shadow-lg"
        >
          {activeDrag.label}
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
  hasToken,
  items,
  selectedId,
  selectedAttemptId = null,
  onSelect,
  onAbortAttempt,
  onOpenTaskEditor,
  onGcTaskWorkspaces,
}: {
  label: string;
  reviewBadgeLabel: string;
  tone: "ok" | "warn" | "info" | "neutral";
  defaultOpen?: boolean;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  hasToken: boolean;
  items: ThreadSummary[];
  selectedId: number | null;
  selectedAttemptId?: number | null;
  onSelect: (workItemId: number) => void;
  onAbortAttempt?: (attemptId: number) => void;
  onOpenTaskEditor?: (workspaceId: number) => void;
  onGcTaskWorkspaces?: (workItemId: number) => void;
}) {
  const { t } = useI18n();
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
            const targetAttemptId =
              selected &&
              selectedAttemptId !== null &&
              thread.attemptIds.includes(selectedAttemptId)
                ? selectedAttemptId
                : thread.winnerAttemptId &&
                    thread.attemptIds.includes(thread.winnerAttemptId)
                  ? thread.winnerAttemptId
                  : (thread.attemptIds[thread.attemptIds.length - 1] ?? null);
            const targetDiff =
              targetAttemptId !== null
                ? getAttemptDiff(views, targetAttemptId)
                : null;
            const targetTerminal = targetDiff
              ? isTerminalState(targetDiff.state)
              : thread.group === "completed";
            const workspaceId =
              targetAttemptId !== null
                ? getAttemptWorkspaceId(views, targetAttemptId)
                : null;
            return (
              <ContextMenu key={thread.workItemId} modal={false}>
                <ContextMenuTrigger asChild>
                  <QueueItem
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
                </ContextMenuTrigger>
                <ContextMenuContent className="w-48">
                  <ContextMenuItem
                    onSelect={() => onSelect(thread.workItemId)}
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    {t("sidebar.taskOpen")}
                  </ContextMenuItem>
                  {workspaceId !== null && onOpenTaskEditor && (
                    <ContextMenuItem
                      disabled={!hasToken}
                      onSelect={() => onOpenTaskEditor(workspaceId)}
                    >
                      <Code className="h-3.5 w-3.5" />
                      {t("sidebar.taskOpenEditor")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem
                    onSelect={() => {
                      void navigator.clipboard
                        ?.writeText(`#${thread.workItemId} ${thread.title}`)
                        .then(() => toast.success(t("sidebar.taskCopied")));
                    }}
                  >
                    <Copy className="h-3.5 w-3.5" />
                    {t("sidebar.taskCopyTitle")}
                  </ContextMenuItem>
                  <ContextMenuSeparator />
                  {targetAttemptId !== null && onAbortAttempt && (
                    <ContextMenuItem
                      disabled={!hasToken || targetTerminal}
                      onSelect={() => onAbortAttempt(targetAttemptId)}
                    >
                      <X className="h-3.5 w-3.5" />
                      {t("sidebar.taskAbort")} #{targetAttemptId}
                    </ContextMenuItem>
                  )}
                  {onGcTaskWorkspaces && (
                    <ContextMenuItem
                      disabled={!hasToken || thread.group !== "completed"}
                      onSelect={() => onGcTaskWorkspaces(thread.workItemId)}
                    >
                      <Trash className="h-3.5 w-3.5" />
                      {t("sidebar.taskCleanup")}
                    </ContextMenuItem>
                  )}
                </ContextMenuContent>
              </ContextMenu>
            );
          })}
        </QueueList>
      </QueueSectionContent>
    </QueueSection>
  );
}
