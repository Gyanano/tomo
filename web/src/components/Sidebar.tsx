import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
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
  Prohibit,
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
  isAttemptAbortable,
  isTerminalState,
  type ThreadSummary,
} from "@/lib/selectors";
import { toast } from "@/components/ui/sonner";
import { useI18n } from "@/lib/i18n";
import { getAvailableBots, resolveBotForAttempt } from "@/lib/bots";
import { formatRelativeTime } from "@/lib/humanize";
import { stripMarkdown } from "@/lib/markdown";
import { basename, cn, shortRef } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { GroupAvatarMosaic } from "./ChatOrgDialogs";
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
  onDeleteBot?: (botId: string) => void;
  onOpenChannelWorkspace?: (channelId: string) => void;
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
  onCancelTask?: (workItemId: number) => void;
  onOpenTaskEditor?: (workspaceId: number) => void;
  onGcTaskWorkspaces?: (workItemId: number) => void;
  onDeleteTask?: (workItemId: number) => void;
  onCollapse: () => void;
}

interface PendingConfirm {
  title: string;
  description: string;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
}

/** Counted independently: one channel can have running work and work that waits for a human. */
interface ChannelCounts {
  attention: number;
  running: number;
}

interface ChannelRow {
  cid: string;
  testId: string;
  pinnedTestId: string;
  badgeTestId: string;
  pinTestId: string;
  name: string;
  subtitle: string;
  renderAvatar: (size: number) => ReactNode;
  counts: ChannelCounts;
  isPinned: boolean;
  /** Category the channel is filed under, which stays set while it is pinned. */
  assignedCategoryId: string | null;
  editLabel: string;
  /** Set when editing changes the chat organization instead of opening settings. */
  editNeedsOrganize?: boolean;
  onEdit: () => void;
  deleteLabel?: string;
  onDelete?: () => void;
}

const DRAG_THRESHOLD_PX = 5;
const PREVIEW_SOURCE_CHARS = 400;
const NO_COUNTS: ChannelCounts = { attention: 0, running: 0 };

function previewText(content: string): string {
  return stripMarkdown(content.slice(0, PREVIEW_SOURCE_CHARS))
    .replace(/\s+/g, " ")
    .trim();
}

