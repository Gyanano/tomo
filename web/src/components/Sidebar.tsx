import { useState } from "react";
import { motion } from "motion/react";
import { TomoLogo } from "@/components/TomoLogo";
import {
  CaretUpDown,
  ChatText,
  Check,
  ClockCounterClockwise,
  Command,
  FlowArrow,
  FolderOpen,
  GearSix,
  GitBranch,
  Kanban,
  Lock,
  Moon,
  Plus,
  SidebarSimple,
  SpinnerGap,
  Sun,
  Trash,
  Tray,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  AppView,
  ResolvedTheme,
  UserSettings,
  ViewsSnapshot,
  WsStatus,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import { SPRING_SMOOTH } from "@/lib/motion";
import { basename, cn, driverLabel, shortRef } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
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

interface SidebarProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  installedClis: string[];
  wsStatus: WsStatus;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
  activeView: AppView;
  selectedWorkItemId: number | null;
  composing: boolean;
  pendingCount: number;
  threads: ThreadSummary[];
  isTauri?: boolean;
  activeRepoPath?: string | null;
  recentRepos?: string[];
  onSwitchRepo?: (path: string) => void;
  onOpenRepoPicker?: () => void;
  onRemoveRecentRepo?: (path: string) => void;
  onSelectView: (view: AppView) => void;
  onNewThread: () => void;
  onSelectThread: (workItemId: number) => void;
  onToggleTheme: () => void;
  onOpenPalette: () => void;
  onOpenSettings: () => void;
  onCollapse: () => void;
}

