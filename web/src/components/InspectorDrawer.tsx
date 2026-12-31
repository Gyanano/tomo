import { isWindows } from "@/lib/desktop";
import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Check,
  Copy,
  GitDiff,
  Info,
  ShieldWarning,
  X,
} from "@phosphor-icons/react";
import type { LiveDiffResponse, ViewsSnapshot } from "@/lib/types";
import { translateDriver, translateState, useI18n } from "@/lib/i18n";
import {
  getAttemptDiff,
  getAttemptDriver,
  getAttemptDriverState,
  getAttemptMeta,
  getAttemptWorkspaceId,
} from "@/lib/selectors";
import { SPRING_SMOOTH, VIEW_TRANSITION } from "@/lib/motion";
import { copyText, formatElapsed, stateTone } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  Artifact,
  ArtifactAction,
  ArtifactActions,
  ArtifactContent,
  ArtifactDescription,
  ArtifactHeader,
  ArtifactTitle,
} from "@/components/ai/artifact";
import { CodeBlock } from "@/components/ai/code-block";
import { DiffViewer } from "./DiffViewer";

interface InspectorDrawerProps {
  views: ViewsSnapshot | null;
  attemptId: number | null;
  liveDiff: LiveDiffResponse | null;
  liveDiffLoading: boolean;
  isTauri?: boolean;
  embedded?: boolean;
  onClose: () => void;
}

