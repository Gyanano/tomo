import { Command } from "cmdk";
import {
  ChatText,
  CheckCircle,
  ClockCounterClockwise,
  FlowArrow,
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

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  threads: ThreadSummary[];
  selectedAttemptId: number | null;
  hasToken: boolean;
  resolvedTheme: ResolvedTheme;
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
        className="max-w-lg overflow-hidden p-0"
        aria-describedby={undefined}
      >
        <DialogTitle className="sr-only">{t("palette.title")}</DialogTitle>
        <Command
          label={t("palette.title")}
          className="w-full bg-bg-surface text-fg"
        >
          <div className="border-b border-border px-3">
            <Command.Input
              autoFocus
              placeholder={t("palette.placeholder")}
              className="h-11 w-full bg-transparent text-sm text-fg placeholder:text-fg-subtle focus:outline-none"
            />
          </div>
          <Command.List className="max-h-80 overflow-y-auto p-1.5 thin-scroll">
            <Command.Empty className="py-6 text-center text-xs text-fg-subtle">
              {t("palette.empty")}
            </Command.Empty>

            <Command.Group heading={t("palette.groupActions")}>
              <PaletteItem onSelect={() => run(onNewThread)}>
                <Plus className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.newThread")}</span>
                <kbd className="font-mono text-[10px] text-fg-subtle">⌘N</kbd>
              </PaletteItem>
              <PaletteItem onSelect={() => run(onOpenSettings)}>
                <GearSix className="h-3.5 w-3.5" />
                <span className="flex-1">{t("palette.openSettings")}</span>
                <kbd className="font-mono text-[10px] text-fg-subtle">⌘,</kbd>
              </PaletteItem>
              <PaletteItem onSelect={() => run(onToggleInspector)}>
                <GitDiff className="h-3.5 w-3.5" />
                {t("palette.toggleDiffDrawer")}
              </PaletteItem>
              <PaletteItem onSelect={() => run(onToggleTheme)}>
                {resolvedTheme === "dark" ? (
                  <Sun className="h-3.5 w-3.5" />
                ) : (
                  <Moon className="h-3.5 w-3.5" />
                )}
                {resolvedTheme === "dark"
                  ? t("palette.switchToLight")
                  : t("palette.switchToDark")}
              </PaletteItem>
            </Command.Group>

            {selectedAttemptId !== null && hasToken && (
              <Command.Group
                heading={t("palette.groupAttempt", { id: selectedAttemptId })}
              >
                <PaletteItem
                  onSelect={() => run(() => onVerifyMerge(selectedAttemptId))}
                >
                  <GitMerge className="h-3.5 w-3.5 text-status-ok" />
                  {t("palette.verifyMerge", { id: selectedAttemptId })}
                </PaletteItem>
                <PaletteItem
                  onSelect={() => run(() => onReview(selectedAttemptId))}
                >
                  <CheckCircle className="h-3.5 w-3.5 text-accent" />
                  {t("palette.crossReview", { id: selectedAttemptId })}
                </PaletteItem>
                <PaletteItem
                  onSelect={() => run(() => onAbort(selectedAttemptId))}
                >
                  <StopCircle className="h-3.5 w-3.5 text-status-danger" />
                  {t("palette.abort", { id: selectedAttemptId })}
                </PaletteItem>
              </Command.Group>
            )}

            <Command.Group heading={t("palette.groupViews")}>
              <PaletteItem onSelect={() => run(() => onSelectView("threads"))}>
                <ChatText className="h-3.5 w-3.5" />
                {t("palette.goThreads")}
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("inbox"))}>
                <Tray className="h-3.5 w-3.5" />
                {t("palette.goInbox")}
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("board"))}>
                <Kanban className="h-3.5 w-3.5" />
                {t("palette.goBoard")}
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("dag"))}>
                <FlowArrow className="h-3.5 w-3.5" />
                {t("palette.goDag")}
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("timeline"))}>
                <ClockCounterClockwise className="h-3.5 w-3.5" />
                {t("palette.goTimeline")}
              </PaletteItem>
            </Command.Group>

            {threads.length > 0 && (
              <Command.Group heading={t("palette.groupThreads")}>
                {threads.map((th) => (
                  <PaletteItem
                    key={th.workItemId}
                    value={`${th.title} #${th.workItemId} ${th.state}`}
                    onSelect={() => run(() => onSelectThread(th.workItemId))}
                  >
                    <ChatText className="h-3.5 w-3.5 text-fg-subtle" />
                    <span className="font-mono text-[11px] text-fg-subtle">
                      #{th.workItemId}
                    </span>
                    <span className="flex-1 truncate">{th.title}</span>
                  </PaletteItem>
                ))}
              </Command.Group>
            )}
          </Command.List>
        </Command>
      </DialogContent>
    </Dialog>
  );
}

function PaletteItem({
  children,
  onSelect,
  value,
}: {
  children: React.ReactNode;
  onSelect: () => void;
  value?: string;
}) {
  return (
    <Command.Item
      value={value}
      onSelect={onSelect}
      className="flex cursor-pointer items-center gap-2 rounded-md px-2.5 py-2 text-xs text-fg-muted transition-colors"
    >
      {children}
    </Command.Item>
  );
}
