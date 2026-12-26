import {
  ArrowRight,
  CheckCircle,
  GitMerge,
  ShieldWarning,
  SpinnerGap,
  StopCircle,
  WarningCircle,
  XCircle,
} from "@phosphor-icons/react";
import type { InboxItem, ViewsSnapshot } from "@/lib/types";
import {
  getAttemptDriver,
  getAttemptDriverState,
  getPendingAttentionItems,
} from "@/lib/selectors";
import { driverLabel, READONLY_TOOLTIP, stateTone } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tip } from "@/components/ui/tooltip";
import type { RejectTarget } from "./RejectDialog";

interface InboxViewProps {
  views: ViewsSnapshot | null;
  hasToken: boolean;
  busyAction: string | null;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onApprove: (item: InboxItem) => void;
  onOpenReject: (target: RejectTarget) => void;
  onVerifyMerge: (attemptId: number) => void;
  onAbort: (attemptId: number) => void;
}

export function InboxView({
  views,
  hasToken,
  busyAction,
  onOpenAttempt,
  onApprove,
  onOpenReject,
  onVerifyMerge,
  onAbort,
}: InboxViewProps) {
  const pending = getPendingAttentionItems(views);
  const attempts = views
    ? Object.values(views.diffs.attempts).sort(
        (a, b) => b.attempt_id - a.attempt_id,
      )
    : [];

  const activeAttempts = attempts.filter((a) => {
    const s = a.state.toLowerCase();
    const ds = getAttemptDriverState(views, a.attempt_id);
    return (
      ds === "Running" ||
      (!s.includes("integrated") &&
        !s.includes("cancel") &&
        !s.includes("fail") &&
        !s.includes("complete"))
    );
  });

  return (
    <ScrollArea className="flex-1 bg-bg-base">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-6 p-6">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">Inbox</h1>
          <p className="text-xs text-fg-muted">
            Active attempts and items awaiting arbiter decision.
          </p>
        </div>

        {/* Pending attention */}
        <section className="flex flex-col gap-3">
          <div className="flex items-center justify-between">
            <h2 className="text-xs font-semibold uppercase tracking-wider text-fg-muted">
              Pending Attention
            </h2>
            <Badge variant={pending.length > 0 ? "warn" : "neutral"}>
              {pending.length}
            </Badge>
          </div>

          {pending.length === 0 ? (
            <Card>
              <CardContent className="p-6 text-center text-xs text-fg-subtle">
                All clear. No items currently require your decision.
              </CardContent>
            </Card>
          ) : (
            <div className="flex flex-col gap-2.5">
              {pending.map((item) => {
                const att = item.attention;
                return (
                  <Card
                    key={att.dedupe_key}
                    className="border-status-warn/35"
                  >
                    <CardContent className="p-4 flex flex-col gap-3">
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="flex items-start gap-2 min-w-0">
                          <WarningCircle className="h-4 w-4 shrink-0 text-status-warn mt-0.5" />
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-xs font-semibold text-fg">
                                {att.reason}
                              </span>
                              {att.blocking && (
                                <Badge variant="warn">blocking</Badge>
                              )}
                              {typeof att.work_item_id === "number" && (
                                <Badge variant="neutral" className="font-mono">
                                  WI #{att.work_item_id}
                                </Badge>
                              )}
                              {typeof att.attempt_id === "number" && (
                                <Badge variant="neutral" className="font-mono">
                                  Attempt #{att.attempt_id}
                                </Badge>
                              )}
                            </div>
                            <p className="mt-1 text-xs text-fg-muted break-words">
                              {att.summary}
                            </p>
                          </div>
                        </div>

                        {typeof att.work_item_id === "number" &&
                          typeof att.attempt_id === "number" && (
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() =>
                                onOpenAttempt(
                                  att.work_item_id!,
                                  att.attempt_id!,
                                )
                              }
                            >
                              Open
                              <ArrowRight className="h-3.5 w-3.5" />
                            </Button>
                          )}
                      </div>

                      {att.protected_paths.length > 0 && (
                        <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                          <ShieldWarning className="h-3.5 w-3.5 text-status-warn shrink-0" />
                          {att.protected_paths.map((p) => (
                            <code
                              key={p}
                              className="rounded border border-status-warn/25 bg-status-warn-soft px-1.5 py-0.5 font-mono text-[10px] text-status-warn"
                            >
                              {p}
                            </code>
                          ))}
                        </div>
                      )}

                      <div className="flex flex-wrap items-center gap-2">
                        <Tip label={!hasToken ? READONLY_TOOLTIP : undefined}>
                          <span>
                            <Button
                              variant="success"
                              size="sm"
                              disabled={!hasToken || busyAction !== null}
                              onClick={() => onApprove(item)}
                            >
                              <CheckCircle className="h-3.5 w-3.5" />
                              Approve
                            </Button>
                          </span>
                        </Tip>
                        <Tip label={!hasToken ? READONLY_TOOLTIP : undefined}>
                          <span>
                            <Button
                              variant="danger"
                              size="sm"
                              disabled={!hasToken || busyAction !== null}
                              onClick={() =>
                                onOpenReject({
                                  attemptId: att.attempt_id,
                                  requestId: att.request_id,
                                  dedupeKey: att.dedupe_key,
                                  summary: att.summary,
                                })
                              }
                            >
                              <XCircle className="h-3.5 w-3.5" />
                              Reject
                            </Button>
                          </span>
                        </Tip>
                        {typeof att.attempt_id === "number" && (
                          <>
                            <Tip
                              label={!hasToken ? READONLY_TOOLTIP : undefined}
                            >
                              <span>
                                <Button
                                  variant="outline"
                                  size="sm"
                                  disabled={!hasToken || busyAction !== null}
                                  onClick={() => onVerifyMerge(att.attempt_id!)}
                                >
                                  <GitMerge className="h-3.5 w-3.5" />
                                  Verify & Merge
                                </Button>
                              </span>
                            </Tip>
                            <Tip
                              label={!hasToken ? READONLY_TOOLTIP : undefined}
                            >
                              <span>
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={!hasToken || busyAction !== null}
                                  onClick={() => onAbort(att.attempt_id!)}
                                >
                                  <StopCircle className="h-3.5 w-3.5 text-status-danger" />
                                  Abort
                                </Button>
                              </span>
                            </Tip>
                          </>
                        )}
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </section>

        {/* Active attempts */}
        <section className="flex flex-col gap-3">
          <div className="flex items-center justify-between">
            <h2 className="text-xs font-semibold uppercase tracking-wider text-fg-muted">
              Active Attempts
            </h2>
            <Badge variant="neutral">{activeAttempts.length}</Badge>
          </div>

          {activeAttempts.length === 0 ? (
            <Card>
              <CardContent className="p-6 text-center text-xs text-fg-subtle">
                No active attempts right now.
              </CardContent>
            </Card>
          ) : (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
              {activeAttempts.map((att) => {
                const ds = getAttemptDriverState(views, att.attempt_id);
                const driver = getAttemptDriver(views, att.attempt_id);
                const wiTitle =
                  att.work_item_id !== undefined
                    ? views?.diffs.work_items[String(att.work_item_id)]?.title ||
                      `Work item #${att.work_item_id}`
                    : `Attempt #${att.attempt_id}`;
                return (
                  <Card key={att.attempt_id}>
                    <CardContent className="p-4 flex flex-col gap-3">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            {ds === "Running" && (
                              <SpinnerGap className="h-3.5 w-3.5 animate-spin text-accent shrink-0" />
                            )}
                            <span className="font-mono text-[11px] text-fg-subtle">
                              #{att.attempt_id}
                            </span>
                            <Badge variant={stateTone(att.state)}>
                              {att.state}
                            </Badge>
                          </div>
                          <div className="mt-1 truncate text-xs font-semibold text-fg">
                            {wiTitle}
                          </div>
                        </div>
                        <Badge variant="neutral">{driverLabel(driver)}</Badge>
                      </div>

                      <div className="flex items-center justify-between text-[11px] text-fg-subtle font-mono">
                        <span>{att.changed_paths.length} files changed</span>
                        <span>{ds}</span>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        {att.work_item_id !== undefined && (
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={() =>
                              onOpenAttempt(att.work_item_id!, att.attempt_id)
                            }
                          >
                            Open Thread
                          </Button>
                        )}
                        <Tip
                          label={
                            !hasToken
                              ? READONLY_TOOLTIP
                              : ds === "Running"
                                ? "Wait for running driver to finish"
                                : undefined
                          }
                        >
                          <span>
                            <Button
                              variant="success"
                              size="sm"
                              disabled={
                                !hasToken ||
                                ds === "Running" ||
                                busyAction !== null
                              }
                              onClick={() => onVerifyMerge(att.attempt_id)}
                            >
                              <GitMerge className="h-3.5 w-3.5" />
                              Verify
                            </Button>
                          </span>
                        </Tip>
                        <Tip label={!hasToken ? READONLY_TOOLTIP : undefined}>
                          <span>
                            <Button
                              variant="danger"
                              size="sm"
                              disabled={!hasToken || busyAction !== null}
                              onClick={() => onAbort(att.attempt_id)}
                            >
                              Abort
                            </Button>
                          </span>
                        </Tip>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </section>
      </div>
    </ScrollArea>
  );
}
