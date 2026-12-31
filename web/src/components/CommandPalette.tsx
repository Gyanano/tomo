import { shortcut } from "@/lib/desktop";
import { useEffect, useState } from "react";
import {
  CalendarBlank,
  ChatCircle,
  ChatText,
  CheckCircle,
  ClockCounterClockwise,
  FileText,
  FlowArrow,
  FolderOpen,
  GearSix,
  GitDiff,
  GitMerge,
  Kanban,
  Moon,
  Plus,
  PuzzlePiece,
  SquaresFour,
  StopCircle,
  Sun,
  Tray,
} from "@phosphor-icons/react";
import { searchGlobal } from "@/lib/api";
import type {
  BotProfile,
  GlobalSearchHit,
  ResolvedTheme,
  ViewsSnapshot,
} from "@/lib/types";
import type { WorkspaceView } from "@/components/IconRail";
import type { PluginDescriptor } from "@/plugins/registry";
import { isAttemptAbortable, type ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { stripMarkdown } from "@/lib/markdown";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { Kbd } from "@/components/ui/kbd";

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  token?: string | null;
  threads: ThreadSummary[];
  bots?: BotProfile[];
  selectedAttemptId: number | null;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
  isTauri?: boolean;
  onOpenRepo?: () => void;
  onSelectView: (view: WorkspaceView) => void;
  enabledPlugins?: readonly PluginDescriptor[];
  onOpenPlugin?: (pluginId: string) => void;
  onSelectBot?: (botId: string) => void;
  onSelectSearchHit?: (hit: GlobalSearchHit) => void;
  onSelectThread: (workItemId: number) => void;
  onNewThread: () => void;
  onToggleInspector: () => void;
  onOpenSettings: () => void;
  onToggleTheme: () => void;
  onVerifyMerge: (attemptId: number) => void;
  onReview: (attemptId: number) => void;
  onAbort: (attemptId: number) => void;
  /** Without it, Verify & Merge is offered for every attempt. */
  views?: ViewsSnapshot | null;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  /** Opens the recipe dialog. Falls back to `onVerifyMerge`. */
  onOpenVerifyMerge?: (attemptId: number) => void;
}

