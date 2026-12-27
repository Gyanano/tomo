import {
  ChatText,
  ClockCounterClockwise,
  Command,
  FlowArrow,
  GearSix,
  GitBranch,
  Kanban,
  Lock,
  Moon,
  Plus,
  SidebarSimple,
  SpinnerGap,
  Sun,
  Tray,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  AppView,
  ResolvedTheme,
  ViewsSnapshot,
  WsStatus,
} from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { basename, cn, driverLabel, shortRef } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Tip } from "@/components/ui/tooltip";

interface SidebarProps {
  views: ViewsSnapshot | null;
  installedClis: string[];
  wsStatus: WsStatus;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
  activeView: AppView;
  selectedWorkItemId: number | null;
  composing: boolean;
  pendingCount: number;
  threads: ThreadSummary[];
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
  installedClis,
  wsStatus,
  hasToken,
  resolvedTheme,
  activeView,
  selectedWorkItemId,
  composing,
  pendingCount,
  threads,
  onSelectView,
  onNewThread,
  onSelectThread,
  onToggleTheme,
  onOpenPalette,
  onOpenSettings,
  onCollapse,
}: SidebarProps) {
  const { t } = useI18n();
  const repoName = views ? basename(views.repo_path) : t("sidebar.brand");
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

  return (
    <aside className="flex h-full w-[260px] shrink-0 flex-col border-r border-border bg-bg-surface">
      {/* Top workspace header */}
      <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
        <div className="flex min-w-0 items-center gap-2">
          <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded border border-border-strong bg-bg-elevated font-mono text-[11px] font-bold text-fg">
            T
          </div>
          <div className="min-w-0">
            <div className="truncate text-xs font-semibold leading-tight text-fg">
              {repoName}
            </div>
            <div className="mt-0.5 flex items-center gap-1.5 text-[10px] leading-tight text-fg-muted">
              <GitBranch className="h-3 w-3 shrink-0" />
              <span className="truncate font-mono">{branch}</span>
            </div>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1">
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

      {/* Navigation */}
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
                "flex h-8 w-full items-center justify-between gap-2 rounded-md border px-2.5 text-xs font-medium transition-colors",
                active
                  ? "border-border-strong bg-bg-elevated text-fg"
                  : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
              )}
            >
              <span className="flex min-w-0 items-center gap-2">
                <Icon className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">{item.label}</span>
              </span>
              {typeof item.badge === "number" && item.badge > 0 && (
                <Badge variant="warn" className="font-mono text-[10px]">
                  {item.badge}
                </Badge>
              )}
            </button>
          );
        })}
      </nav>

      <Separator className="my-2" />

      {/* Thread list */}
      <ScrollArea className="flex-1 px-2">
        <div className="flex flex-col gap-3 pb-3">
          {threads.length === 0 ? (
            <div className="px-2.5 py-6 text-center text-[11px] text-fg-subtle">
              {t("sidebar.emptyThreads")}
            </div>
          ) : (
            <>
              <ThreadGroup
                label={t("sidebar.groupAttention")}
                reviewBadgeLabel={t("sidebar.reviewBadge")}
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
                items={grouped.completed}
                selectedId={
                  activeView === "threads" && !composing
                    ? selectedWorkItemId
                    : null
                }
                onSelect={onSelectThread}
              />
            </>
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
  items,
  selectedId,
  onSelect,
}: {
  label: string;
  reviewBadgeLabel: string;
  items: ThreadSummary[];
  selectedId: number | null;
  onSelect: (workItemId: number) => void;
}) {
  if (items.length === 0) return null;

  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-center justify-between px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
        <span>{label}</span>
        <span className="font-mono">{items.length}</span>
      </div>
      {items.map((thread) => {
        const selected = selectedId === thread.workItemId;
        return (
          <button
            key={thread.workItemId}
            type="button"
            onClick={() => onSelect(thread.workItemId)}
            className={cn(
              "flex w-full flex-col gap-1 rounded-md border px-2.5 py-2 text-left transition-colors",
              selected
                ? "border-border-strong bg-bg-elevated text-fg"
                : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
            )}
          >
            <div className="flex min-w-0 items-center gap-1.5">
              {thread.isRunning || thread.isReviewing ? (
                <SpinnerGap className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
              ) : thread.needsAttention ? (
                <WarningCircle className="h-3.5 w-3.5 shrink-0 text-status-warn" />
              ) : null}
              <span className="shrink-0 font-mono text-[10px] text-fg-subtle">
                #{thread.workItemId}
              </span>
              <span className="truncate text-xs font-medium text-fg">
                {thread.title}
              </span>
            </div>
            <div className="flex items-center justify-between gap-1.5">
              <div className="flex min-w-0 flex-wrap items-center gap-1">
                {thread.drivers.slice(0, 2).map((d) => (
                  <span
                    key={d}
                    className="rounded border border-border bg-bg-base px-1 py-px font-mono text-[10px] text-fg-subtle"
                  >
                    {d}
                  </span>
                ))}
                {thread.isReviewing && (
                  <span className="rounded border border-accent/35 bg-accent-soft px-1 py-px font-mono text-[10px] text-accent">
                    {reviewBadgeLabel}
                  </span>
                )}
                {thread.attemptIds.length > 1 && (
                  <span className="font-mono text-[10px] text-fg-subtle">
                    x{thread.attemptIds.length}
                  </span>
                )}
              </div>
              {thread.changedFilesCount > 0 && (
                <span className="shrink-0 font-mono text-[10px] text-fg-subtle">
                  {thread.changedFilesCount}f
                </span>
              )}
            </div>
          </button>
        );
      })}
    </div>
  );
}
