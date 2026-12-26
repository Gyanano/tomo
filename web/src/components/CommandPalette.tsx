import { Command } from "cmdk";
import {
  ChatText,
  CheckCircle,
  ClockCounterClockwise,
  GitDiff,
  FlowArrow,
  GitMerge,
  Kanban,
  Moon,
  Plus,
  StopCircle,
  Sun,
  Tray,
} from "@phosphor-icons/react";
import type { AppView, ThemeMode } from "@/lib/types";
import type { ThreadSummary } from "@/lib/selectors";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";

interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  threads: ThreadSummary[];
  selectedAttemptId: number | null;
  hasToken: boolean;
  theme: ThemeMode;
  onSelectView: (view: AppView) => void;
  onSelectThread: (workItemId: number) => void;
  onNewThread: () => void;
  onToggleInspector: () => void;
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
  theme,
  onSelectView,
  onSelectThread,
  onNewThread,
  onToggleInspector,
  onToggleTheme,
  onVerifyMerge,
  onReview,
  onAbort,
}: CommandPaletteProps) {
  const run = (fn: () => void) => {
    onOpenChange(false);
    fn();
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        hideClose
        className="max-w-lg p-0 overflow-hidden"
        aria-describedby={undefined}
      >
        <DialogTitle className="sr-only">Command palette</DialogTitle>
        <Command label="Command palette" className="w-full bg-bg-surface text-fg">
          <div className="border-b border-border px-3">
            <Command.Input
              autoFocus
              placeholder="Type a command or jump to a thread..."
              className="h-11 w-full bg-transparent text-sm text-fg placeholder:text-fg-subtle focus:outline-none"
            />
          </div>
          <Command.List className="max-h-80 overflow-y-auto thin-scroll p-1.5">
            <Command.Empty className="py-6 text-center text-xs text-fg-subtle">
              No matching commands.
            </Command.Empty>

            <Command.Group heading="Actions">
              <PaletteItem onSelect={() => run(onNewThread)}>
                <Plus className="h-3.5 w-3.5" />
                New Thread
              </PaletteItem>
              <PaletteItem onSelect={() => run(onToggleInspector)}>
                <GitDiff className="h-3.5 w-3.5" />
                Toggle Diff Drawer
              </PaletteItem>
              <PaletteItem onSelect={() => run(onToggleTheme)}>
                {theme === "dark" ? (
                  <Sun className="h-3.5 w-3.5" />
                ) : (
                  <Moon className="h-3.5 w-3.5" />
                )}
                Switch to {theme === "dark" ? "Light" : "Dark"} Theme
              </PaletteItem>
            </Command.Group>

            {selectedAttemptId !== null && hasToken && (
              <Command.Group heading={`Attempt #${selectedAttemptId}`}>
                <PaletteItem
                  onSelect={() => run(() => onVerifyMerge(selectedAttemptId))}
                >
                  <GitMerge className="h-3.5 w-3.5 text-status-ok" />
                  Verify & Merge Attempt #{selectedAttemptId}
                </PaletteItem>
                <PaletteItem
                  onSelect={() => run(() => onReview(selectedAttemptId))}
                >
                  <CheckCircle className="h-3.5 w-3.5 text-accent" />
                  Cross-Review Attempt #{selectedAttemptId}
                </PaletteItem>
                <PaletteItem
                  onSelect={() => run(() => onAbort(selectedAttemptId))}
                >
                  <StopCircle className="h-3.5 w-3.5 text-status-danger" />
                  Abort Attempt #{selectedAttemptId}
                </PaletteItem>
              </Command.Group>
            )}

            <Command.Group heading="Views">
              <PaletteItem onSelect={() => run(() => onSelectView("threads"))}>
                <ChatText className="h-3.5 w-3.5" />
                Go to Threads
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("inbox"))}>
                <Tray className="h-3.5 w-3.5" />
                Go to Inbox
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("board"))}>
                <Kanban className="h-3.5 w-3.5" />
                Go to Board
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("dag"))}>
                <FlowArrow className="h-3.5 w-3.5" />
                Go to DAG
              </PaletteItem>
              <PaletteItem onSelect={() => run(() => onSelectView("timeline"))}>
                <ClockCounterClockwise className="h-3.5 w-3.5" />
                Go to Timeline
              </PaletteItem>
            </Command.Group>

            {threads.length > 0 && (
              <Command.Group heading="Threads">
                {threads.map((t) => (
                  <PaletteItem
                    key={t.workItemId}
                    value={`${t.title} #${t.workItemId} ${t.state}`}
                    onSelect={() => run(() => onSelectThread(t.workItemId))}
                  >
                    <ChatText className="h-3.5 w-3.5 text-fg-subtle" />
                    <span className="font-mono text-[11px] text-fg-subtle">
                      #{t.workItemId}
                    </span>
                    <span className="truncate flex-1">{t.title}</span>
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
