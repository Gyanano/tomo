import {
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
  StopCircle,
  Sun,
  Tray,
} from "@phosphor-icons/react";
import type { AppView, ResolvedTheme } from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import { useI18n } from "@/lib/i18n";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  threads: ThreadSummary[];
  selectedAttemptId: number | null;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
  isTauri?: boolean;
  onOpenRepo?: () => void;
  onSelectView: (view: AppView) => void;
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
  selectedAttemptId,
  hasToken,
  resolvedTheme,
  isTauri = false,
  onOpenRepo,
  onSelectView,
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
                <kbd className="font-mono text-[10px] text-fg-subtle">⌘N</kbd>
              </CommandItem>
              {isTauri && onOpenRepo && (
                <CommandItem onSelect={() => run(onOpenRepo)}>
                  <FolderOpen className="h-3.5 w-3.5" />
                  <span className="flex-1">{t("desktop.openRepository")}</span>
                  <kbd className="font-mono text-[10px] text-fg-subtle">⌘O</kbd>
                </CommandItem>
              )}
              <CommandItem onSelect={() => run(onOpenSettings)}>
                <GearSix className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.openSettings")}</span>
                <kbd className="font-mono text-[10px] text-fg-subtle">⌘,</kbd>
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
              <CommandItem onSelect={() => run(() => onSelectView("threads"))}>
                <ChatText className="h-3.5 w-3.5" />
                {t("palette.goThreads")}
              </CommandItem>
              <CommandItem onSelect={() => run(() => onSelectView("inbox"))}>
                <Tray className="h-3.5 w-3.5" />
                {t("palette.goInbox")}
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
        </Command>
      </DialogContent>
    </Dialog>
  );
}
