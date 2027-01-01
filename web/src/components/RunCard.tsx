import { memo } from "react";
import {
  CheckCircle,
  SpinnerGap,
  StopCircle,
  WarningCircle,
  WifiSlash,
  XCircle,
} from "@phosphor-icons/react";
import type { BotProfile, ChatRun } from "@/lib/types";
import { deviceOfChannel, useAwayDevice } from "@/lib/devices";
import { formatMoment } from "@/lib/humanize";
import { useI18n, type TranslateFn, type TranslationKey } from "@/lib/i18n";
import { BotAvatar } from "@/components/BotAvatar";
import { FailedCheckHint } from "@/components/HandoffCard";
import { QuestionCard } from "@/components/QuestionCard";
import { RunProgress } from "@/components/RunProgress";
import { RunFiles } from "@/components/RunFiles";
import { RunResult } from "@/components/ResultBadge";
import { TicketLink } from "@/components/TicketLink";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";

const REASONS: Record<string, TranslationKey> = {
  question: "run.question",
  checks: "run.checks",
  conflict: "run.conflict",
  merge: "run.merge",
  untrusted: "run.untrusted",
  interrupted: "run.interrupted",
  review: "run.review",
};

/** When the engine of a task has quota again, if that is what it waits for. */
function quotaAt(run: ChatRun): number | null {
  const at = run.status === "needs_you" && run.reason?.startsWith("quota:") ? Number(run.reason.slice(6)) : NaN;
  return Number.isFinite(at) ? at : null;
}

/** The status in words, with the time when it is about waiting. */
export function runStatusText(run: ChatRun, t: TranslateFn): string {
  const at = quotaAt(run);
  return at === null ? t(runStatusKey(run)) : t("run.quota", { time: formatMoment(at) });
}

function runStatusKey(run: ChatRun): TranslationKey {
  switch (run.status) {
    case "working":
      return "run.working";
    case "needs_you":
      return REASONS[run.reason ?? ""] ?? "run.review";
    case "done":
      // A check-only task counts as merged too, but it changed nothing.
      if (run.undone) return "run.undone";
      return run.merged && run.changed_files !== 0 ? "run.doneMerged" : "run.done";
    case "failed":
      return "run.failed";
    default:
      return "run.stopped";
  }
}

export function RunIcon({ run }: { run: ChatRun }) {
  const size = "h-3.5 w-3.5 shrink-0";
  if (useAwayDevice(run)) return <WifiSlash className={`${size} text-status-warn`} />;
  switch (run.status) {
    case "working":
      return <SpinnerGap className={`${size} animate-spin text-fg-muted`} />;
    case "needs_you":
      return <WarningCircle className={`${size} text-status-warn`} weight="fill" />;
    case "done":
      return <CheckCircle className={`${size} text-status-ok`} weight="fill" />;
    case "failed":
      return <XCircle className={`${size} text-status-danger`} weight="fill" />;
    default:
      return <StopCircle className={`${size} text-fg-subtle`} weight="fill" />;
  }
}

/** Live state of a task that a main chat started, in whatever project it runs. */
export const RunCard = memo(function RunCard({
  run,
  botById,
  token,
  hasToken,
  onOpen,
  onAnswered,
}: {
  run: ChatRun;
  botById: Map<string, BotProfile>;
  token: string | null;
  hasToken: boolean;
  onOpen: (run: ChatRun) => void;
  onAnswered: () => void;
}) {
  const { t } = useI18n();
  const away = useAwayDevice(run);
  const lead = botById.get(run.lead_bot_id) ?? null;
  const asks = run.status === "needs_you" && run.reason === "question";
  return (
    <Card data-testid={`run-card-${run.id}`} className="flex w-full flex-col gap-2 p-3">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        {lead && <BotAvatar avatar={lead.avatar} size={20} label={lead.name} />}
        <span className="min-w-0 flex-1 truncate text-xs font-semibold text-fg">
          {run.title}
        </span>
        <TicketLink ticket={run.ticket} />
        <Badge variant="neutral" className="max-w-[45%] truncate text-[10px]">
          {run.project}
        </Badge>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-fg-muted">
        <span className="flex min-w-0 items-center gap-1.5">
          <RunIcon run={run} />
          <span>{away ? t("devices.taskAway", { name: away.name }) : runStatusText(run, t)}</span>
          {run.team.length > 0 && (
            <span className="text-fg-subtle">
              · {t("run.team", { count: run.team.length })}
            </span>
          )}
          {run.status === "done" && !!run.changed_files && (
            <span className="text-fg-subtle">
              · {t("run.files", { count: run.changed_files })}
            </span>
          )}
        </span>
        <span className="flex items-center gap-2">
          <RunResult run={run} />
          {run.device ? (
            <span className="text-fg-subtle">{t("devices.runsOn", { name: run.device })}</span>
          ) : (
            <Button variant="outline" size="sm" type="button" onClick={() => onOpen(run)}>
              {run.status === "needs_you" && !asks ? t("run.handle") : t("run.open")}
            </Button>
          )}
        </span>
      </div>
      {run.progress && <RunProgress progress={run.progress} />}
      {run.ordered_by && (
        <p className="text-[11px] text-fg-muted">{t("devices.orderedBy", { who: run.ordered_by })}</p>
      )}
      {typeof run.push === "string" && (
        <p className={run.push ? "text-[11px] text-status-warn [overflow-wrap:anywhere]" : "text-[11px] text-fg-muted"}>
          {run.push ? t("push.failed", { reason: run.push }) : t("push.done")}
        </p>
      )}
      {!deviceOfChannel(run.channel_id) && <RunFiles run={run} token={token} disabled={!hasToken} />}
      {run.status !== "working" && <FailedCheckHint by={run.failed_check_by} />}
      {asks && run.device && (
        <p className="text-[11px] text-fg-muted">{t("devices.answerHere")}</p>
      )}
      {asks && !run.device && (
        <QuestionCard
          attemptId={run.attempt_id}
          token={token}
          repoPath={run.repo_path}
          hasToken={hasToken}
          onAnswered={onAnswered}
        />
      )}
    </Card>
  );
});