export function CommandPalette({
  open,
  onOpenChange,
  token = null,
  threads,
  bots = [],
  selectedAttemptId,
  hasToken,
  resolvedTheme,
  isTauri = false,
  onOpenRepo,
  onSelectView,
  enabledPlugins = [],
  onOpenPlugin,
  onSelectBot,
  onSelectSearchHit,
  onSelectThread,
  onNewThread,
  onToggleInspector,
  onOpenSettings,
  onToggleTheme,
  onVerifyMerge,
  onReview,
  onAbort,
  views,
  onAdoptDecision,
  onOpenVerifyMerge,
}: CommandPaletteProps) {
  const { t } = useI18n();
  const readiness =
    views !== undefined && selectedAttemptId !== null
      ? getAttemptMergeReadiness(views, selectedAttemptId)
      : null;
  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<GlobalSearchHit[]>([]);

  useEffect(() => {
    if (!open) {
      setSearchQuery("");
      setSearchHits([]);
      return;
    }
    const q = searchQuery.trim();
    if (!hasToken || q.length < 2) {
      setSearchHits([]);
      return;
    }
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void searchGlobal(q, token, { limit: 12, signal: controller.signal })
        .then((res) => setSearchHits(res.hits ?? []))
        .catch(() => {
          if (!controller.signal.aborted) setSearchHits([]);
        });
    }, 220);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [open, searchQuery, hasToken, token]);

  const run = (fn: () => void) => {
    onOpenChange(false);
    fn();
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        hideClose
        fast
        className="max-w-lg overflow-hidden p-0"
        aria-describedby={undefined}
      >
        <DialogTitle className="sr-only">{t("palette.title")}</DialogTitle>
        <Command label={t("palette.title")}>
          <CommandInput
            autoFocus
            value={searchQuery}
            onValueChange={setSearchQuery}
            placeholder={t("palette.placeholder")}
          />
          <CommandList>
            <CommandEmpty>{t("palette.empty")}</CommandEmpty>

            {searchHits.length > 0 && onSelectSearchHit && (
              <CommandGroup heading={t("palette.groupSearch")}>
                {searchHits.map((hit) => (
                  <CommandItem
                    key={hit.doc_id}
                    value={`${searchQuery} ${hit.title} ${hit.snippet}`}
                    onSelect={() => run(() => onSelectSearchHit(hit))}
                  >
                    <FileText className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-xs font-medium">
                        {stripMarkdown(hit.title)}
                      </div>
                      {hit.snippet && (
                        <div className="truncate text-[11px] text-fg-muted">
                          {stripMarkdown(hit.snippet)}
                        </div>
                      )}
                    </div>
                    <Badge variant="neutral" className="shrink-0 text-[10px]">
                      {hit.kind === "bot_file"
                        ? t("palette.kindBotFile")
                        : hit.kind === "chat_message"
                          ? t("palette.kindChat")
                          : t("palette.kindWorkItem")}
                    </Badge>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            <CommandGroup heading={t("palette.groupActions")}>
              <CommandItem onSelect={() => run(onNewThread)}>
                <Plus className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.newThread")}</span>
                <Kbd>{shortcut("N")}</Kbd>
              </CommandItem>
              {isTauri && onOpenRepo && (
                <CommandItem onSelect={() => run(onOpenRepo)}>
                  <FolderOpen className="h-3.5 w-3.5" />
                  <span className="flex-1">{t("desktop.openRepository")}</span>
                  <Kbd>{shortcut("O")}</Kbd>
                </CommandItem>
              )}
              <CommandItem onSelect={() => run(onOpenSettings)}>
                <GearSix className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.openSettings")}</span>
                <Kbd>{shortcut(",")}</Kbd>
              </CommandItem>
              <CommandItem onSelect={() => run(onToggleInspector)}>
                <GitDiff className="h-3.5 w-3.5" />
                {t("palette.toggleDiffDrawer")}
              </CommandItem>
              <CommandItem onSelect={() => run(onToggleTheme)}>
                {resolvedTheme === "dark" ? (
                  <Sun className="h-3.5 w-3.5" />
                ) : (
                  <Moon className="h-3.5 w-3.5" />
                )}
                {resolvedTheme === "dark"
                  ? t("palette.switchToLight")
                  : t("palette.switchToDark")}
              </CommandItem>
            </CommandGroup>

            {bots.length > 0 && onSelectBot && (
              <CommandGroup heading={t("palette.groupBots")}>
                {bots.map((bot) => (
                  <CommandItem
                    key={bot.id}
                    value={`${bot.name} ${bot.role} ${bot.id}`}
                    onSelect={() => run(() => onSelectBot(bot.id))}
                  >
                    <BotAvatar avatar={bot.avatar} size={18} />
                    <span className="flex-1 truncate">{bot.name}</span>
                    <span className="text-[10px] text-fg-subtle">
                      {bot.role}
                    </span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            {selectedAttemptId !== null && hasToken && (
              <CommandGroup
                heading={t("palette.groupAttempt", { id: selectedAttemptId })}
              >
                {(!readiness || readiness.canVerifyMerge) && (
                  <CommandItem
                    onSelect={() =>
                      run(() =>
                        (onOpenVerifyMerge ?? onVerifyMerge)(selectedAttemptId),
                      )
                    }
                  >
                    <GitMerge className="h-3.5 w-3.5 text-status-ok" />
                    {t("palette.verifyMerge", { id: selectedAttemptId })}
                  </CommandItem>
                )}
                {readiness?.canAdopt && onAdoptDecision && (
                  <CommandItem
                    onSelect={() =>
                      run(() => void onAdoptDecision(selectedAttemptId))
                    }
                  >
                    <CheckCircle className="h-3.5 w-3.5 text-status-ok" />
                    {t("verifyMerge.adopt")}
                  </CommandItem>
                )}
                <CommandItem
                  onSelect={() => run(() => onReview(selectedAttemptId))}
                >
                  <CheckCircle className="h-3.5 w-3.5 text-accent" />
                  {t("palette.crossReview", { id: selectedAttemptId })}
                </CommandItem>
                {isAttemptAbortable(views ?? null, selectedAttemptId) && (
                  <CommandItem
                    onSelect={() => run(() => onAbort(selectedAttemptId))}
                  >
                    <StopCircle className="h-3.5 w-3.5 text-status-danger" />
                    {t("palette.abort", { id: selectedAttemptId })}
                  </CommandItem>
                )}
              </CommandGroup>
            )}

            <CommandGroup heading={t("palette.groupViews")}>
              <CommandItem onSelect={() => run(() => onSelectView("chat"))}>
                <ChatCircle className="h-3.5 w-3.5" />
                {t("palette.goChat")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("inbox"))}>
                <Tray className="h-3.5 w-3.5" />
                {t("palette.goInbox")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("panorama"))}>
                <SquaresFour className="h-3.5 w-3.5" />
                {t("palette.goPanorama")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("threads"))}>
                <ChatText className="h-3.5 w-3.5" />
                {t("palette.goThreads")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("board"))}>
                <Kanban className="h-3.5 w-3.5" />
                {t("palette.goBoard")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("dag"))}>
                <FlowArrow className="h-3.5 w-3.5" />
                {t("palette.goDag")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("timeline"))}>
                <ClockCounterClockwise className="h-3.5 w-3.5" />
                {t("palette.goTimeline")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("schedule"))}>
                <CalendarBlank className="h-3.5 w-3.5" />
                {t("palette.goSchedule")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("plugins"))}>
                <PuzzlePiece className="h-3.5 w-3.5" />
                {t("palette.goPlugins")}
              </CommandItem>
            </CommandGroup>

            {enabledPlugins.length > 0 && onOpenPlugin && (
              <CommandGroup heading={t("palette.groupPlugins")}>
                {enabledPlugins.map((plugin) => {
                  const PluginIcon = plugin.icon;
                  const label = t(plugin.nameKey);
                  return (
                    <CommandItem
                      key={plugin.id}
                      value={`${label} ${t(plugin.descriptionKey)} ${plugin.id}`}
                      onSelect={() => run(() => onOpenPlugin(plugin.id))}
                    >
                      <PluginIcon className="h-3.5 w-3.5" />
                      <span className="flex-1 truncate">{label}</span>
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}

            {threads.length > 0 && (
              <CommandGroup heading={t("palette.groupThreads")}>
                {threads.map((th) => (
                  <CommandItem
                    key={th.workItemId}
                    value={`${th.title} #${th.workItemId} ${th.state}`}
                    onSelect={() => run(() => onSelectThread(th.workItemId))}
                  >
                    <ChatText className="h-3.5 w-3.5 text-fg-subtle" />
                    <span className="font-mono text-[11px] text-fg-subtle">
                      #{th.workItemId}
                    </span>
                    <span className="flex-1 truncate">{th.title}</span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
          </CommandList>
          <div className="flex items-center justify-between border-t border-border bg-bg-base/60 px-3 py-2 text-[10px] text-fg-subtle">
            <div className="flex items-center gap-3">
              <span className="flex items-center gap-1">
                <Kbd className="h-4 px-1 text-[9px]">↑↓</Kbd>
                {t("palette.hintNavigate")}
              </span>
              <span className="flex items-center gap-1">
                <Kbd className="h-4 px-1 text-[9px]">↵</Kbd>
                {t("palette.hintSelect")}
              </span>
            </div>
            <span className="flex items-center gap-1">
              <Kbd className="h-4 px-1 text-[9px]">Esc</Kbd>
              {t("palette.hintClose")}
            </span>
          </div>
        </Command>
      </DialogContent>
    </Dialog>
  );
}