export function InspectorDrawer({
  views,
  attemptId,
  liveDiff,
  liveDiffLoading,
  isTauri: _isTauri = false,
  embedded = false,
  onClose,
}: InspectorDrawerProps) {
  const { t } = useI18n();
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
    ? t("inspector.liveDiffSource")
    : hasSnapshotDiff
      ? t("inspector.snapshotDiffSource")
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

  const tabItems = [
    { value: "diff", label: t("inspector.tabDiff") },
    { value: "manifest", label: t("inspector.tabManifest") },
    { value: "details", label: t("inspector.tabDetails") },
  ] as const;

  return (
    <Artifact className={embedded ? "border-l-0" : undefined}>
      {!embedded && (
        <ArtifactHeader>
          <div className="flex min-w-0 items-center gap-2">
            <GitDiff className="h-4 w-4 shrink-0 text-fg-muted" />
            <div className="flex min-w-0 flex-col">
              <ArtifactTitle>
                {t("inspector.title")}
                {attemptId !== null ? ` #${attemptId}` : ""}
              </ArtifactTitle>
              {diffSource && <ArtifactDescription>{diffSource}</ArtifactDescription>}
            </div>
          </div>
          <ArtifactActions>
            <ArtifactAction
              onClick={onClose}
              aria-label={t("inspector.closeAria")}
            >
              <X className="h-4 w-4" />
            </ArtifactAction>
          </ArtifactActions>
        </ArtifactHeader>
      )}

      {attemptId === null ? (
        <div className="flex flex-1 items-center justify-center p-6 text-center text-xs text-fg-subtle">
          {t("inspector.empty")}
        </div>
      ) : (
        <ArtifactContent>
        <Tabs
          value={tab}
          onValueChange={setTab}
          className="flex h-full min-h-0 flex-1 flex-col"
        >
          <div className="border-b border-border px-3 py-2">
            <TabsList className="grid w-full grid-cols-3">
              {tabItems.map((item) => {
                const active = tab === item.value;
                return (
                  <TabsTrigger
                    key={item.value}
                    value={item.value}
                    className="relative data-[state=active]:border-transparent data-[state=active]:bg-transparent"
                  >
                    {active && (
                      <motion.span
                        layoutId="inspector-tab-active"
                        transition={SPRING_SMOOTH}
                        className="absolute inset-0 rounded border border-border-strong bg-bg-elevated"
                      />
                    )}
                    <span className="relative z-10">{item.label}</span>
                  </TabsTrigger>
                );
              })}
            </TabsList>
          </div>

          <ScrollArea
            className="min-w-0 flex-1"
            viewportClassName="[&>div]:!block [&>div]:min-w-0 [&>div]:w-full"
          >
            <div className="min-w-0 p-3">
              <AnimatePresence mode="wait" initial={false}>
                {tab === "diff" && (
                  <motion.div
                    key={`diff-${attemptId}`}
                    initial={{ opacity: 0, y: 5 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -3 }}
                    transition={VIEW_TRANSITION}
                    className="min-w-0"
                  >
                    <DiffViewer
                      files={effectiveFiles}
                      diffText={effectiveDiff}
                      protectedPaths={protectedPaths}
                      sourceLabel={diffSource}
                      loading={liveDiffLoading}
                    />
                  </motion.div>
                )}

                {tab === "manifest" && (
                  <motion.div
                    key={`manifest-${attemptId}`}
                    initial={{ opacity: 0, y: 5 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -3 }}
                    transition={VIEW_TRANSITION}
                    className="flex flex-col gap-3"
                  >
                    <div className="flex flex-col gap-1.5">
                      <div className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted">
                        <ShieldWarning className="h-3.5 w-3.5" />
                        {t("inspector.protectedPaths")}
                      </div>
                      {protectedPaths.length === 0 ? (
                        <div className="rounded-md border border-border bg-bg-base p-3 text-xs text-fg-subtle">
                          {t("inspector.noProtectedPaths")}
                        </div>
                      ) : (
                        <div className="flex flex-col gap-1 rounded-md border border-status-warn/30 bg-status-warn-soft p-2.5">
                          {protectedPaths.map((p) => (
                            <div
                              key={p}
                              className="break-all font-mono text-[11px] text-status-warn"
                            >
                              {p}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>

                    <div className="flex flex-col gap-1.5">
                      <div className="text-[11px] font-medium text-fg-muted">
                        {t("inspector.frozenManifest")}
                      </div>
                      {diff?.pending_manifest ? (
                        <CodeBlock
                          language="json"
                          code={JSON.stringify(diff.pending_manifest, null, 2)}
                        />
                      ) : (
                        <div className="rounded-md border border-border bg-bg-base p-3 text-xs text-fg-subtle">
                          {t("inspector.noManifest")}
                        </div>
                      )}
                    </div>
                  </motion.div>
                )}

                {tab === "details" && (
                  <motion.div
                    key={`details-${attemptId}`}
                    initial={{ opacity: 0, y: 5 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -3 }}
                    transition={VIEW_TRANSITION}
                    className="flex flex-col gap-3"
                  >
                    <div className="divide-y divide-border rounded-md border border-border bg-bg-base">
                      <DetailRow
                        label={t("inspector.driver")}
                        value={
                          <span className="flex items-center gap-1.5">
                            <span>{translateDriver(t, driver)}</span>
                            <Badge
                              variant={
                                driverState === "Running"
                                  ? "info"
                                  : driverState === "ConfirmedStopped"
                                    ? "neutral"
                                    : "warn"
                              }
                            >
                              {translateState(t, driverState)}
                            </Badge>
                          </span>
                        }
                      />
                      <DetailRow
                        label={t("inspector.attemptState")}
                        value={
                          diff ? (
                            <Badge variant={stateTone(diff.state)}>
                              {translateState(t, diff.state)}
                            </Badge>
                          ) : (
                            t("common.unknown")
                          )
                        }
                      />
                      <DetailRow
                        label={t("inspector.verifyOutcome")}
                        value={
                          diff ? (
                            <Badge variant={stateTone(diff.verify_outcome)}>
                              {translateState(t, diff.verify_outcome)}
                            </Badge>
                          ) : (
                            t("common.none")
                          )
                        }
                      />
                      <DetailRow
                        label={t("inspector.sandbox")}
                        value={isWindows ? t("settings.sandboxNone") : meta?.sandbox_tier || "native"}
                        mono
                      />
                      <DetailRow
                        label={t("inspector.workspaceId")}
                        value={
                          workspaceId !== null
                            ? `#${workspaceId}`
                            : t("common.none")
                        }
                        mono
                      />
                      <DetailRow
                        label={t("inspector.turns")}
                        value={meta ? String(meta.turns_used) : "0"}
                        mono
                      />
                      <DetailRow
                        label={t("inspector.elapsed")}
                        value={meta ? formatElapsed(meta.elapsed_ms) : "0s"}
                        mono
                      />
                      <DetailRow
                        label={t("inspector.sessionRef")}
                        value={meta?.session_id || t("common.none")}
                        mono
                      />
                      <DetailRow
                        label={t("inspector.baseOid")}
                        value={
                          diff?.base_oid
                            ? diff.base_oid.slice(0, 12)
                            : t("common.none")
                        }
                        mono
                      />
                      <DetailRow
                        label={t("inspector.candidateOid")}
                        value={
                          diff?.candidate_oid
                            ? diff.candidate_oid.slice(0, 12)
                            : t("common.none")
                        }
                        mono
                      />
                    </div>

                    {meta?.workspace_path && (
                      <div className="flex flex-col gap-1.5">
                        <div className="text-[11px] font-medium text-fg-muted">
                          {t("inspector.workspacePath")}
                        </div>
                        <div className="flex items-center gap-1.5 rounded-md border border-border bg-bg-base p-2">
                          <code className="min-w-0 flex-1 break-all font-mono text-[11px] text-fg">
                            {meta.workspace_path}
                          </code>
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            onClick={() =>
                              void handleCopyPath(meta.workspace_path!)
                            }
                            aria-label={t("inspector.copyWorkspacePath")}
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
                        {t("inspector.frozenVerifyRecipe")}
                      </div>
                      {meta?.verify_program ? (
                        <div className="break-all rounded-md border border-border bg-bg-base p-2.5 font-mono text-[11px] text-fg">
                          {[meta.verify_program, ...meta.verify_args].join(" ")}
                        </div>
                      ) : (
                        <div className="rounded-md border border-border bg-bg-base p-2.5 text-xs text-fg-subtle">
                          {t("inspector.noVerifyRecipe")}
                        </div>
                      )}
                    </div>
                  </motion.div>
                )}
              </AnimatePresence>
            </div>
          </ScrollArea>
        </Tabs>
        </ArtifactContent>
      )}
    </Artifact>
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
      <span className="shrink-0 text-fg-muted">{label}</span>
      <span
        className={
          mono
            ? "break-all text-right font-mono text-fg"
            : "break-all text-right text-fg"
        }
      >
        {value}
      </span>
    </div>
  );
}