export function Sidebar({
  views,
  settings = null,
  installedClis,
  wsStatus,
  hasToken,
  resolvedTheme,
  activeView,
  selectedWorkItemId,
  composing,
  pendingCount,
  threads,
  isTauri = false,
  activeRepoPath = null,
  recentRepos = [],
  onSwitchRepo,
  onOpenRepoPicker,
  onRemoveRecentRepo,
  onSelectView,
  onNewThread,
  onSelectThread,
  onToggleTheme,
  onOpenPalette,
  onOpenSettings,
  onCollapse,
}: SidebarProps) {
  const { t } = useI18n();
  const [repoMenuOpen, setRepoMenuOpen] = useState(false);

  const effectiveRepoPath = activeRepoPath || views?.repo_path || "";
  const repoName = effectiveRepoPath
    ? basename(effectiveRepoPath)
    : t("sidebar.brand");
  const branch = views ? shortRef(views.default_target_ref) : "main";
  const installed = new Set(installedClis.map((c) => c.toLowerCase()));

  const grouped = {
    attention: threads.filter((th) => th.group === "attention"),
    active: threads.filter((th) => th.group === "active"),
    completed: threads.filter((th) => th.group === "completed"),
  };

  const navItems: Array<{
    id: AppView;
    label: string;
    icon: typeof ChatText;
    badge?: number;
  }> = [
    { id: "threads", label: t("sidebar.navThreads"), icon: ChatText },
    {
      id: "inbox",
      label: t("sidebar.navInbox"),
      icon: Tray,
      badge: pendingCount || undefined,
    },
    { id: "board", label: t("sidebar.navBoard"), icon: Kanban },
    { id: "dag", label: t("sidebar.navDag"), icon: FlowArrow },
    {
      id: "timeline",
      label: t("sidebar.navTimeline"),
      icon: ClockCounterClockwise,
    },
  ];

  const wsLabel =
    wsStatus === "connected"
      ? t("sidebar.wsConnected")
      : wsStatus === "reconnecting"
        ? t("sidebar.wsReconnecting")
        : t("sidebar.wsOffline");

  const themeToggleLabel =
    resolvedTheme === "dark"
      ? t("sidebar.switchToLight")
      : t("sidebar.switchToDark");

  const repoHeaderContent = (
    <div className="flex min-w-0 items-center gap-2">
      <TomoLogo size={26} />
      <div className="min-w-0 text-left">
        <div className="truncate text-xs font-semibold leading-tight text-fg">
          {repoName}
        </div>
        <div className="mt-0.5 flex items-center gap-1.5 text-[10px] leading-tight text-fg-muted">
          <GitBranch className="h-3 w-3 shrink-0" />
          <span className="truncate font-mono">{branch}</span>
        </div>
      </div>
    </div>
  );

  return (
    <aside className="flex h-full w-full min-w-0 flex-col bg-bg-surface">
      {/* macOS overlay traffic-light safe area + draggable header */}
      {isTauri && (
        <div
          data-tauri-drag-region
          className="h-8 w-full shrink-0"
          aria-hidden="true"
        />
      )}

      {/* Top workspace header */}
      <div
        data-tauri-drag-region={isTauri ? "" : undefined}
        className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5"
      >
        {isTauri && onOpenRepoPicker ? (
          <Popover open={repoMenuOpen} onOpenChange={setRepoMenuOpen}>
            <PopoverTrigger asChild>
              <button
                type="button"
                data-no-drag
                aria-label={t("desktop.switchRepository")}
                className="press-scale flex min-w-0 flex-1 items-center justify-between gap-1.5 rounded-md px-1.5 py-1 hover:bg-bg-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                {repoHeaderContent}
                <CaretUpDown className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
              </button>
            </PopoverTrigger>
            <PopoverContent align="start" className="w-[244px] p-1.5">
              <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                {t("desktop.recentRepositories")}
              </div>
              <div className="flex max-h-56 flex-col gap-0.5 overflow-y-auto thin-scroll">
                {recentRepos.length === 0 ? (
                  <div className="px-2 py-2.5 text-[11px] text-fg-subtle">
                    {t("desktop.noRecentRepos")}
                  </div>
                ) : (
                  recentRepos.map((path) => {
                    const isCurrent = path === effectiveRepoPath;
                    return (
                      <div
                        key={path}
                        className="group flex items-center gap-1 rounded-md px-1.5 py-1 hover:bg-bg-hover"
                      >
                        <button
                          type="button"
                          onClick={() => {
                            setRepoMenuOpen(false);
                            if (!isCurrent) onSwitchRepo?.(path);
                          }}
                          className="flex min-w-0 flex-1 items-center gap-2 text-left"
                        >
                          <GitBranch className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-xs font-medium text-fg">
                              {basename(path)}
                            </div>
                            <div className="truncate font-mono text-[10px] text-fg-subtle">
                              {path}
                            </div>
                          </div>
                          {isCurrent && (
                            <Check className="h-3.5 w-3.5 shrink-0 text-accent" />
                          )}
                        </button>
                        {onRemoveRecentRepo && !isCurrent && (
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              onRemoveRecentRepo(path);
                            }}
                            aria-label={t("desktop.removeRecent")}
                            className="rounded p-1 text-fg-subtle opacity-0 hover:bg-bg-elevated hover:text-status-danger group-hover:opacity-100 focus-visible:opacity-100"
                          >
                            <Trash className="h-3 w-3" />
                          </button>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
              <Separator className="my-1.5" />
              <button
                type="button"
                onClick={() => {
                  setRepoMenuOpen(false);
                  onOpenRepoPicker();
                }}
                className="press-scale flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-xs font-medium text-fg hover:bg-bg-hover"
              >
                <span className="flex items-center gap-2">
                  <FolderOpen className="h-3.5 w-3.5 text-accent" />
                  {t("desktop.openRepository")}
                </span>
                <kbd className="rounded border border-border bg-bg-elevated px-1 py-0.5 font-mono text-[10px] text-fg-subtle">
                  ⌘O
                </kbd>
              </button>
            </PopoverContent>
          </Popover>
        ) : (
          repoHeaderContent
        )}

        <div className="flex shrink-0 items-center gap-1" data-no-drag>
          <Tip
            label={t("sidebar.realtimeStream", { status: wsLabel })}
            side="bottom"
          >
            <span
              className={cn(
                "inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] font-medium",
                wsStatus === "connected" &&
                  "border-status-ok/30 bg-status-ok-soft text-status-ok",
                wsStatus === "reconnecting" &&
                  "border-status-warn/30 bg-status-warn-soft text-status-warn",
                wsStatus === "offline" &&
                  "border-status-danger/30 bg-status-danger-soft text-status-danger",
              )}
            >
              <span
                className={cn(
                  "h-1.5 w-1.5 rounded-full",
                  wsStatus === "connected" && "bg-status-ok",
                  wsStatus === "reconnecting" && "bg-status-warn",
                  wsStatus === "offline" && "bg-status-danger",
                )}
              />
              {wsStatus === "connected"
                ? t("sidebar.wsLive")
                : wsStatus === "reconnecting"
                  ? t("sidebar.wsSync")
                  : t("sidebar.wsOff")}
            </span>
          </Tip>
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
      </div>

      {/* Primary action + read-only indicator */}
      <div className="flex flex-col gap-2 px-3 pb-2 pt-3">
        <Button
          variant="default"
          className="w-full justify-center"
          onClick={onNewThread}
        >
          <Plus className="h-3.5 w-3.5" weight="bold" />
          {t("sidebar.newThread")}
        </Button>
        {!hasToken && (
          <div className="flex items-center gap-1.5 rounded-md border border-status-warn/30 bg-status-warn-soft px-2.5 py-1.5 text-[11px] text-status-warn">
            <Lock className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 truncate">
              {t("sidebar.readonlyBanner")}
            </span>
          </div>
        )}
      </div>

      {/* Navigation with shared layoutId sliding pill */}
      <nav
        aria-label={t("sidebar.primaryViews")}
        className="flex flex-col gap-0.5 px-2 py-1"
      >
        {navItems.map((item) => {
          const Icon = item.icon;
          const active =
            activeView === item.id &&
            !(item.id === "threads" && composing && selectedWorkItemId === null);
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => onSelectView(item.id)}
              className={cn(
                "press-scale relative flex h-8 w-full items-center justify-between gap-2 rounded-md px-2.5 text-xs font-medium",
                active
                  ? "text-fg"
                  : "text-fg-muted hover:bg-bg-hover/70 hover:text-fg",
              )}
            >
              {active && (
                <motion.span
                  layoutId="sidebar-nav-active"
                  transition={SPRING_SMOOTH}
                  className="absolute inset-0 rounded-md border border-border-strong bg-bg-elevated"
                />
              )}
              <span className="relative z-10 flex min-w-0 items-center gap-2">
                <Icon className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">{item.label}</span>
              </span>
              {typeof item.badge === "number" && item.badge > 0 && (
                <Badge
                  variant="warn"
                  className="relative z-10 font-mono text-[10px]"
                >
                  {item.badge}
                </Badge>
              )}
            </button>
          );
        })}
      </nav>

      <Separator className="my-2" />

      {/* Thread queue */}
      <ScrollArea className="flex-1 px-2">
        <div className="pb-3">
          {threads.length === 0 ? (
            <div className="px-2.5 py-6 text-center text-[11px] text-fg-subtle">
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
                defaultOpen={grouped.active.length === 0 && grouped.attention.length === 0}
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

      {/* Footer */}
      <div className="flex flex-col gap-2 border-t border-border px-3 py-2.5">
        <div className="flex items-center gap-1.5">
          <Button
            variant="outline"
            size="sm"
            className="flex-1 justify-between text-fg-muted"
            onClick={onOpenPalette}
          >
            <span className="flex items-center gap-1.5 truncate">
              <Command className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate">{t("sidebar.command")}</span>
            </span>
            <kbd className="rounded border border-border bg-bg-elevated px-1 py-0.5 font-mono text-[10px] text-fg-subtle">
              ⌘K
            </kbd>
          </Button>
          <Tip label={`${t("sidebar.settings")} (⌘,)`} side="top">
            <Button
              variant="outline"
              size="icon-sm"
              onClick={onOpenSettings}
              aria-label={t("sidebar.settings")}
            >
              <GearSix className="h-3.5 w-3.5" />
            </Button>
          </Tip>
          <Tip label={themeToggleLabel} side="top">
            <Button
              variant="outline"
              size="icon-sm"
              onClick={onToggleTheme}
              aria-label={themeToggleLabel}
            >
              {resolvedTheme === "dark" ? (
                <Sun className="h-3.5 w-3.5" />
              ) : (
                <Moon className="h-3.5 w-3.5" />
              )}
            </Button>
          </Tip>
        </div>

        <div className="flex items-center justify-between gap-2 text-[10px]">
          <span className="font-medium uppercase tracking-wider text-fg-subtle">
            {t("sidebar.clis")}
          </span>
          <div className="flex items-center gap-1">
            {(["claude", "codex"] as const).map((cli) => {
              const available = installed.has(cli);
              return (
                <Tip
                  key={cli}
                  label={
                    available
                      ? t("sidebar.cliDetected", { cli: driverLabel(cli) })
                      : t("sidebar.cliMissing", { cli: driverLabel(cli) })
                  }
                >
                  <Badge variant={available ? "ok" : "neutral"}>
                    {driverLabel(cli)}
                  </Badge>
                </Tip>
              );
            })}
          </div>
        </div>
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
                      variant={primaryBot.avatar}
                      size={18}
                      title={primaryBot.name}
                    />
                  ) : (
                    <QueueItemIndicator tone={tone} />
                  )}
                  <span className="truncate text-xs font-medium text-fg">
                    {thread.title}
                  </span>
                  {(thread.isRunning || thread.isReviewing) && (
                    <SpinnerGap className="ml-auto h-3 w-3 shrink-0 animate-spin text-accent" />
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
                      <span className="rounded border border-accent/35 bg-accent-soft px-1 py-px text-[9px] text-accent">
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
