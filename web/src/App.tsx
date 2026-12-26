import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  GitDiff,
  SidebarSimple,
  SpinnerGap,
  Command,
  Plus,
} from "@phosphor-icons/react";
import type {
  AppView,
  CreateTaskBody,
  InboxItem,
  LiveDiffResponse,
  ThemeMode,
  ViewsSnapshot,
  WsStatus,
} from "@/lib/types";
import {
  createTask,
  fetchLiveDiff,
  fetchViews,
  openEditor,
  readArbiterToken,
  requestReview,
  sendCommand,
  sendFollowUp,
  verifyAndMerge,
  wsReadonlyUrl,
} from "@/lib/api";
import {
  buildThreadSummaries,
  getAttemptDiff,
  getAttemptDriverState,
  getAttemptWorkspaceId,
  getPendingAttentionItems,
  getPrimaryAttemptId,
  isTerminalState,
} from "@/lib/selectors";
import { cn } from "@/lib/utils";
import { TooltipProvider, Tip } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { Sidebar } from "@/components/Sidebar";
import { Composer } from "@/components/Composer";
import { ThreadView } from "@/components/ThreadView";
import { InspectorDrawer } from "@/components/InspectorDrawer";
import { InboxView } from "@/components/InboxView";
import { BoardView } from "@/components/BoardView";
import { DagView } from "@/components/DagView";
import { TimelineView } from "@/components/TimelineView";
import { CommandPalette } from "@/components/CommandPalette";
import { RejectDialog, type RejectTarget } from "@/components/RejectDialog";
import { Toasts, type ToastMessage } from "@/components/Toasts";

const THEME_STORAGE_KEY = "tomo.theme";
const BACKOFF_MS = [1000, 2000, 5000];

function readInitialTheme(): ThemeMode {
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    // Ignore storage errors.
  }
  return "dark";
}

