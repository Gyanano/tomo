import { ArrowUUpLeft, CheckCircle, Package, XCircle } from "@phosphor-icons/react";
import type { ChatRun, ResultMark } from "@/lib/types";
import { deviceOfChannel } from "@/lib/devices";
import { useI18n } from "@/lib/i18n";
import { runTarget, sameTask, useResults, type ResultTarget } from "@/lib/results";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Tip } from "@/components/ui/tooltip";

function Mark({
  target,
  mark,
  compact,
  className,
}: {
  target: ResultTarget;
  mark: ResultMark;
  compact?: boolean;
  className?: string;
}) {
  const { t } = useI18n();
  const results = useResults();
  const shown = sameTask(results.shown, target);
  const parts = [
    mark.undone && t("undo.undone"),
    mark.checked === true && !mark.undone && t("results.passed"),
    mark.checked === false && t("results.notPassed"),
    mark.files > 0 && t("results.fileCount", { count: mark.files }),
  ].filter(Boolean);
  const words = parts.length > 0 ? parts.join(" · ") : t("results.title");
  const Icon = mark.undone ? ArrowUUpLeft : mark.checked === true ? CheckCircle : mark.checked === false ? XCircle : Package;
  const button = (
    <Button
      variant="outline"
      size="sm"
      type="button"
      aria-pressed={shown}
      aria-label={compact ? `${t("results.show")}: ${words}` : undefined}
      data-testid={`result-badge-${target.run ?? target.item}`}
      onClick={(e) => {
        e.stopPropagation();
        results.open(target);
      }}
      className={cn(
        "h-6 shrink-0 gap-1 rounded-full px-2 text-[10px] font-medium text-fg-muted hover:text-fg",
        shown && "border-accent text-fg",
        className,
      )}
    >
      <Icon
        weight={mark.checked === null || mark.undone ? "regular" : "fill"}
        className={cn(
          "h-3.5 w-3.5 shrink-0",
          !mark.undone && mark.checked === true && "text-status-ok",
          !mark.undone && mark.checked === false && "text-status-danger",
        )}
      />
      {compact ? (mark.files > 0 ? <span className="tabular-nums">{mark.files}</span> : null) : <span>{words}</span>}
    </Button>
  );
  return <Tip label={compact ? words : t("results.show")}>{button}</Tip>;
}

/** Leads to the result of a task of the open project. Shows nothing while there is none. */
export function ItemResult({ item, title, compact, className }: {
  item: number;
  title: string;
  compact?: boolean;
  className?: string;
}) {
  const { marks, repo } = useResults();
  const mark = marks[String(item)];
  if (!mark || !repo) return null;
  const target = { repo, item, title, version: JSON.stringify(mark) };
  return <Mark target={target} mark={mark} compact={compact} className={className} />;
}

/** Leads to the result of a task of a chat, wherever it ran. */
export function RunResult({ run, compact, className }: {
  run: ChatRun;
  compact?: boolean;
  className?: string;
}) {
  const files = run.files?.length ?? 0;
  const checked = run.checked ?? null;
  // The files of a chat of another device are over there.
  if (deviceOfChannel(run.channel_id)) return null;
  if (run.status !== "done" && checked === null && files === 0 && !run.progress) return null;
  return <Mark target={runTarget(run)} mark={{ checked, files, undone: run.undone }} compact={compact} className={className} />;
}
