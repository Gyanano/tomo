import {
  CalendarBlank,
  ChatCircle,
  ChatText,
  CheckCircle,
  ClockCounterClockwise,
  FlowArrow,
  FolderOpen,
  GearSix,
  GitDiff,
  GitMerge,
  Kanban,
  Moon,
  Plus,
  PuzzlePiece,
  StopCircle,
  Sun,
  Tray,
} from "@phosphor-icons/react";
import type {
  BotProfile,
  ResolvedTheme,
} from "@/lib/types";
import type { WorkspaceView } from "@/components/IconRail";
import type { ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { BotAvatar } from "./BotAvatar";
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
  threads: ThreadSummary[];
  bots?: BotProfile[];
  selectedAttemptId: number | null;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
  isTauri?: boolean;
  onOpenRepo?: () => void;
  onSelectView: (view: WorkspaceView) => void;
  onSelectBot?: (botId: string) => void;
  onSelectThread: (workItemId: number) => void;
  onNewThread: () => void;
  onToggleInspector: () => void;
  onOpenSettings: () => void;
  onToggleTheme: () => void;
  onVerifyMerge: (attemptId: number) => void;
  onReview: (attemptId: number) => void;
  onAbort: (attemptId: number) => void;
}

export function CommandPalette({
  open,
  onOpenChange,
  threads,
  bots = [],
  selectedAttemptId,
  hasToken,
  resolvedTheme,
  isTauri = false,
  onOpenRepo,
  onSelectView,
  onSelectBot,
  onSelectThread,
  onNewThread,
  onToggleInspector,
  onOpenSettings,
  onToggleTheme,
  onVerifyMerge,
  onReview,
  onAbort,
}: CommandPaletteProps) {
  const { t } = useI18n();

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
          <CommandInput autoFocus placeholder={t("palette.placeholder")} />
          <CommandList>
            <CommandEmpty>{t("palette.empty")}</CommandEmpty>

            <CommandGroup heading={t("palette.groupActions")}>
              <CommandItem onSelect={() => run(onNewThread)}>
                <Plus className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.newThread")}</span>
                <Kbd>⌘N</Kbd>
              </CommandItem>
              {isTauri && onOpenRepo && (
                <CommandItem onSelect={() => run(onOpenRepo)}>
                  <FolderOpen className="h-3.5 w-3.5" />
                  <span className="flex-1">{t("desktop.openRepository")}</span>
                  <Kbd>⌘O</Kbd>
                </CommandItem>
              )}
              <CommandItem onSelect={() => run(onOpenSettings)}>
                <GearSix className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.openSettings")}</span>
                <Kbd>⌘,</Kbd>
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
                <CommandItem
                  onSelect={() => run(() => onVerifyMerge(selectedAttemptId))}
                >
                  <GitMerge className="h-3.5 w-3.5 text-status-ok" />
                  {t("palette.verifyMerge", { id: selectedAttemptId })}
                </CommandItem>
                <CommandItem
                  onSelect={() => run(() => onReview(selectedAttemptId))}
                >
                  <CheckCircle className="h-3.5 w-3.5 text-accent" />
                  {t("palette.crossReview", { id: selectedAttemptId })}
                </CommandItem>
                <CommandItem
                  onSelect={() => run(() => onAbort(selectedAttemptId))}
                >
                  <StopCircle className="h-3.5 w-3.5 text-status-danger" />
                  {t("palette.abort", { id: selectedAttemptId })}
                </CommandItem>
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
