import { useEffect, useState } from "react";
import {
  Check,
  Copy,
  GitDiff,
  Info,
  ShieldWarning,
  X,
} from "@phosphor-icons/react";
import type { LiveDiffResponse, ViewsSnapshot } from "@/lib/types";
import {
  getAttemptDiff,
  getAttemptDriver,
  getAttemptDriverState,
  getAttemptMeta,
  getAttemptWorkspaceId,
} from "@/lib/selectors";
import {
  copyText,
  driverLabel,
  formatElapsed,
  stateTone,
} from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { DiffViewer } from "./DiffViewer";

interface InspectorDrawerProps {
  views: ViewsSnapshot | null;
  attemptId: number | null;
  liveDiff: LiveDiffResponse | null;
  liveDiffLoading: boolean;
  onClose: () => void;
}

export function InspectorDrawer({
  views,
  attemptId,
  liveDiff,
  liveDiffLoading,
  onClose,
}: InspectorDrawerProps) {
  const [tab, setTab] = useState("diff");
  const [copiedPath, setCopiedPath] = useState(false);

  useEffect(() => {
    setCopiedPath(false);
  }, [attemptId]);

  const meta = attemptId !== null ? getAttemptMeta(views, attemptId) : null;
  const diff = attemptId !== null ? getAttemptDiff(views, attemptId) : null;
  const workspaceId =
    attemptId !== null ? getAttemptWorkspaceId(views, attemptId) : null;
  const driver =
    attemptId !== null ? getAttemptDriver(views, attemptId) : "unknown";
  const driverState =
    attemptId !== null ? getAttemptDriverState(views, attemptId) : "Unknown";

  const hasLiveDirtyDiff =
    Boolean(liveDiff?.dirty) && Boolean(liveDiff?.diff.trim());
  const hasSnapshotDiff = Boolean(diff?.diff_summary?.trim());

  const effectiveFiles = hasLiveDirtyDiff
    ? liveDiff!.files.length > 0
      ? liveDiff!.files
      : diff?.changed_paths ?? []
    : diff?.changed_paths && diff.changed_paths.length > 0
      ? diff.changed_paths
      : liveDiff?.files ?? [];

  const effectiveDiff = hasLiveDirtyDiff
    ? liveDiff!.diff
    : hasSnapshotDiff
      ? diff!.diff_summary!
      : liveDiff?.diff ?? "";

  const diffSource = hasLiveDirtyDiff
    ? "Uncommitted live diff"
    : hasSnapshotDiff
      ? "Committed turn diff"
      : undefined;

  const protectedPaths = Array.from(
    new Set([
      ...(diff?.protected_paths ?? []),
      ...(diff?.pending_protected_paths ?? []),
    ]),
  );

  const handleCopyPath = async (p: string) => {
    const ok = await copyText(p);
    if (ok) {
      setCopiedPath(true);
      window.setTimeout(() => setCopiedPath(false), 1600);
    }
  };

  return (
    <aside className="flex h-full w-full min-w-0 lg:w-[380px] shrink-0 flex-col border-l border-border bg-bg-surface shadow-xl lg:shadow-none">
      <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
        <div className="flex items-center gap-2 min-w-0">
          <GitDiff className="h-4 w-4 shrink-0 text-fg-muted" />
          <span className="truncate text-xs font-semibold text-fg">
            Inspector
            {attemptId !== null ? ` #${attemptId}` : ""}
          </span>
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={onClose}
          aria-label="Close inspector drawer"
        >
          <X className="h-4 w-4" />
        </Button>
      </div>

      {attemptId === null ? (
        <div className="flex flex-1 items-center justify-center p-6 text-center text-xs text-fg-subtle">
          Select a thread or attempt to inspect diffs, manifest, and runtime
          details.
        </div>
      ) : (
        <Tabs
          value={tab}
          onValueChange={setTab}
          className="flex flex-1 min-h-0 flex-col"
        >
          <div className="border-b border-border px-3 py-2">
            <TabsList className="w-full grid grid-cols-3">
              <TabsTrigger value="diff">Diff</TabsTrigger>
              <TabsTrigger value="manifest">Manifest</TabsTrigger>
              <TabsTrigger value="details">Details</TabsTrigger>
            </TabsList>
          </div>

          <ScrollArea
            className="flex-1 min-w-0"
            viewportClassName="[&>div]:!block [&>div]:min-w-0 [&>div]:w-full"
          >
            <div className="p-3 min-w-0">
              <TabsContent value="diff" className="min-w-0">
                <DiffViewer
                  key={attemptId}
                  files={effectiveFiles}
                  diffText={effectiveDiff}
                  protectedPaths={protectedPaths}
                  sourceLabel={diffSource}
                  loading={liveDiffLoading}
                />
              </TabsContent>

              <TabsContent value="manifest" className="flex flex-col gap-3">
                <div className="flex flex-col gap-1.5">
                  <div className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted">
                    <ShieldWarning className="h-3.5 w-3.5" />
                    Protected paths
                  </div>
                  {protectedPaths.length === 0 ? (
                    <div className="rounded-md border border-border bg-bg-base p-3 text-xs text-fg-subtle">
                      No protected paths touched.
                    </div>
                  ) : (
                    <div className="flex flex-col gap-1 rounded-md border border-status-warn/30 bg-status-warn-soft p-2.5">
                      {protectedPaths.map((p) => (
                        <div
                          key={p}
                          className="font-mono text-[11px] text-status-warn break-all"
                        >
                          {p}
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <div className="text-[11px] font-medium text-fg-muted">
                    Frozen ActionManifest
                  </div>
                  {diff?.pending_manifest ? (
                    <pre className="overflow-x-auto thin-scroll rounded-md border border-border bg-bg-base p-3 font-mono text-[11px] leading-relaxed text-fg">
                      {JSON.stringify(diff.pending_manifest, null, 2)}
                    </pre>
                  ) : (
                    <div className="rounded-md border border-border bg-bg-base p-3 text-xs text-fg-subtle">
                      No pending ActionManifest for this attempt.
                    </div>
                  )}
                </div>
              </TabsContent>

              <TabsContent value="details" className="flex flex-col gap-3">
                <div className="rounded-md border border-border bg-bg-base divide-y divide-border">
                  <DetailRow
                    label="Driver"
                    value={
                      <span className="flex items-center gap-1.5">
                        <span>{driverLabel(driver)}</span>
                        <Badge
                          variant={
                            driverState === "Running"
                              ? "info"
                              : driverState === "ConfirmedStopped"
                                ? "neutral"
                                : "warn"
                          }
                        >
                          {driverState}
                        </Badge>
                      </span>
                    }
                  />
                  <DetailRow
                    label="Attempt State"
                    value={
                      diff ? (
                        <Badge variant={stateTone(diff.state)}>
                          {diff.state}
                        </Badge>
                      ) : (
                        "Unknown"
                      )
                    }
                  />
                  <DetailRow
                    label="Verify Outcome"
                    value={
                      diff ? (
                        <Badge variant={stateTone(diff.verify_outcome)}>
                          {diff.verify_outcome}
                        </Badge>
                      ) : (
                        "None"
                      )
                    }
                  />
                  <DetailRow
                    label="Sandbox"
                    value={meta?.sandbox_tier || "native"}
                    mono
                  />
                  <DetailRow
                    label="Workspace ID"
                    value={workspaceId !== null ? `#${workspaceId}` : "None"}
                    mono
                  />
                  <DetailRow
                    label="Turns"
                    value={meta ? String(meta.turns_used) : "0"}
                    mono
                  />
                  <DetailRow
                    label="Elapsed"
                    value={meta ? formatElapsed(meta.elapsed_ms) : "0s"}
                    mono
                  />
                  <DetailRow
                    label="SessionRef"
                    value={meta?.session_id || "None"}
                    mono
                  />
                  <DetailRow
                    label="Base OID"
                    value={diff?.base_oid ? diff.base_oid.slice(0, 12) : "None"}
                    mono
                  />
                  <DetailRow
                    label="Candidate OID"
                    value={
                      diff?.candidate_oid
                        ? diff.candidate_oid.slice(0, 12)
                        : "None"
                    }
                    mono
                  />
                </div>

                {meta?.workspace_path && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-[11px] font-medium text-fg-muted">
                      Workspace path
                    </div>
                    <div className="flex items-center gap-1.5 rounded-md border border-border bg-bg-base p-2">
                      <code className="min-w-0 flex-1 break-all font-mono text-[11px] text-fg">
                        {meta.workspace_path}
                      </code>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        onClick={() => void handleCopyPath(meta.workspace_path!)}
                        aria-label="Copy workspace path"
                      >
                        {copiedPath ? (
                          <Check className="h-3.5 w-3.5 text-status-ok" />
                        ) : (
                          <Copy className="h-3.5 w-3.5" />
                        )}
                      </Button>
                    </div>
                  </div>
                )}

                <div className="flex flex-col gap-1.5">
                  <div className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted">
                    <Info className="h-3.5 w-3.5" />
                    Frozen Verify Recipe
                  </div>
                  {meta?.verify_program ? (
                    <div className="rounded-md border border-border bg-bg-base p-2.5 font-mono text-[11px] text-fg break-all">
                      {[meta.verify_program, ...meta.verify_args].join(" ")}
                    </div>
                  ) : (
                    <div className="rounded-md border border-border bg-bg-base p-2.5 text-xs text-fg-subtle">
                      No verify recipe configured.
                    </div>
                  )}
                </div>
              </TabsContent>
            </div>
          </ScrollArea>
        </Tabs>
      )}
    </aside>
  );
}

function DetailRow({
  label,
  value,
  mono,
}: {
  label: string;
  value: React.ReactNode;
  mono?: boolean;
}) {
  return (
    <div className="flex items-center justify-between gap-3 px-3 py-2 text-[11px]">
      <span className="text-fg-muted shrink-0">{label}</span>
      <span
        className={
          mono
            ? "font-mono text-fg text-right break-all"
            : "text-fg text-right break-all"
        }
      >
        {value}
      </span>
    </div>
  );
}