export function App() {
  const [token, setToken] = useState<string | null>(() => readArbiterToken());
  const [theme, setTheme] = useState<ThemeMode>(() => readInitialTheme());
  const [views, setViews] = useState<ViewsSnapshot | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [wsStatus, setWsStatus] = useState<WsStatus>("reconnecting");

  const [activeView, setActiveView] = useState<AppView>("threads");
  const [selectedWorkItemId, setSelectedWorkItemId] = useState<number | null>(
    null,
  );
  const [selectedAttemptId, setSelectedAttemptId] = useState<number | null>(
    null,
  );
  const [composing, setComposing] = useState(true);
  const [composerDeps, setComposerDeps] = useState<number[]>([]);

  const [sidebarOpen, setSidebarOpen] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth >= 1024 : true,
  );
  const [inspectorOpen, setInspectorOpen] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth >= 1100 : true,
  );
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [rejectTarget, setRejectTarget] = useState<RejectTarget | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const [liveDiff, setLiveDiff] = useState<LiveDiffResponse | null>(null);
  const [liveDiffLoading, setLiveDiffLoading] = useState(false);

  const refreshTimerRef = useRef<number | null>(null);
  const lastCursorRef = useRef<number>(-1);
  const hasAutoSelectedRef = useRef(false);

  const pushToast = useCallback(
    (kind: ToastMessage["kind"], title: string, detail?: string) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setToasts((prev) => [...prev.slice(-4), { id, kind, title, detail }]);
      if (kind !== "error") {
        window.setTimeout(() => {
          setToasts((prev) => prev.filter((t) => t.id !== id));
        }, 4200);
      }
    },
    [],
  );

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  // Theme class + localStorage
  useEffect(() => {
    const root = document.documentElement;
    root.classList.remove("dark", "light");
    root.classList.add(theme);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // Ignore storage errors.
    }
  }, [theme]);

  // Listen for hash token changes
  useEffect(() => {
    const onHash = () => setToken(readArbiterToken());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  // Auto-collapse side panels when viewport narrows below desktop breakpoints.
  useEffect(() => {
    const onResize = () => {
      if (window.innerWidth < 1024) {
        setSidebarOpen(false);
      }
      if (window.innerWidth < 1100) {
        setInspectorOpen(false);
      }
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // Global Cmd+K / Ctrl+K shortcut
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Fetch views snapshot
  const refreshViews = useCallback(async () => {
    try {
      const data = await fetchViews();
      lastCursorRef.current = data.cursor;
      setViews(data);
      setLoadError(null);

      // Select latest thread only on initial load if tasks already exist.
      if (!hasAutoSelectedRef.current) {
        hasAutoSelectedRef.current = true;
        const summaries = buildThreadSummaries(data);
        if (summaries.length > 0) {
          const first = summaries[0];
          setSelectedWorkItemId(first.workItemId);
          setSelectedAttemptId(getPrimaryAttemptId(data, first.workItemId));
          setComposing(false);
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setLoadError(msg);
    }
  }, []);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimerRef.current !== null) return;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      void refreshViews();
    }, 120);
  }, [refreshViews]);

  useEffect(() => {
    void refreshViews();
    return () => {
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
      }
    };
  }, [refreshViews]);

  // WebSocket /ws/readonly with exponential backoff (1s -> 2s -> 5s)
  useEffect(() => {
    let cancelled = false;
    let ws: WebSocket | null = null;
    let retryTimer: number | null = null;
    let retryAttempt = 0;

    const connect = () => {
      if (cancelled) return;
      setWsStatus("reconnecting");
      try {
        ws = new WebSocket(wsReadonlyUrl());
      } catch {
        setWsStatus("offline");
        scheduleReconnect();
        return;
      }

      ws.onopen = () => {
        if (cancelled) return;
        retryAttempt = 0;
        setWsStatus("connected");
        scheduleRefresh();
      };

      ws.onmessage = (ev) => {
        if (cancelled) return;
        try {
          const msg = JSON.parse(String(ev.data)) as Record<string, unknown>;
          if (msg.kind === "log_update") {
            scheduleRefresh();
            return;
          }
          if (
            typeof msg.cursor === "number" &&
            msg.cursor > lastCursorRef.current
          ) {
            scheduleRefresh();
            return;
          }
          scheduleRefresh();
        } catch {
          scheduleRefresh();
        }
      };

      ws.onerror = () => {
        if (cancelled) return;
        setWsStatus("offline");
      };

      ws.onclose = () => {
        if (cancelled) return;
        setWsStatus("reconnecting");
        scheduleReconnect();
      };
    };

    const scheduleReconnect = () => {
      if (cancelled || retryTimer !== null) return;
      const delay = BACKOFF_MS[Math.min(retryAttempt, BACKOFF_MS.length - 1)];
      retryAttempt += 1;
      retryTimer = window.setTimeout(() => {
        retryTimer = null;
        connect();
      }, delay);
    };

    connect();

    return () => {
      cancelled = true;
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      if (ws) {
        ws.onopen = null;
        ws.onmessage = null;
        ws.onerror = null;
        ws.onclose = null;
        ws.close();
      }
    };
  }, [scheduleRefresh]);

  const threads = useMemo(() => buildThreadSummaries(views), [views]);
  const pendingItems = useMemo(() => getPendingAttentionItems(views), [views]);

  const effectiveAttemptId = useMemo(() => {
    if (selectedWorkItemId === null) return selectedAttemptId;
    return getPrimaryAttemptId(views, selectedWorkItemId, selectedAttemptId);
  }, [views, selectedWorkItemId, selectedAttemptId]);

  const effectiveDriverState = useMemo(
    () =>
      effectiveAttemptId !== null
        ? getAttemptDriverState(views, effectiveAttemptId)
        : "Unknown",
    [views, effectiveAttemptId],
  );

  const effectiveWorkspaceId = useMemo(
    () =>
      effectiveAttemptId !== null
        ? getAttemptWorkspaceId(views, effectiveAttemptId)
        : null,
    [views, effectiveAttemptId],
  );

  const effectiveAttemptTerminal = useMemo(() => {
    if (effectiveAttemptId === null) return false;
    const diff = getAttemptDiff(views, effectiveAttemptId);
    return diff ? isTerminalState(diff.state) : false;
  }, [views, effectiveAttemptId]);

  // Fetch live diff only while workspace exists and attempt is non-terminal.
  useEffect(() => {
    if (
      !inspectorOpen ||
      effectiveAttemptId === null ||
      effectiveWorkspaceId === null ||
      effectiveAttemptTerminal
    ) {
      setLiveDiff(null);
      setLiveDiffLoading(false);
      return;
    }
    let cancelled = false;
    const controller = new AbortController();

    const load = async () => {
      setLiveDiffLoading(true);
      try {
        const d = await fetchLiveDiff(effectiveAttemptId, controller.signal);
        if (!cancelled) setLiveDiff(d);
      } catch {
        // Non-fatal: snapshot diff remains available.
      } finally {
        if (!cancelled) setLiveDiffLoading(false);
      }
    };

    void load();

    let poll: number | null = null;
    if (effectiveDriverState === "Running") {
      poll = window.setInterval(() => void load(), 4000);
    }

    return () => {
      cancelled = true;
      controller.abort();
      if (poll !== null) window.clearInterval(poll);
    };
  }, [
    inspectorOpen,
    effectiveAttemptId,
    effectiveWorkspaceId,
    effectiveAttemptTerminal,
    effectiveDriverState,
    views?.cursor,
  ]);

  const hasToken = Boolean(token);

  const handleToggleTheme = useCallback(() => {
    setTheme((prev) => (prev === "dark" ? "light" : "dark"));
  }, []);

  const handleSelectView = useCallback((v: AppView) => {
    setActiveView(v);
    if (v === "board") {
      setInspectorOpen(false);
    }
    if (v === "threads" && selectedWorkItemId === null) {
      setComposing(true);
    }
    if (window.innerWidth < 1024) setSidebarOpen(false);
  }, [selectedWorkItemId]);

  const handleNewThread = useCallback((deps: number[] = []) => {
    setComposerDeps(deps);
    setActiveView("threads");
    setComposing(true);
    if (window.innerWidth < 1024) setSidebarOpen(false);
  }, []);

  const handleSelectThread = useCallback(
    (workItemId: number) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(getPrimaryAttemptId(views, workItemId));
      setComposing(false);
      setActiveView("threads");
      if (window.innerWidth < 1024) setSidebarOpen(false);
    },
    [views],
  );

  const handleOpenAttempt = useCallback(
    (workItemId: number, attemptId: number) => {
      setSelectedWorkItemId(workItemId);
      setSelectedAttemptId(attemptId);
      setComposing(false);
      setActiveView("threads");
      if (window.innerWidth < 1024) setSidebarOpen(false);
    },
    [],
  );

  const handleCreateTask = useCallback(
    async (body: CreateTaskBody) => {
      setBusyAction("create-task");
      try {
        const res = await createTask(token, body);
        pushToast(
          "success",
          res.status === "blocked"
            ? `Task #${res.work_item_id} queued (blocked on dependencies)`
            : `Task #${res.work_item_id} started`,
          res.attempt_ids.length > 0
            ? `Attempts: ${res.attempt_ids.map((id) => `#${id}`).join(", ")}`
            : undefined,
        );
        setSelectedWorkItemId(res.work_item_id);
        setSelectedAttemptId(res.attempt_ids[0] ?? null);
        setComposing(false);
        setComposerDeps([]);
        setActiveView("threads");
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          "Failed to start task",
          err instanceof Error ? err.message : String(err),
        );
        throw err;
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleFollowUp = useCallback(
    async (attemptId: number, prompt: string) => {
      setBusyAction(`followup-${attemptId}`);
      try {
        await sendFollowUp(token, attemptId, { prompt });
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          `Follow-up failed for Attempt #${attemptId}`,
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleReview = useCallback(
    async (attemptId: number, reviewerDriver?: string) => {
      setBusyAction(`review-${attemptId}`);
      try {
        const res = await requestReview(token, attemptId, reviewerDriver);
        pushToast(
          "success",
          `Cross-review started for Attempt #${attemptId}`,
          `Reviewer: ${res.reviewer_driver}`,
        );
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          `Cross-review failed for Attempt #${attemptId}`,
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleVerifyMerge = useCallback(
    async (attemptId: number) => {
      setBusyAction(`verify-${attemptId}`);
      try {
        const res = await verifyAndMerge(token, attemptId);
        pushToast(
          "success",
          `Verify & Merge: ${res.outcome}`,
          res.backup_ref ? `Backup ref: ${res.backup_ref}` : undefined,
        );
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          `Verify & Merge failed for Attempt #${attemptId}`,
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleAbort = useCallback(
    async (attemptId: number) => {
      setBusyAction(`abort-${attemptId}`);
      try {
        await sendCommand(token, { kind: "Abort", attempt_id: attemptId });
        pushToast("info", `Abort sent for Attempt #${attemptId}`);
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          `Abort failed for Attempt #${attemptId}`,
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleApprove = useCallback(
    async (item: InboxItem) => {
      const att = item.attention;
      setBusyAction(`approve-${att.dedupe_key}`);
      try {
        await sendCommand(token, {
          kind: "ApproveOneShot",
          attempt_id: att.attempt_id,
          request_id: att.request_id,
          manifest_digest_hex: att.manifest_digest_hex,
          dedupe_key: att.dedupe_key,
        });
        pushToast("success", "Approved pending action");
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          "Approval failed",
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleRejectSubmit = useCallback(
    async (target: RejectTarget, comment: string) => {
      setBusyAction("reject");
      try {
        await sendCommand(token, {
          kind: "CommentAndReject",
          attempt_id: target.attemptId,
          request_id: target.requestId,
          comment,
          dedupe_key: target.dedupeKey,
        });
        pushToast("info", "Action rejected with comment");
        setRejectTarget(null);
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          "Reject failed",
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const handleEditorAction = useCallback(
    async (
      workspaceId: number,
      action: "read_only" | "take_over" | "return",
    ) => {
      setBusyAction(`editor-${workspaceId}`);
      try {
        if (action === "return") {
          await sendCommand(token, {
            kind: "ReturnWorkspace",
            workspace_id: workspaceId,
          });
          pushToast("info", `Workspace #${workspaceId} returned to bot`);
        } else {
          await openEditor(token, workspaceId, action);
          pushToast(
            "success",
            action === "take_over"
              ? `Took over Workspace #${workspaceId}`
              : `Opened Workspace #${workspaceId} read-only`,
          );
        }
        await refreshViews();
      } catch (err) {
        pushToast(
          "error",
          `Editor action failed for Workspace #${workspaceId}`,
          err instanceof Error ? err.message : String(err),
        );
      } finally {
        setBusyAction(null);
      }
    },
    [token, pushToast, refreshViews],
  );

  const showMobileChrome = !sidebarOpen;

  return (
    <TooltipProvider delayDuration={250}>
      <div className="flex h-full w-full overflow-hidden bg-bg-base text-fg">
        {/* Desktop & mobile sidebar */}
        {sidebarOpen && (
          <>
            <div
              className="fixed inset-0 z-30 bg-black/50 lg:hidden"
              onClick={() => setSidebarOpen(false)}
              aria-hidden="true"
            />
            <div className="fixed inset-y-0 left-0 z-40 shadow-xl lg:static lg:z-auto lg:shadow-none flex h-full">
              <Sidebar
                views={views}
                wsStatus={wsStatus}
                hasToken={hasToken}
                theme={theme}
                activeView={activeView}
                selectedWorkItemId={selectedWorkItemId}
                composing={composing}
                pendingCount={pendingItems.length}
                threads={threads}
                onSelectView={handleSelectView}
                onNewThread={() => handleNewThread([])}
                onSelectThread={handleSelectThread}
                onToggleTheme={handleToggleTheme}
                onOpenPalette={() => setPaletteOpen(true)}
                onCollapse={() => setSidebarOpen(false)}
              />
            </div>
          </>
        )}

        {/* Center workspace */}
        <main className="flex h-full min-w-0 flex-1 flex-col overflow-hidden">
          {/* Compact top utility bar when sidebar is collapsed */}
          {showMobileChrome && (
            <div className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border bg-bg-surface px-3">
              <div className="flex items-center gap-1.5">
                <Tip label="Expand sidebar">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    onClick={() => setSidebarOpen(true)}
                    aria-label="Expand sidebar"
                  >
                    <SidebarSimple className="h-4 w-4" />
                  </Button>
                </Tip>
                <span className="text-xs font-semibold text-fg">TOMO</span>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => handleNewThread([])}
                >
                  <Plus className="h-3.5 w-3.5" />
                  New
                </Button>
              </div>
              <div className="flex items-center gap-1">
                <Tip label="Command palette (Cmd+K)">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    onClick={() => setPaletteOpen(true)}
                    aria-label="Open command palette"
                  >
                    <Command className="h-4 w-4" />
                  </Button>
                </Tip>
                <Tip label="Toggle Diff Drawer">
                  <Button
                    variant={inspectorOpen ? "secondary" : "ghost"}
                    size="icon-sm"
                    onClick={() => setInspectorOpen((p) => !p)}
                    aria-label="Toggle Diff Drawer"
                  >
                    <GitDiff className="h-4 w-4" />
                  </Button>
                </Tip>
              </div>
            </div>
          )}

          {/* Error banner if initial/refresh fetch fails */}
          {loadError && (
            <div className="flex items-center justify-between gap-3 border-b border-status-danger/35 bg-status-danger-soft px-4 py-2 text-xs text-status-danger shrink-0">
              <span className="truncate font-mono">{loadError}</span>
              <Button
                variant="outline"
                size="sm"
                onClick={() => void refreshViews()}
              >
                Retry
              </Button>
            </div>
          )}

          {/* Initial loading state */}
          {!views && !loadError ? (
            <div className="flex flex-1 items-center justify-center gap-2 text-xs text-fg-muted">
              <SpinnerGap className="h-4 w-4 animate-spin text-accent" />
              Connecting to TOMO kernel...
            </div>
          ) : activeView === "threads" ? (
            composing || selectedWorkItemId === null ? (
              <Composer
                views={views}
                hasToken={hasToken}
                busy={busyAction === "create-task"}
                initialDependsOn={composerDeps}
                onSubmit={handleCreateTask}
              />
            ) : (
              <ThreadView
                views={views}
                workItemId={selectedWorkItemId}
                selectedAttemptId={effectiveAttemptId}
                hasToken={hasToken}
                inspectorOpen={inspectorOpen}
                busyAction={busyAction}
                onSelectAttempt={setSelectedAttemptId}
                onToggleInspector={() => setInspectorOpen((p) => !p)}
                onFollowUp={handleFollowUp}
                onReview={(aid, d) => void handleReview(aid, d)}
                onVerifyMerge={(aid) => void handleVerifyMerge(aid)}
                onAbort={(aid) => void handleAbort(aid)}
                onEditorAction={(wsId, act) =>
                  void handleEditorAction(wsId, act)
                }
                onApprove={(item) => void handleApprove(item)}
                onOpenReject={setRejectTarget}
              />
            )
          ) : activeView === "inbox" ? (
            <InboxView
              views={views}
              hasToken={hasToken}
              busyAction={busyAction}
              onOpenAttempt={handleOpenAttempt}
              onApprove={(item) => void handleApprove(item)}
              onOpenReject={setRejectTarget}
              onVerifyMerge={(aid) => void handleVerifyMerge(aid)}
              onAbort={(aid) => void handleAbort(aid)}
            />
          ) : activeView === "board" ? (
            <BoardView views={views} onSelectThread={handleSelectThread} />
          ) : activeView === "dag" ? (
            <DagView
              views={views}
              onOpenAttempt={handleOpenAttempt}
              onSelectThread={handleSelectThread}
              onAddDependentTask={(parentId) => handleNewThread([parentId])}
            />
          ) : (
            <TimelineView views={views} onOpenAttempt={handleOpenAttempt} />
          )}
        </main>

        {/* Right collapsible inspector drawer */}
        {inspectorOpen && (
          <>
            <div
              className="fixed inset-0 z-30 bg-black/50 lg:hidden"
              onClick={() => setInspectorOpen(false)}
              aria-hidden="true"
            />
            <div
              className={cn(
                "fixed inset-y-0 right-0 z-40 w-[min(380px,100vw)] max-w-full lg:static lg:z-auto lg:w-[380px] flex h-full",
              )}
            >
              <InspectorDrawer
                views={views}
                attemptId={effectiveAttemptId}
                liveDiff={liveDiff}
                liveDiffLoading={liveDiffLoading}
                onClose={() => setInspectorOpen(false)}
              />
            </div>
          </>
        )}

        <CommandPalette
          open={paletteOpen}
          onOpenChange={setPaletteOpen}
          threads={threads}
          selectedAttemptId={effectiveAttemptId}
          hasToken={hasToken}
          theme={theme}
          onSelectView={handleSelectView}
          onSelectThread={handleSelectThread}
          onNewThread={() => handleNewThread([])}
          onToggleInspector={() => setInspectorOpen((p) => !p)}
          onToggleTheme={handleToggleTheme}
          onVerifyMerge={(aid) => void handleVerifyMerge(aid)}
          onReview={(aid) => void handleReview(aid)}
          onAbort={(aid) => void handleAbort(aid)}
        />

        <RejectDialog
          target={rejectTarget}
          busy={busyAction === "reject"}
          onOpenChange={(open) => {
            if (!open) setRejectTarget(null);
          }}
          onSubmit={(target, comment) =>
            void handleRejectSubmit(target, comment)
          }
        />

        <Toasts toasts={toasts} onDismiss={dismissToast} />
      </div>
    </TooltipProvider>
  );
}
export default App;