function isClosedState(state: string): boolean {
  return isTerminalState(state) || state.toLowerCase().includes("abandoned");
}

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
  onDeleteBot,
  onOpenChannelWorkspace,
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
  onCancelTask,
  onOpenTaskEditor,
  onGcTaskWorkspaces,
  onDeleteTask,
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

  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm | null>(
    null,
  );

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

  const channelCounts = useMemo(() => {
    const counts = new Map<string, ChannelCounts>();
    // A group counts the tasks that were dispatched from its own channel.
    const groupsByWorkItem = new Map<number, Set<string>>();
    for (const g of chatState?.chat_groups ?? []) {
      const cid = `group:${g.id}`;
      for (const msg of chatState?.messages[cid] ?? []) {
        for (const wid of msg.linked_work_item_ids ?? []) {
          const cids = groupsByWorkItem.get(wid) ?? new Set<string>();
          cids.add(cid);
          groupsByWorkItem.set(wid, cids);
        }
      }
    }
    for (const th of threads) {
      const isAttn = th.group === "attention" || th.needsAttention;
      const isRun = th.isRunning || th.isReviewing;
      if (!isAttn && !isRun) continue;
      const cids = new Set<string>([
        "superagent",
        ...(groupsByWorkItem.get(th.workItemId) ?? []),
        ...th.attemptIds.map(
          (aid) => `bot:${resolveBotForAttempt(views, settings, aid).id}`,
        ),
      ]);
      for (const cid of cids) {
        const cur = counts.get(cid) ?? { ...NO_COUNTS };
        if (isAttn) cur.attention += 1;
        if (isRun) cur.running += 1;
        counts.set(cid, cur);
      }
    }
    const awaitingConfirm =
      Object.values(chatState?.messages ?? {})
        .flat()
        .filter((msg) => msg.pending_confirmation).length +
      (chatState?.bot_proposals ?? []).filter((p) => !p.confirmed).length;
    if (awaitingConfirm > 0) {
      const cur = counts.get("superagent") ?? { ...NO_COUNTS };
      cur.attention += awaitingConfirm;
      counts.set("superagent", cur);
    }
    return counts;
  }, [
    threads,
    views,
    settings,
    chatState?.chat_groups,
    chatState?.messages,
    chatState?.bot_proposals,
  ]);

  const grouped = {
    attention: threads.filter((th) => th.group === "attention"),
    active: threads.filter((th) => th.group === "active"),
    completed: threads.filter((th) => th.group === "completed"),
  };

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
    const list = chatState?.messages[cid] ?? [];
    // Command feedback cards carry untranslated fallback text, so previews skip them.
    for (let i = list.length - 1; i >= 0; i--) {
      if (!list[i].system_event) return list[i];
    }
    return null;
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

  const defaultGroupsCategoryId =
    sortedCategories.find((c) => c.id === "cat-groups")?.id ?? null;
  const defaultBotsCategoryId =
    sortedCategories.find((c) => c.id === "cat-bots")?.id ?? null;
  const validCategoryIds = new Set(sortedCategories.map((c) => c.id));
  const resolveGroupCategoryId = (raw: string | null | undefined) => {
    if (raw && validCategoryIds.has(raw)) return raw;
    return defaultGroupsCategoryId;
  };
  const resolveBotCategoryId = (botId: string) => {
    const raw = botCatMap[botId];
    if (raw && validCategoryIds.has(raw)) return raw;
    return defaultBotsCategoryId;
  };

  const isSuperagentPinned = pinnedSet.has("superagent");
  const superagentCategoryId = botCatMap.superagent ?? null;
  const effectiveSuperagentCategoryId = !isSuperagentPinned
    ? resolveBotCategoryId("superagent")
    : superagentCategoryId;
  const superagentInValidCategory =
    !isSuperagentPinned && effectiveSuperagentCategoryId !== null;
  const superagentVisible =
    !q ||
    `${t("chat.superagentTitle")} superagent tomobot 总控`
      .toLowerCase()
      .includes(q);
  const showSuperagentPinned = isSuperagentPinned && superagentVisible;
  const showSuperagentInCategory = (catId: string) =>
    superagentVisible &&
    superagentInValidCategory &&
    effectiveSuperagentCategoryId === catId;
  const showSuperagentUncat =
    superagentVisible && !isSuperagentPinned && !superagentInValidCategory;

  const uncatGroups = unpinnedGroups.filter(
    (g) => resolveGroupCategoryId(g.category_id) === null,
  );
  const uncatBots = unpinnedBots.filter(
    (b) => resolveBotCategoryId(b.id) === null,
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

  const renderChannelRow = (
    row: ChannelRow,
    pinnedCard: boolean,
    categoryId: string | null,
  ) => {
    const { cid, isPinned, counts } = row;
    const selected = activeView === "chat" && activeChannelId === cid;
    const last = lastMessageFor(cid);
    const badgeCount = counts.attention;
    const [dotClass, dotLabel] =
      counts.running > 0
        ? ["bg-status-ok", t("sidebar.channelRunning")]
        : counts.attention > 0
          ? ["bg-status-warn", t("sidebar.channelAttention")]
          : ["bg-fg-subtle/50", t("sidebar.channelIdle")];
    const pinLabel = isPinned ? t("chat.unpinChannel") : t("chat.pinChannel");
    const isDragging = activeDrag?.kind === "channel" && activeDrag.id === cid;
    const dropPosition =
      !pinnedCard &&
      dropTarget?.kind === "item-reorder" &&
      dropTarget.targetId === cid
        ? dropTarget.position
        : null;

    return (
      <div key={cid} className="flex flex-col gap-0.5">
        {dropPosition === "before" && renderDropLine()}
        <ContextMenu>
          <ContextMenuTrigger asChild>
            <div
              data-testid={pinnedCard ? row.pinnedTestId : row.testId}
              data-dnd-item={pinnedCard ? undefined : cid}
              data-dnd-item-cat={
                pinnedCard ? undefined : (categoryId ?? "__uncat__")
              }
              onPointerDown={(e) =>
                startPointerDrag(e, {
                  kind: "channel",
                  id: cid,
                  label: row.name,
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
                <div className="relative flex shrink-0">
                  {row.renderAvatar(pinnedCard ? 26 : 24)}
                  {badgeCount > 0 && (
                    <span
                      data-testid={row.badgeTestId}
                      className="absolute -right-1 -top-1 flex h-4 min-w-[16px] items-center justify-center rounded-full bg-status-warn px-1 font-mono text-[9px] font-semibold leading-none text-black ring-2 ring-bg-surface tabular-nums"
                    >
                      {badgeCount > 99 ? "99+" : badgeCount}
                    </span>
                  )}
                  <span
                    role="img"
                    aria-label={dotLabel}
                    title={dotLabel}
                    className={cn(
                      "absolute bottom-0 right-0 h-1.5 w-1.5 rounded-full ring-[1.5px] ring-bg-surface",
                      dotClass,
                    )}
                  />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="flex items-center justify-between gap-1.5">
                    <span
                      className={cn(
                        "truncate text-xs text-fg",
                        pinnedCard ? "font-semibold" : "font-medium",
                      )}
                    >
                      {row.name}
                    </span>
                    {!pinnedCard && last ? (
                      <span className="shrink-0 font-mono text-[10px] tabular-nums text-fg-subtle transition-opacity group-hover/ch:opacity-0">
                        {formatRelativeTime(last.created_at_ms, t)}
                      </span>
                    ) : null}
                  </div>
                  <div className="truncate text-[10px] text-fg-subtle">
                    {row.subtitle}
                  </div>
                </div>
              </Button>

              <div className="pointer-events-none absolute inset-y-0 right-1.5 flex shrink-0 items-center">
                <Tip label={pinLabel} side="right">
                  <Button
                    data-no-dnd
                    data-no-press-scale
                    data-testid={row.pinTestId}
                    variant="ghost"
                    size="icon-sm"
                    disabled={!canOrganize}
                    onClick={(e) => {
                      e.stopPropagation();
                      onTogglePinChannel?.(cid);
                    }}
                    className={cn(
                      "pointer-events-auto h-6 w-6 shrink-0 text-fg-subtle transition-opacity hover:text-fg",
                      isPinned
                        ? "opacity-80 group-hover/ch:opacity-100"
                        : "opacity-0 group-hover/ch:opacity-100 focus-visible:opacity-100",
                    )}
                    aria-label={pinLabel}
                  >
                    <PushPin
                      weight={isPinned ? "fill" : "regular"}
                      className="h-3.5 w-3.5 shrink-0"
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
              {pinLabel}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => onOpenChannelWorkspace?.(cid)}>
              <FolderOpen className="h-3.5 w-3.5" />
              {t("chat.openBotWorkspace")}
            </ContextMenuItem>
            <ContextMenuItem
              disabled={row.editNeedsOrganize && !canOrganize}
              onSelect={row.onEdit}
            >
              <SlidersHorizontal className="h-3.5 w-3.5" />
              {row.editLabel}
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
                    {!row.assignedCategoryId && (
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
                      {row.assignedCategoryId === cat.id && (
                        <Check className="ml-auto h-3.5 w-3.5 text-fg-subtle" />
                      )}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
            {row.onDelete && (
              <>
                <ContextMenuSeparator />
                <ContextMenuItem
                  disabled={!canOrganize}
                  onSelect={row.onDelete}
                  className="text-status-danger data-[highlighted]:text-status-danger"
                >
                  <Trash className="h-3.5 w-3.5" />
                  {row.deleteLabel}
                </ContextMenuItem>
              </>
            )}
          </ContextMenuContent>
        </ContextMenu>
        {dropPosition === "after" && renderDropLine()}
      </div>
    );
  };

  const requestDelete = (label: string, name: string, onConfirm: () => void) =>
    setPendingConfirm({
      title: label,
      description: name,
      confirmLabel: t("common.delete"),
      cancelLabel: t("common.cancel"),
      onConfirm,
    });

  const renderGroupRow = (
    group: ChatGroup,
    pinnedCard = false,
    categoryId: string | null = null,
  ) => {
    const cid = `group:${group.id}`;
    const members = (group.member_bot_ids ?? [])
      .map((id) => botById.get(id))
      .filter((b): b is BotProfile => Boolean(b));
    const last = lastMessageFor(cid);
    return renderChannelRow(
      {
        cid,
        testId: `group-${group.id}`,
        pinnedTestId: `pinned-group-${group.id}`,
        badgeTestId: `group-badge-${group.id}`,
        pinTestId: `quick-pin-group-${group.id}`,
        name: group.name,
        subtitle: last
          ? previewText(last.content)
          : `${members.length} ${t("chat.groupsSection")}`,
        renderAvatar: (size) => <GroupAvatarMosaic bots={members} size={size} />,
        counts: channelCounts.get(cid) ?? NO_COUNTS,
        isPinned: group.pinned || pinnedSet.has(cid),
        assignedCategoryId: group.category_id,
        editLabel: t("chat.editGroup"),
        editNeedsOrganize: true,
        onEdit: () => onEditGroup?.(group),
        deleteLabel: t("chat.deleteGroup"),
        onDelete: () =>
          requestDelete(t("chat.deleteGroup"), group.name, () =>
            onDeleteGroup?.(group.id),
          ),
      },
      pinnedCard,
      categoryId,
    );
  };

  const renderBotRow = (
    bot: BotProfile,
    pinnedCard = false,
    categoryId: string | null = null,
  ) => {
    const cid = `bot:${bot.id}`;
    const last = lastMessageFor(cid);
    return renderChannelRow(
      {
        cid,
        testId: `bot-${bot.id}`,
        pinnedTestId: `pinned-bot-${bot.id}`,
        badgeTestId: `bot-badge-${bot.id}`,
        pinTestId: `quick-pin-bot-${bot.id}`,
        name: bot.name,
        subtitle: last ? previewText(last.content) : bot.role,
        renderAvatar: (size) => <BotAvatar avatar={bot.avatar} size={size} />,
        counts: channelCounts.get(cid) ?? NO_COUNTS,
        isPinned: pinnedSet.has(cid),
        assignedCategoryId: botCatMap[bot.id] ?? null,
        editLabel: t("rightSidebar.editBot"),
        onEdit: () => onEditBot?.(bot),
        deleteLabel: t("common.delete"),
        onDelete: () =>
          requestDelete(t("common.delete"), bot.name, () =>
            onDeleteBot?.(bot.id),
          ),
      },
      pinnedCard,
      categoryId,
    );
  };

  const renderSuperagentRow = (
    pinnedCard = false,
    categoryId: string | null = null,
  ) =>
    renderChannelRow(
      {
        cid: "superagent",
        testId: "superagent-row",
        pinnedTestId: "pinned-superagent",
        badgeTestId: "superagent-badge",
        pinTestId: "quick-pin-superagent",
        name: t("chat.superagentTitle"),
        subtitle: chatState?.superagent_auto_dispatch
          ? t("chat.superagentSubtitleAuto")
          : t("chat.superagentSubtitleManual"),
        renderAvatar: (size) => <TomoLogo size={size} />,
        counts: channelCounts.get("superagent") ?? NO_COUNTS,
        isPinned: isSuperagentPinned,
        assignedCategoryId: superagentCategoryId,
        editLabel: t("rightSidebar.editBot"),
        onEdit: () => onOpenSuperagentSettings?.(),
      },
      pinnedCard,
      categoryId,
    );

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

  const requestCancelTask = (workItemId: number) =>
    setPendingConfirm({
      title: t("sidebar.taskCancelConfirmTitle", { id: workItemId }),
      description: t("sidebar.taskCancelConfirmDesc"),
      confirmLabel: t("sidebar.taskCancel"),
      cancelLabel: t("sidebar.taskKeep"),
      onConfirm: () => onCancelTask?.(workItemId),
    });

  const confirmDialog = (
    <AlertDialog
      open={pendingConfirm !== null}
      onOpenChange={(open) => {
        if (!open) setPendingConfirm(null);
      }}
    >
      {pendingConfirm && (
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{pendingConfirm.title}</AlertDialogTitle>
            <AlertDialogDescription>
              {pendingConfirm.description}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{pendingConfirm.cancelLabel}</AlertDialogCancel>
            <AlertDialogAction onClick={pendingConfirm.onConfirm}>
              {pendingConfirm.confirmLabel}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      )}
    </AlertDialog>
  );

  if (activeView !== "chat") {
    return (
      <aside className="flex h-full w-full min-w-0 flex-col bg-bg-surface">
        {confirmDialog}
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
                  onCancelTask={onCancelTask ? requestCancelTask : undefined}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
                  onDeleteTask={onDeleteTask}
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
                  onCancelTask={onCancelTask ? requestCancelTask : undefined}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
                  onDeleteTask={onDeleteTask}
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
                  onCancelTask={onCancelTask ? requestCancelTask : undefined}
                  onOpenTaskEditor={onOpenTaskEditor}
                  onGcTaskWorkspaces={onGcTaskWorkspaces}
                  onDeleteTask={onDeleteTask}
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
      {confirmDialog}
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
                  (g) => resolveGroupCategoryId(g.category_id) === cat.id,
                );
                const catBots = unpinnedBots.filter(
                  (b) => resolveBotCategoryId(b.id) === cat.id,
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

              {/* Uncategorized Groups (only shown if default category was deleted) */}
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
                    t("chat.uncategorizedSection"),
                    uncatGroups.length,
                    groupsCollapsed,
                    () => setGroupsCollapsed((prev) => !prev),
                  )}
                  {!groupsCollapsed &&
                    uncatGroups.map((g) => renderGroupRow(g, false, null))}
                </div>
              )}

              {/* Uncategorized Bot DMs (only shown if default category was deleted) */}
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
                    t("chat.uncategorizedSection"),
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
  onCancelTask,
  onOpenTaskEditor,
  onGcTaskWorkspaces,
  onDeleteTask,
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
  onCancelTask?: (workItemId: number) => void;
  onOpenTaskEditor?: (workspaceId: number) => void;
  onGcTaskWorkspaces?: (workItemId: number) => void;
  onDeleteTask?: (workItemId: number) => void;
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
              ? isClosedState(targetDiff.state)
              : thread.group === "completed";
            const isTaskOpen =
              !isClosedState(thread.state) &&
              typeof thread.winnerAttemptId !== "number";
            const canAbort =
              isTaskOpen &&
              targetAttemptId !== null &&
              isAttemptAbortable(views, targetAttemptId);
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
                      disabled={!hasToken || !canAbort}
                      onSelect={() => onAbortAttempt(targetAttemptId)}
                    >
                      <X className="h-3.5 w-3.5" />
                      {t("sidebar.taskAbort")} #{targetAttemptId}
                    </ContextMenuItem>
                  )}
                  {targetAttemptId !== null && onCancelTask && (
                    <ContextMenuItem
                      disabled={!hasToken || !isTaskOpen}
                      onSelect={() => onCancelTask(thread.workItemId)}
                    >
                      <Prohibit className="h-3.5 w-3.5" />
                      {t("sidebar.taskCancel")}
                    </ContextMenuItem>
                  )}
                  {onGcTaskWorkspaces && (
                    <ContextMenuItem
                      disabled={
                        !hasToken ||
                        !(thread.group === "completed" || targetTerminal)
                      }
                      onSelect={() => onGcTaskWorkspaces(thread.workItemId)}
                    >
                      <Trash className="h-3.5 w-3.5" />
                      {t("sidebar.taskCleanup")}
                    </ContextMenuItem>
                  )}
                  {onDeleteTask && (
                    <ContextMenuItem
                      disabled={
                        !hasToken ||
                        !(thread.group === "completed" || targetTerminal)
                      }
                      className="text-status-danger focus:text-status-danger"
                      onSelect={() => onDeleteTask(thread.workItemId)}
                    >
                      <Trash className="h-3.5 w-3.5" />
                      {t("sidebar.taskDelete")}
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
